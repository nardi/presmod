//! Contains `ProjectDiff`, the poster changes between two revisions of a project, and
//! the functions that load the revisions and match their modules and poster items.
//!
//! The comparison works on `PosterContent`, a text form of a poster that owns its
//! strings. The two revisions then need no shared lifetime, and the JSON output in
//! `diff_json.rs` needs only the text and the two project indexes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;
use std::hash::Hash;
use std::io;
use std::path::{Path, PathBuf};

use crate::cache::Cache;
use crate::checks::{CheckSelection, check_project, select_checked_modules};
use crate::code_changes::{CodeChange, DemonstrationSources, SourceRevision, create_code_changes};
use crate::command_error::CommandError;
use crate::coverage::CoverageReport;
use crate::diff_model::{
    Change, ChapterContent, ChapterIdentity, DeclarationKind, DemonstrationChange,
    DemonstrationContent, EntryContent, OrderChange, PosterContent,
};
use crate::docstrings::{Docstring, write_cleaned_docstring};
use crate::git::{CommitReader, GitRepository, Revision, RevisionRange, select_source_files};
use crate::index::{ModuleId, ProjectIndex, to_module_id};
use crate::markdown::{DemonstrationNumber, write_declaration, write_dedented_code};
use crate::poster_model::{
    ChapterHeading, ChapterItem, DefinitionKind, Demonstration, EntryOrigin, InterfaceSection,
    TestFileItem,
};
use crate::posters::{PosterInputs, create_poster};
use crate::project::{DiskReader, FileReader, Project, ProjectError};
use crate::project_loading::resolve_override_file;
use crate::project_location::{
    LocatedProject, list_project_paths, locate_projects, select_project,
};
use crate::rules::Rule;
use crate::rules::Severity;
use crate::settings::{RuleLevels, SettingsSource, find_project};
use crate::titles::{TitleSource, write_title};
use crate::violations::{RuleViolation, ViolationFile, ViolationSink};

/// A module in the index of the old revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OldModuleId(pub ModuleId);

/// A module in the index of the new revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NewModuleId(pub ModuleId);

/// The source of the file content for one revision.
enum RevisionSource {
    /// The files of a commit.
    Commit(Box<CommitReader>),
    /// The files on disk, with the file from standard input.
    WorkingTree {
        /// The path relative to the project root and the content for the file from
        /// standard input.
        override_file: Option<(String, String)>,
    },
}

/// A loaded project for one revision, with the source of its files.
pub struct RevisionProject {
    /// The project.
    pub project: Project,
    /// The source of the file content.
    source: RevisionSource,
}

impl RevisionProject {
    /// Parses the source module and the test file for the poster of a module.
    pub fn parse_module(&mut self, module: ModuleId) -> Result<(), ProjectError> {
        match &mut self.source {
            RevisionSource::Commit(reader) => self.project.parse_module(module, reader.as_mut()),
            RevisionSource::WorkingTree { override_file } => {
                let project_root = self.project.settings.project_root.clone();
                let mut reader = DiskReader {
                    project_root: &project_root,
                    override_file: override_file.clone(),
                };
                self.project.parse_module(module, &mut reader)
            }
        }
    }
}

/// The options that control how `load_revisions` reads the two revisions.
pub struct RevisionOptions<'o> {
    /// The current directory, which is the start for the search for `pyproject.toml` and
    /// the base for relative paths.
    pub current_directory: &'o Path,
    /// Whether the command uses the cache, which `--no-cache` turns off.
    pub uses_cache: bool,
    /// The revisions.
    pub range: &'o RevisionRange,
    /// The path from `--stdin-filename` and the content from standard input.
    pub override_file: Option<(&'o Path, String)>,
}

/// The two loaded revisions of a project, with the files that git detects as renamed.
pub struct LoadedRevisions {
    /// The old revision.
    pub old: RevisionProject,
    /// The new revision.
    pub new: RevisionProject,
    /// The cache, which both revisions share.
    pub cache: Cache,
    /// The renamed files as pairs of the old and the new path, relative to the project
    /// root.
    pub renames: Vec<(String, String)>,
    /// The commit ID for the old revision.
    pub old_commit: String,
    /// The commit ID for the new revision, or `None` for the working tree.
    pub new_commit: Option<String>,
    /// Whether the `[tool.presmod.lint]` table differs between the revisions.
    pub lint_changed: bool,
}

/// Loads the project in a commit, with the linter configuration in `lint_source`.
/// `lint_source` is `None` when the commit is the new revision.
///
/// `located` is the project on disk. The settings and the files of the commit are at the
/// same paths.
fn load_commit(
    repository: &GitRepository,
    located: &LocatedProject,
    commit: &str,
    lint_source: Option<&SettingsSource>,
    cache: &mut Cache,
) -> Result<(RevisionProject, SettingsSource), CommandError> {
    let language = located.settings.language;
    let project_root = &repository.directory;
    let files = repository.list_files(commit).map_err(CommandError::Git)?;
    let mut reader = CommitReader::new(&files, repository.open_blob_reader());
    let member = located
        .source
        .workspace
        .as_ref()
        .map(|workspace| workspace.location.clone());
    // The settings of the workspace are above the project root when the command runs in
    // the directory of a member. A workspace outside the git repository has no files in a
    // commit, so its settings count as empty.
    let mut workspace_reader = member
        .as_ref()
        .filter(|location| location.workspace_root != *project_root)
        .map(|location| {
            let workspace = GitRepository {
                directory: location.workspace_root.clone(),
            };
            let files = workspace.list_files(commit).unwrap_or_default();
            CommitReader::new(&files, workspace.open_blob_reader())
        });
    let settings_reader = workspace_reader.as_mut().unwrap_or(&mut reader);
    let source = SettingsSource::read(language, project_root.clone(), member, |path| {
        settings_reader
            .read_file(path)
            .map_err(|error| io::Error::new(error.kind(), format!("{error} in the commit")))
    })?;
    let mut settings = source.parse()?;
    if let Some(lint_source) = lint_source {
        settings.lint = lint_source.parse()?.lint;
    }
    let mut source_files = select_source_files(language, &files);
    source_files.retain(|file| located.contains_file(&file.path));
    let project = Project::load(settings, source_files, &mut reader, cache)?;
    let revision_source = RevisionSource::Commit(Box::new(reader));
    let revision = RevisionProject {
        project,
        source: revision_source,
    };
    Ok((revision, source))
}

/// Finds the project from the current directory upward and loads the two revisions.
///
/// In the root of a workspace with several members, the file from standard input or
/// `paths`, which are relative to the current directory, select the member. The result is
/// an error that lists the members when they do not select one.
pub fn load_revisions(
    options: RevisionOptions<'_>,
    paths: &[PathBuf],
) -> Result<LoadedRevisions, CommandError> {
    let (project_root, language) = find_project(options.current_directory)?;
    if options.override_file.is_some() && !options.range.ends_in_working_tree() {
        return Err(CommandError::StdinWithoutWorkingTree);
    }
    let override_file = resolve_override_file(
        &project_root,
        options.current_directory,
        options.override_file,
    )?;
    let repository = GitRepository {
        directory: project_root.clone(),
    };
    let (old_commit, new_revision) = repository
        .resolve_range(options.range)
        .map_err(CommandError::Git)?;
    let renames = repository
        .find_renames(&old_commit, &new_revision)
        .map_err(CommandError::Git)?;
    let mut selected_paths = list_project_paths(
        &project_root,
        options.current_directory,
        paths.iter().map(PathBuf::as_path),
    );
    selected_paths.extend(override_file.iter().map(|(path, _)| path.clone()));
    let projects = locate_projects(project_root.clone(), language)?;
    let located = select_project(projects, None, &selected_paths)?;
    let mut cache = if options.uses_cache {
        Cache::open(&located.settings.cache_dir)
    } else {
        Cache::disabled()
    };
    let new_commit = match &new_revision {
        Revision::Commit { id } => Some(id.clone()),
        Revision::WorkingTree => None,
    };
    let (new, new_source) = match new_revision {
        Revision::Commit { id } => load_commit(&repository, &located, &id, None, &mut cache)
            .map_err(|error| located.describe_error(error))?,
        Revision::WorkingTree => {
            let mut reader = DiskReader {
                project_root: &project_root,
                override_file: override_file.clone(),
            };
            let project = Project::load(
                located.settings.clone(),
                located.files.clone(),
                &mut reader,
                &mut cache,
            )
            .map_err(|error| located.describe_error(error.into()))?;
            let source = RevisionSource::WorkingTree { override_file };
            (RevisionProject { project, source }, located.source.clone())
        }
    };
    let (old, old_source) = load_commit(
        &repository,
        &located,
        &old_commit,
        Some(&new_source),
        &mut cache,
    )
    .map_err(|error| located.describe_error(error))?;
    Ok(LoadedRevisions {
        old,
        new,
        cache,
        renames,
        old_commit,
        new_commit,
        lint_changed: old_source.lint_tables() != new_source.lint_tables(),
    })
}

/// Returns the cleaned text of an optional docstring, or an empty text.
fn clean_docstring(docstring: Option<&Docstring<'_>>) -> String {
    let mut text = String::new();
    if let Some(docstring) = docstring {
        write_cleaned_docstring(docstring, &mut text);
    }
    text
}

/// Returns the entry content for an item in `__all__`.
fn create_entry_content(
    index: &ProjectIndex,
    name: &str,
    origin: &EntryOrigin<'_>,
) -> EntryContent {
    let mut declaration = String::new();
    let mut docstring = String::new();
    // Writing into a `String` never returns an error.
    let kind = match origin {
        EntryOrigin::Definition(definition) => {
            let _ = write_declaration(&mut declaration, name, &definition.kind, &mut String::new());
            docstring = clean_docstring(definition.docstring.as_ref());
            match definition.kind {
                DefinitionKind::Function { .. } => DeclarationKind::Signature,
                _ => DeclarationKind::Declaration,
            }
        }
        EntryOrigin::Reexport {
            module,
            definition_name,
        } => {
            let path = index.module_path(*module);
            let _ = write!(declaration, "from {path} import {definition_name}");
            if *definition_name != name {
                let _ = write!(declaration, " as {name}");
            }
            declaration.push('\n');
            DeclarationKind::Import
        }
        EntryOrigin::ModuleReexport { module } => {
            let _ = writeln!(declaration, "import {}", index.module_path(*module));
            DeclarationKind::Import
        }
        EntryOrigin::ExternalImport { module, name } => {
            let _ = match name {
                Some(name) => writeln!(declaration, "from {module} import {name}"),
                None => writeln!(declaration, "import {module}"),
            };
            DeclarationKind::Import
        }
        EntryOrigin::Extern { header } => {
            let _ = match header {
                Some(header) => writeln!(declaration, "cdef extern from \"{header}\""),
                None => writeln!(declaration, "cdef extern from *"),
            };
            DeclarationKind::Import
        }
        EntryOrigin::Unresolved => DeclarationKind::Declaration,
    };
    EntryContent {
        name: name.to_owned(),
        kind,
        declaration,
        docstring,
    }
}

/// Returns the demonstration content for a demonstration with its number.
fn create_demonstration_content(
    demonstration: &Demonstration<'_>,
    number: DemonstrationNumber,
) -> DemonstrationContent {
    let anchor = demonstration.anchor;
    let name = match anchor.class_name {
        Some(class_name) => format!("{class_name}.{}", anchor.function_name),
        None => anchor.function_name.to_owned(),
    };
    let mut title = String::new();
    let mut body = String::new();
    // Writing into a `String` never returns an error.
    let _ = write_title(
        &mut title,
        demonstration.title,
        anchor.function_name,
        TitleSource::Function,
    );
    if let Some(code) = demonstration.body {
        let _ = write_dedented_code(&mut body, code);
    }
    let mut docstring = String::new();
    if let crate::titles::Title::Docstring(paragraph) = demonstration.title {
        docstring.push_str(paragraph.trim());
    }
    let description = clean_docstring(demonstration.description.as_ref());
    if !description.is_empty() {
        docstring.push_str("\n\n");
        docstring.push_str(&description);
    }
    DemonstrationContent {
        name,
        number: number.to_string(),
        title,
        description,
        docstring,
        body,
    }
}

/// Creates the poster for a parsed module and returns its content as text.
pub fn create_poster_content(project: &Project, module: ModuleId) -> PosterContent {
    let index = &project.index;
    let test_file = index.test_file(module);
    // The rule violations on the poster are not part of the comparison, so the sink
    // uses the default rule levels.
    let levels = RuleLevels(Rule::ALL.map(Rule::default_level));
    let mut sink = ViolationSink::new(levels, levels);
    let inputs = PosterInputs {
        index,
        project_root: &project.settings.project_root,
        module,
        source: project
            .module_source(module)
            .expect("The source module is parsed."),
        test_source: test_file.and_then(|test_file| project.test_source(test_file)),
        coverage: None,
    };
    let poster = create_poster(&inputs, &mut sink);
    let mut content = PosterContent {
        overview: clean_docstring(poster.overview.as_ref()),
        ..PosterContent::default()
    };
    if let InterfaceSection::Declared(entries) = &poster.interface {
        content.entries = entries
            .iter()
            .map(|entry| create_entry_content(index, entry.name, &entry.origin))
            .collect();
        for entry in entries {
            if let EntryOrigin::Definition(definition) = &entry.origin {
                // A name that occurs twice in `__all__` has its demonstrations only in the
                // first entry.
                let references = content.references.entry(entry.name.to_owned());
                references.or_default().extend(&definition.demonstrations);
            }
        }
    }
    let numbering = poster.demonstrations.numbering();
    let mut chapter_number = 0;
    let crate::poster_model::DemonstrationsSection::TestFile {
        introduction,
        items,
        ..
    } = &poster.demonstrations
    else {
        return content;
    };
    content.introduction = clean_docstring(introduction.as_ref());
    for item in items {
        let chapter = match item {
            TestFileItem::Code(code) => {
                let _ = write_dedented_code(&mut content.helper_code, *code);
                continue;
            }
            TestFileItem::Chapter(chapter) => chapter,
        };
        chapter_number += 1;
        let number = DemonstrationNumber {
            chapter: chapter_number,
            demonstration: None,
            numbering,
        };
        let mut title = String::new();
        let (identity, introduction) = match &chapter.heading {
            ChapterHeading::Untitled => (ChapterIdentity::Untitled, None),
            ChapterHeading::TestClass {
                name,
                title: class_title,
                introduction,
                ..
            } => {
                let _ = write_title(&mut title, *class_title, name, TitleSource::Class);
                let name = (*name).to_owned();
                (ChapterIdentity::TestClass { name }, introduction.as_ref())
            }
        };
        content.chapters.push(ChapterContent {
            identity,
            number: number.to_string(),
            title,
            introduction: clean_docstring(introduction),
        });
        let mut demonstration_number = 0;
        for item in &chapter.items {
            match item {
                ChapterItem::Code(code) => {
                    let _ = write_dedented_code(&mut content.helper_code, *code);
                }
                ChapterItem::Demonstration(demonstration) => {
                    demonstration_number += 1;
                    let number = DemonstrationNumber {
                        demonstration: Some(demonstration_number),
                        ..number
                    };
                    let demonstration = create_demonstration_content(demonstration, number);
                    content.demonstrations.push(demonstration);
                }
            }
        }
    }
    content
}

/// Returns the change for a text that exists in both revisions.
fn compare_texts(old: String, new: String) -> Change<String> {
    if old == new {
        Change::Unchanged(new)
    } else {
        Change::Changed { old, new }
    }
}

/// Matches the items of two lists by key.
///
/// The result contains the new items in the new order, followed by the removed items
/// in the old order. `is_same` compares the content of two matched items.
pub(crate) fn match_items<T, K: Eq + Hash>(
    old: Vec<T>,
    new: Vec<T>,
    key: impl Fn(&T) -> K,
    is_same: impl Fn(&T, &T) -> bool,
) -> Vec<Change<T>> {
    // A key can occur more than once, as in an `__all__` with a repeated name. The
    // occurrences then match in order.
    let mut positions: HashMap<K, VecDeque<usize>> = HashMap::new();
    for (position, item) in old.iter().enumerate() {
        positions.entry(key(item)).or_default().push_back(position);
    }
    let mut old_items: Vec<Option<T>> = old.into_iter().map(Some).collect();
    let mut changes = Vec::with_capacity(new.len());
    for item in new {
        let old_item = positions
            .get_mut(&key(&item))
            .and_then(VecDeque::pop_front)
            .and_then(|position| old_items[position].take());
        changes.push(match old_item {
            None => Change::Added(item),
            Some(old_item) if is_same(&old_item, &item) => Change::Unchanged(item),
            Some(old_item) => Change::Changed {
                old: old_item,
                new: item,
            },
        });
    }
    changes.extend(old_items.into_iter().flatten().map(Change::Removed));
    changes
}

/// Returns the order change for two lists of matched keys.
///
/// `matched_old` contains the keys of the matched items in the old order, under their
/// new names. `new_order` contains the keys of all new items in the new order.
fn compare_order(
    matched_old: Vec<&str>,
    matched_new: Vec<&str>,
    new_order: Vec<&str>,
) -> OrderChange {
    if matched_old == matched_new {
        OrderChange::Unchanged
    } else {
        OrderChange::Changed(new_order.into_iter().map(str::to_owned).collect())
    }
}

/// Returns whether two demonstrations have the same content, apart from the number.
fn is_same_demonstration(old: &DemonstrationContent, new: &DemonstrationContent) -> bool {
    old.title == new.title && old.description == new.description && old.body == new.body
}

/// Returns whether two demonstrations have the same body, except for the function name.
///
/// The body of a property test contains the function header, which contains the name.
fn has_same_body(old: &DemonstrationContent, new: &DemonstrationContent) -> bool {
    let create_header = |name: &str| format!("fn {}", name.rsplit('.').next().unwrap_or(name));
    let renamed_body = old
        .body
        .replacen(&create_header(&old.name), &create_header(&new.name), 1);
    old.body == new.body || renamed_body == new.body
}

/// Matches the demonstrations by qualified name and detects the renamed tests.
///
/// A removed and an added test with the same docstring and the same body are one
/// renamed test, at the position of the added test.
fn match_demonstrations(
    old: Vec<DemonstrationContent>,
    new: Vec<DemonstrationContent>,
) -> Vec<DemonstrationChange> {
    let changes = match_items(old, new, |item| item.name.clone(), is_same_demonstration);
    let mut removed: Vec<Option<DemonstrationContent>> = changes
        .iter()
        .filter_map(|change| match change {
            Change::Removed(item) => Some(Some(item.clone())),
            _ => None,
        })
        .collect();
    let mut result = Vec::with_capacity(changes.len());
    for change in changes {
        let renamed = match &change {
            Change::Added(new) => removed.iter_mut().find_map(|slot| {
                slot.take_if(|old| old.docstring == new.docstring && has_same_body(old, new))
            }),
            _ => None,
        };
        let change = match (change, renamed) {
            (Change::Added(new), Some(old)) => DemonstrationChange {
                renamed_from: Some(old.name.clone()),
                change: if is_same_demonstration(&old, &new) {
                    Change::Unchanged(new)
                } else {
                    Change::Changed { old, new }
                },
            },
            (Change::Removed(old), _) => {
                // A removed test that became a rename is already in the result.
                if !removed.iter().flatten().any(|item| item.name == old.name) {
                    continue;
                }
                DemonstrationChange {
                    renamed_from: None,
                    change: Change::Removed(old),
                }
            }
            (change, _) => DemonstrationChange {
                renamed_from: None,
                change,
            },
        };
        result.push(change);
    }
    result
}

/// All poster changes for a matched module.
#[derive(Clone, Debug, PartialEq)]
pub struct PosterDiff {
    /// The change to the module docstring.
    pub overview: Change<String>,
    /// The changes to the entries, in the new `__all__` order, followed by the removed
    /// entries.
    pub entries: Vec<Change<EntryContent>>,
    /// The change to the order of the matched entries.
    pub entry_order: OrderChange,
    /// The change to the test file docstring.
    pub introduction: Change<String>,
    /// The changes to the chapters, in the new order, followed by the removed chapters.
    pub chapters: Vec<Change<ChapterContent>>,
    /// The changes to the demonstrations, in the new order, followed by the removed
    /// demonstrations.
    pub demonstrations: Vec<DemonstrationChange>,
    /// The change to the order of the matched demonstrations.
    pub demonstration_order: OrderChange,
    /// The change to the code outside the demonstrations.
    pub helper_code: Change<String>,
}

impl PosterDiff {
    /// Compares the content of two posters.
    pub fn new(old: PosterContent, new: PosterContent) -> PosterDiff {
        let old_entry_names: Vec<String> =
            old.entries.iter().map(|entry| entry.name.clone()).collect();
        let entries = match_items(
            old.entries,
            new.entries,
            |entry| entry.name.clone(),
            |old, new| old.declaration == new.declaration && old.docstring == new.docstring,
        );
        let matched_entries: Vec<&str> = entries
            .iter()
            .filter(|change| matches!(change, Change::Unchanged(_) | Change::Changed { .. }))
            .map(|change| change.latest().name.as_str())
            .collect();
        let entry_order = compare_order(
            old_entry_names
                .iter()
                .map(String::as_str)
                .filter(|name| matched_entries.contains(name))
                .collect(),
            matched_entries.clone(),
            entries
                .iter()
                .filter(|change| !matches!(change, Change::Removed(_)))
                .map(|change| change.latest().name.as_str())
                .collect(),
        );
        let chapters = match_items(
            old.chapters,
            new.chapters,
            |chapter| chapter.identity.clone(),
            |old, new| old.title == new.title && old.introduction == new.introduction,
        );
        let old_demonstration_names: Vec<String> = old
            .demonstrations
            .iter()
            .map(|item| item.name.clone())
            .collect();
        let demonstrations = match_demonstrations(old.demonstrations, new.demonstrations);
        // A renamed test is compared under its new name.
        let new_names: HashMap<&str, &str> = demonstrations
            .iter()
            .map(|item| {
                let new_name = item.change.latest().name.as_str();
                (item.renamed_from.as_deref().unwrap_or(new_name), new_name)
            })
            .collect();
        let matched_demonstrations: Vec<&str> = demonstrations
            .iter()
            .filter(|item| match item.change {
                Change::Unchanged(_) | Change::Changed { .. } => true,
                Change::Added(_) => item.renamed_from.is_some(),
                Change::Removed(_) => false,
            })
            .map(|item| item.change.latest().name.as_str())
            .collect();
        let demonstration_order = compare_order(
            old_demonstration_names
                .iter()
                .filter_map(|name| new_names.get(name.as_str()).copied())
                .filter(|name| matched_demonstrations.contains(name))
                .collect(),
            matched_demonstrations,
            demonstrations
                .iter()
                .filter(|item| !matches!(item.change, Change::Removed(_)))
                .map(|item| item.change.latest().name.as_str())
                .collect(),
        );
        PosterDiff {
            overview: compare_texts(old.overview, new.overview),
            entries,
            entry_order,
            introduction: compare_texts(old.introduction, new.introduction),
            chapters,
            demonstrations,
            demonstration_order,
            helper_code: compare_texts(old.helper_code, new.helper_code),
        }
    }

    /// Returns whether the two posters show the same content.
    pub fn is_empty(&self) -> bool {
        self.overview.is_unchanged()
            && self.entries.iter().all(Change::is_unchanged)
            && self.entry_order == OrderChange::Unchanged
            && self.introduction.is_unchanged()
            && self.chapters.iter().all(Change::is_unchanged)
            && self
                .demonstrations
                .iter()
                .all(|item| item.renamed_from.is_none() && item.change.is_unchanged())
            && self.demonstration_order == OrderChange::Unchanged
            && self.helper_code.is_unchanged()
    }
}

/// A change to a module.
#[derive(Clone, Debug, PartialEq)]
pub enum ModuleChange {
    /// The module is only in the new revision.
    Added { new: NewModuleId },
    /// The module is only in the old revision.
    Removed {
        old: OldModuleId,
        /// The nearest module before the removed module in the old storyline that is also
        /// in the new revision, or `None` if no such module comes before it.
        after: Option<NewModuleId>,
    },
    /// The module is in both revisions. The paths differ for a moved module.
    Matched {
        old: OldModuleId,
        new: NewModuleId,
        poster: Box<PosterDiff>,
        /// The code changes in the source module.
        code: Vec<CodeChange>,
    },
}

/// The mark for a module in a changed storyline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorylineMark {
    /// The module is in both revisions at the same module path.
    Unchanged,
    /// The module is only in the new revision.
    Added,
    /// The module is in both revisions at a different module path.
    Moved,
}

/// A module in a changed storyline, with its mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorylineEntry {
    /// The module.
    pub module: NewModuleId,
    /// The mark.
    pub mark: StorylineMark,
}

/// The new storyline for a package whose storyline changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorylineChange {
    /// The package.
    pub package: NewModuleId,
    /// The modules in the new storyline.
    pub entries: Vec<StorylineEntry>,
    /// The modules that were in the old storyline and are not in the new revision.
    pub removed: Vec<OldModuleId>,
}

/// Whether a rule violation exists only in the new or only in the old revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViolationChangeKind {
    /// The rule violation exists only in the new revision.
    Introduced,
    /// The rule violation exists only in the old revision.
    Resolved,
}

/// A rule violation that exists in only one of the two revisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViolationChange {
    /// The revision that contains the rule violation.
    pub kind: ViolationChangeKind,
    /// The rule.
    pub rule: Rule,
    /// The severity in the revision that contains the rule violation.
    pub severity: Severity,
    /// The module path in the new revision, or in the old revision for a removed module.
    /// For a test file without a source module, this is the path of the test file.
    pub module: String,
    /// The name or text that the rule violation is about, if it is about one.
    pub subject: Option<String>,
}

/// The poster changes between two revisions of a project.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectDiff {
    /// The packages whose storyline changed, along the new storyline.
    pub storylines: Vec<StorylineChange>,
    /// The changed modules along the new storyline. A removed module is at its position
    /// in the old storyline.
    pub modules: Vec<ModuleChange>,
    /// The introduced rule violations in the order of `presmod check`, followed by the
    /// resolved rule violations.
    pub violations: Vec<ViolationChange>,
    /// Whether the `[tool.presmod.lint]` table differs between the revisions.
    pub lint_changed: bool,
}

impl ProjectDiff {
    /// Returns whether a poster or a storyline changed, with the indexes of the old and
    /// the new revision. A module with only code changes has no poster change.
    pub fn has_poster_change(&self, old: &ProjectIndex, new: &ProjectIndex) -> bool {
        !self.storylines.is_empty()
            || self.modules.iter().any(|change| match change {
                ModuleChange::Matched {
                    old: old_module,
                    new: new_module,
                    poster,
                    ..
                } => {
                    !poster.is_empty()
                        || old.module_path(old_module.0) != new.module_path(new_module.0)
                }
                ModuleChange::Added { .. } | ModuleChange::Removed { .. } => true,
            })
    }

    /// Returns whether an introduced rule violation has the severity error.
    pub fn has_introduced_error(&self) -> bool {
        self.violations.iter().any(|violation| {
            violation.kind == ViolationChangeKind::Introduced
                && violation.severity == Severity::Error
        })
    }
}

/// The modules that are in both revisions, in both directions.
pub struct ModuleMatching {
    /// The new module for each old module.
    pub old_to_new: Vec<Option<NewModuleId>>,
    /// The old module for each new module.
    pub new_to_old: Vec<Option<OldModuleId>>,
}

/// Matches the modules of two revisions by file path, with the renames from git.
pub fn match_modules(
    old: &ProjectIndex,
    new: &ProjectIndex,
    renames: &[(String, String)],
) -> ModuleMatching {
    let renames: HashMap<&str, &str> = renames
        .iter()
        .map(|(old_path, new_path)| (old_path.as_str(), new_path.as_str()))
        .collect();
    let mut matching = ModuleMatching {
        old_to_new: vec![None; old.module_count()],
        new_to_old: vec![None; new.module_count()],
    };
    for module in old.module_ids() {
        let path = old.module_file(module);
        let new_path = renames.get(path).copied().unwrap_or(path);
        let Some(new_module) = new.layout.find_module_file(new_path).map(to_module_id) else {
            continue;
        };
        if matching.new_to_old[new_module.index()].is_none() {
            matching.old_to_new[module.index()] = Some(NewModuleId(new_module));
            matching.new_to_old[new_module.index()] = Some(OldModuleId(module));
        }
    }
    matching
}

/// Returns the modules along the storyline, with each package before its contents.
fn walk_storyline(index: &ProjectIndex) -> Vec<ModuleId> {
    let mut order = Vec::with_capacity(index.module_count());
    let mut stack = vec![index.top_package()];
    while let Some(module) = stack.pop() {
        order.push(module);
        stack.extend(
            index
                .contents(module)
                .iter()
                .rev()
                .map(|entry| entry.module),
        );
    }
    order
}

/// Returns whether the source module or the test file of a module is selected.
pub fn is_selected(index: &ProjectIndex, module: ModuleId, selection: &CheckSelection) -> bool {
    let test_file = index.test_file(module);
    selection.contains(index.module_file(module))
        || test_file
            .is_some_and(|test_file| selection.contains(&index.layout.test_files[test_file].path))
}

/// Returns the storyline change for a package, or `None` if its storyline is the same.
fn compare_storyline(
    old: &ProjectIndex,
    new: &ProjectIndex,
    matching: &ModuleMatching,
    package: (OldModuleId, NewModuleId),
) -> Option<StorylineChange> {
    let (old_package, new_package) = package;
    let mut entries = Vec::new();
    for entry in new.contents(new_package.0) {
        let mark = match matching.new_to_old[entry.module.index()] {
            None => StorylineMark::Added,
            Some(old_module) if old.module_path(old_module.0) != new.module_path(entry.module) => {
                StorylineMark::Moved
            }
            Some(_) => StorylineMark::Unchanged,
        };
        entries.push(StorylineEntry {
            module: NewModuleId(entry.module),
            mark,
        });
    }
    let mut removed = Vec::new();
    let mut matched_old = Vec::new();
    for entry in old.contents(old_package.0) {
        match matching.old_to_new[entry.module.index()] {
            None => removed.push(OldModuleId(entry.module)),
            Some(new_module) => matched_old.push(new_module),
        }
    }
    let matched_new: Vec<NewModuleId> = entries
        .iter()
        .filter(|entry| entry.mark != StorylineMark::Added)
        .map(|entry| entry.module)
        .collect();
    let is_same = removed.is_empty()
        && matched_old == matched_new
        && entries
            .iter()
            .all(|entry| entry.mark == StorylineMark::Unchanged);
    (!is_same).then_some(StorylineChange {
        package: new_package,
        entries,
        removed,
    })
}

/// The comparison key for a rule violation: the rule, the module and the subject.
type ViolationKey = (Rule, String, Option<String>);

/// Returns the comparison key for a rule violation in `index`.
///
/// With `new_modules`, `index` is the old index, and a matched module has the module
/// path from the new index.
fn create_violation_key(
    index: &ProjectIndex,
    new_modules: Option<(&ProjectIndex, &[Option<NewModuleId>])>,
    violation: &RuleViolation<'_>,
) -> ViolationKey {
    // A test file without a source module is the error value.
    let module = match violation.file {
        ViolationFile::SourceModule { module } | ViolationFile::Companion { module, .. } => {
            Ok(module)
        }
        ViolationFile::TestFile { test_file } => {
            index.test_file_modules(test_file).next().ok_or(test_file)
        }
    };
    let module = match module {
        Ok(module) => {
            let new_module = new_modules.and_then(|(new_index, old_to_new)| {
                old_to_new[module.index()].map(|new_module| (new_index, new_module.0))
            });
            let (index, module) = new_module.unwrap_or((index, module));
            index.module_path(module).to_owned()
        }
        Err(test_file) => index.layout.test_files[test_file].path.clone(),
    };
    let subject = violation.subject.as_deref().map(str::to_owned);
    (violation.rule, module, subject)
}

/// Returns the rule violations in `violations` whose keys are not in `other_keys`.
///
/// Equal keys match in order, so a key that occurs twice in `keys` and once in
/// `other_keys` gives one result.
fn select_unmatched_violations(
    violations: &[RuleViolation<'_>],
    keys: Vec<ViolationKey>,
    other_keys: &[ViolationKey],
    kind: ViolationChangeKind,
) -> Vec<ViolationChange> {
    let mut remaining: HashMap<&ViolationKey, usize> = HashMap::new();
    for key in other_keys {
        *remaining.entry(key).or_default() += 1;
    }
    let mut changes = Vec::new();
    for (violation, key) in violations.iter().zip(keys) {
        match remaining.get_mut(&key) {
            Some(count) if *count > 0 => *count -= 1,
            _ => changes.push(ViolationChange {
                kind,
                rule: key.0,
                severity: violation.severity,
                module: key.1,
                subject: key.2,
            }),
        }
    }
    changes
}

/// Returns the rule violations that exist in only one revision.
///
/// The rule violations are compared without a coverage report, because a report exists
/// only for the new revision. `PMC002` is therefore not compared.
fn compare_violations(
    old: &mut RevisionProject,
    new: &mut RevisionProject,
    matching: &ModuleMatching,
    selection: &CheckSelection,
) -> Result<Vec<ViolationChange>, CommandError> {
    let old_modules = select_checked_modules(&old.project, selection);
    for &module in &old_modules {
        old.parse_module(module)?;
    }
    let new_modules = select_checked_modules(&new.project, selection);
    for &module in &new_modules {
        new.parse_module(module)?;
    }
    let old_violations = check_project(&old.project, &old_modules, selection, None)?;
    let new_violations = check_project(&new.project, &new_modules, selection, None)?;
    let new_index = &new.project.index;
    let old_keys: Vec<ViolationKey> = old_violations
        .iter()
        .map(|violation| {
            let new_modules = Some((new_index, matching.old_to_new.as_slice()));
            create_violation_key(&old.project.index, new_modules, violation)
        })
        .collect();
    let new_keys: Vec<ViolationKey> = new_violations
        .iter()
        .map(|violation| create_violation_key(new_index, None, violation))
        .collect();
    let mut changes = select_unmatched_violations(
        &new_violations,
        new_keys.clone(),
        &old_keys,
        ViolationChangeKind::Introduced,
    );
    changes.extend(select_unmatched_violations(
        &old_violations,
        old_keys,
        &new_keys,
        ViolationChangeKind::Resolved,
    ));
    Ok(changes)
}

/// Returns the code changes in the source module of a matched module, with the
/// demonstrations in the new poster that relate to them.
fn compare_module_code(
    old: (&RevisionProject, OldModuleId, &PosterContent),
    new: (&RevisionProject, NewModuleId, &PosterContent),
    poster: &PosterDiff,
    coverage: Option<&CoverageReport>,
) -> Vec<CodeChange> {
    let names = |content: &PosterContent| -> HashSet<String> {
        content
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    };
    let (old_names, new_names) = (names(old.2), names(new.2));
    let old_names: HashSet<&str> = old_names.iter().map(String::as_str).collect();
    let new_names: HashSet<&str> = new_names.iter().map(String::as_str).collect();
    let new_index = &new.0.project.index;
    let test_path = new_index
        .test_file(new.1.0)
        .map(|test_file| new_index.layout.test_files[test_file].path.as_str());
    let sources = DemonstrationSources {
        references: &new.2.references,
        demonstrations: &poster.demonstrations,
        project_root: &new.0.project.settings.project_root,
        coverage: coverage.zip(test_path),
    };
    let message = "The source module is parsed.";
    create_code_changes(
        &SourceRevision {
            source: old.0.project.module_source(old.1.0).expect(message),
            exported_items: &old_names,
        },
        &SourceRevision {
            source: new.0.project.module_source(new.1.0).expect(message),
            exported_items: &new_names,
        },
        &sources,
    )
}

/// Compares the posters, the storylines, the source modules and the rule violations of
/// two revisions.
///
/// The output contains only the modules whose source module or test file is in
/// `selection`, in either revision. The coverage report applies to the new revision.
pub fn create_project_diff(
    loaded: &mut LoadedRevisions,
    selection: &CheckSelection,
    coverage: Option<&CoverageReport>,
) -> Result<ProjectDiff, CommandError> {
    let (old, new) = (&mut loaded.old, &mut loaded.new);
    let matching = match_modules(&old.project.index, &new.project.index, &loaded.renames);
    let old_walk = walk_storyline(&old.project.index);
    let new_walk = walk_storyline(&new.project.index);
    // Each removed module follows the nearest matched module before it in the old
    // storyline, so it appears at its old position.
    let mut removed_after: HashMap<Option<NewModuleId>, Vec<OldModuleId>> = HashMap::new();
    let mut anchor = None;
    for &module in &old_walk {
        match matching.old_to_new[module.index()] {
            Some(new_module) => anchor = Some(new_module),
            None if is_selected(&old.project.index, module, selection) => {
                removed_after
                    .entry(anchor)
                    .or_default()
                    .push(OldModuleId(module));
            }
            None => {}
        }
    }
    let mut diff = ProjectDiff {
        storylines: Vec::new(),
        modules: Vec::new(),
        violations: Vec::new(),
        lint_changed: loaded.lint_changed,
    };
    let removed_modules = |anchor| {
        removed_after
            .get(&anchor)
            .into_iter()
            .flatten()
            .map(move |old| ModuleChange::Removed {
                old: *old,
                after: anchor,
            })
    };
    diff.modules.extend(removed_modules(None));
    for &module in &new_walk {
        let new_module = NewModuleId(module);
        let old_module = matching.new_to_old[module.index()];
        let is_selected = is_selected(&new.project.index, module, selection)
            || old_module
                .is_some_and(|old_module| is_selected(&old.project.index, old_module.0, selection));
        if is_selected {
            match old_module {
                None => diff.modules.push(ModuleChange::Added { new: new_module }),
                Some(old_module) => {
                    old.parse_module(old_module.0)?;
                    new.parse_module(module)?;
                    let old_content = create_poster_content(&old.project, old_module.0);
                    let new_content = create_poster_content(&new.project, module);
                    let poster = PosterDiff::new(old_content.clone(), new_content.clone());
                    let code = compare_module_code(
                        (old, old_module, &old_content),
                        (new, new_module, &new_content),
                        &poster,
                        coverage,
                    );
                    let is_moved = old.project.index.module_path(old_module.0)
                        != new.project.index.module_path(module);
                    if is_moved || !poster.is_empty() || !code.is_empty() {
                        diff.modules.push(ModuleChange::Matched {
                            old: old_module,
                            new: new_module,
                            poster: Box::new(poster),
                            code,
                        });
                    }
                    let storyline = compare_storyline(
                        &old.project.index,
                        &new.project.index,
                        &matching,
                        (old_module, new_module),
                    );
                    diff.storylines.extend(storyline);
                }
            }
        }
        diff.modules.extend(removed_modules(Some(new_module)));
    }
    diff.violations = compare_violations(old, new, &matching, selection)?;
    Ok(diff)
}

#[cfg(test)]
mod tests {
    //! Shows how diffs load revisions, compare lines and items, and print changes.
    use super::{
        LoadedRevisions, ModuleChange, ModuleMatching, NewModuleId, OldModuleId, PosterDiff,
        ProjectDiff, RevisionOptions, RevisionProject, StorylineChange, StorylineEntry,
        StorylineMark, ViolationChange, ViolationChangeKind, create_poster_content,
        create_project_diff, is_selected, load_revisions, match_items, match_modules,
    };
    use crate::checks::CheckSelection;
    use crate::code_changes::CodeChange;
    use crate::code_changes::CodeLocation;
    use crate::commands::{DiffFormat, DiffOptions, print_diff};
    use crate::diff_model::Change;
    use crate::diff_model::ChapterIdentity;
    use crate::diff_model::DeclarationKind;
    use crate::diff_model::PosterContent;
    use crate::git::RevisionRange;
    use crate::git_testing::{commit_all, create_repository, run_git, write_files};
    use crate::language::Language;
    use crate::project_testing::{DEMO_FILES, WORKSPACE_FILES, load_memory_project};
    use crate::rules::Rule;
    use crate::rules::Severity;
    use std::path::Path;
    use std::path::PathBuf;

    /// Returns the error from `load_revisions` for the project in `directory`.
    fn load_error(
        directory: &Path,
        range: &RevisionRange,
        override_file: Option<(&Path, String)>,
    ) -> String {
        let options = RevisionOptions {
            current_directory: directory,
            uses_cache: false,
            range,
            override_file,
        };
        load_revisions(options, &[]).err().unwrap().to_string()
    }

    /// Standard input with a committed revision range is rejected with an error that names `--stdin-filename`.
    #[test]
    fn standard_input_needs_the_working_tree() {
        let directory = create_repository(DEMO_FILES);
        let range = RevisionRange::parse(Some("HEAD..HEAD"));
        let override_file = Some((Path::new("src/demo/tokens.py"), String::new()));
        let message = load_error(directory.path(), &range, override_file);
        assert!(message.contains("`--stdin-filename`"), "{message}");
    }

    /// In a workspace, a path selects the member, whose files are the only files in both
    /// revisions.
    ///
    /// A diff in the directory of the member has the same settings, and a diff without a path
    /// is an error that lists the members.
    #[test]
    fn a_path_selects_the_workspace_member() {
        let directory = create_repository(WORKSPACE_FILES);
        let manifest = WORKSPACE_FILES[0].1;
        write_files(
            directory.path(),
            &[
                ("Cargo.toml", &manifest.replace("off", "error")),
                ("crates/second/src/lib.rs", "//! Changed docs.\n"),
            ],
        );
        let member = directory.path().join("crates/second");
        commit_all(directory.path(), "Change the second crate");
        for argument in ["HEAD~1", "HEAD~1..HEAD"] {
            let range = RevisionRange::parse(Some(argument));
            for (current_directory, path) in [
                (directory.path(), "crates/second/src/lib.rs"),
                (member.as_path(), "src/lib.rs"),
            ] {
                let options = RevisionOptions {
                    current_directory,
                    uses_cache: false,
                    range: &range,
                    override_file: None,
                };
                let loaded = load_revisions(options, &[PathBuf::from(path)]).unwrap();
                assert!(loaded.lint_changed);
                for revision in [&loaded.old, &loaded.new] {
                    let project = &revision.project;
                    assert_eq!(project.index.layout.package, "second_crate");
                    assert_eq!(project.index.layout.source_modules.len(), 1);
                    assert_eq!(
                        project
                            .settings
                            .lint
                            .project_level(Rule::UndemonstratedItem),
                        crate::rules::RuleLevel::Reported(Severity::Error)
                    );
                }
            }
        }
        let range = RevisionRange::parse(None);
        let message = load_error(directory.path(), &range, None);
        assert!(message.contains("`first` in `crates/first`"), "{message}");
        let override_file = Some((Path::new("crates/first/src/lib.rs"), String::new()));
        let range = RevisionRange::parse(Some("HEAD~1..HEAD"));
        let message = load_error(directory.path(), &range, override_file);
        assert!(message.contains("--stdin-filename"), "{message}");
    }

    /// An error for a workspace member in a commit names the member.
    #[test]
    fn an_error_in_a_commit_names_the_workspace_member() {
        let directory = create_repository(WORKSPACE_FILES);
        let manifest = ("crates/second/Cargo.toml", "[package\n");
        write_files(directory.path(), &[manifest]);
        commit_all(directory.path(), "Break the second crate");
        write_files(directory.path(), &[WORKSPACE_FILES[4]]);
        for argument in ["HEAD", "HEAD~1..HEAD"] {
            let range = RevisionRange::parse(Some(argument));
            let options = RevisionOptions {
                current_directory: directory.path(),
                uses_cache: false,
                range: &range,
                override_file: None,
            };
            let paths = [PathBuf::from("crates/second")];
            let message = load_revisions(options, &paths).err().unwrap().to_string();
            assert!(
                message.starts_with("In the workspace member `crates/second`: "),
                "{message}"
            );
        }
    }

    /// An unknown revision returns an error that contains the revision name.
    #[test]
    fn an_unknown_revision_is_an_error() {
        let directory = create_repository(DEMO_FILES);
        let range = RevisionRange::parse(Some("unknown"));
        let message = load_error(directory.path(), &range, None);
        assert!(message.contains("unknown"), "{message}");
    }

    /// A commit without the project settings file returns an error that ends with `in the commit`.
    #[test]
    fn a_commit_without_pyproject_toml_is_an_error() {
        let directory = create_repository(&DEMO_FILES[1..]);
        write_files(directory.path(), &DEMO_FILES[..1]);
        commit_all(directory.path(), "Add the settings");
        let range = RevisionRange::parse(Some("HEAD~1..HEAD"));
        let message = load_error(directory.path(), &range, None);
        assert!(message.ends_with("in the commit"), "{message}");
    }

    /// A commit with the settings in `presmod.toml` loads, and a commit with the settings in both
    /// the project file and `presmod.toml` is an error that names both files.
    #[test]
    fn a_commit_reads_the_settings_from_presmod_toml() {
        let directory = create_repository(DEMO_FILES);
        write_files(directory.path(), &[("presmod.toml", "[python]\n")]);
        commit_all(directory.path(), "Add the settings file");
        let range = RevisionRange::parse(Some("HEAD~1..HEAD"));
        let options = RevisionOptions {
            current_directory: directory.path(),
            uses_cache: false,
            range: &range,
            override_file: None,
        };
        assert!(load_revisions(options, &[]).is_ok());
        write_files(
            directory.path(),
            &[(
                "pyproject.toml",
                "[tool.presmod]\n[project]\nname = \"demo\"\n",
            )],
        );
        commit_all(directory.path(), "Repeat the settings");
        // The working tree has the settings in one place only, so the error comes from the commit.
        write_files(directory.path(), &[("pyproject.toml", DEMO_FILES[0].1)]);
        let range = RevisionRange::parse(Some("HEAD~1..HEAD"));
        let message = load_error(directory.path(), &range, None);
        assert!(message.contains("`presmod.toml`"), "{message}");
    }

    /// Standard input with a path outside the project is rejected as not in the project.
    #[test]
    fn standard_input_must_have_a_path_in_the_project() {
        let directory = create_repository(DEMO_FILES);
        let range = RevisionRange::parse(None);
        let override_file = Some((Path::new("../outside.py"), String::new()));
        let message = load_error(directory.path(), &range, override_file);
        assert!(message.contains("is not in the project"), "{message}");
    }

    /// Standard input replaces the file in the working tree when the diff is printed.
    #[test]
    fn standard_input_replaces_a_file_in_the_working_tree() {
        let directory = create_repository(DEMO_FILES);
        let range = RevisionRange::parse(None);
        let text = "\"\"\"Splits text into words.\"\"\"\n";
        let options = DiffOptions {
            revisions: RevisionOptions {
                current_directory: directory.path(),
                uses_cache: true,
                range: &range,
                override_file: Some((Path::new("src/demo/tokens.py"), text.to_owned())),
            },
            paths: &[],
            coverage_path: None,
            format: DiffFormat::Markdown,
            context: Some(3),
        };
        let mut output = Vec::new();
        print_diff(&mut output, options).unwrap();
        let markdown = String::from_utf8(output).unwrap();
        // The output is not an `AutoStream`, so it contains the color codes.
        let line =
            "> Splits text into \x1b[31m~~tokens~~\x1b[0m \x1b[32m<ins>words</ins>\x1b[0m.\n";
        assert!(markdown.contains(line), "{markdown}");
    }

    /// Items with a repeated key match in their original order.
    #[test]
    fn repeated_keys_match_in_order() {
        let changes = match_items(
            vec![("a", 1), ("b", 2), ("a", 3)],
            vec![("a", 1), ("a", 4), ("c", 5)],
            |item| item.0,
            |old, new| old.1 == new.1,
        );
        let expected = vec![
            Change::Unchanged(("a", 1)),
            Change::Changed {
                old: ("a", 3),
                new: ("a", 4),
            },
            Change::Added(("c", 5)),
            Change::Removed(("b", 2)),
        ];
        assert_eq!(changes, expected);
    }

    /// Returns the loaded revisions for a repository where the second commit changes three modules.
    ///
    /// The second commit moves `demo.tokens` to `demo.words`, removes `demo.parse` and adds `demo.extra`.
    fn load_changed_modules(directory: &Path) -> LoadedRevisions {
        run_git(
            directory,
            &["mv", "src/demo/tokens.py", "src/demo/words.py"],
        );
        run_git(directory, &["rm", "-q", "src/demo/parse.py"]);
        let extra = "\"\"\"Adds extras.\"\"\"\n\n__all__ = [\"extra\"]\n\n\ndef extra() -> int:\n    \"\"\"Return one.\"\"\"\n    return 1\n";
        write_files(directory, &[("src/demo/extra.py", extra)]);
        commit_all(directory, "Change the modules");
        let range = RevisionRange::parse(Some("HEAD~1..HEAD"));
        load_revisions(
            RevisionOptions {
                current_directory: directory,
                uses_cache: false,
                range: &range,
                override_file: None,
            },
            &[],
        )
        .unwrap()
    }

    /// Returns the poster content for `demo.tokens` in `DEMO_FILES`, with a different module docstring.
    fn create_tokens_content(overview: &str) -> PosterContent {
        let tokens = format!(
            "\"\"\"{overview}\"\"\"\n\nimport re\n\n__all__ = [\"tokenize\"]\n\n\ndef tokenize(text: str) -> list[str]:\n    \"\"\"Split `text` at whitespace.\"\"\"\n    return re.split(r\"\\s+\", text)\n"
        );
        let files: Vec<(&str, &str)> = DEMO_FILES
            .iter()
            .map(|&(path, text)| {
                if path == "src/demo/tokens.py" {
                    (path, tokens.as_str())
                } else {
                    (path, text)
                }
            })
            .collect();
        let project = load_memory_project(&files);
        let module = project.index.find_module("demo.tokens").unwrap();
        create_poster_content(&project, module)
    }

    /// The loaded revisions contain the two projects, the commit IDs and the renamed files.
    #[test]
    fn loaded_revisions_contain_both_projects_and_the_renames() {
        let directory = create_repository(DEMO_FILES);
        let loaded: LoadedRevisions = load_changed_modules(directory.path());
        let old: &RevisionProject = &loaded.old;
        let new: &RevisionProject = &loaded.new;
        assert!(old.project.index.find_module("demo.tokens").is_some());
        assert!(new.project.index.find_module("demo.tokens").is_none());
        assert!(new.project.index.find_module("demo.words").is_some());
        assert_ne!(Some(loaded.old_commit.clone()), loaded.new_commit);
        let renames = vec![(
            "src/demo/tokens.py".to_owned(),
            "src/demo/words.py".to_owned(),
        )];
        assert_eq!(loaded.renames, renames);
        assert!(!loaded.lint_changed);
    }

    /// A module is matched by its file path, or by the path in a rename that git detects.
    #[test]
    fn modules_match_by_path_and_by_rename() {
        let directory = create_repository(DEMO_FILES);
        let loaded = load_changed_modules(directory.path());
        let (old_index, new_index) = (&loaded.old.project.index, &loaded.new.project.index);
        let matching: ModuleMatching = match_modules(old_index, new_index, &loaded.renames);
        let old_tokens = old_index.find_module("demo.tokens").unwrap();
        let old_parse = old_index.find_module("demo.parse").unwrap();
        let new_words = new_index.find_module("demo.words").unwrap();
        let new_extra = new_index.find_module("demo.extra").unwrap();
        let old_package = old_index.top_package();
        let new_package = new_index.top_package();
        assert_eq!(
            matching.old_to_new[old_tokens.index()],
            Some(NewModuleId(new_words))
        );
        assert_eq!(
            matching.new_to_old[new_words.index()],
            Some(OldModuleId(old_tokens))
        );
        assert_eq!(
            matching.old_to_new[old_package.index()],
            Some(NewModuleId(new_package))
        );
        assert_eq!(matching.old_to_new[old_parse.index()], None);
        assert_eq!(matching.new_to_old[new_extra.index()], None);
        let without_renames = match_modules(old_index, new_index, &[]);
        assert_eq!(without_renames.old_to_new[old_tokens.index()], None);
    }

    /// The project diff lists an added module, a moved module and a removed module.
    #[test]
    fn a_project_diff_lists_added_moved_and_removed_modules() {
        let directory = create_repository(DEMO_FILES);
        let mut loaded = load_changed_modules(directory.path());
        let diff: ProjectDiff =
            create_project_diff(&mut loaded, &CheckSelection::All, None).unwrap();
        let (old_index, new_index) = (&loaded.old.project.index, &loaded.new.project.index);
        let old_tokens = OldModuleId(old_index.find_module("demo.tokens").unwrap());
        let old_parse = OldModuleId(old_index.find_module("demo.parse").unwrap());
        let new_words = NewModuleId(new_index.find_module("demo.words").unwrap());
        let new_extra = NewModuleId(new_index.find_module("demo.extra").unwrap());
        assert_eq!(diff.modules.len(), 3);
        assert_eq!(diff.modules[0], ModuleChange::Added { new: new_extra });
        assert!(matches!(
            &diff.modules[1],
            ModuleChange::Matched { old, new, code, .. }
                if *old == old_tokens && *new == new_words && code.is_empty()
        ));
        let removed = ModuleChange::Removed {
            old: old_parse,
            after: Some(new_words),
        };
        assert_eq!(diff.modules[2], removed);
        assert!(diff.has_poster_change(old_index, new_index));
        assert!(!diff.lint_changed);
    }

    /// A C/C++ project reads its settings from `presmod.toml` in each revision.
    #[test]
    fn a_cpp_project_diff_reads_the_settings_file() {
        let directory = create_repository(&[
            ("presmod.toml", "[cpp]\npackage = \"demo\"\n"),
            ("src/a.h", "/// Declares a.\n\n/// Returns one.\nint a();\n"),
        ]);
        write_files(
            directory.path(),
            &[(
                "src/a.h",
                "/// Declares a number.\n\n/// Returns one.\nint a();\n",
            )],
        );
        commit_all(directory.path(), "Change the docs");
        let range = RevisionRange::parse(Some("HEAD~1..HEAD"));
        let mut loaded = load_revisions(
            RevisionOptions {
                current_directory: directory.path(),
                uses_cache: false,
                range: &range,
                override_file: None,
            },
            &[],
        )
        .unwrap();
        let diff = create_project_diff(&mut loaded, &CheckSelection::All, None).unwrap();
        assert_eq!(loaded.new.project.settings.language, Language::Cpp);
        assert!(diff.has_poster_change(&loaded.old.project.index, &loaded.new.project.index));
    }

    /// The storyline of a package lists the added module, the moved module and the removed module.
    #[test]
    fn a_changed_storyline_has_marks_and_removed_modules() {
        let directory = create_repository(DEMO_FILES);
        let mut loaded = load_changed_modules(directory.path());
        let diff = create_project_diff(&mut loaded, &CheckSelection::All, None).unwrap();
        let (old_index, new_index) = (&loaded.old.project.index, &loaded.new.project.index);
        let expected = StorylineChange {
            package: NewModuleId(new_index.top_package()),
            entries: vec![
                StorylineEntry {
                    module: NewModuleId(new_index.find_module("demo.extra").unwrap()),
                    mark: StorylineMark::Added,
                },
                StorylineEntry {
                    module: NewModuleId(new_index.find_module("demo.words").unwrap()),
                    mark: StorylineMark::Moved,
                },
            ],
            removed: vec![OldModuleId(old_index.find_module("demo.parse").unwrap())],
        };
        assert_eq!(diff.storylines, vec![expected]);
    }

    /// A rule violation in one revision is introduced or resolved, and an introduced error is reported.
    #[test]
    fn violations_are_introduced_or_resolved() {
        let directory = create_repository(DEMO_FILES);
        let mut loaded = load_changed_modules(directory.path());
        let diff = create_project_diff(&mut loaded, &CheckSelection::All, None).unwrap();
        let resolved = ViolationChange {
            kind: ViolationChangeKind::Resolved,
            rule: Rule::MissingTestModule,
            severity: Severity::Error,
            module: "demo.parse".to_owned(),
            subject: None,
        };
        let introduced: Vec<&str> = diff
            .violations
            .iter()
            .filter(|change| change.kind == ViolationChangeKind::Introduced)
            .map(|change| change.module.as_str())
            .collect();
        assert_eq!(introduced, ["demo.extra", "demo.words"]);
        assert!(diff.violations.contains(&resolved));
        assert!(diff.has_introduced_error());
        let only_resolved = ProjectDiff {
            violations: vec![resolved],
            ..diff
        };
        assert!(!only_resolved.has_introduced_error());
    }

    /// A paths selection selects a module through its source file or its test file.
    #[test]
    fn a_module_is_selected_by_its_source_file_or_its_test_file() {
        let project = load_memory_project(DEMO_FILES);
        let tokens = project.index.find_module("demo.tokens").unwrap();
        let parse = project.index.find_module("demo.parse").unwrap();
        let source = CheckSelection::Paths(vec!["src/demo/tokens.py".to_owned()]);
        let test_file = CheckSelection::Paths(vec!["tests/test_tokens.py".to_owned()]);
        assert!(is_selected(&project.index, tokens, &source));
        assert!(is_selected(&project.index, tokens, &test_file));
        assert!(!is_selected(&project.index, parse, &source));
        assert!(!is_selected(&project.index, parse, &test_file));
        assert!(is_selected(&project.index, parse, &CheckSelection::All));
    }

    /// The poster content of a module contains its overview, its entries and its demonstrations.
    #[test]
    fn poster_content_has_the_overview_entries_and_demonstrations() {
        let content = create_tokens_content("Splits text into tokens.");
        assert_eq!(content.overview, "Splits text into tokens.");
        assert_eq!(content.entries.len(), 1);
        assert_eq!(content.entries[0].name, "tokenize");
        assert_eq!(content.entries[0].kind, DeclarationKind::Signature);
        assert_eq!(content.introduction, "Demonstrations for `tokenize`.");
        assert_eq!(content.chapters[0].identity, ChapterIdentity::Untitled);
        assert_eq!(content.demonstrations[0].name, "test_words");
        assert_eq!(content.references["tokenize"], vec![0]);
    }

    /// Two posters with the same content have an empty poster diff, and a changed docstring is a change.
    #[test]
    fn a_poster_diff_is_empty_only_for_equal_posters() {
        let old = create_tokens_content("Splits text into tokens.");
        let same = PosterDiff::new(old.clone(), old.clone());
        assert!(same.is_empty());
        let new = create_tokens_content("Splits text into words.");
        let changed = PosterDiff::new(old, new);
        assert!(!changed.is_empty());
        assert!(matches!(
            changed.overview,
            Change::Changed { ref old, ref new }
                if old == "Splits text into tokens." && new == "Splits text into words."
        ));
    }

    /// A property test in a `proptest!` call matches the test with the same name, and a
    /// renamed test with the same docs and the same code matches as well.
    #[test]
    fn property_tests_match_by_name_and_by_rename() {
        let create_content = |functions: &str| {
            let source = format!(
                "//! Doubles.\n\n/// Doubles.\npub fn double(n: u32) -> u32 {{\n    n * 2\n}}\n\n#[cfg(test)]\nmod tests {{\n    //! Shows `double`.\n\n    use crate::double;\n\n    proptest! {{\n{functions}    }}\n}}\n"
            );
            let project = load_memory_project(&[
                ("Cargo.toml", "[package]\nname = \"demo\"\n"),
                ("src/lib.rs", &source),
            ]);
            let module = project.index.find_module("demo").unwrap();
            create_poster_content(&project, module)
        };
        let old = create_content(
            "/// Even.\n#[test]\nfn even(n in 0..9) { double(n); }\n/// Large.\n#[test]\nfn large(n in 0..9) { double(n); }\n",
        );
        assert!(PosterDiff::new(old.clone(), old.clone()).is_empty());
        let new = create_content(
            "/// Even.\n#[test]\nfn is_even(n in 0..9) { double(n); }\n/// Large.\n#[test]\nfn large(n in 5..9) { double(n); }\n",
        );
        let changes = PosterDiff::new(old, new).demonstrations;
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].renamed_from.as_deref(), Some("even"));
        assert_eq!(changes[0].change.latest().name, "is_even");
        assert_eq!(changes[1].renamed_from, None);
        assert!(matches!(
            &changes[1].change,
            Change::Changed { old, new }
                if old.body.contains("0..9") && new.body.contains("5..9")
        ));
    }

    /// A module with only code changes has no poster change, and a changed storyline is a poster change.
    #[test]
    fn code_changes_alone_are_not_a_poster_change() {
        let project = load_memory_project(DEMO_FILES);
        let index = &project.index;
        let module = index.find_module("demo.tokens").unwrap();
        let content = create_tokens_content("Splits text into tokens.");
        let code = vec![CodeChange {
            location: CodeLocation::ModuleLevel,
            inserted_lines: 1,
            deleted_lines: 0,
            demonstrations: Vec::new(),
        }];
        let mut diff = ProjectDiff {
            storylines: Vec::new(),
            modules: vec![ModuleChange::Matched {
                old: OldModuleId(module),
                new: NewModuleId(module),
                poster: Box::new(PosterDiff::new(content.clone(), content)),
                code,
            }],
            violations: Vec::new(),
            lint_changed: false,
        };
        assert!(!diff.has_poster_change(index, index));
        diff.storylines.push(StorylineChange {
            package: NewModuleId(index.top_package()),
            entries: Vec::new(),
            removed: Vec::new(),
        });
        assert!(diff.has_poster_change(index, index));
    }

    /// `create_poster_content` records `cdef extern` entries as imports, with the header
    /// name or `*`.
    #[test]
    fn poster_content_records_extern_entries_as_imports() {
        let project = load_memory_project(&[
            ("pyproject.toml", "[project]\nname = \"cydemo\"\n"),
            (
                "src/cydemo/__init__.py",
                "\"\"\"Demo.\"\"\"\n\n__all__ = []\n",
            ),
            (
                "src/cydemo/_clock.pxd",
                concat!(
                    "\"\"\"Clock declarations.\"\"\"\n\n",
                    "__all__ = [\"read_clock\", \"inline_tick\"]\n\n",
                    "cdef extern from \"clock.h\":\n",
                    "    double read_clock()\n\n",
                    "cdef extern from *:\n",
                    "    int inline_tick()\n",
                ),
            ),
        ]);
        let module = project.index.find_module("cydemo._clock").unwrap();
        let content = create_poster_content(&project, module);
        assert_eq!(content.entries.len(), 2);
        assert_eq!(content.entries[0].kind, DeclarationKind::Import);
        assert_eq!(
            content.entries[0].declaration,
            "cdef extern from \"clock.h\"\n"
        );
        assert_eq!(content.entries[1].declaration, "cdef extern from *\n");
    }
}
