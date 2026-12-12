//! Contains the commands `show`, `check`, `diff` and `explain`, and the steps that they share:
//! the loading of a project and the rendering of a poster.
//!
//! The functions in this module write to the streams that they receive, so that the
//! tests can run them without a terminal. The parsing of the command line arguments is
//! in `cli.rs`, and the server mode is in `server.rs`.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use anstream::AutoStream;
use anstream::stream::{AsLockedWrite, RawStream};
use xxhash_rust::xxh3::Xxh3;

use crate::aliases::AliasError;
use crate::cache::{Cache, RenderedKind};
use crate::checks::{
    CheckSelection, RuleLevel, Severity, ViolationSink, check_project, is_checked,
    select_checked_modules,
};
use crate::coverage::{CoverageError, CoverageReport};
use crate::diff::{
    LoadedRevisions, ModuleChange, NewModuleId, ProjectDiff, RevisionOptions, RevisionProject,
    create_project_diff, load_revisions,
};
use crate::diff_json::create_diff_json;
use crate::diff_markdown::{DiffDocument, ModulePosters, write_diff_markdown};
use crate::diff_pages::write_diff_fragment;
use crate::git::{GitError, RevisionRange};
use crate::html::{PageTheme, write_page_html, write_poster_html};
use crate::index::{ModuleId, to_module_id};
use crate::layout::{LayoutError, ProjectFile, relative_project_path, walk_project_files};
use crate::markdown::write_poster_markdown;
use crate::posters::{Poster, PosterInputs, create_poster};
use crate::project::{DiskReader, Project, ProjectError};
use crate::rules::Rule;
use crate::rules::{write_rule_explanation, write_rule_list};
use crate::settings::{SettingsError, load_settings};
use crate::terminal::{
    PathDisplay, Spinner, StatusWriter, format_duration, write_styled_markdown,
    write_violations_json, write_violations_text,
};

/// An error that stops a command.
#[derive(Debug)]
pub enum CommandError {
    /// The settings cannot be read.
    Settings(SettingsError),
    /// The project cannot be loaded.
    Project(ProjectError),
    /// The coverage report cannot be read.
    UnreadableCoverage { path: PathBuf, message: String },
    /// The coverage report is not a coverage.py JSON report.
    InvalidCoverage { path: PathBuf, error: CoverageError },
    /// The current directory cannot be read.
    UnreadableCurrentDirectory(io::Error),
    /// Standard input cannot be read.
    UnreadableInput(io::Error),
    /// The path for `--stdin-filename` is not in the project.
    OutsideProject { path: PathBuf },
    /// The code for `presmod explain` is not a rule code.
    UnknownRule { code: String },
    /// An alias cannot be added or removed.
    Alias(AliasError),
    /// The server cannot start.
    Server(io::Error),
    /// The output cannot be written.
    Output(io::Error),
    /// A `git` command for `presmod diff` failed.
    Git(GitError),
    /// `--stdin-filename` is given for a range whose new revision is a commit.
    StdinWithoutWorkingTree,
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Settings(error) => error.fmt(formatter),
            CommandError::Project(error) => error.fmt(formatter),
            CommandError::UnreadableCoverage { path, message } => {
                write!(
                    formatter,
                    "Cannot read the coverage report `{}`: {message}.",
                    path.display()
                )
            }
            CommandError::InvalidCoverage { path, error } => {
                write!(formatter, "In `{}`: {error}", path.display())
            }
            CommandError::UnreadableCurrentDirectory(error) => {
                write!(formatter, "Cannot read the current directory: {error}.")
            }
            CommandError::UnreadableInput(error) => {
                write!(formatter, "Cannot read standard input: {error}.")
            }
            CommandError::OutsideProject { path } => {
                write!(
                    formatter,
                    "The file `{}` is not in the project.",
                    path.display()
                )
            }
            CommandError::UnknownRule { code } => {
                write!(
                    formatter,
                    "`{code}` is not a rule code. Run `presmod explain` for a list of all rules."
                )
            }
            CommandError::Alias(error) => error.fmt(formatter),
            CommandError::Server(error) => write!(formatter, "Cannot start the server: {error}."),
            CommandError::Output(error) => write!(formatter, "Cannot write the output: {error}."),
            CommandError::Git(error) => error.fmt(formatter),
            CommandError::StdinWithoutWorkingTree => formatter.write_str(
                "`--stdin-filename` needs the working tree as the new revision, so the range cannot end in a commit.",
            ),
        }
    }
}

impl From<SettingsError> for CommandError {
    fn from(error: SettingsError) -> CommandError {
        CommandError::Settings(error)
    }
}

impl From<ProjectError> for CommandError {
    fn from(error: ProjectError) -> CommandError {
        CommandError::Project(error)
    }
}

impl From<LayoutError> for CommandError {
    fn from(error: LayoutError) -> CommandError {
        CommandError::Project(ProjectError::Layout(error))
    }
}

/// The options that control how `load_project` reads a project.
pub struct LoadOptions<'o> {
    /// The current directory, which is the start for the search for `pyproject.toml` and
    /// the base for relative paths.
    pub current_directory: &'o Path,
    /// Whether the command uses the cache, which `--no-cache` turns off.
    pub uses_cache: bool,
    /// The path from `--stdin-filename` and the content from standard input.
    pub override_file: Option<(&'o Path, String)>,
}

/// A loaded project with its cache.
pub struct LoadedProject {
    /// The project.
    pub project: Project,
    /// The cache.
    pub cache: Cache,
    /// The path and the content for the file from standard input, with the path relative
    /// to the project root.
    pub override_file: Option<(String, String)>,
    /// The hash of the project files and the settings, which is an input for each
    /// rendered poster. It is `None` when a file comes from standard input, because such
    /// content is not cached.
    pub input_hash: Option<u64>,
    /// The Python files in the project, as the walk found them.
    pub files: Vec<ProjectFile>,
}

/// Returns a hash of the file paths, sizes and modification times and the settings.
///
/// A change to any file changes the hash, so that each rendered poster is created again.
/// A file change that keeps the size and the modification time does not change it.
fn hash_project_files(files: &[ProjectFile], settings_fingerprint: u64) -> u64 {
    let mut hasher = Xxh3::new();
    hasher.update(&settings_fingerprint.to_le_bytes());
    for file in files {
        hasher.update(file.path.as_bytes());
        hasher.update(&[0]);
        hasher.update(&file.size.to_le_bytes());
        hasher.update(&file.modified.to_le_bytes());
    }
    hasher.digest()
}

/// Returns the file from standard input with its path relative to the project root.
///
/// `override_file` contains the path from `--stdin-filename`, relative to
/// `current_directory`, and the content.
pub(crate) fn resolve_override_file(
    project_root: &Path,
    current_directory: &Path,
    override_file: Option<(&Path, String)>,
) -> Result<Option<(String, String)>, CommandError> {
    let Some((path, text)) = override_file else {
        return Ok(None);
    };
    let relative =
        relative_project_path(project_root, &current_directory.join(path)).ok_or_else(|| {
            CommandError::OutsideProject {
                path: path.to_path_buf(),
            }
        })?;
    Ok(Some((relative, text)))
}

/// Finds the project from the current directory upward and loads its index.
pub fn load_project(options: LoadOptions<'_>) -> Result<LoadedProject, CommandError> {
    let settings = load_settings(options.current_directory)?;
    let project_root = settings.project_root.clone();
    let override_file = resolve_override_file(
        &project_root,
        options.current_directory,
        options.override_file,
    )?;
    let mut cache = if options.uses_cache {
        Cache::open(&settings.cache_dir)
    } else {
        Cache::disabled()
    };
    let files = walk_project_files(&project_root);
    let input_hash = override_file
        .is_none()
        .then(|| hash_project_files(&files, settings.fingerprint));
    let mut reader = DiskReader {
        project_root: &project_root,
        override_file: override_file.clone(),
    };
    let project = Project::load(settings, files.clone(), &mut reader, &mut cache)?;
    Ok(LoadedProject {
        project,
        cache,
        override_file,
        input_hash,
        files,
    })
}

/// The output of `presmod show --print`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PosterFormat {
    /// The poster markdown.
    Markdown,
    /// The HTML fragment.
    Html,
}

/// Returns the rendered poster for a module, from the cache or newly rendered.
///
/// The theme applies only to `RenderedKind::Page`. Each new rendering is stored in the
/// cache, unless a file comes from standard input.
pub fn render_poster(
    loaded: &mut LoadedProject,
    module: ModuleId,
    kind: RenderedKind,
    theme: PageTheme,
) -> Result<String, CommandError> {
    let module_path = loaded.project.index.module_path(module).to_owned();
    let entry_hash = loaded.input_hash.map(|input_hash| {
        let mut hasher = Xxh3::new();
        hasher.update(&input_hash.to_le_bytes());
        hasher.update(&[kind as u8, theme as u8]);
        hasher.digest()
    });
    if let Some(entry_hash) = entry_hash
        && let Some(content) = loaded.cache.find_rendered(kind, &module_path, entry_hash)
    {
        return Ok(content);
    }
    // The reader cannot borrow the project root from the project that it parses into.
    let project_root = loaded.project.settings.project_root.clone();
    let mut reader = DiskReader {
        project_root: &project_root,
        override_file: loaded.override_file.clone(),
    };
    loaded.project.parse_module(module, &mut reader)?;
    let content = write_poster_output(&loaded.project, module, kind, theme)?;
    if let Some(entry_hash) = entry_hash {
        loaded
            .cache
            .store_rendered(kind, &module_path, entry_hash, &content);
    }
    Ok(content)
}

/// Creates the poster for a parsed module and returns it with its markdown.
pub(crate) fn create_poster_markdown(
    project: &Project,
    module: ModuleId,
) -> Result<(Poster<'_>, String), CommandError> {
    let index = &project.index;
    let lint = &project.settings.lint;
    let module_levels = lint.levels_for(index.module_file(module))?;
    let test_file = index.test_file(module);
    let test_levels = match test_file {
        Some(test_file) => lint.levels_for(&index.layout.test_files[test_file].path)?,
        None => module_levels,
    };
    let mut sink = ViolationSink::new(module_levels, test_levels);
    let inputs = PosterInputs {
        index,
        module,
        // `parse_module` parses the source module and the test file before this call.
        source: project
            .module_source(module)
            .expect("The source module is parsed."),
        test_source: test_file.and_then(|test_file| project.test_source(test_file)),
        coverage: None,
    };
    let poster = create_poster(&inputs, &mut sink);
    let mut markdown = String::new();
    // Writing into a `String` never returns an error.
    let _ = write_poster_markdown(&mut markdown, index, &poster, &mut sink);
    Ok((poster, markdown))
}

/// Creates the poster for a parsed module and writes it in the form for `kind`.
pub(crate) fn write_poster_output(
    project: &Project,
    module: ModuleId,
    kind: RenderedKind,
    theme: PageTheme,
) -> Result<String, CommandError> {
    let index = &project.index;
    let (poster, markdown) = create_poster_markdown(project, module)?;
    let mut output = String::new();
    match kind {
        RenderedKind::Markdown => return Ok(markdown),
        RenderedKind::Fragment => {
            let _ = write_poster_html(&mut output, index, &poster, &markdown);
        }
        RenderedKind::Page => {
            let _ = write_page_html(&mut output, index, &poster, &markdown, theme);
        }
    }
    Ok(output)
}

/// Returns the module for a command line target in a loaded project.
pub fn resolve_module(
    loaded: &LoadedProject,
    target: Option<&str>,
    current_directory: &Path,
) -> Result<ModuleId, CommandError> {
    let project = &loaded.project;
    let index = project.index.layout.resolve_target(
        target,
        &project.settings.project_root,
        current_directory,
    )?;
    Ok(to_module_id(index))
}

/// Writes the poster for a target to `output`, for `presmod show --print`.
pub fn print_poster<W: Write>(
    output: &mut W,
    options: LoadOptions<'_>,
    target: Option<&str>,
    format: PosterFormat,
) -> Result<(), CommandError> {
    let current_directory = options.current_directory;
    let mut loaded = load_project(options)?;
    let module = resolve_module(&loaded, target, current_directory)?;
    let kind = match format {
        PosterFormat::Markdown => RenderedKind::Markdown,
        PosterFormat::Html => RenderedKind::Fragment,
    };
    let content = render_poster(&mut loaded, module, kind, PageTheme::Auto)?;
    // A cache that cannot be written is no error, as `Cache` describes.
    let _ = loaded.cache.save();
    output
        .write_all(content.as_bytes())
        .map_err(CommandError::Output)
}

/// The output format of `presmod check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViolationFormat {
    /// One line for each rule violation, with a summary on standard error.
    Text,
    /// A JSON list.
    Json,
}

/// The options for `presmod check`.
pub struct CheckOptions<'o> {
    /// The files and directories to check, relative to the current directory. An empty
    /// list checks the whole project.
    pub paths: &'o [PathBuf],
    /// The output format.
    pub format: ViolationFormat,
    /// The path to a coverage.py JSON report.
    pub coverage_path: Option<&'o Path>,
}

/// Returns the modification time of a file in nanoseconds since the Unix epoch, or 0.
fn read_modification_time(path: &Path) -> u128 {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos())
}

/// Reads the coverage report for `presmod check --coverage`.
///
/// `path` is relative to `current_directory`. The error messages contain `path` as given.
fn read_coverage(path: &Path, current_directory: &Path) -> Result<CoverageReport, CommandError> {
    let text = fs::read_to_string(current_directory.join(path)).map_err(|error| {
        CommandError::UnreadableCoverage {
            path: path.to_path_buf(),
            message: error.to_string(),
        }
    })?;
    CoverageReport::parse(&text).map_err(|error| CommandError::InvalidCoverage {
        path: path.to_path_buf(),
        error,
    })
}

/// Returns the selection for paths relative to the current directory. An empty list
/// selects the whole project.
fn select_paths(
    project_root: &Path,
    current_directory: &Path,
    paths: &[PathBuf],
) -> Result<CheckSelection, CommandError> {
    if paths.is_empty() {
        return Ok(CheckSelection::All);
    }
    let mut relative_paths = Vec::new();
    for path in paths {
        let relative = relative_project_path(project_root, &current_directory.join(path))
            .ok_or_else(|| CommandError::OutsideProject { path: path.clone() })?;
        relative_paths.push(relative);
    }
    Ok(CheckSelection::Paths(relative_paths))
}

/// Runs `presmod check`, writes the rule violations to `output` and the status lines to
/// `status`, and returns whether it found an error.
pub fn run_check<O, S>(
    output: &mut AutoStream<O>,
    status: &mut StatusWriter<S>,
    options: LoadOptions<'_>,
    check_options: CheckOptions<'_>,
    shows_spinner: bool,
) -> Result<bool, CommandError>
where
    O: RawStream + AsLockedWrite,
    S: RawStream + AsLockedWrite,
{
    let start = Instant::now();
    let current_directory = options.current_directory;
    let coverage_report = check_options
        .coverage_path
        .map(|path| read_coverage(path, current_directory))
        .transpose()?;
    let spinner = Spinner::start("Checking the project", shows_spinner);
    let mut loaded = load_project(options)?;
    let project_root = loaded.project.settings.project_root.clone();
    let selection = match &loaded.override_file {
        Some((path, _)) => CheckSelection::Paths(vec![path.clone()]),
        None => select_paths(&project_root, current_directory, check_options.paths)?,
    };
    let modules = select_checked_modules(&loaded.project, &selection);
    let mut reader = DiskReader {
        project_root: &project_root,
        override_file: loaded.override_file.clone(),
    };
    for &module in &modules {
        loaded.project.parse_module(module, &mut reader)?;
    }
    let project = &loaded.project;
    let violations = check_project(project, &modules, &selection, coverage_report.as_ref())?;
    spinner.finish();
    let paths = PathDisplay::new(&project_root, current_directory);
    let index = &project.index;
    let write_result = match check_options.format {
        ViolationFormat::Text => write_violations_text(output, index, &paths, &violations),
        ViolationFormat::Json => write_violations_json(output, index, &paths, &violations),
    };
    write_result.map_err(CommandError::Output)?;
    let file_count = index
        .layout
        .source_modules
        .iter()
        .map(|module| module.file.path.as_str())
        .chain(
            index
                .layout
                .test_files
                .iter()
                .map(|file| file.path.as_str()),
        )
        .filter(|path| is_checked(project, &selection, path))
        .count();
    if let Some(coverage_path) = check_options.coverage_path {
        let report_time = read_modification_time(&current_directory.join(coverage_path));
        let newest_file = loaded.files.iter().max_by_key(|file| file.modified);
        if let Some(file) = newest_file.filter(|file| file.modified > report_time) {
            let _ = status.write_warning(format_args!(
                "The source file `{}` is newer than the coverage report, so the coverage can be out of date.",
                paths.display(&file.path)
            ));
        }
    }
    let error_count = violations
        .iter()
        .filter(|violation| violation.severity == Severity::Error)
        .count();
    let file_noun = if file_count == 1 { "file" } else { "files" };
    // The status lines are optional output, so an error that writes them is ignored.
    let _ = status.write_status(
        "Checked",
        format_args!(
            "{file_count} {file_noun} in {}",
            format_duration(start.elapsed())
        ),
    );
    if check_options.format == ViolationFormat::Text {
        let _ = status.write_violation_summary(error_count, violations.len() - error_count);
    }
    let _ = loaded.cache.save();
    Ok(error_count > 0)
}

/// The options for `presmod diff`.
pub struct DiffOptions<'o> {
    /// The revisions and the options for their loading.
    pub revisions: RevisionOptions<'o>,
    /// The files and directories whose modules the output contains, relative to the
    /// current directory. An empty list selects the whole project.
    pub paths: &'o [PathBuf],
    /// The path to a coverage.py JSON report for the new revision.
    pub coverage_path: Option<&'o Path>,
    /// The output format.
    pub format: DiffFormat,
}

/// The output formats for `presmod diff --print`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffFormat {
    /// The markdown, with color codes for a terminal.
    Markdown,
    /// One JSON object.
    Json,
    /// The HTML fragment for one diff page.
    Html,
}

/// The facts about the poster changes that set the exit status of `presmod diff`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffOutcome {
    /// Whether a poster or a storyline changed.
    pub has_poster_change: bool,
    /// Whether the new revision has a rule violation with the severity error that the
    /// old revision does not have.
    pub has_introduced_error: bool,
}

/// The two loaded revisions and their poster changes.
pub struct LoadedDiff {
    /// The loaded revisions.
    pub revisions: LoadedRevisions,
    /// The poster changes.
    pub diff: ProjectDiff,
    /// The selection for the paths after `--`.
    pub selection: CheckSelection,
}

impl LoadedDiff {
    /// Returns the inputs for the markdown and the JSON output.
    pub fn create_document<'d>(
        &'d self,
        range: &'d RevisionRange,
        added_posters: &'d HashMap<NewModuleId, String>,
    ) -> DiffDocument<'d> {
        DiffDocument {
            range,
            old_commit: &self.revisions.old_commit,
            new_commit: self.revisions.new_commit.as_deref(),
            old: &self.revisions.old.project.index,
            new: &self.revisions.new.project.index,
            diff: &self.diff,
            added_posters,
        }
    }
}

/// Loads the two revisions and compares the modules in `paths`, for `presmod diff`.
///
/// The paths are relative to the current directory, and an empty list selects the whole
/// project.
pub fn load_diff(
    revisions: RevisionOptions<'_>,
    paths: &[PathBuf],
    coverage_path: Option<&Path>,
) -> Result<LoadedDiff, CommandError> {
    let current_directory = revisions.current_directory;
    let coverage = coverage_path
        .map(|path| read_coverage(path, current_directory))
        .transpose()?;
    let mut loaded = load_revisions(revisions)?;
    let project_root = loaded.new.project.settings.project_root.clone();
    let selection = select_paths(&project_root, current_directory, paths)?;
    let diff = create_project_diff(&mut loaded, &selection, coverage.as_ref())?;
    Ok(LoadedDiff {
        revisions: loaded,
        diff,
        selection,
    })
}

/// Returns the poster markdown for a module in one revision.
fn create_revision_markdown(
    revision: &mut RevisionProject,
    module: ModuleId,
) -> Result<String, CommandError> {
    revision.parse_module(module)?;
    let (_, markdown) = create_poster_markdown(&revision.project, module)?;
    Ok(markdown)
}

/// Returns the poster markdown for each added module.
fn create_added_posters(
    loaded: &mut LoadedDiff,
) -> Result<HashMap<NewModuleId, String>, CommandError> {
    let mut added_posters = HashMap::new();
    for change in &loaded.diff.modules {
        if let ModuleChange::Added { new: module } = change {
            let markdown = create_revision_markdown(&mut loaded.revisions.new, module.0)?;
            added_posters.insert(*module, markdown);
        }
    }
    Ok(added_posters)
}

/// Returns the posters for the page of each module whose poster changed, in the order
/// of `ProjectDiff::modules`.
///
/// A module counts when it was added, removed or moved, or when its `PosterDiff` is not
/// empty. A module with only code changes does not count.
fn create_module_posters(loaded: &mut LoadedDiff) -> Result<Vec<ModulePosters>, CommandError> {
    let revisions = &mut loaded.revisions;
    let mut pages = Vec::new();
    for change in &loaded.diff.modules {
        let posters = match change {
            ModuleChange::Added { new } => ModulePosters::Added {
                new: create_revision_markdown(&mut revisions.new, new.0)?,
            },
            ModuleChange::Removed { old, .. } => ModulePosters::Removed {
                old: create_revision_markdown(&mut revisions.old, old.0)?,
            },
            ModuleChange::Matched {
                old, new, poster, ..
            } => {
                let old_path = revisions.old.project.index.module_path(old.0);
                let new_path = revisions.new.project.index.module_path(new.0);
                let moved_from = (old_path != new_path).then(|| old_path.to_owned());
                if poster.is_empty() && moved_from.is_none() {
                    continue;
                }
                ModulePosters::Matched {
                    old: create_revision_markdown(&mut revisions.old, old.0)?,
                    new: create_revision_markdown(&mut revisions.new, new.0)?,
                    moved_from,
                }
            }
        };
        pages.push(posters);
    }
    Ok(pages)
}

/// Writes the poster changes between two revisions to `output`, for
/// `presmod diff --print`.
///
/// The markdown contains color codes for the line diffs and the headings. An `output`
/// that is an `AutoStream` removes them when the stream is not a terminal.
pub fn print_diff<W: Write>(
    output: &mut W,
    options: DiffOptions<'_>,
) -> Result<DiffOutcome, CommandError> {
    let range = options.revisions.range;
    let mut loaded = load_diff(options.revisions, options.paths, options.coverage_path)?;
    let added_posters = match options.format {
        DiffFormat::Json => create_added_posters(&mut loaded)?,
        DiffFormat::Markdown | DiffFormat::Html => HashMap::new(),
    };
    let outcome = DiffOutcome {
        has_poster_change: loaded.diff.has_poster_change(
            &loaded.revisions.old.project.index,
            &loaded.revisions.new.project.index,
        ),
        has_introduced_error: loaded.diff.has_introduced_error(),
    };
    match options.format {
        DiffFormat::Markdown => {
            let pages = create_module_posters(&mut loaded)?;
            let mut markdown = String::new();
            // Writing into a `String` never returns an error.
            let _ = write_diff_markdown(&mut markdown, range, &pages);
            write_styled_markdown(output, markdown.trim_end()).map_err(CommandError::Output)?;
        }
        DiffFormat::Json => {
            let json = create_diff_json(&loaded.create_document(range, &added_posters));
            writeln!(output, "{json:#}").map_err(CommandError::Output)?;
        }
        DiffFormat::Html => {
            let mut html = String::new();
            write_diff_fragment(&mut html, &mut loaded, range)?;
            output
                .write_all(html.as_bytes())
                .map_err(CommandError::Output)?;
        }
    }
    // A cache that cannot be written is no error, as `Cache` describes.
    let _ = loaded.revisions.cache.save();
    Ok(outcome)
}

/// Writes the explanation for a rule, or the list of all rules without a code, for
/// `presmod explain`.
///
/// The explanation contains the level in the project when the current directory is in a
/// project with valid settings.
pub fn run_explain<W: Write>(
    output: &mut W,
    code: Option<&str>,
    current_directory: &Path,
) -> Result<(), CommandError> {
    let mut text = String::new();
    match code {
        None => {
            // Writing into a `String` never returns an error.
            let _ = write_rule_list(&mut text);
        }
        Some(code) => {
            let rule = Rule::from_code(&code.to_ascii_uppercase()).ok_or_else(|| {
                CommandError::UnknownRule {
                    code: code.to_owned(),
                }
            })?;
            let project_level: Option<RuleLevel> = load_settings(current_directory)
                .ok()
                .map(|settings| settings.lint.project_level(rule));
            let _ = write_rule_explanation(&mut text, rule, project_level);
        }
    }
    output
        .write_all(text.as_bytes())
        .map_err(CommandError::Output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::testing::{DEMO_FILES, write_project_directory};

    /// Returns the options that load the project in `directory` with the cache.
    fn cached_options(directory: &Path) -> LoadOptions<'_> {
        LoadOptions {
            current_directory: directory,
            uses_cache: true,
            override_file: None,
        }
    }

    #[test]
    fn the_project_hash_covers_paths_sizes_times_and_settings() {
        let file = ProjectFile {
            path: "a.py".to_owned(),
            size: 1,
            modified: 2,
        };
        let hash = hash_project_files(std::slice::from_ref(&file), 0);
        let changed_files = [
            ProjectFile {
                path: "b.py".to_owned(),
                ..file.clone()
            },
            ProjectFile {
                size: 3,
                ..file.clone()
            },
            ProjectFile {
                modified: 3,
                ..file.clone()
            },
        ];
        for changed in changed_files {
            assert_ne!(hash_project_files(&[changed], 0), hash);
        }
        assert_ne!(hash_project_files(&[file], 1), hash);
    }

    #[test]
    fn a_file_change_with_the_same_size_and_time_keeps_the_cached_poster() {
        let directory = write_project_directory(DEMO_FILES);
        let path = directory.path().join("src/demo/tokens.py");
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let mut loaded = load_project(cached_options(directory.path())).unwrap();
        let module = resolve_module(&loaded, Some("demo.tokens"), directory.path()).unwrap();
        let first =
            render_poster(&mut loaded, module, RenderedKind::Markdown, PageTheme::Auto).unwrap();
        loaded.cache.save().unwrap();
        // The new text has the same length as the old text.
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("Splits", "Breaks")).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let mut loaded = load_project(cached_options(directory.path())).unwrap();
        let second =
            render_poster(&mut loaded, module, RenderedKind::Markdown, PageTheme::Auto).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn html_posters_are_fragments() {
        let directory = write_project_directory(DEMO_FILES);
        let mut output = Vec::new();
        print_poster(
            &mut output,
            cached_options(directory.path()),
            Some("demo.tokens"),
            PosterFormat::Html,
        )
        .unwrap();
        let html = String::from_utf8(output).unwrap();
        assert!(html.starts_with("<article class=\"poster\">"), "{html}");
    }

    #[test]
    fn standard_input_must_have_a_path_in_the_project() {
        let directory = write_project_directory(DEMO_FILES);
        let options = LoadOptions {
            override_file: Some((Path::new("../outside.py"), String::new())),
            ..cached_options(directory.path())
        };
        let error = load_project(options).err().unwrap();
        assert!(
            matches!(error, CommandError::OutsideProject { .. }),
            "{error}"
        );
    }

    #[test]
    fn explanations_accept_lowercase_codes() {
        let directory = write_project_directory(DEMO_FILES);
        let mut output = Vec::new();
        run_explain(&mut output, Some("pm001"), directory.path()).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("PM001"), "{text}");
        let error = run_explain(&mut Vec::new(), Some("PM999"), directory.path())
            .err()
            .unwrap();
        assert!(matches!(error, CommandError::UnknownRule { .. }), "{error}");
    }
}
