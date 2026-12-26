//! Contains `Settings` and `load_settings`, which reads the `[tool.presmod]` table in
//! `pyproject.toml`, the `[package.metadata.presmod]` table in `Cargo.toml` or a table in
//! the settings file, and `LintScope`, which matches the `include` and `exclude` patterns.
//!
//! `SettingsSource` contains the texts for one project. A member of a Cargo workspace has
//! two texts, because it inherits the settings in the `Cargo.toml` file of the workspace.
//!
//! The settings are read once for each command. All other modules receive them as a
//! reference, so this module is the only place that knows the table layout.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use xxhash_rust::xxh3::Xxh3;

use crate::language::{
    Language, LanguageError, SETTINGS_FILE_NAME, detect_language, detect_languages,
    has_cpp_build_file, has_settings_file_table,
};
use crate::layout::{join_path, strip_directory};
use crate::rules::Rule;
use crate::rules::{RuleLevel, Severity};
use crate::workspaces::{MemberLocation, find_enclosing_workspace, normalize_manifest_path};

/// The settings for one project, from its project file or the settings file.
#[derive(Clone)]
pub struct Settings {
    /// The language of the project.
    pub language: Language,
    /// The directory that contains the project file, or the workspace root for a member
    /// that a command loads from the workspace root.
    pub project_root: PathBuf,
    /// The directory of the crate relative to the project root. It is empty except for a
    /// member that a command loads from the workspace root.
    pub crate_directory: String,
    /// The value of `path` in the `[lib]` table of `Cargo.toml`, relative to the project
    /// root, if the table has one.
    pub library_path: Option<String>,
    /// The value of `name` in the `[project]` table of `pyproject.toml`, or in the
    /// `[package]` table of `Cargo.toml`, if the table has one.
    pub project_name: Option<String>,
    /// The name of the top-level package, if `package` is set.
    pub package: Option<String>,
    /// The test root for the mirrored layout, relative to the project root, if `test-root` is set.
    pub test_root: Option<String>,
    /// The cache directory, from `cache-dir` or the default `.presmod_cache`.
    pub cache_dir: PathBuf,
    /// The names of the attributes that mark a Rust test function, in addition to the
    /// default names, from `test-attributes`.
    pub test_attributes: Vec<String>,
    /// The settings for `presmod check`.
    pub lint: LintSettings,
    /// A hash of the project file, which is an input for the cached posters.
    pub fingerprint: u64,
}

/// The `[tool.presmod.lint]` table.
#[derive(Clone)]
pub struct LintSettings {
    /// The files that the linter checks.
    pub scope: LintScope,
    /// The project levels from `[tool.presmod.lint.rules]`, with `None` for the default level.
    project_levels: [Option<RuleLevel>; Rule::COUNT],
    /// The levels from `[tool.presmod.lint.per-path-rules]`, in the order of the table. The
    /// levels from the workspace come before the levels from the member.
    path_levels: Vec<PathLevels>,
}

/// The directory that the patterns in one settings table are relative to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PatternBase {
    /// The project root.
    ProjectRoot,
    /// This directory below the project root, for the table of a member that a command
    /// loads from the workspace root.
    CrateDirectory(String),
    /// The workspace root above the project root, for the inherited table of the member in
    /// this directory of the workspace.
    WorkspaceRoot(String),
}

impl PatternBase {
    /// Returns the path for the comparison with a pattern, for a path relative to the
    /// project root. The result is `None` for a path outside the directory.
    fn rebase_path<'p>(&self, path: &'p str) -> Option<Cow<'p, str>> {
        match self {
            Self::ProjectRoot => Some(Cow::Borrowed(path)),
            Self::CrateDirectory(directory) => strip_directory(path, directory).map(Cow::Borrowed),
            Self::WorkspaceRoot(directory) => Some(Cow::Owned(join_path(directory, path))),
        }
    }
}

/// A list of patterns with the directory that they are relative to.
#[derive(Clone)]
struct PathPatterns {
    /// The compiled patterns.
    patterns: GlobSet,
    /// The directory.
    base: PatternBase,
}

impl PathPatterns {
    /// Returns whether a pattern matches `path`, which is relative to the project root.
    fn is_match(&self, path: &str) -> bool {
        self.base
            .rebase_path(path)
            .is_some_and(|rebased| self.patterns.is_match(rebased.as_ref()))
    }
}

/// The rule levels for the files that match one pattern.
#[derive(Clone)]
struct PathLevels {
    /// The directory that the pattern is relative to, which also identifies the table that
    /// contains the pattern.
    base: PatternBase,
    /// The pattern as it is written in the project file.
    pattern: String,
    /// The compiled pattern.
    matcher: GlobMatcher,
    /// The level for each rule, with `None` for a rule that the table does not set.
    levels: [Option<RuleLevel>; Rule::COUNT],
}

/// The level for each rule in one file.
#[derive(Clone, Copy)]
pub struct RuleLevels(pub [RuleLevel; Rule::COUNT]);

impl RuleLevels {
    /// Returns the level of `rule`.
    pub fn level(&self, rule: Rule) -> RuleLevel {
        self.0[rule.index()]
    }
}

/// The files that the linter checks, from `include` and `exclude`.
#[derive(Clone)]
pub struct LintScope {
    /// The compiled `include` patterns.
    include: PathPatterns,
    /// The compiled `exclude` patterns.
    exclude: PathPatterns,
}

impl LintScope {
    /// Returns whether the linter checks the file at `path`, relative to the project root.
    pub fn contains(&self, path: &str) -> bool {
        self.include.is_match(path) && !self.exclude.is_match(path)
    }
}

/// An error in the settings, which stops the command.
#[derive(Debug)]
pub enum SettingsError {
    /// No directory from the start directory upward contains a project file.
    ProjectNotFound { start: PathBuf },
    /// A directory contains more than one project file, and the files do not show which
    /// language `presmod` reads.
    AmbiguousLanguage { directory: PathBuf },
    /// A directory contains a `presmod` settings table for more than one language, and
    /// the command reads one language.
    MultipleLanguages { directory: PathBuf },
    /// `--language` names a language whose project file is in no directory from the
    /// current directory upward.
    LanguageNotFound { language: Language, start: PathBuf },
    /// The project file cannot be read.
    Unreadable { path: PathBuf, message: String },
    /// The project file is not valid TOML, or the table has a wrong value.
    Invalid { path: PathBuf, message: String },
    /// The project file and `presmod.toml` both contain the settings of one language.
    DuplicateSettings {
        language: Language,
        project_file: PathBuf,
    },
    /// A rule table contains a key that is not a rule code.
    UnknownRule { code: String },
    /// A glob pattern is not valid.
    InvalidPattern { pattern: String, message: String },
    /// Two per-path patterns set different levels for one rule in one file.
    ConflictingLevels {
        rule: Rule,
        path: String,
        first_pattern: String,
        second_pattern: String,
    },
}

/// Returns one text for each language, created by `describe`, as a list with "or"
/// before the last text.
fn list_alternatives(describe: impl Fn(Language) -> String) -> String {
    let texts = Language::ALL.map(describe);
    let (last, others) = texts
        .split_last()
        .expect("More than one language is supported.");
    format!("{} or {last}", others.join(", "))
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProjectNotFound { start } => write!(
                formatter,
                "No project file ({}) is in `{}` or a parent directory.",
                list_alternatives(|language| format!("`{}`", language.project_file_name())),
                start.display()
            ),
            Self::AmbiguousLanguage { directory } => write!(
                formatter,
                "`{}` contains more than one project file. Add a `presmod` table to at \
                 least one of them: {}.",
                directory.display(),
                list_alternatives(|language| format!(
                    "`{}` in `{}`",
                    language.settings_table_name(),
                    language.project_file_name()
                ))
            ),
            Self::MultipleLanguages { directory } => write!(
                formatter,
                "`{}` contains a `presmod` settings table for more than one language. Only \
                 `presmod check` reads more than one language.",
                directory.display()
            ),
            Self::LanguageNotFound { language, start } => write!(
                formatter,
                "No `{}` is in `{}` or a parent directory.",
                language.project_file_name(),
                start.display()
            ),
            Self::Unreadable { path, message } => {
                write!(formatter, "Cannot read `{}`: {message}", path.display())
            }
            Self::Invalid { path, message } => {
                write!(formatter, "`{}` is not valid: {message}", path.display())
            }
            Self::DuplicateSettings {
                language,
                project_file,
            } => write!(
                formatter,
                "`{}` contains the settings for {}, and `{}` contains them as well. Keep the \
                 settings in one of the files.",
                project_file.display(),
                language.name(),
                SETTINGS_FILE_NAME
            ),
            Self::UnknownRule { code } => {
                write!(
                    formatter,
                    "`{code}` in `[tool.presmod.lint]` is not a rule code."
                )
            }
            Self::InvalidPattern { pattern, message } => {
                write!(formatter, "The pattern `{pattern}` is not valid: {message}")
            }
            Self::ConflictingLevels {
                rule,
                path,
                first_pattern,
                second_pattern,
            } => write!(
                formatter,
                "The patterns `{first_pattern}` and `{second_pattern}` in \
                 `[tool.presmod.lint.per-path-rules]` set different levels for {} in `{path}`.",
                rule.code()
            ),
        }
    }
}

/// The table with the `presmod` settings, which has the same keys in each language.
#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct PresmodTable {
    /// The name of the top-level package.
    package: Option<String>,
    /// The test root for the mirrored layout.
    test_root: Option<String>,
    /// The cache directory, relative to the project root.
    cache_dir: Option<String>,
    /// The names of additional attributes that mark a Rust test function.
    test_attributes: Option<Vec<String>>,
    /// The `[tool.presmod.lint]` table.
    lint: Option<LintTable>,
}

/// The `[tool.presmod.lint]` table.
#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct LintTable {
    /// The patterns for the files to check.
    include: Option<Vec<String>>,
    /// The patterns for the files to skip.
    exclude: Option<Vec<String>>,
    /// The level for each rule in the whole project.
    rules: Option<BTreeMap<String, LevelName>>,
    /// The levels for the files that match a pattern.
    per_path_rules: Option<BTreeMap<String, BTreeMap<String, LevelName>>>,
}

/// A rule level as it is written in `pyproject.toml`.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum LevelName {
    Error,
    Warning,
    Off,
}

impl LevelName {
    /// Returns the rule level for this name.
    fn level(self) -> RuleLevel {
        match self {
            Self::Error => RuleLevel::Reported(Severity::Error),
            Self::Warning => RuleLevel::Reported(Severity::Warning),
            Self::Off => RuleLevel::Off,
        }
    }
}

/// Finds the project root from `start` upward and reads the settings.
pub fn load_settings(start: &Path) -> Result<Settings, SettingsError> {
    let (project_root, language) = find_project(start)?;
    load_language_settings(project_root, language)
}

/// Reads the settings of `language` from its project file in `project_root`, and from the
/// `Cargo.toml` file of the workspace for a member of a workspace.
pub fn load_language_settings(
    project_root: PathBuf,
    language: Language,
) -> Result<Settings, SettingsError> {
    SettingsSource::find(language, project_root)?.load()
}

/// The `Cargo.toml` text of a workspace whose settings a member inherits.
#[derive(Clone, Debug)]
pub struct WorkspaceSource {
    /// The place of the member.
    pub location: MemberLocation,
    /// The text, with the table from the settings file added.
    pub text: String,
}

/// The texts that contain the settings for one project.
#[derive(Clone, Debug)]
pub struct SettingsSource {
    /// The language of the project.
    pub language: Language,
    /// The project root. It is the workspace root for a member that a command loads from
    /// the workspace root.
    pub project_root: PathBuf,
    /// The text of the project file, with the table from the settings file added.
    pub text: String,
    /// The workspace that contains the project, if it is a member of one.
    pub workspace: Option<WorkspaceSource>,
}

impl SettingsSource {
    /// Reads the texts for the project in `project_root` from the files on disk, with the
    /// text of its workspace for a member of a Cargo workspace.
    pub fn find(
        language: Language,
        project_root: PathBuf,
    ) -> Result<SettingsSource, SettingsError> {
        let member = match language {
            Language::Rust => find_enclosing_workspace(&project_root),
            Language::Python | Language::Cpp => None,
        };
        Self::read_from_disk(language, project_root, member)
    }

    /// Reads the texts with `read_file`, which receives paths relative to the workspace root
    /// for a member of a workspace, and relative to the project root for another project.
    ///
    /// A `Cargo.toml` file that is not in the workspace root counts as an empty file, because
    /// a member in an old commit can have no workspace.
    pub fn read(
        language: Language,
        project_root: PathBuf,
        member: Option<MemberLocation>,
        mut read_file: impl FnMut(&str) -> io::Result<String>,
    ) -> Result<SettingsSource, SettingsError> {
        let (base, directory) = match &member {
            Some(location) => (&location.workspace_root, location.directory.as_str()),
            None => (&project_root, ""),
        };
        let mut read_directory = |directory: &str, is_optional: bool| {
            let absolute = base.join(directory);
            let name = language.project_file_name();
            let text = match read_file(&join_path(directory, name)) {
                Ok(text) => text,
                Err(error) if is_optional && error.kind() == io::ErrorKind::NotFound => {
                    String::new()
                }
                Err(error) => {
                    return Err(SettingsError::Unreadable {
                        path: absolute.join(name),
                        message: error.to_string(),
                    });
                }
            };
            let settings_text = read_file(&join_path(directory, SETTINGS_FILE_NAME)).ok();
            merge_settings_file(language, &absolute, &text, settings_text.as_deref())
        };
        // A language without a project file reads the settings file only, which is optional.
        let text = read_directory(directory, !language.has_project_file())?;
        let workspace_text = member
            .is_some()
            .then(|| read_directory("", true))
            .transpose()?;
        Ok(SettingsSource {
            language,
            text,
            workspace: member
                .zip(workspace_text)
                .map(|(location, text)| WorkspaceSource { location, text }),
            project_root,
        })
    }

    /// Reads the texts from the files on disk.
    pub fn read_from_disk(
        language: Language,
        project_root: PathBuf,
        member: Option<MemberLocation>,
    ) -> Result<SettingsSource, SettingsError> {
        let base = member
            .as_ref()
            .map_or(&project_root, |location| &location.workspace_root)
            .clone();
        Self::read(language, project_root, member, |path| {
            std::fs::read_to_string(base.join(path))
        })
    }

    /// Reads the settings from the texts, and the name of a C/C++ project from its build
    /// file on disk.
    pub fn load(&self) -> Result<Settings, SettingsError> {
        let mut settings = self.parse()?;
        if self.language == Language::Cpp && settings.project_name.is_none() {
            settings.project_name = read_cpp_project_name(&settings.project_root);
        }
        Ok(settings)
    }

    /// Returns the `lint` tables in the texts, which decide the linter configuration.
    pub fn lint_tables(&self) -> [Option<toml::Value>; 2] {
        let workspace = self.workspace.as_ref();
        [
            read_lint_table(self.language, &self.text),
            workspace.and_then(|workspace| read_lint_table(self.language, &workspace.text)),
        ]
    }

    /// Returns the location of the member that a command loads from the workspace root, or
    /// `None` for another project.
    fn loaded_member(&self) -> Option<&MemberLocation> {
        self.workspace
            .as_ref()
            .map(|workspace| &workspace.location)
            .filter(|location| location.workspace_root == self.project_root)
    }

    /// Returns the cache directory for the `cache-dir` settings of the project and of its
    /// workspace.
    ///
    /// A cache in a directory of the workspace has a subdirectory for each member, and the
    /// commands in the workspace root and in the member use different ones. The file paths
    /// in their cache entries differ, so a shared cache would lose entries each time.
    fn select_cache_directory(&self, own: Option<&str>, inherited: Option<&str>) -> PathBuf {
        const DEFAULT_NAME: &str = ".presmod_cache";
        let Some(WorkspaceSource { location, .. }) = &self.workspace else {
            return self.project_root.join(own.unwrap_or(DEFAULT_NAME));
        };
        let workspace_root = &location.workspace_root;
        let member_root = workspace_root.join(&location.directory);
        let is_loaded_from_workspace = self.loaded_member().is_some();
        let directory = match (own, inherited) {
            (Some(own), _) => member_root.join(own),
            (None, Some(inherited)) => workspace_root.join(inherited),
            (None, None) if is_loaded_from_workspace => workspace_root.join(DEFAULT_NAME),
            (None, None) => return member_root.join(DEFAULT_NAME),
        };
        if is_loaded_from_workspace {
            directory.join("members").join(&location.directory)
        } else if own.is_some() {
            directory
        } else {
            directory.join("member-roots").join(&location.directory)
        }
    }

    /// Reads the settings from the texts.
    ///
    /// A key in the table of a member replaces the same key in the table of the workspace.
    /// In the `lint` table, this applies to each rule, and the levels for paths in the member
    /// replace the levels for paths in the workspace. A member does not inherit `package`,
    /// because this key selects one crate in the workspace root.
    pub fn parse(&self) -> Result<Settings, SettingsError> {
        let language = self.language;
        let project_file = |root: &Path| root.join(language.project_file_name());
        let (path, own_base) = match self.loaded_member() {
            Some(location) => (
                project_file(&location.workspace_root.join(&location.directory)),
                PatternBase::CrateDirectory(location.directory.clone()),
            ),
            None => (project_file(&self.project_root), PatternBase::ProjectRoot),
        };
        let (file, table) = read_settings_table(language, &path, &self.text)?;
        let mut hasher = Xxh3::new();
        hasher.update(self.text.as_bytes());
        let mut inherited = PresmodTable::default();
        let mut workspace_base = PatternBase::ProjectRoot;
        if let Some(workspace) = &self.workspace {
            let path = project_file(&workspace.location.workspace_root);
            (_, inherited) = read_settings_table(language, &path, &workspace.text)?;
            // The separator keeps the hash different when text moves between the files.
            hasher.update(&[0]);
            hasher.update(workspace.text.as_bytes());
            if self.loaded_member().is_none() {
                workspace_base = PatternBase::WorkspaceRoot(workspace.location.directory.clone());
            }
        }
        let name_table = match language {
            Language::Python => file.get("project"),
            Language::Rust => file.get("package"),
            Language::Cpp => None,
        };
        let project_name = name_table
            .and_then(|table| table.get("name"))
            .and_then(toml::Value::as_str)
            .map(str::to_owned);
        let crate_directory = self
            .loaded_member()
            .map(|location| location.directory.clone())
            .unwrap_or_default();
        let library_path = file
            .get("lib")
            .filter(|_| language == Language::Rust)
            .and_then(|table| table.get("path"))
            .and_then(toml::Value::as_str)
            .and_then(normalize_manifest_path)
            .map(|path| join_path(&crate_directory, &path));
        let cache_dir =
            self.select_cache_directory(table.cache_dir.as_deref(), inherited.cache_dir.as_deref());
        let lint = create_lint_settings(
            language,
            (inherited.lint.unwrap_or_default(), workspace_base),
            (table.lint.unwrap_or_default(), own_base),
        )?;
        Ok(Settings {
            language,
            project_root: self.project_root.clone(),
            crate_directory,
            library_path,
            project_name,
            package: table.package,
            test_root: table
                .test_root
                .or(inherited.test_root)
                .map(|root| root.trim_end_matches('/').to_owned()),
            cache_dir,
            test_attributes: table
                .test_attributes
                .or(inherited.test_attributes)
                .unwrap_or_default(),
            lint,
            fingerprint: hasher.digest(),
        })
    }
}

/// Returns the parsed project file and its table with the `presmod` settings. The errors
/// contain `path`.
fn read_settings_table(
    language: Language,
    path: &Path,
    text: &str,
) -> Result<(toml::Table, PresmodTable), SettingsError> {
    let invalid = |error: toml::de::Error| SettingsError::Invalid {
        path: path.to_path_buf(),
        message: error.message().to_owned(),
    };
    let file: toml::Table = text.parse().map_err(invalid)?;
    let table = match read_presmod_value(language, &file) {
        Some(value) => value.clone().try_into().map_err(invalid)?,
        None => PresmodTable::default(),
    };
    // Only the last segment of an attribute path is compared, so a path never matches.
    if let Some(name) = table
        .test_attributes
        .iter()
        .flatten()
        .find(|name| syn::parse_str::<syn::Ident>(name).is_err())
    {
        return Err(SettingsError::Invalid {
            path: path.to_path_buf(),
            message: format!(
                "`test-attributes` contains `{name}`, which is not an attribute name. For an \
                 attribute with a path, use the last segment, such as `my_test` for \
                 `#[my_crate::my_test]`."
            ),
        });
    }
    Ok((file, table))
}

/// Returns the project name of a C/C++ project, which is the name in the `project` call
/// of `CMakeLists.txt` or `meson.build`, or else the name of the root directory.
fn read_cpp_project_name(project_root: &Path) -> Option<String> {
    ["CMakeLists.txt", "meson.build"]
        .iter()
        .filter_map(|name| std::fs::read_to_string(project_root.join(name)).ok())
        .find_map(|text| find_project_call_name(&text))
        .or_else(|| {
            project_root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
}

/// Returns the first argument of the first `project(` call in the text of a CMake or
/// Meson file, without quotes. A call that has no name returns `None`.
pub(crate) fn find_project_call_name(text: &str) -> Option<String> {
    let lowered = text.to_ascii_lowercase();
    let mut start = 0;
    while let Some(offset) = lowered[start..].find("project") {
        let after = start + offset + "project".len();
        let rest = text[after..].trim_start();
        let is_word_start = lowered[..start + offset]
            .chars()
            .next_back()
            .is_none_or(|character| !character.is_alphanumeric() && character != '_');
        if is_word_start && let Some(arguments) = rest.strip_prefix('(') {
            let name: String = arguments
                .trim_start()
                .trim_start_matches(['\'', '"'])
                .chars()
                .take_while(|character| {
                    !character.is_whitespace() && !matches!(character, ')' | ',' | '\'' | '"')
                })
                .collect();
            return (!name.is_empty()).then_some(name);
        }
        start = after;
    }
    None
}

/// Returns the text of the project file of `language` in `project_root`, with the table
/// from the settings file added as `merge_settings_file` describes.
pub fn read_project_file(project_root: &Path, language: Language) -> Result<String, SettingsError> {
    SettingsSource::read_from_disk(language, project_root.to_path_buf(), None)
        .map(|source| source.text)
}

/// Returns the text of a project file with the settings of `language` from the text of
/// the settings file, or the text of the project file unchanged if the settings file is absent
/// or has no table for the language.
///
/// The table `[python]` or `[rust]` in the settings file is added to the project
/// file at the place where the language reads its settings, such as `[tool.presmod]`.
/// Everything that reads the settings then works on one text. The function reports an
/// error and does not merge when the project file has settings for the language as well,
/// because the user could not see which file wins.
pub fn merge_settings_file(
    language: Language,
    project_root: &Path,
    project_text: &str,
    settings_text: Option<&str>,
) -> Result<String, SettingsError> {
    // For a language without a project file, the project text is the settings file.
    let Some(settings_text) = settings_text.filter(|_| language.has_project_file()) else {
        return Ok(project_text.to_owned());
    };
    let invalid = |message: String| SettingsError::Invalid {
        path: project_root.join(SETTINGS_FILE_NAME),
        message,
    };
    let settings_file: toml::Table = settings_text
        .parse()
        .map_err(|error: toml::de::Error| invalid(error.message().to_owned()))?;
    if !has_settings_file_table(language, settings_text) {
        return Ok(project_text.to_owned());
    }
    // An invalid project file is reported when its text is parsed.
    let Ok(mut project) = project_text.parse::<toml::Table>() else {
        return Ok(project_text.to_owned());
    };
    if read_presmod_value(language, &project).is_some() {
        return Err(SettingsError::DuplicateSettings {
            language,
            project_file: project_root.join(language.project_file_name()),
        });
    }
    let value = settings_file[language.identifier()].clone();
    if !value.is_table() {
        return Err(invalid(format!(
            "`[{}]` is not a table.",
            language.identifier()
        )));
    }
    let path = created_settings_path(language, &project);
    let (last, parents) = path.split_last().expect("The path has keys.");
    let mut table = &mut project;
    for key in parents {
        table = table
            .entry(*key)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| SettingsError::Invalid {
                path: project_root.join(language.project_file_name()),
                message: format!("`{key}` is not a table."),
            })?;
    }
    table.insert((*last).to_owned(), value);
    // A table of TOML values always serializes, because the values came from parsed text.
    Ok(toml::to_string(&project).expect("A parsed TOML table serializes."))
}

/// Returns the keys at which `merge_settings_file` adds the settings. For Rust, the keys
/// lead to `workspace.metadata` when the file has a workspace and no package.
pub(crate) fn created_settings_path(
    language: Language,
    table: &toml::Table,
) -> &'static [&'static str] {
    match language {
        Language::Python => &["tool", "presmod"],
        Language::Rust if !table.contains_key("package") && table.contains_key("workspace") => {
            &["workspace", "metadata", "presmod"]
        }
        Language::Rust => &["package", "metadata", "presmod"],
        Language::Cpp => &["cpp"],
    }
}

/// Returns the `lint` table in the text of a project file, or `None` if the text has no
/// such table or is not valid TOML.
pub fn read_lint_table(language: Language, text: &str) -> Option<toml::Value> {
    let table: toml::Table = text.parse().ok()?;
    read_presmod_value(language, &table)?.get("lint").cloned()
}

/// Returns the keys that lead to the `presmod` settings in a parsed project file. For
/// Rust, the settings are in `package.metadata` or in `workspace.metadata`.
pub(crate) fn presmod_settings_path(
    language: Language,
    table: &toml::Table,
) -> Option<&'static [&'static str]> {
    match language {
        Language::Python => Some(&["tool", "presmod"]),
        Language::Rust => {
            let has_settings = |section: &str| {
                table
                    .get(section)
                    .and_then(|value| value.get("metadata"))
                    .and_then(|value| value.get("presmod"))
                    .is_some()
            };
            if has_settings("package") {
                Some(&["package", "metadata", "presmod"])
            } else if has_settings("workspace") {
                Some(&["workspace", "metadata", "presmod"])
            } else {
                None
            }
        }
        Language::Cpp => table.contains_key("cpp").then_some(&["cpp"]),
    }
}

/// Returns the table with the `presmod` settings in a parsed project file.
fn read_presmod_value(language: Language, table: &toml::Table) -> Option<&toml::Value> {
    let path = presmod_settings_path(language, table)?;
    let (first, rest) = path.split_first()?;
    rest.iter()
        .try_fold(table.get(*first)?, |value, key| value.get(*key))
}

/// Returns the first directory from `start` upward that contains a project file, with
/// the language that the project file sets.
///
/// The directory must have the settings of one language only. `presmod check` reads all
/// languages and uses `find_project_languages` instead.
pub fn find_project(start: &Path) -> Result<(PathBuf, Language), SettingsError> {
    let mut directory = Some(start);
    while let Some(candidate) = directory {
        match detect_language(candidate) {
            Ok(Some(language)) => return Ok((candidate.to_path_buf(), language)),
            Ok(None) => {}
            Err(LanguageError::Ambiguous) => {
                return Err(SettingsError::AmbiguousLanguage {
                    directory: candidate.to_path_buf(),
                });
            }
            Err(LanguageError::Multiple) => {
                return Err(SettingsError::MultipleLanguages {
                    directory: candidate.to_path_buf(),
                });
            }
        }
        directory = candidate.parent();
    }
    Err(SettingsError::ProjectNotFound {
        start: start.to_path_buf(),
    })
}

/// Returns the first directory from `start` upward that contains a project file, with
/// every language that the directory sets.
///
/// With `requested`, the directory is the first one with the project file of that
/// language, and the list contains only that language. The project files of the other
/// languages do not matter then, so this also reads a directory that `detect_languages`
/// calls ambiguous.
pub fn find_project_languages(
    start: &Path,
    requested: Option<Language>,
) -> Result<(PathBuf, Vec<Language>), SettingsError> {
    let mut directory = Some(start);
    while let Some(candidate) = directory {
        if let Some(language) = requested {
            let has_settings_file = std::fs::read_to_string(candidate.join(SETTINGS_FILE_NAME))
                .is_ok_and(|text| has_settings_file_table(language, &text));
            let has_project_file = language.has_project_file()
                && candidate.join(language.project_file_name()).is_file();
            let has_build_file = language == Language::Cpp && has_cpp_build_file(candidate);
            if has_project_file || has_build_file || has_settings_file {
                return Ok((candidate.to_path_buf(), vec![language]));
            }
        } else {
            match detect_languages(candidate) {
                Ok(languages) if languages.is_empty() => {}
                Ok(languages) => return Ok((candidate.to_path_buf(), languages)),
                Err(_) => {
                    return Err(SettingsError::AmbiguousLanguage {
                        directory: candidate.to_path_buf(),
                    });
                }
            }
        }
        directory = candidate.parent();
    }
    Err(match requested {
        Some(language) => SettingsError::LanguageNotFound {
            language,
            start: start.to_path_buf(),
        },
        None => SettingsError::ProjectNotFound {
            start: start.to_path_buf(),
        },
    })
}

/// Returns the first directory from `start` upward that contains a project file.
pub fn find_project_root(start: &Path) -> Result<PathBuf, SettingsError> {
    find_project(start).map(|(project_root, _)| project_root)
}

/// Reads the settings from the text of `pyproject.toml` in `project_root`.
pub fn parse_settings(project_root: PathBuf, text: &str) -> Result<Settings, SettingsError> {
    parse_language_settings(Language::Python, project_root, text)
}

/// Reads the settings from the text of the project file of `language` in `project_root`.
pub fn parse_language_settings(
    language: Language,
    project_root: PathBuf,
    text: &str,
) -> Result<Settings, SettingsError> {
    SettingsSource {
        language,
        project_root,
        text: text.to_owned(),
        workspace: None,
    }
    .parse()
}

/// Compiles the scope and the rule levels in the `[tool.presmod.lint]` tables of the
/// workspace and of the project, each with the directory that its patterns are relative to.
fn create_lint_settings(
    language: Language,
    (inherited, inherited_base): (LintTable, PatternBase),
    (own, own_base): (LintTable, PatternBase),
) -> Result<LintSettings, SettingsError> {
    let select_patterns = |own: Option<Vec<String>>,
                           inherited: Option<Vec<String>>,
                           default: Vec<String>|
     -> Result<PathPatterns, SettingsError> {
        let (patterns, base) = match (own, inherited) {
            (None, Some(inherited)) => (inherited, &inherited_base),
            (own, _) => (own.unwrap_or(default), &own_base),
        };
        Ok(PathPatterns {
            patterns: compile_patterns(&patterns)?,
            base: base.clone(),
        })
    };
    let default_include = vec![format!(
        "**/*.{{{}}}",
        language.source_extensions().join(",")
    )];
    let default_exclude = language
        .default_lint_excludes()
        .iter()
        .map(|pattern| (*pattern).to_owned())
        .collect();
    let scope = LintScope {
        include: select_patterns(own.include, inherited.include, default_include)?,
        exclude: select_patterns(own.exclude, inherited.exclude, default_exclude)?,
    };
    let inherited_levels = read_levels(inherited.rules.unwrap_or_default())?;
    let mut project_levels = read_levels(own.rules.unwrap_or_default())?;
    for (level, inherited_level) in project_levels.iter_mut().zip(inherited_levels) {
        *level = level.or(inherited_level);
    }
    let mut path_levels = Vec::new();
    for (table, base) in [
        (inherited.per_path_rules, inherited_base),
        (own.per_path_rules, own_base),
    ] {
        for (pattern, levels) in table.unwrap_or_default() {
            path_levels.push(PathLevels {
                base: base.clone(),
                matcher: compile_pattern(&pattern)?.compile_matcher(),
                levels: read_levels(levels)?,
                pattern,
            });
        }
    }
    Ok(LintSettings {
        scope,
        project_levels,
        path_levels,
    })
}

/// Converts a table of rule codes and level names into a level for each rule.
fn read_levels(
    table: BTreeMap<String, LevelName>,
) -> Result<[Option<RuleLevel>; Rule::COUNT], SettingsError> {
    let mut levels = [None; Rule::COUNT];
    for (code, level) in table {
        let rule = Rule::from_code(&code).ok_or(SettingsError::UnknownRule { code })?;
        levels[rule.index()] = Some(level.level());
    }
    Ok(levels)
}

/// Compiles a glob pattern in which `*` does not match a path separator.
fn compile_pattern(pattern: &str) -> Result<globset::Glob, SettingsError> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map_err(|error| SettingsError::InvalidPattern {
            pattern: pattern.to_owned(),
            message: error.kind().to_string(),
        })
}

/// Compiles a list of glob patterns into one set.
fn compile_patterns(patterns: &[String]) -> Result<GlobSet, SettingsError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(compile_pattern(pattern)?);
    }
    // A set of valid patterns always compiles.
    Ok(builder.build().expect("valid patterns compile into a set"))
}

impl LintSettings {
    /// Returns the level of `rule` in `[tool.presmod.lint.rules]`, or its default level.
    pub fn project_level(&self, rule: Rule) -> RuleLevel {
        self.project_levels[rule.index()].unwrap_or_else(|| rule.default_level())
    }

    /// Returns the level of each rule for the file at `path`, relative to the project root.
    ///
    /// A level for a path replaces the project level, and the project level replaces the
    /// default level. A level for a path in a member replaces the level for the path in its
    /// workspace.
    pub fn levels_for(&self, path: &str) -> Result<RuleLevels, SettingsError> {
        let mut levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        let mut sources: [Option<&PathLevels>; Rule::COUNT] = [None; Rule::COUNT];
        for rule in Rule::ALL {
            if let Some(level) = self.project_levels[rule.index()] {
                levels.0[rule.index()] = level;
            }
        }
        for path_levels in self.path_levels.iter().filter(|entry| {
            entry
                .base
                .rebase_path(path)
                .is_some_and(|rebased| entry.matcher.is_match(rebased.as_ref()))
        }) {
            for rule in Rule::ALL {
                let Some(level) = path_levels.levels[rule.index()] else {
                    continue;
                };
                match sources[rule.index()] {
                    Some(first)
                        if first.base == path_levels.base && levels.0[rule.index()] != level =>
                    {
                        return Err(SettingsError::ConflictingLevels {
                            rule,
                            path: path.to_owned(),
                            first_pattern: first.pattern.clone(),
                            second_pattern: path_levels.pattern.clone(),
                        });
                    }
                    _ => {
                        levels.0[rule.index()] = level;
                        sources[rule.index()] = Some(path_levels);
                    }
                }
            }
        }
        Ok(levels)
    }
}

#[cfg(test)]
mod tests {
    //! Shows how the project settings are parsed and checked.
    use super::{
        LintScope, LintSettings, RuleLevels, Settings, SettingsError, SettingsSource,
        WorkspaceSource, created_settings_path, find_project, find_project_call_name,
        find_project_languages, find_project_root, load_language_settings, load_settings,
        merge_settings_file, parse_language_settings, parse_settings, presmod_settings_path,
        read_lint_table, read_project_file,
    };
    use crate::language::Language;
    use crate::project_testing::{DEMO_FILES, WORKSPACE_FILES, write_project_directory};
    use crate::rules::Rule;
    use crate::rules::RuleLevel;
    use crate::rules::Severity;
    use crate::workspaces::MemberLocation;
    use std::path::Path;
    use std::path::PathBuf;

    fn settings_from(text: &str) -> Result<Settings, SettingsError> {
        parse_settings(PathBuf::from("/project"), text)
    }

    /// `presmod_settings_path` gives the keys of the settings table for each language, and for Rust it prefers `package.metadata`, then `workspace.metadata`.
    #[test]
    fn the_settings_path_depends_on_the_language() {
        let empty = toml::Table::new();
        assert_eq!(
            presmod_settings_path(Language::Python, &empty),
            Some(&["tool", "presmod"][..])
        );
        let package: toml::Table = "[package.metadata.presmod]\n".parse().unwrap();
        assert_eq!(
            presmod_settings_path(Language::Rust, &package),
            Some(&["package", "metadata", "presmod"][..])
        );
        let workspace: toml::Table = "[workspace.metadata.presmod]\n".parse().unwrap();
        assert_eq!(
            presmod_settings_path(Language::Rust, &workspace),
            Some(&["workspace", "metadata", "presmod"][..])
        );
        assert_eq!(presmod_settings_path(Language::Rust, &empty), None);
    }

    /// Returns the settings of the member `crates/first` in the workspace `/project`, for the
    /// texts of the two `Cargo.toml` files. The project root is the workspace root or the
    /// directory of the member.
    fn member_settings(
        project_root: &str,
        member_text: &str,
        workspace_text: &str,
    ) -> Result<Settings, SettingsError> {
        SettingsSource {
            language: Language::Rust,
            project_root: PathBuf::from(project_root),
            text: member_text.to_owned(),
            workspace: Some(WorkspaceSource {
                location: MemberLocation {
                    workspace_root: PathBuf::from("/project"),
                    directory: "crates/first".to_owned(),
                },
                text: workspace_text.to_owned(),
            }),
        }
        .parse()
    }

    /// A member inherits each key of the workspace table that its own table does not contain,
    /// except `package`.
    ///
    /// The patterns are relative to the directory of their file, so a command in the workspace
    /// root and a command in the member give the same levels.
    #[test]
    fn a_member_inherits_the_settings_of_the_workspace() {
        let workspace_text = r#"
[workspace.metadata.presmod]
package = "other"
test-root = "checks"
[workspace.metadata.presmod.lint]
include = ["crates/*/src/**"]
exclude = ["crates/first/src/old.rs"]
rules = { PMD001 = "off", PMD006 = "error" }
[workspace.metadata.presmod.lint.per-path-rules]
"crates/first/src/a.rs" = { PMC001 = "off", PMT001 = "off" }
"#;
        let member_text = r#"
[package]
name = "first"
[lib]
path = "src/core.rs"
[package.metadata.presmod.lint]
rules = { PMD001 = "warning" }
[package.metadata.presmod.lint.per-path-rules]
"src/a.rs" = { PMC001 = "warning" }
"#;
        for (project_root, prefix) in [("/project", "crates/first/"), ("/project/crates/first", "")]
        {
            let settings = member_settings(project_root, member_text, workspace_text).unwrap();
            assert_eq!(settings.package, None);
            assert_eq!(settings.test_root.as_deref(), Some("checks"));
            assert_eq!(settings.library_path, Some(format!("{prefix}src/core.rs")));
            let lint = &settings.lint;
            assert!(lint.scope.contains(&format!("{prefix}src/a.rs")));
            assert!(!lint.scope.contains(&format!("{prefix}src/old.rs")));
            assert!(!lint.scope.contains(&format!("{prefix}benches/a.rs")));
            assert_eq!(
                lint.project_level(Rule::MissingModuleDocs),
                RuleLevel::Reported(Severity::Warning)
            );
            assert_eq!(
                lint.project_level(Rule::GeneratedTitle),
                RuleLevel::Reported(Severity::Error)
            );
            let levels = lint.levels_for(&format!("{prefix}src/a.rs")).unwrap();
            assert_eq!(
                levels.level(Rule::UndemonstratedItem),
                RuleLevel::Reported(Severity::Warning)
            );
            assert_eq!(levels.level(Rule::MissingTestModule), RuleLevel::Off);
        }
    }

    /// The patterns in the table of a member replace the patterns of the workspace, and are
    /// relative to the directory of the member.
    #[test]
    fn a_member_replaces_the_patterns_of_the_workspace() {
        let settings = member_settings(
            "/project",
            "[package.metadata.presmod.lint]\nexclude = [\"src/new.rs\"]\n",
            "[workspace.metadata.presmod.lint]\nexclude = [\"**/old.rs\"]\n",
        )
        .unwrap();
        assert!(!settings.lint.scope.contains("crates/first/src/new.rs"));
        assert!(settings.lint.scope.contains("crates/first/src/old.rs"));
        assert!(!settings.lint.scope.contains("crates/second/src/old.rs"));
    }

    /// Each member has its own cache directory, and a command in the workspace root and a
    /// command in the member use different ones.
    #[test]
    fn a_member_has_separate_cache_directories() {
        let own = "[package.metadata.presmod]\ncache-dir = \"own\"\n";
        let inherited = "[workspace.metadata.presmod]\ncache-dir = \"build\"\n";
        for (member_text, workspace_text, from_workspace, from_member) in [
            (
                "",
                "",
                "/project/.presmod_cache/members/crates/first",
                "/project/crates/first/.presmod_cache",
            ),
            (
                "",
                inherited,
                "/project/build/members/crates/first",
                "/project/build/member-roots/crates/first",
            ),
            (
                own,
                inherited,
                "/project/crates/first/own/members/crates/first",
                "/project/crates/first/own",
            ),
        ] {
            let select = |project_root: &str| {
                member_settings(project_root, member_text, workspace_text)
                    .unwrap()
                    .cache_dir
            };
            assert_eq!(select("/project"), PathBuf::from(from_workspace));
            assert_eq!(select("/project/crates/first"), PathBuf::from(from_member));
        }
    }

    /// An error in the workspace table names the `Cargo.toml` file of the workspace, and a
    /// change in either file changes the fingerprint.
    #[test]
    fn the_workspace_text_is_part_of_the_settings() {
        let invalid = "[workspace.metadata.presmod]\nunknown = 1\n";
        let error = member_settings("/project", "", invalid).err().unwrap();
        // The separator in an error message depends on the operating system.
        let manifest = Path::new("/project").join("Cargo.toml");
        let start = format!("`{}` is not valid", manifest.display());
        assert!(error.to_string().starts_with(&start), "{error}");
        let fingerprint = |member: &str, workspace: &str| {
            member_settings("/project", member, workspace)
                .unwrap()
                .fingerprint
        };
        assert_ne!(fingerprint("", ""), fingerprint("", "#"));
        assert_ne!(fingerprint("#", ""), fingerprint("", "#"));
    }

    /// `SettingsSource::find` reads the workspace text for a member on disk, and the lint
    /// tables of both files are the linter configuration.
    #[test]
    fn a_member_on_disk_finds_the_text_of_its_workspace() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let member = directory.path().join("crates/first");
        let source = SettingsSource::find(Language::Rust, member.clone()).unwrap();
        assert!(source.workspace.is_some());
        assert!(source.lint_tables().iter().all(Option::is_some));
        assert_eq!(
            load_settings(&directory.path().join("crates/second/src"))
                .unwrap()
                .lint
                .project_level(Rule::UndemonstratedItem),
            RuleLevel::Off
        );
        let python = write_project_directory(DEMO_FILES);
        let source =
            SettingsSource::read_from_disk(Language::Python, python.path().to_path_buf(), None)
                .unwrap();
        assert_eq!(source.load().unwrap().project_name.as_deref(), Some("demo"));
    }

    /// A project file that cannot be read is an error, and a workspace file that does not
    /// exist counts as empty.
    #[test]
    fn a_missing_workspace_file_counts_as_empty() {
        let location = MemberLocation {
            workspace_root: PathBuf::from("/project"),
            directory: "first".to_owned(),
        };
        let read = |existing: &'static str| {
            SettingsSource::read(
                Language::Rust,
                PathBuf::from("/project"),
                Some(location.clone()),
                move |path| match path == existing {
                    true => Ok(String::new()),
                    false => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
                },
            )
        };
        assert_eq!(
            read("first/Cargo.toml").unwrap().workspace.unwrap().text,
            ""
        );
        let error = read("Cargo.toml").err().unwrap();
        let manifest = Path::new("/project").join("first").join("Cargo.toml");
        assert!(
            error.to_string().contains(&manifest.display().to_string()),
            "{error}"
        );
    }

    /// Settings without a `tool.presmod` table use the default values.
    #[test]
    fn defaults_apply_without_a_table() {
        let settings = settings_from("[project]\nname = \"demo\"\n").unwrap();
        assert_eq!(settings.project_name.as_deref(), Some("demo"));
        assert_eq!(settings.package, None);
        assert_eq!(settings.cache_dir, PathBuf::from("/project/.presmod_cache"));
        let lint: &LintSettings = &settings.lint;
        let scope: &LintScope = &lint.scope;
        assert!(scope.contains("src/demo/tokens.py"));
        assert!(!scope.contains("src/demo/tokens.rs"));
        let levels: RuleLevels = lint.levels_for("src/demo/tokens.py").unwrap();
        assert_eq!(
            levels.level(Rule::GeneratedTitle),
            RuleLevel::Reported(Severity::Warning)
        );
        assert_eq!(
            levels.level(Rule::MissingAll),
            RuleLevel::Reported(Severity::Error)
        );
        assert_eq!(
            lint.project_level(Rule::MissingAll),
            RuleLevel::Reported(Severity::Error)
        );
    }

    /// The `tool.presmod` table sets the paths, the rule levels, and the per-path rule levels.
    #[test]
    fn the_table_sets_paths_and_levels() {
        let settings = settings_from(
            r#"
[tool.presmod]
package = "demo"
test-root = "tests/unit/"
cache-dir = "build/cache"

[tool.presmod.lint]
exclude = ["src/demo/_vendor/**"]

[tool.presmod.lint.rules]
PMD006 = "error"
PMC001 = "off"

[tool.presmod.lint.per-path-rules]
"src/demo/_version.py" = { PMT001 = "off" }
"src/demo/legacy/**" = { PMD001 = "warning" }
"#,
        )
        .unwrap();
        assert_eq!(settings.package.as_deref(), Some("demo"));
        assert_eq!(settings.test_root.as_deref(), Some("tests/unit"));
        assert_eq!(settings.cache_dir, PathBuf::from("/project/build/cache"));
        assert!(!settings.lint.scope.contains("src/demo/_vendor/x/y.py"));
        assert!(settings.lint.scope.contains("src/demo/x.py"));
        let levels = settings.lint.levels_for("src/demo/_version.py").unwrap();
        assert_eq!(levels.level(Rule::MissingTestModule), RuleLevel::Off);
        assert_eq!(
            levels.level(Rule::GeneratedTitle),
            RuleLevel::Reported(Severity::Error)
        );
        assert_eq!(levels.level(Rule::UndemonstratedItem), RuleLevel::Off);
        let legacy = settings.lint.levels_for("src/demo/legacy/a/b.py").unwrap();
        assert_eq!(
            legacy.level(Rule::MissingModuleDocs),
            RuleLevel::Reported(Severity::Warning)
        );
    }

    /// A member inherits `test-attributes` from the workspace table, and its own list
    /// replaces the inherited one.
    #[test]
    fn a_member_inherits_the_test_attributes() {
        let read = |own: &str| {
            let directory = write_project_directory(&[
                (
                    "Cargo.toml",
                    "[workspace]\nmembers = [\"first\"]\n\n[workspace.metadata.presmod]\ntest-attributes = [\"shared\"]\n",
                ),
                (
                    "first/Cargo.toml",
                    &format!("[package]\nname = \"first\"\n{own}"),
                ),
            ]);
            SettingsSource::find(Language::Rust, directory.path().join("first"))
                .unwrap()
                .load()
                .unwrap()
                .test_attributes
        };
        assert_eq!(read(""), ["shared"]);
        assert_eq!(
            read("[package.metadata.presmod]\ntest-attributes = [\"own\"]\n"),
            ["own"]
        );
    }

    /// `test-attributes` contains names, so a path is an error.
    #[test]
    fn test_attributes_are_names_without_a_path() {
        let read = |value: &str| {
            let text = format!("[package.metadata.presmod]\ntest-attributes = {value}\n");
            parse_language_settings(Language::Rust, PathBuf::from("/project"), &text)
        };
        assert_eq!(read("[\"my_test\"]").unwrap().test_attributes, ["my_test"]);
        let error = read("[\"my_crate::my_test\"]").err().unwrap().to_string();
        assert!(
            error.contains("`my_crate::my_test`, which is not an attribute name"),
            "{error}"
        );
    }

    /// A `*` in a pattern does not match a path separator.
    #[test]
    fn a_star_does_not_match_a_separator() {
        let settings = settings_from("[tool.presmod.lint]\ninclude = [\"src/*.py\"]\n").unwrap();
        assert!(settings.lint.scope.contains("src/a.py"));
        assert!(!settings.lint.scope.contains("src/demo/a.py"));
    }

    /// Per-path rules that set different levels for the same file are an error.
    #[test]
    fn conflicting_path_levels_are_an_error() {
        let settings = settings_from(
            r#"
[tool.presmod.lint.per-path-rules]
"src/**" = { PMD001 = "off" }
"src/demo/*.py" = { PMD001 = "warning" }
"tests/**" = { PMD001 = "warning" }
"#,
        )
        .unwrap();
        let error = settings.lint.levels_for("src/demo/a.py").err().unwrap();
        assert_eq!(
            error.to_string(),
            "The patterns `src/**` and `src/demo/*.py` in `[tool.presmod.lint.per-path-rules]` \
             set different levels for PMD001 in `src/demo/a.py`."
        );
        assert!(settings.lint.levels_for("tests/a.py").is_ok());
    }

    /// Per-path rules that set the same level for the same file are not an error.
    #[test]
    fn equal_path_levels_are_not_an_error() {
        let settings = settings_from(
            r#"
[tool.presmod.lint.per-path-rules]
"src/**" = { PMD001 = "off" }
"src/demo/*.py" = { PMD001 = "off" }
"#,
        )
        .unwrap();
        let levels = settings.lint.levels_for("src/demo/a.py").unwrap();
        assert_eq!(levels.level(Rule::MissingModuleDocs), RuleLevel::Off);
    }

    /// Unknown rule codes, unknown keys, and invalid patterns are errors.
    #[test]
    fn wrong_values_are_errors() {
        let unknown_rule = settings_from("[tool.presmod.lint.rules]\nPM999 = \"off\"\n");
        assert_eq!(
            unknown_rule.err().unwrap().to_string(),
            "`PM999` in `[tool.presmod.lint]` is not a rule code."
        );
        let unknown_key = settings_from("[tool.presmod]\ncolour = 1\n").err().unwrap();
        let project_file = Path::new("/project").join("pyproject.toml");
        let message = format!("`{}` is not valid:", project_file.display());
        assert!(
            unknown_key.to_string().starts_with(&message),
            "{unknown_key}"
        );
        let pattern = settings_from("[tool.presmod.lint]\nexclude = [\"a[\"]\n");
        assert!(
            pattern
                .err()
                .unwrap()
                .to_string()
                .starts_with("The pattern `a[` is not valid:")
        );
        let per_path =
            settings_from("[tool.presmod.lint.per-path-rules]\n\"a[\" = { PMD001 = \"off\" }\n");
        assert!(per_path.is_err());
    }

    /// The project root is the first directory above the current one that has a project file.
    #[test]
    fn the_project_root_is_found_upward() {
        let directory = tempfile::tempdir().unwrap();
        let nested = directory.path().join("src/demo");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            directory.path().join("pyproject.toml"),
            "[project]\nname = \"x\"\n",
        )
        .unwrap();
        let settings = load_settings(&nested).unwrap();
        assert_eq!(settings.project_root, directory.path());
        let missing = load_settings(Path::new("/")).err().unwrap();
        assert_eq!(
            missing.to_string(),
            "No project file (`pyproject.toml`, `Cargo.toml` or `presmod.toml`) is in `/` or a parent directory."
        );
    }

    /// A directory with both project files and no settings table is an ambiguous project.
    #[test]
    fn two_project_files_without_a_settings_table_are_ambiguous() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("pyproject.toml"), "").unwrap();
        std::fs::write(directory.path().join("Cargo.toml"), "").unwrap();
        let error = find_project(directory.path()).unwrap_err();
        assert!(matches!(error, SettingsError::AmbiguousLanguage { .. }));
        assert_eq!(
            error.to_string(),
            format!(
                "`{}` contains more than one project file. Add a `presmod` table to at least one of them: `[tool.presmod]` in `pyproject.toml`, `[package.metadata.presmod]` in `Cargo.toml` or `[cpp]` in `presmod.toml`.",
                directory.path().display()
            )
        );
        assert!(matches!(
            find_project_root(directory.path()),
            Err(SettingsError::AmbiguousLanguage { .. })
        ));
        assert!(matches!(
            find_project_languages(directory.path(), None),
            Err(SettingsError::AmbiguousLanguage { .. })
        ));
    }

    /// A directory with a settings table for each language has more than one language, and only `find_project_languages` accepts it.
    #[test]
    fn two_settings_tables_in_one_directory_have_two_languages() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("pyproject.toml"), "[tool.presmod]\n").unwrap();
        std::fs::write(
            directory.path().join("Cargo.toml"),
            "[package.metadata.presmod]\n",
        )
        .unwrap();
        let error = find_project(directory.path()).unwrap_err();
        assert!(matches!(error, SettingsError::MultipleLanguages { .. }));
        assert_eq!(
            error.to_string(),
            format!(
                "`{}` contains a `presmod` settings table for more than one language. Only `presmod check` reads more than one language.",
                directory.path().display()
            )
        );
        let nested = directory.path().join("src");
        std::fs::create_dir(&nested).unwrap();
        let (root, languages) = find_project_languages(&nested, None).unwrap();
        assert_eq!(root, directory.path());
        assert_eq!(languages, [Language::Python, Language::Rust]);
    }

    /// `load_language_settings` reads the project file of the given language, also when another project file is in the directory.
    #[test]
    fn load_language_settings_reads_the_project_file_of_the_language() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("pyproject.toml"),
            "[project]\nname = \"py_name\"\n",
        )
        .unwrap();
        std::fs::write(
            directory.path().join("Cargo.toml"),
            "[package]\nname = \"rs_name\"\n",
        )
        .unwrap();
        let load =
            |language| load_language_settings(directory.path().to_path_buf(), language).unwrap();
        assert_eq!(
            load(Language::Python).project_name.as_deref(),
            Some("py_name")
        );
        assert_eq!(
            load(Language::Rust).project_name.as_deref(),
            Some("rs_name")
        );
    }

    /// A requested language selects the first directory with its project file, whatever the other project files contain.
    #[test]
    fn a_requested_language_selects_its_project_file() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("pyproject.toml"), "").unwrap();
        std::fs::write(directory.path().join("Cargo.toml"), "").unwrap();
        let (root, languages) =
            find_project_languages(directory.path(), Some(Language::Rust)).unwrap();
        assert_eq!(root, directory.path());
        assert_eq!(languages, [Language::Rust]);
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("pyproject.toml"), "").unwrap();
        let error = find_project_languages(other.path(), Some(Language::Rust)).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "No `Cargo.toml` is in `{}` or a parent directory.",
                other.path().display()
            )
        );
        let missing = find_project_languages(Path::new("/"), None).unwrap_err();
        assert!(matches!(missing, SettingsError::ProjectNotFound { .. }));
    }

    /// The project root from `find_project_root` is the directory of the project file.
    #[test]
    fn find_project_root_returns_the_project_directory() {
        let directory = tempfile::tempdir().unwrap();
        let nested = directory.path().join("src/demo");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            directory.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .unwrap();
        assert_eq!(find_project_root(&nested).unwrap(), directory.path());
    }

    /// A project file that is a directory or is not UTF-8 is an error.
    #[test]
    fn an_unreadable_project_file_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("pyproject.toml")).unwrap();
        std::fs::write(directory.path().join("x"), "").unwrap();
        // A directory named `pyproject.toml` is not a project file.
        assert!(matches!(
            load_settings(directory.path()),
            Err(SettingsError::ProjectNotFound { .. })
        ));
        // A project file that is not UTF-8 cannot be read.
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("pyproject.toml"), [0xff]).unwrap();
        let error = load_settings(directory.path()).err().unwrap();
        assert!(error.to_string().starts_with("Cannot read `"), "{error}");
    }

    /// The settings for a Rust project come from the `package.metadata.presmod` table and include Rust files.
    #[test]
    fn rust_settings_come_from_the_package_metadata_table() {
        let text = "[package]\nname = \"demo\"\n\n[package.metadata.presmod]\npackage = \"demo\"\n";
        let settings =
            parse_language_settings(Language::Rust, PathBuf::from("/project"), text).unwrap();
        assert_eq!(settings.language, Language::Rust);
        assert_eq!(settings.project_name.as_deref(), Some("demo"));
        assert_eq!(settings.package.as_deref(), Some("demo"));
        assert!(settings.lint.scope.contains("src/lib.rs"));
        assert!(!settings.lint.scope.contains("src/demo.py"));
        let error = parse_language_settings(Language::Rust, PathBuf::from("/project"), "[package")
            .err()
            .unwrap();
        let message = error.to_string();
        assert!(message.contains("Cargo.toml"), "{message}");
    }

    /// `read_project_file` returns the text of the project file for a language, and an error when the file is missing.
    #[test]
    fn the_project_file_text_is_read_for_the_language() {
        let directory = tempfile::tempdir().unwrap();
        let text = "[package]\nname = \"demo\"\n";
        std::fs::write(directory.path().join("Cargo.toml"), text).unwrap();
        assert_eq!(
            read_project_file(directory.path(), Language::Rust).unwrap(),
            text
        );
        let error = read_project_file(directory.path(), Language::Python)
            .err()
            .unwrap();
        assert!(matches!(error, SettingsError::Unreadable { .. }), "{error}");
    }

    /// `read_lint_table` returns the `lint` table in the settings of each language, and `None` when no table is present.
    #[test]
    fn the_lint_table_is_read_for_each_language() {
        let python = "[tool.presmod.lint]\ninclude = [\"src/**\"]\n";
        let table = read_lint_table(Language::Python, python).unwrap();
        assert_eq!(table["include"][0].as_str(), Some("src/**"));
        let rust = "[workspace.metadata.presmod.lint]\nexclude = [\"target/**\"]\n";
        let table = read_lint_table(Language::Rust, rust).unwrap();
        assert_eq!(table["exclude"][0].as_str(), Some("target/**"));
        assert!(read_lint_table(Language::Python, "[project]\nname = \"demo\"\n").is_none());
        assert!(read_lint_table(Language::Python, "[tool.presmod").is_none());
        assert!(read_lint_table(Language::Rust, python).is_none());
    }

    /// A table in `presmod.toml` becomes the settings table of the language in the project file.
    #[test]
    fn the_settings_file_adds_the_table_of_its_language() {
        let root = Path::new("/project");
        let merge = |language, project: &str, file: &str| {
            merge_settings_file(language, root, project, Some(file))
        };
        let python = merge(
            Language::Python,
            "[project]\nname = \"demo\"\n",
            "[python]\npackage = \"demo\"\n[python.lint]\nexclude = [\"x/**\"]\n",
        )
        .unwrap();
        let settings = parse_language_settings(Language::Python, root.into(), &python).unwrap();
        assert_eq!(settings.package.as_deref(), Some("demo"));
        assert_eq!(settings.project_name.as_deref(), Some("demo"));
        assert!(!settings.lint.scope.contains("x/a.py"));
        let rust = merge(
            Language::Rust,
            "[package]\nname = \"demo\"\n",
            "[rust]\npackage = \"demo\"\n",
        )
        .unwrap();
        assert!(rust.contains("[package.metadata.presmod]"), "{rust}");
        let workspace = merge(
            Language::Rust,
            "[workspace]\nmembers = []\n",
            "[rust]\npackage = \"demo\"\n",
        )
        .unwrap();
        assert!(
            workspace.contains("[workspace.metadata.presmod]"),
            "{workspace}"
        );
    }

    /// The project file stays unchanged when `presmod.toml` is absent or has no table for the language.
    #[test]
    fn the_settings_file_without_a_table_changes_nothing() {
        let root = Path::new("/project");
        let text = "[project]\nname = \"demo\"\n";
        for file in [None, Some("[rust]\n")] {
            assert_eq!(
                merge_settings_file(Language::Python, root, text, file).unwrap(),
                text
            );
        }
        // The error of an invalid project file comes from the parser of the settings.
        assert_eq!(
            merge_settings_file(Language::Python, root, "[project", Some("[python]\n")).unwrap(),
            "[project"
        );
    }

    /// Settings for one language in both files are an error that names both files, and an invalid settings file is an error.
    #[test]
    fn two_places_for_the_settings_of_a_language_are_an_error() {
        let root = Path::new("/project");
        let error = merge_settings_file(
            Language::Python,
            root,
            "[tool.presmod]\n",
            Some("[python]\n"),
        )
        .unwrap_err();
        // The path separator depends on the platform, so the expected message joins the path.
        assert_eq!(
            error.to_string(),
            format!(
                "`{}` contains the settings for Python, and `presmod.toml` contains them as \
                 well. Keep the settings in one of the files.",
                root.join("pyproject.toml").display()
            )
        );
        let error = merge_settings_file(Language::Python, root, "", Some("[python")).unwrap_err();
        assert!(error.to_string().starts_with(&format!(
            "`{}` is not valid",
            root.join("presmod.toml").display()
        )));
        let error =
            merge_settings_file(Language::Python, root, "", Some("python = 1\n")).unwrap_err();
        assert!(
            error.to_string().contains("`[python]` is not a table."),
            "{error}"
        );
        let error = merge_settings_file(Language::Python, root, "tool = 1\n", Some("[python]\n"))
            .unwrap_err();
        assert!(
            error.to_string().contains("`tool` is not a table."),
            "{error}"
        );
    }

    /// The files in a directory give the settings of a language from either place, and a table in `presmod.toml` selects a requested language.
    #[test]
    fn the_settings_file_is_read_from_the_project_root() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("pyproject.toml"), "").unwrap();
        std::fs::write(directory.path().join("Cargo.toml"), "").unwrap();
        std::fs::write(
            directory.path().join("presmod.toml"),
            "[rust]\npackage = \"demo\"\n",
        )
        .unwrap();
        let (root, languages) = find_project_languages(directory.path(), None).unwrap();
        assert_eq!(root, directory.path());
        assert_eq!(languages, [Language::Rust]);
        let settings =
            load_language_settings(directory.path().to_path_buf(), Language::Rust).unwrap();
        assert_eq!(settings.package.as_deref(), Some("demo"));
        let (_, languages) =
            find_project_languages(directory.path(), Some(Language::Python)).unwrap();
        assert_eq!(languages, [Language::Python]);
        assert_eq!(find_project(directory.path()).unwrap().1, Language::Rust);
        let changed = settings.fingerprint;
        std::fs::write(directory.path().join("presmod.toml"), "[rust]\n").unwrap();
        let settings =
            load_language_settings(directory.path().to_path_buf(), Language::Rust).unwrap();
        assert_ne!(settings.fingerprint, changed);
    }

    /// The function `find_project_call_name` reads the first argument of the first
    /// `project` call, and ignores other names that contain the word.
    #[test]
    fn the_project_name_is_the_first_argument_of_the_project_call() {
        let name = |text: &str| find_project_call_name(text);
        assert_eq!(name("project(Demo LANGUAGES CXX)"), Some("Demo".to_owned()));
        assert_eq!(name("PROJECT ( demo )\n"), Some("demo".to_owned()));
        assert_eq!(
            name("project('my-lib', 'cpp', version: '1')"),
            Some("my-lib".to_owned())
        );
        assert_eq!(name("project(\"quoted\")"), Some("quoted".to_owned()));
        assert_eq!(
            name("add_subproject(a)\nproject_name(b)\nproject\nproject(real)"),
            Some("real".to_owned())
        );
        assert_eq!(name("project()"), None);
        assert_eq!(name("cmake_minimum_required(VERSION 3.20)"), None);
    }

    /// A C/C++ project has the name from `CMakeLists.txt`, from `meson.build` or from its
    /// directory, and the settings file can set the name of the package.
    #[test]
    fn a_cpp_project_name_comes_from_the_build_file_or_the_directory() {
        let load = |files: &[(&str, &str)]| {
            let directory = write_project_directory(files);
            let settings =
                load_language_settings(directory.path().to_owned(), Language::Cpp).unwrap();
            (settings, directory)
        };
        let (settings, _) = load(&[("CMakeLists.txt", "# Header.\nproject(Demo)\n")]);
        assert_eq!(settings.project_name.as_deref(), Some("Demo"));
        let (settings, _) = load(&[("meson.build", "project('mesonic', 'cpp')\n")]);
        assert_eq!(settings.project_name.as_deref(), Some("mesonic"));
        let (settings, directory) = load(&[("main.cc", "")]);
        assert_eq!(
            settings.project_name.as_deref(),
            directory.path().file_name().and_then(|name| name.to_str())
        );
        let (settings, _) = load(&[
            ("CMakeLists.txt", "project(Demo)\n"),
            ("presmod.toml", "[cpp]\npackage = \"custom\"\n"),
        ]);
        assert_eq!(settings.package.as_deref(), Some("custom"));
        assert_eq!(settings.project_name.as_deref(), Some("Demo"));
    }

    /// The function `created_settings_path` returns the `cpp` table for C/C++.
    #[test]
    fn the_cpp_settings_are_in_the_cpp_table() {
        assert_eq!(
            created_settings_path(Language::Cpp, &toml::Table::new()),
            ["cpp"]
        );
    }
}
