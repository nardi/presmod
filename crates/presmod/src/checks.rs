//! Contains `Rule`, `Severity`, `RuleLevel` and `RuleViolation`, the types for the rules of
//! the convention, and `check_project`, which finds the rule violations in a project.
//!
//! The rules themselves are applied where the data is created: the interface rules in
//! `interface.rs`, the test file rules in `demonstrations.rs` and so on. This module
//! collects the rule violations from those modules, applies the rule levels and sorts the
//! result for the output.

use std::borrow::Cow;
use std::fmt::{self, Write};

use crate::coverage::CoverageReport;
use crate::index::{ModuleId, ProjectIndex, TestFileState};
use crate::markdown::write_poster_markdown;
use crate::posters::{PosterInputs, create_poster};
use crate::project::Project;
use crate::settings::{RuleLevels, SettingsError};

/// A rule of the convention. The code of each variant is in its doc comment.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Rule {
    /// `PM001`
    MissingModuleDocstring,
    /// `PM002`
    MissingAll,
    /// `PM003`
    NonLiteralAll,
    /// `PM004`
    UnresolvedAllName,
    /// `PM005`
    MissingTestFile,
    /// `PM006`
    OrphanTestFile,
    /// `PM007`
    SharedTestFile,
    /// `PM008`
    MissingTestFileDocstring,
    /// `PM009`
    MissingTestDocstring,
    /// `PM010`
    GeneratedTitle,
    /// `PM011`
    NestedTestClass,
    /// `PM012`
    UndemonstratedName,
    /// `PM013`
    UnresolvedReference,
    /// `PM014`
    ImportCycle,
    /// `PM015`
    UncoveredName,
    /// `PM016`
    EscapedMath,
}

impl Rule {
    /// The number of rules.
    pub const COUNT: usize = 16;

    /// All rules, in the order of their codes.
    pub const ALL: [Rule; Rule::COUNT] = [
        Rule::MissingModuleDocstring,
        Rule::MissingAll,
        Rule::NonLiteralAll,
        Rule::UnresolvedAllName,
        Rule::MissingTestFile,
        Rule::OrphanTestFile,
        Rule::SharedTestFile,
        Rule::MissingTestFileDocstring,
        Rule::MissingTestDocstring,
        Rule::GeneratedTitle,
        Rule::NestedTestClass,
        Rule::UndemonstratedName,
        Rule::UnresolvedReference,
        Rule::ImportCycle,
        Rule::UncoveredName,
        Rule::EscapedMath,
    ];

    /// Returns the position of the rule in `Rule::ALL`.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Returns the rule code, such as `PM001`.
    pub fn code(self) -> &'static str {
        const CODES: [&str; Rule::COUNT] = [
            "PM001", "PM002", "PM003", "PM004", "PM005", "PM006", "PM007", "PM008", "PM009",
            "PM010", "PM011", "PM012", "PM013", "PM014", "PM015", "PM016",
        ];
        CODES[self.index()]
    }

    /// Returns the rule with the code `code`, if a rule has this code.
    ///
    /// The comparison ignores the letter case, so `pm001` is also a code.
    pub fn from_code(code: &str) -> Option<Rule> {
        Rule::ALL
            .into_iter()
            .find(|rule| rule.code().eq_ignore_ascii_case(code))
    }

    /// Returns the level of the rule when `pyproject.toml` does not set one.
    pub fn default_level(self) -> RuleLevel {
        match self {
            Rule::MissingTestFileDocstring
            | Rule::MissingTestDocstring
            | Rule::GeneratedTitle
            | Rule::UndemonstratedName
            | Rule::UnresolvedReference
            | Rule::UncoveredName => RuleLevel::Reported(Severity::Warning),
            _ => RuleLevel::Reported(Severity::Error),
        }
    }
}

/// The severity of a rule violation, which sets the exit status of `presmod check`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    /// Returns the name of the severity in lower case, as in the JSON output.
    pub fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// The configured level of a rule for one file, from the defaults or `[tool.presmod.lint]`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RuleLevel {
    Off,
    Reported(Severity),
}

/// The file that contains a rule violation.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ViolationFile {
    /// A source module.
    SourceModule { module: ModuleId },
    /// A test file, by its index in the project layout.
    TestFile { test_file: usize },
}

/// The place of a rule violation in its file.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ViolationLocation {
    /// The rule violation applies to the whole file.
    File,
    /// The rule violation applies to one line, counted from 1.
    Line(u32),
}

impl ViolationLocation {
    /// Returns the line number, which is 1 for a rule violation in the whole file.
    pub fn line(self) -> u32 {
        match self {
            ViolationLocation::File => 1,
            ViolationLocation::Line(line) => line,
        }
    }
}

/// A rule violation that `check_project` reports.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RuleViolation<'a> {
    /// The rule.
    pub rule: Rule,
    /// The severity from the rule level for the file.
    pub severity: Severity,
    /// The file that contains the rule violation.
    pub file: ViolationFile,
    /// The place in the file.
    pub location: ViolationLocation,
    /// The name or text that the rule violation is about, if it is about one.
    pub subject: Option<Cow<'a, str>>,
}

/// Collects the rule violations for one poster, with the rule levels for its files.
pub struct ViolationSink<'a> {
    /// The rule levels for the source module.
    pub module_levels: RuleLevels,
    /// The rule levels for the test file.
    pub test_levels: RuleLevels,
    /// The rule violations, in the order in which they were reported.
    pub violations: Vec<RuleViolation<'a>>,
}

impl<'a> ViolationSink<'a> {
    /// Creates a sink that stores the rule violations.
    pub fn new(module_levels: RuleLevels, test_levels: RuleLevels) -> ViolationSink<'a> {
        ViolationSink {
            module_levels,
            test_levels,
            violations: Vec::new(),
        }
    }

    /// Returns the rule level for a rule in a file.
    pub fn level(&self, rule: Rule, file: ViolationFile) -> RuleLevel {
        match file {
            ViolationFile::SourceModule { .. } => self.module_levels.level(rule),
            ViolationFile::TestFile { .. } => self.test_levels.level(rule),
        }
    }

    /// Stores a rule violation, unless the rule is off for the file.
    pub fn report(
        &mut self,
        rule: Rule,
        file: ViolationFile,
        location: ViolationLocation,
        subject: Option<Cow<'a, str>>,
    ) {
        if let RuleLevel::Reported(severity) = self.level(rule, file) {
            self.violations.push(RuleViolation {
                rule,
                severity,
                file,
                location,
                subject,
            });
        }
    }
}

/// The files for which `check_project` reports rule violations.
pub enum CheckSelection {
    /// All files in the linter scope.
    All,
    /// The files at these paths and the files in these directories, relative to the
    /// project root. An empty path selects the whole project.
    Paths(Vec<String>),
}

impl CheckSelection {
    /// Returns whether the selection contains the file at `path`.
    pub fn contains(&self, path: &str) -> bool {
        match self {
            CheckSelection::All => true,
            CheckSelection::Paths(paths) => paths.iter().any(|selected| {
                selected.is_empty()
                    || path == selected
                    || path
                        .strip_prefix(selected.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }),
        }
    }
}

/// A writer that discards its input. `check_project` writes each poster into it to find
/// the rule violations in the docstrings.
struct DiscardingWriter;

impl Write for DiscardingWriter {
    fn write_str(&mut self, _text: &str) -> fmt::Result {
        Ok(())
    }
}

/// Returns the path of the file that contains a rule violation, relative to the project
/// root.
pub fn find_violation_path(index: &ProjectIndex, file: ViolationFile) -> &str {
    match file {
        ViolationFile::SourceModule { module } => index.module_file(module),
        ViolationFile::TestFile { test_file } => &index.layout.test_files[test_file].path,
    }
}

/// Returns whether the linter checks the file at `path`, which is in the linter scope
/// and in the selection.
pub fn is_checked(project: &Project, selection: &CheckSelection, path: &str) -> bool {
    project.settings.lint.scope.contains(path) && selection.contains(path)
}

/// Returns the modules whose posters `check_project` creates for a selection.
///
/// A poster is necessary when the linter checks its source module or its test file.
/// The project must parse the files for these modules before `check_project` runs.
pub fn select_checked_modules(project: &Project, selection: &CheckSelection) -> Vec<ModuleId> {
    let index = &project.index;
    index
        .module_ids()
        .filter(|module| {
            let test_path = index
                .test_file(*module)
                .map(|test_file| index.layout.test_files[test_file].path.as_str());
            is_checked(project, selection, index.module_file(*module))
                || test_path.is_some_and(|path| is_checked(project, selection, path))
        })
        .collect()
}

/// Returns the rule violations in the selected files, sorted by path, line and code.
///
/// Each module in `modules` must be parsed. The function creates the poster for each
/// module and writes its markdown, so that the rules for docstrings are applied as well.
/// It also reports `PM006` for each test file without a source module and `PM014` for
/// each module in an import cycle.
pub fn check_project<'a>(
    project: &'a Project,
    modules: &[ModuleId],
    selection: &CheckSelection,
    coverage: Option<&'a CoverageReport>,
) -> Result<Vec<RuleViolation<'a>>, SettingsError> {
    let index = &project.index;
    let lint = &project.settings.lint;
    let mut violations = Vec::new();
    for &module in modules {
        let module_levels = lint.levels_for(index.module_file(module))?;
        let test_file = index.test_file(module);
        let test_levels = match test_file {
            Some(test_file) => lint.levels_for(&index.layout.test_files[test_file].path)?,
            None => module_levels,
        };
        let mut sink = ViolationSink::new(module_levels, test_levels);
        let source = project
            .module_source(module)
            .expect("The caller parses each module before the check.");
        let inputs = PosterInputs {
            index,
            module,
            source,
            test_source: test_file.and_then(|test_file| project.test_source(test_file)),
            coverage,
        };
        let poster = create_poster(&inputs, &mut sink);
        // A `DiscardingWriter` never returns an error.
        let _ = write_poster_markdown(&mut DiscardingWriter, index, &poster, &mut sink);
        violations.append(&mut sink.violations);
    }
    for test_file in 0..index.layout.test_files.len() {
        if index.test_file_modules(test_file).next().is_none() {
            let levels = lint.levels_for(&index.layout.test_files[test_file].path)?;
            let mut sink = ViolationSink::new(levels, levels);
            sink.report(
                Rule::OrphanTestFile,
                ViolationFile::TestFile { test_file },
                ViolationLocation::File,
                None,
            );
            violations.append(&mut sink.violations);
        }
    }
    for cycle in index.find_import_cycles() {
        for &module in &cycle {
            let levels = lint.levels_for(index.module_file(module))?;
            let mut sink = ViolationSink::new(levels, levels);
            let mut others = String::new();
            // Writing into a `String` never returns an error.
            let _ = write_name_list(
                &mut others,
                cycle
                    .iter()
                    .filter(|other| **other != module)
                    .map(|other| index.module_path(*other)),
            );
            sink.report(
                Rule::ImportCycle,
                ViolationFile::SourceModule { module },
                ViolationLocation::File,
                Some(Cow::Owned(others)),
            );
            violations.append(&mut sink.violations);
        }
    }
    violations.retain(|violation| {
        is_checked(
            project,
            selection,
            find_violation_path(index, violation.file),
        )
    });
    violations.sort_by(|first, second| {
        find_violation_path(index, first.file)
            .cmp(find_violation_path(index, second.file))
            .then(first.location.line().cmp(&second.location.line()))
            .then(first.rule.cmp(&second.rule))
    });
    violations.dedup();
    Ok(violations)
}

/// Writes names in backticks as a list, such as `` `a`, `b` and `c` ``.
pub fn write_name_list<'n, W: Write>(
    output: &mut W,
    names: impl Iterator<Item = &'n str>,
) -> fmt::Result {
    let mut names = names.peekable();
    let mut is_first = true;
    while let Some(name) = names.next() {
        if !is_first {
            let separator = if names.peek().is_some() {
                ", "
            } else {
                " and "
            };
            output.write_str(separator)?;
        }
        write!(output, "`{name}`")?;
        is_first = false;
    }
    Ok(())
}

/// Writes the message for a rule violation, as one or two sentences.
pub fn write_violation_message<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    violation: &RuleViolation<'_>,
) -> fmt::Result {
    let subject = violation.subject.as_deref().unwrap_or_default();
    match violation.rule {
        Rule::MissingModuleDocstring => output.write_str("The module has no docstring."),
        Rule::MissingAll => output.write_str("The module has no `__all__`."),
        Rule::NonLiteralAll => output
            .write_str("The value of `__all__` is not a list or tuple with only string literals."),
        Rule::UnresolvedAllName => {
            write!(
                output,
                "`__all__` contains `{subject}`, which the module does not define or import."
            )
        }
        Rule::MissingTestFile => {
            output.write_str("The module has no test file.")?;
            if let ViolationFile::SourceModule { module } = violation.file
                && let TestFileState::Missing { expected_path } = &index.module(module).test_file
            {
                write!(output, " The expected path is `{expected_path}`.")?;
            }
            Ok(())
        }
        Rule::OrphanTestFile => output.write_str("The test file has no source module."),
        Rule::SharedTestFile => {
            let ViolationFile::SourceModule { module } = violation.file else {
                return output.write_str("Several modules map to the same test file name.");
            };
            let source = &index.layout.source_modules[module.index()];
            let mut modules: Vec<ModuleId> = match &index.module(module).test_file {
                TestFileState::Shared { others } => others.clone(),
                _ => Vec::new(),
            };
            modules.push(module);
            modules.sort();
            let names = modules.iter().map(|module| index.module_path(*module));
            output.write_str("The modules ")?;
            write_name_list(output, names)?;
            write!(
                output,
                " map to the same test file name `{}`.",
                source.test_file_name
            )
        }
        Rule::MissingTestFileDocstring => output.write_str("The test file has no docstring."),
        Rule::MissingTestDocstring => write!(output, "The test `{subject}` has no docstring."),
        Rule::GeneratedTitle => {
            write!(
                output,
                "The first docstring paragraph for `{subject}` is not one sentence."
            )
        }
        Rule::NestedTestClass => write!(
            output,
            "The test class `{subject}` is nested in another test class."
        ),
        Rule::UndemonstratedName => write!(output, "No demonstration refers to `{subject}`."),
        Rule::UnresolvedReference => write!(output, "The reference `{subject}` does not resolve."),
        Rule::ImportCycle => write!(output, "The module is in an import cycle with {subject}."),
        Rule::UncoveredName => write!(
            output,
            "No test in the module's own test file executes `{subject}`."
        ),
        Rule::EscapedMath => write!(
            output,
            "The math contains the escape sequence `{subject}`, which Python reads as a control character. Use a raw string."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::to_module_id;
    use crate::project::testing::{DEMO_FILES, load_memory_project};

    fn write_names(names: &[&str]) -> String {
        let mut output = String::new();
        write_name_list(&mut output, names.iter().copied()).unwrap();
        output
    }

    #[test]
    fn name_lists_use_commas_and_a_final_and() {
        assert_eq!(write_names(&["a"]), "`a`");
        assert_eq!(write_names(&["a", "b"]), "`a` and `b`");
        assert_eq!(write_names(&["a", "b", "c"]), "`a`, `b` and `c`");
    }

    fn write_message(rule: Rule, file: ViolationFile) -> String {
        let project = load_memory_project(DEMO_FILES);
        let violation = RuleViolation {
            rule,
            severity: Severity::Warning,
            file,
            location: ViolationLocation::File,
            subject: None,
        };
        let mut output = String::new();
        write_violation_message(&mut output, &project.index, &violation).unwrap();
        output
    }

    #[test]
    fn test_file_messages_without_a_module_state_are_general() {
        let test_file = ViolationFile::TestFile { test_file: 0 };
        assert_eq!(
            write_message(Rule::MissingTestFile, test_file),
            "The module has no test file."
        );
        assert_eq!(
            write_message(Rule::SharedTestFile, test_file),
            "Several modules map to the same test file name."
        );
        let module = ViolationFile::SourceModule {
            module: to_module_id(1),
        };
        let tokens = ViolationFile::SourceModule {
            module: to_module_id(2),
        };
        assert_eq!(
            write_message(Rule::MissingTestFile, tokens),
            "The module has no test file."
        );
        assert!(
            write_message(Rule::SharedTestFile, module)
                .starts_with("The modules `demo.parse` map to the same test file name")
        );
    }

    #[test]
    fn rule_levels_differ_for_source_modules_and_test_files() {
        let module_levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut test_levels = module_levels;
        test_levels.0[Rule::MissingTestDocstring.index()] = RuleLevel::Off;
        let mut sink = ViolationSink::new(module_levels, test_levels);
        let test_file = ViolationFile::TestFile { test_file: 0 };
        sink.report(
            Rule::MissingTestDocstring,
            test_file,
            ViolationLocation::File,
            None,
        );
        assert!(sink.violations.is_empty());
        let module = ViolationFile::SourceModule {
            module: to_module_id(0),
        };
        sink.report(
            Rule::MissingTestDocstring,
            module,
            ViolationLocation::File,
            None,
        );
        assert_eq!(sink.violations.len(), 1);
    }
}
