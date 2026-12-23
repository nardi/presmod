//! Contains `RuleViolation`, a rule violation that `check_project` reports, and
//! `ViolationSink`, which collects the rule violations for one poster.
//!
//! The types are in their own module, because the code that applies a rule reports its
//! rule violations to a sink, and `check_project` in `checks.rs` calls that code.

use std::borrow::Cow;

use crate::index::ModuleId;
use crate::rules::{Rule, RuleLevel, Severity};
use crate::settings::RuleLevels;

/// The file that contains a rule violation.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ViolationFile {
    /// A source module.
    SourceModule { module: ModuleId },
    /// A companion file of a source module, by its position in
    /// `SourceModuleFile::companions`.
    Companion { module: ModuleId, companion: usize },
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
            ViolationFile::SourceModule { .. } | ViolationFile::Companion { .. } => {
                self.module_levels.level(rule)
            }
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

#[cfg(test)]
mod tests {
    //! Shows how the rule levels differ for source modules and test files.

    use super::{RuleViolation, ViolationFile, ViolationLocation, ViolationSink};
    use crate::index::to_module_id;
    use crate::rules::Rule;
    use crate::rules::RuleLevel;
    use crate::rules::Severity;
    use crate::settings::RuleLevels;

    /// A rule can be off for test files and reported for source modules.
    #[test]
    fn rule_levels_differ_for_source_modules_and_test_files() {
        let module_levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut test_levels = module_levels;
        test_levels.0[Rule::MissingTestDocs.index()] = RuleLevel::Off;
        let mut sink = ViolationSink::new(module_levels, test_levels);
        let test_file = ViolationFile::TestFile { test_file: 0 };
        sink.report(
            Rule::MissingTestDocs,
            test_file,
            ViolationLocation::File,
            None,
        );
        assert!(sink.violations.is_empty());
        let module = ViolationFile::SourceModule {
            module: to_module_id(0),
        };
        sink.report(Rule::MissingTestDocs, module, ViolationLocation::File, None);
        let companion = ViolationFile::Companion {
            module: to_module_id(0),
            companion: 0,
        };
        sink.report(
            Rule::HiddenItemImport,
            companion,
            ViolationLocation::Line(1),
            None,
        );
        // The stored `RuleViolation` has the severity from the rule level of the file.
        let expected = vec![
            RuleViolation {
                rule: Rule::MissingTestDocs,
                severity: Severity::Warning,
                file: module,
                location: ViolationLocation::File,
                subject: None,
            },
            RuleViolation {
                rule: Rule::HiddenItemImport,
                severity: Severity::Warning,
                file: companion,
                location: ViolationLocation::Line(1),
                subject: None,
            },
        ];
        assert_eq!(sink.violations, expected);
    }
}
