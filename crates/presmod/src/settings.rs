//! Contains `Settings` and `load_settings`, which reads the `[tool.presmod]` table in
//! `pyproject.toml`, and `LintScope`, which matches the `include` and `exclude` patterns.
//!
//! The settings are read once for each command. All other modules receive them as a
//! reference, so this module is the only place that knows the table layout.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use xxhash_rust::xxh3::xxh3_64;

use crate::checks::{RuleLevel, Severity};
use crate::rules::Rule;

/// The name of the project file that contains the settings.
pub const PROJECT_FILE_NAME: &str = "pyproject.toml";

/// The settings for one project, from `pyproject.toml`.
pub struct Settings {
    /// The directory that contains `pyproject.toml`.
    pub project_root: PathBuf,
    /// The value of `name` in the `[project]` table, if the table has one.
    pub project_name: Option<String>,
    /// The name of the top-level package, if `package` is set.
    pub package: Option<String>,
    /// The test root for the mirrored layout, relative to the project root, if `test-root` is set.
    pub test_root: Option<String>,
    /// The cache directory, from `cache-dir` or the default `.presmod_cache`.
    pub cache_dir: PathBuf,
    /// The settings for `presmod check`.
    pub lint: LintSettings,
    /// A hash of `pyproject.toml`, which is an input for the cached posters.
    pub fingerprint: u64,
}

/// The `[tool.presmod.lint]` table.
pub struct LintSettings {
    /// The files that the linter checks.
    pub scope: LintScope,
    /// The project levels from `[tool.presmod.lint.rules]`, with `None` for the default level.
    project_levels: [Option<RuleLevel>; Rule::COUNT],
    /// The levels from `[tool.presmod.lint.per-path-rules]`, in the order of the table.
    path_levels: Vec<PathLevels>,
}

/// The rule levels for the files that match one pattern.
struct PathLevels {
    /// The pattern as it is written in `pyproject.toml`.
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
pub struct LintScope {
    /// The compiled `include` patterns.
    include: GlobSet,
    /// The compiled `exclude` patterns.
    exclude: GlobSet,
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
    /// No directory from the start directory upward contains `pyproject.toml`.
    ProjectNotFound { start: PathBuf },
    /// `pyproject.toml` cannot be read.
    Unreadable { path: PathBuf, message: String },
    /// `pyproject.toml` is not valid TOML, or the table has a wrong value.
    Invalid { path: PathBuf, message: String },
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

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProjectNotFound { start } => write!(
                formatter,
                "No `{PROJECT_FILE_NAME}` is in `{}` or a parent directory.",
                start.display()
            ),
            Self::Unreadable { path, message } => {
                write!(formatter, "Cannot read `{}`: {message}", path.display())
            }
            Self::Invalid { path, message } => {
                write!(formatter, "`{}` is not valid: {message}", path.display())
            }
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

/// The parts of `pyproject.toml` that `presmod` reads.
#[derive(Deserialize)]
struct ProjectFile {
    /// The `[project]` table.
    project: Option<ProjectTable>,
    /// The `[tool]` table.
    tool: Option<ToolTable>,
}

/// The `[project]` table.
#[derive(Deserialize)]
struct ProjectTable {
    /// The distribution name.
    name: Option<String>,
}

/// The `[tool]` table.
#[derive(Deserialize)]
struct ToolTable {
    /// The `[tool.presmod]` table.
    presmod: Option<PresmodTable>,
}

/// The `[tool.presmod]` table.
#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct PresmodTable {
    /// The name of the top-level package.
    package: Option<String>,
    /// The test root for the mirrored layout.
    test_root: Option<String>,
    /// The cache directory, relative to the project root.
    cache_dir: Option<String>,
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
    let project_root = find_project_root(start)?;
    let text = read_project_file(&project_root)?;
    parse_settings(project_root, &text)
}

/// Returns the text of `pyproject.toml` in `project_root`.
pub fn read_project_file(project_root: &Path) -> Result<String, SettingsError> {
    let path = project_root.join(PROJECT_FILE_NAME);
    std::fs::read_to_string(&path).map_err(|error| SettingsError::Unreadable {
        path: path.clone(),
        message: error.to_string(),
    })
}

/// Returns the `[tool.presmod.lint]` table in the text of `pyproject.toml`, or `None`
/// if the text has no such table or is not valid TOML.
pub fn read_lint_table(text: &str) -> Option<toml::Value> {
    let table: toml::Table = text.parse().ok()?;
    table.get("tool")?.get("presmod")?.get("lint").cloned()
}

/// Returns the first directory from `start` upward that contains `pyproject.toml`.
pub fn find_project_root(start: &Path) -> Result<PathBuf, SettingsError> {
    let mut directory = Some(start);
    while let Some(candidate) = directory {
        if candidate.join(PROJECT_FILE_NAME).is_file() {
            return Ok(candidate.to_path_buf());
        }
        directory = candidate.parent();
    }
    Err(SettingsError::ProjectNotFound {
        start: start.to_path_buf(),
    })
}

/// Reads the settings from the text of `pyproject.toml` in `project_root`.
pub fn parse_settings(project_root: PathBuf, text: &str) -> Result<Settings, SettingsError> {
    let project_file: ProjectFile =
        toml::from_str(text).map_err(|error| SettingsError::Invalid {
            path: project_root.join(PROJECT_FILE_NAME),
            message: error.message().to_owned(),
        })?;
    let table = project_file
        .tool
        .and_then(|tool| tool.presmod)
        .unwrap_or_default();
    let lint = create_lint_settings(table.lint.unwrap_or_default())?;
    let cache_dir = project_root.join(table.cache_dir.as_deref().unwrap_or(".presmod_cache"));
    Ok(Settings {
        project_name: project_file.project.and_then(|project| project.name),
        package: table.package,
        test_root: table
            .test_root
            .map(|root| root.trim_end_matches('/').to_owned()),
        cache_dir,
        lint,
        fingerprint: xxh3_64(text.as_bytes()),
        project_root,
    })
}

/// Compiles the scope and the rule levels in the `[tool.presmod.lint]` table.
fn create_lint_settings(table: LintTable) -> Result<LintSettings, SettingsError> {
    let include = table.include.unwrap_or_else(|| vec!["**/*.py".to_owned()]);
    let exclude = table.exclude.unwrap_or_default();
    let scope = LintScope {
        include: compile_patterns(&include)?,
        exclude: compile_patterns(&exclude)?,
    };
    let project_levels = read_levels(table.rules.unwrap_or_default())?;
    let mut path_levels = Vec::new();
    for (pattern, levels) in table.per_path_rules.unwrap_or_default() {
        path_levels.push(PathLevels {
            matcher: compile_pattern(&pattern)?.compile_matcher(),
            levels: read_levels(levels)?,
            pattern,
        });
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
    /// default level.
    pub fn levels_for(&self, path: &str) -> Result<RuleLevels, SettingsError> {
        let mut levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        let mut sources: [Option<&str>; Rule::COUNT] = [None; Rule::COUNT];
        for rule in Rule::ALL {
            if let Some(level) = self.project_levels[rule.index()] {
                levels.0[rule.index()] = level;
            }
        }
        for path_levels in self
            .path_levels
            .iter()
            .filter(|entry| entry.matcher.is_match(path))
        {
            for rule in Rule::ALL {
                let Some(level) = path_levels.levels[rule.index()] else {
                    continue;
                };
                match sources[rule.index()] {
                    Some(first_pattern) if levels.0[rule.index()] != level => {
                        return Err(SettingsError::ConflictingLevels {
                            rule,
                            path: path.to_owned(),
                            first_pattern: first_pattern.to_owned(),
                            second_pattern: path_levels.pattern.clone(),
                        });
                    }
                    _ => {
                        levels.0[rule.index()] = level;
                        sources[rule.index()] = Some(&path_levels.pattern);
                    }
                }
            }
        }
        Ok(levels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_from(text: &str) -> Result<Settings, SettingsError> {
        parse_settings(PathBuf::from("/project"), text)
    }

    #[test]
    fn defaults_apply_without_a_table() {
        let settings = settings_from("[project]\nname = \"demo\"\n").unwrap();
        assert_eq!(settings.project_name.as_deref(), Some("demo"));
        assert_eq!(settings.package, None);
        assert_eq!(settings.cache_dir, PathBuf::from("/project/.presmod_cache"));
        assert!(settings.lint.scope.contains("src/demo/tokens.py"));
        let levels = settings.lint.levels_for("src/demo/tokens.py").unwrap();
        assert_eq!(
            levels.level(Rule::GeneratedTitle),
            RuleLevel::Reported(Severity::Warning)
        );
        assert_eq!(
            levels.level(Rule::MissingAll),
            RuleLevel::Reported(Severity::Error)
        );
    }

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
PM010 = "error"
PM012 = "off"

[tool.presmod.lint.per-path-rules]
"src/demo/_version.py" = { PM005 = "off" }
"src/demo/legacy/**" = { PM001 = "warning" }
"#,
        )
        .unwrap();
        assert_eq!(settings.package.as_deref(), Some("demo"));
        assert_eq!(settings.test_root.as_deref(), Some("tests/unit"));
        assert_eq!(settings.cache_dir, PathBuf::from("/project/build/cache"));
        assert!(!settings.lint.scope.contains("src/demo/_vendor/x/y.py"));
        assert!(settings.lint.scope.contains("src/demo/x.py"));
        let levels = settings.lint.levels_for("src/demo/_version.py").unwrap();
        assert_eq!(levels.level(Rule::MissingTestFile), RuleLevel::Off);
        assert_eq!(
            levels.level(Rule::GeneratedTitle),
            RuleLevel::Reported(Severity::Error)
        );
        assert_eq!(levels.level(Rule::UndemonstratedName), RuleLevel::Off);
        let legacy = settings.lint.levels_for("src/demo/legacy/a/b.py").unwrap();
        assert_eq!(
            legacy.level(Rule::MissingModuleDocstring),
            RuleLevel::Reported(Severity::Warning)
        );
    }

    #[test]
    fn a_star_does_not_match_a_separator() {
        let settings = settings_from("[tool.presmod.lint]\ninclude = [\"src/*.py\"]\n").unwrap();
        assert!(settings.lint.scope.contains("src/a.py"));
        assert!(!settings.lint.scope.contains("src/demo/a.py"));
    }

    #[test]
    fn conflicting_path_levels_are_an_error() {
        let settings = settings_from(
            r#"
[tool.presmod.lint.per-path-rules]
"src/**" = { PM001 = "off" }
"src/demo/*.py" = { PM001 = "warning" }
"tests/**" = { PM001 = "warning" }
"#,
        )
        .unwrap();
        let error = settings.lint.levels_for("src/demo/a.py").err().unwrap();
        assert_eq!(
            error.to_string(),
            "The patterns `src/**` and `src/demo/*.py` in `[tool.presmod.lint.per-path-rules]` \
             set different levels for PM001 in `src/demo/a.py`."
        );
        assert!(settings.lint.levels_for("tests/a.py").is_ok());
    }

    #[test]
    fn equal_path_levels_are_not_an_error() {
        let settings = settings_from(
            r#"
[tool.presmod.lint.per-path-rules]
"src/**" = { PM001 = "off" }
"src/demo/*.py" = { PM001 = "off" }
"#,
        )
        .unwrap();
        let levels = settings.lint.levels_for("src/demo/a.py").unwrap();
        assert_eq!(levels.level(Rule::MissingModuleDocstring), RuleLevel::Off);
    }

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
            settings_from("[tool.presmod.lint.per-path-rules]\n\"a[\" = { PM001 = \"off\" }\n");
        assert!(per_path.is_err());
    }

    #[test]
    fn the_project_root_is_found_upward() {
        let directory = tempfile::tempdir().unwrap();
        let nested = directory.path().join("src/demo");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            directory.path().join(PROJECT_FILE_NAME),
            "[project]\nname = \"x\"\n",
        )
        .unwrap();
        let settings = load_settings(&nested).unwrap();
        assert_eq!(settings.project_root, directory.path());
        let missing = load_settings(Path::new("/")).err().unwrap();
        assert_eq!(
            missing.to_string(),
            "No `pyproject.toml` is in `/` or a parent directory."
        );
    }

    #[test]
    fn an_unreadable_project_file_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join(PROJECT_FILE_NAME)).unwrap();
        std::fs::write(directory.path().join("x"), "").unwrap();
        // A directory named `pyproject.toml` is not a project file.
        assert!(matches!(
            load_settings(directory.path()),
            Err(SettingsError::ProjectNotFound { .. })
        ));
        // A project file that is not UTF-8 cannot be read.
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(PROJECT_FILE_NAME), [0xff]).unwrap();
        let error = load_settings(directory.path()).err().unwrap();
        assert!(error.to_string().starts_with("Cannot read `"), "{error}");
    }
}
