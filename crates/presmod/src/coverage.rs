//! Contains `CoverageReport`, the line coverage from a coverage.py or `cargo llvm-cov`
//! JSON report, with `CoverageReport::measure_lines`, which calculates the share of lines
//! in a definition that the tests execute.
//!
//! `presmod` does not run tests. A Python report comes from a test run with pytest-cov and
//! the option `--cov-context=test`, followed by `coverage json --show-contexts`. Each
//! executed line then has a list of test contexts in the form `<pytest node ID>|run`.
//! A Rust report comes from `cargo llvm-cov --json`. It has no contexts, so a line counts
//! as executed when any test in the run executes it, and not only the tests in the same
//! file.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use serde::Deserialize;

use crate::layout::canonicalize_existing_part;

/// The coverage data for one source file.
#[derive(Debug, Default, Deserialize)]
pub struct FileCoverage {
    /// The lines that the test run executed.
    #[serde(default)]
    executed_lines: Vec<u32>,
    /// The lines that coverage.py measures and that the test run did not execute.
    #[serde(default)]
    missing_lines: Vec<u32>,
    /// The test contexts for each executed line, with the line number as the key.
    #[serde(default)]
    contexts: HashMap<String, Vec<String>>,
    /// Whether the report has no test contexts, so that an executed line is not tied to a test file.
    #[serde(skip)]
    has_no_contexts: bool,
}

/// The fields in a coverage.py JSON report that `presmod` reads.
#[derive(Debug, Deserialize)]
struct PythonReportFile {
    /// The coverage data, with the measured file path as the key.
    files: HashMap<String, FileCoverage>,
}

/// The fields in a `cargo llvm-cov --json` report that `presmod` reads.
#[derive(Debug, Deserialize)]
struct LlvmReportFile {
    /// The exports in the report. `cargo llvm-cov` writes one.
    data: Vec<LlvmExport>,
}

/// One export in a `cargo llvm-cov` report.
#[derive(Debug, Deserialize)]
struct LlvmExport {
    /// The coverage data for each measured file.
    files: Vec<LlvmFile>,
}

/// The coverage segments for one file in a `cargo llvm-cov` report.
#[derive(Debug, Deserialize)]
pub(crate) struct LlvmFile {
    /// The path of the file.
    filename: String,
    /// The segments of the file, in the order of the file.
    segments: Vec<LlvmSegment>,
}

/// A segment of a source file with one execution count.
///
/// The fields are the line, the column, the execution count, whether the segment has a
/// count, whether a region starts, and whether the segment is a gap between regions.
type LlvmSegment = (u32, u32, u64, bool, bool, bool);

/// The kinds of report that `presmod` reads.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ReportFile {
    /// A report from `cargo llvm-cov --json`.
    Llvm(LlvmReportFile),
    /// A report from `coverage json`.
    Python(PythonReportFile),
}

/// Calculates which lines a file has executed and which lines it has missed.
///
/// A segment with a count covers the lines up to the next segment. The next line is
/// included when the next segment starts after the first column. A line is executed when
/// a segment with a positive count covers it, and missing when only segments with the count
/// zero cover it.
pub(crate) fn read_llvm_file(file: &LlvmFile) -> FileCoverage {
    let mut counts: std::collections::BTreeMap<u32, u64> = std::collections::BTreeMap::new();
    for (index, segment) in file.segments.iter().enumerate() {
        let (line, _, count, has_count, _, is_gap) = *segment;
        if !has_count || is_gap {
            continue;
        }
        let last_line = match file.segments.get(index + 1) {
            Some(next) if next.1 > 1 => next.0,
            Some(next) => next.0.saturating_sub(1).max(line),
            None => line,
        };
        for covered in line..=last_line {
            let entry = counts.entry(covered).or_insert(0);
            *entry = (*entry).max(count);
        }
    }
    let mut coverage = FileCoverage {
        has_no_contexts: true,
        ..FileCoverage::default()
    };
    for (line, count) in counts {
        if count > 0 {
            coverage.executed_lines.push(line);
        } else {
            coverage.missing_lines.push(line);
        }
    }
    coverage
}

/// The line coverage for each measured file, from a coverage.py JSON report.
#[derive(Debug, Default)]
pub struct CoverageReport {
    /// The coverage data, with the file path as the key. The paths use `/` as the separator.
    files: HashMap<String, FileCoverage>,
}

/// An error in the content of a coverage report.
#[derive(Debug)]
pub struct CoverageError {
    /// The message from the JSON parser.
    message: String,
}

impl fmt::Display for CoverageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "The coverage report is not a coverage.py or `cargo llvm-cov` JSON report: {}.",
            self.message
        )
    }
}

/// The result of a coverage measurement for the lines in a definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCoverage {
    /// The report does not contain the source file.
    FileNotMeasured,
    /// The definition has no lines that coverage.py measures.
    NoStatements,
    /// The number of measured lines, and the number that the tests in the test file execute.
    Measured { statements: u32, executed: u32 },
}

impl CoverageReport {
    /// Reads a coverage.py JSON report.
    pub fn parse(text: &str) -> Result<CoverageReport, CoverageError> {
        let report: ReportFile = serde_json::from_str(text).map_err(|error| CoverageError {
            message: error.to_string(),
        })?;
        let files: HashMap<String, FileCoverage> = match report {
            ReportFile::Python(report) => report.files,
            ReportFile::Llvm(report) => report
                .data
                .iter()
                .flat_map(|export| &export.files)
                .map(|file| (file.filename.clone(), read_llvm_file(file)))
                .collect(),
        }
        .into_iter()
        .map(|(path, coverage)| (report_key(&path), coverage))
        .collect();
        Ok(CoverageReport { files })
    }

    /// Adds the files of `other` to this report. A file in both reports has the data of
    /// `other`.
    pub fn merge(&mut self, other: CoverageReport) {
        self.files.extend(other.files);
    }

    /// Returns the coverage data for a file, by its path relative to `project_root`.
    ///
    /// A relative path in the report matches when it equals `project_path`. An absolute
    /// path matches when it equals `project_root` joined with `project_path`, where the
    /// root is taken as given and in its canonical form. Other paths do not match, so a
    /// dependency with a file of the same suffix is ignored.
    fn find_file(&self, project_root: &Path, project_path: &str) -> Option<&FileCoverage> {
        if let Some(coverage) = self.files.get(project_path) {
            return Some(coverage);
        }
        [
            project_root.to_path_buf(),
            canonicalize_existing_part(project_root),
        ]
        .iter()
        .find_map(|root| {
            self.files
                .get(&report_key(&root.join(project_path).to_string_lossy()))
        })
    }

    /// Measures the lines from `first_line` to `last_line` in a source file.
    ///
    /// The source path is relative to `project_root`. A line counts as executed when one
    /// of its test contexts has a node ID whose file part is the test file path, or ends
    /// with `/` followed by it. A line that only the import of the module executes, such
    /// as a `def` line or a constant, has only the empty context. Such a line is not
    /// counted, because no test can execute it.
    pub fn measure_lines(
        &self,
        project_root: &Path,
        source_path: &str,
        first_line: u32,
        last_line: u32,
        test_path: &str,
    ) -> LineCoverage {
        let Some(file) = self.find_file(project_root, source_path) else {
            return LineCoverage::FileNotMeasured;
        };
        let in_range = |line: &&u32| (first_line..=last_line).contains(*line);
        if file.has_no_contexts {
            let executed = file.executed_lines.iter().filter(in_range).count();
            let statements = executed + file.missing_lines.iter().filter(in_range).count();
            if statements == 0 {
                return LineCoverage::NoStatements;
            }
            return LineCoverage::Measured {
                statements: u32::try_from(statements).unwrap_or(u32::MAX),
                executed: u32::try_from(executed).unwrap_or(u32::MAX),
            };
        }
        let is_import_line = |line: &&u32| {
            file.contexts
                .get(&line.to_string())
                .is_some_and(|contexts| contexts.iter().all(String::is_empty))
        };
        let statements = file
            .executed_lines
            .iter()
            .filter(in_range)
            .filter(|line| !is_import_line(line))
            .count()
            + file.missing_lines.iter().filter(in_range).count();
        if statements == 0 {
            return LineCoverage::NoStatements;
        }
        let executed = file
            .executed_lines
            .iter()
            .filter(in_range)
            .filter(|line| {
                file.contexts
                    .get(&line.to_string())
                    .is_some_and(|contexts| {
                        contexts
                            .iter()
                            .any(|context| is_test_file_context(context, test_path))
                    })
            })
            .count();
        LineCoverage::Measured {
            statements: u32::try_from(statements).unwrap_or(u32::MAX),
            executed: u32::try_from(executed).unwrap_or(u32::MAX),
        }
    }
}

impl CoverageReport {
    /// Returns the qualified names of the tests in the test file at `test_path` that
    /// execute a line of a source file, such as `TestEdges.test_empty`.
    ///
    /// The names do not contain the parameters of a parametrized test, so such a test
    /// can occur more than once.
    pub fn find_executing_tests(
        &self,
        project_root: &Path,
        source_path: &str,
        line: u32,
        test_path: &str,
    ) -> Vec<String> {
        let contexts = self
            .find_file(project_root, source_path)
            .and_then(|file| file.contexts.get(&line.to_string()));
        contexts
            .into_iter()
            .flatten()
            .filter(|context| is_test_file_context(context, test_path))
            .filter_map(|context| context.split_once("::"))
            .map(|(_, test)| {
                let test = test.split_once('|').map_or(test, |(test, _)| test);
                let test = test.split_once('[').map_or(test, |(test, _)| test);
                test.replace("::", ".")
            })
            .collect()
    }
}

/// Returns the key of a file path in a report, with `/` as the separator and no leading `./`.
fn report_key(path: &str) -> String {
    let slashes = path.replace('\\', "/");
    slashes.strip_prefix("./").unwrap_or(&slashes).to_owned()
}

/// Returns whether a test context comes from a test in the test file at `test_path`.
pub(crate) fn is_test_file_context(context: &str, test_path: &str) -> bool {
    let Some((node_file, _)) = context.split_once("::") else {
        return false;
    };
    let node_file = node_file.replace('\\', "/");
    node_file == test_path
        || node_file
            .strip_suffix(test_path)
            .is_some_and(|start| start.ends_with('/'))
}

#[cfg(test)]
mod tests {
    //! Shows how coverage reports are parsed, measured per line and matched to tests.
    use super::{
        CoverageError, CoverageReport, FileCoverage, LineCoverage, LlvmFile, is_test_file_context,
        read_llvm_file,
    };
    use std::path::Path;

    /// The project root of the absolute paths in `REPORT` and `LLVM_REPORT`.
    const ROOT: &str = "/home/user/demo";

    const REPORT: &str = r#"{
        "meta": {"version": "7.18.0"},
        "files": {
            "/home/user/demo/src/demo/tokens.py": {
                "executed_lines": [1, 3, 4, 8],
                "missing_lines": [5],
                "excluded_lines": [],
                "contexts": {
                    "1": [""],
                    "3": ["tests/test_tokens.py::test_words|run", "tests/test_tokens.py::test_split[a]|run"],
                    "4": ["tests/test_parse.py::test_parse|run"],
                    "8": ["tests\\test_tokens.py::TestEdge::test_empty|run"]
                }
            }
        }
    }"#;

    /// Executing tests are named with their class name before the test name, when the test has a class.
    #[test]
    fn executing_tests_have_qualified_names() {
        let report = CoverageReport::parse(REPORT).unwrap();
        let tests = |line| {
            report.find_executing_tests(
                Path::new(ROOT),
                "src/demo/tokens.py",
                line,
                "tests/test_tokens.py",
            )
        };
        assert_eq!(tests(3), ["test_words", "test_split"]);
        assert_eq!(tests(4), Vec::<String>::new());
        assert_eq!(tests(8), ["TestEdge.test_empty"]);
        assert_eq!(tests(9), Vec::<String>::new());
    }

    /// Only tests from the given test file count as executing a line.
    #[test]
    fn only_the_own_test_file_counts() {
        let report = CoverageReport::parse(REPORT).unwrap();
        assert_eq!(
            report.measure_lines(
                Path::new(ROOT),
                "src/demo/tokens.py",
                2,
                5,
                "tests/test_tokens.py"
            ),
            LineCoverage::Measured {
                statements: 3,
                executed: 1
            }
        );
        assert_eq!(
            report.measure_lines(
                Path::new(ROOT),
                "src/demo/tokens.py",
                8,
                9,
                "tests/test_tokens.py"
            ),
            LineCoverage::Measured {
                statements: 1,
                executed: 1
            }
        );
    }

    /// A line range without statements and a file missing from the report give different results.
    #[test]
    fn lines_without_statements_and_missing_files_are_distinct() {
        let report = CoverageReport::parse(REPORT).unwrap();
        assert_eq!(
            report.measure_lines(
                Path::new(ROOT),
                "src/demo/tokens.py",
                6,
                7,
                "tests/test_tokens.py"
            ),
            LineCoverage::NoStatements
        );
        assert_eq!(
            report.measure_lines(
                Path::new(ROOT),
                "src/demo/other.py",
                1,
                9,
                "tests/test_other.py"
            ),
            LineCoverage::FileNotMeasured
        );
        assert_eq!(
            report.measure_lines(
                Path::new("/home/user/demo/src"),
                "demo/tokens.py",
                1,
                9,
                "test_tokens.py"
            ),
            LineCoverage::Measured {
                statements: 4,
                executed: 2
            }
        );
    }

    /// Lines that only the module import executes do not count as statements.
    #[test]
    fn lines_that_only_the_import_executes_do_not_count() {
        let report = CoverageReport::parse(REPORT).unwrap();
        assert_eq!(
            report.measure_lines(
                Path::new(ROOT),
                "src/demo/tokens.py",
                1,
                1,
                "tests/test_tokens.py"
            ),
            LineCoverage::NoStatements
        );
    }

    /// A file of a dependency with the same suffix as a project file does not match it.
    #[test]
    fn a_dependency_file_with_the_same_suffix_is_ignored() {
        let report = CoverageReport::parse(
            r#"{"files": {
                "/home/user/.cargo/registry/src/dep-1.0.0/src/builder.rs": {
                    "executed_lines": [1, 2], "missing_lines": []
                }
            }}"#,
        )
        .unwrap();
        let root = Path::new(ROOT);
        assert!(report.find_file(root, "src/builder.rs").is_none());
        assert_eq!(
            report.measure_lines(root, "src/builder.rs", 1, 2, "tests/test_builder.rs"),
            LineCoverage::FileNotMeasured
        );
        let report = CoverageReport::parse(
            r#"{"files": {
                "/home/user/.cargo/registry/src/dep-1.0.0/src/builder.rs": {
                    "executed_lines": [1, 2], "missing_lines": []
                },
                "/home/user/demo/src/builder.rs": {
                    "executed_lines": [1], "missing_lines": [2]
                }
            }}"#,
        )
        .unwrap();
        assert_eq!(
            report.measure_lines(root, "src/builder.rs", 1, 2, "tests/test_builder.rs"),
            LineCoverage::Measured {
                statements: 2,
                executed: 0
            }
        );
    }

    /// A relative report path matches only when it equals the project path, ignoring a leading `./`.
    #[test]
    fn a_relative_report_path_matches_the_project_path_only() {
        let report = CoverageReport::parse(
            r#"{"files": {
                "./src/lib.rs": {"executed_lines": [1], "missing_lines": []},
                "other/src/util.rs": {"executed_lines": [1], "missing_lines": []}
            }}"#,
        )
        .unwrap();
        let root = Path::new(ROOT);
        assert!(report.find_file(root, "src/lib.rs").is_some());
        assert!(report.find_file(root, "src/util.rs").is_none());
        assert!(report.find_file(root, "util.rs").is_none());
    }

    /// An absolute report path with Windows separators matches the project file under the root.
    #[test]
    fn windows_separators_match_the_project_root() {
        let report = CoverageReport::parse(
            r#"{"files": {
                "C:\\proj\\src\\lib.rs": {"executed_lines": [1], "missing_lines": []}
            }}"#,
        )
        .unwrap();
        assert!(
            report
                .find_file(Path::new("C:\\proj"), "src/lib.rs")
                .is_some()
        );
        assert!(
            report
                .find_file(Path::new("C:\\other"), "src/lib.rs")
                .is_none()
        );
    }

    /// A context counts as a test file context only when it has a test node ID in the test file.
    #[test]
    fn a_context_without_a_node_id_does_not_count() {
        assert!(!is_test_file_context("", "tests/test_tokens.py"));
        assert!(is_test_file_context(
            "tests/test_tokens.py::test_words|run",
            "tests/test_tokens.py"
        ));
        assert!(!is_test_file_context(
            "tests/xtest_tokens.py::test|run",
            "test_tokens.py"
        ));
    }

    /// Parsing a file that is not a coverage.py JSON report returns an error.
    #[test]
    fn invalid_reports_are_errors() {
        let error: CoverageError = CoverageReport::parse("{}").unwrap_err();
        assert!(error.to_string().starts_with(
            "The coverage report is not a coverage.py or `cargo llvm-cov` JSON report: "
        ));
        assert!(!error.message.is_empty());
        assert!(error.to_string().ends_with(&format!("{}.", error.message)));
    }

    /// An llvm-cov report has segments, with the path of each file.
    const LLVM_REPORT: &str = r#"{
        "type": "llvm.coverage.json.export",
        "version": "3.1.0",
        "data": [{"files": [{
            "filename": "/home/user/demo/src/lib.rs",
            "segments": [
                [3, 10, 2, true, true, false],
                [5, 1, 0, false, false, false],
                [7, 5, 0, true, true, false],
                [7, 9, 4, true, true, true],
                [9, 1, 0, true, true, false],
                [10, 1, 0, false, false, false],
                [12, 3, 5, true, true, false],
                [14, 1, 0, true, true, false]
            ]
        }]}]
    }"#;

    /// A merged report contains the files of both reports.
    #[test]
    fn merged_reports_contain_the_files_of_each_report() {
        let mut report = CoverageReport::parse(REPORT).unwrap();
        report.merge(CoverageReport::parse(LLVM_REPORT).unwrap());
        assert!(
            report
                .find_file(Path::new(ROOT), "src/demo/tokens.py")
                .is_some()
        );
        assert!(report.find_file(Path::new(ROOT), "src/lib.rs").is_some());
        assert!(report.find_file(Path::new(ROOT), "src/other.rs").is_none());
    }

    /// A line in an llvm-cov report is executed when a segment with a count covers it.
    #[test]
    fn llvm_segments_give_executed_and_missing_lines() {
        let report = CoverageReport::parse(LLVM_REPORT).unwrap();
        let measure = |first, last| {
            report.measure_lines(Path::new(ROOT), "src/lib.rs", first, last, "src/lib.rs")
        };
        assert_eq!(
            measure(3, 4),
            LineCoverage::Measured {
                statements: 2,
                executed: 2
            }
        );
        assert_eq!(
            measure(7, 7),
            LineCoverage::Measured {
                statements: 1,
                executed: 0
            }
        );
        assert_eq!(
            measure(9, 13),
            LineCoverage::Measured {
                statements: 3,
                executed: 2
            }
        );
        assert_eq!(
            measure(14, 14),
            LineCoverage::Measured {
                statements: 1,
                executed: 0
            }
        );
        assert_eq!(measure(20, 30), LineCoverage::NoStatements);
        assert_eq!(
            report.measure_lines(Path::new(ROOT), "src/other.rs", 1, 9, "src/other.rs"),
            LineCoverage::FileNotMeasured
        );
        assert!(
            report
                .find_executing_tests(Path::new(ROOT), "src/lib.rs", 3, "src/lib.rs")
                .is_empty()
        );
    }

    /// A `FileCoverage` entry in a coverage.py report has an empty list for each key that the entry omits.
    #[test]
    fn absent_keys_in_a_python_file_entry_give_empty_lists() {
        let coverage: FileCoverage = serde_json::from_str(r#"{"executed_lines": [2, 3]}"#).unwrap();
        assert_eq!(coverage.executed_lines, [2, 3]);
        assert!(coverage.missing_lines.is_empty());
        assert!(coverage.contexts.is_empty());
        assert!(!coverage.has_no_contexts);
    }

    /// A `FileCoverage` from an llvm-cov file has no contexts, and its lines are executed or missing.
    #[test]
    fn an_llvm_file_has_executed_and_missing_lines_without_contexts() {
        let file = LlvmFile {
            filename: "src/lib.rs".to_owned(),
            segments: vec![
                (1, 1, 3, true, true, false),
                (2, 1, 0, true, true, false),
                (3, 1, 0, false, false, false),
            ],
        };
        let coverage: FileCoverage = read_llvm_file(&file);
        assert_eq!(coverage.executed_lines, [1]);
        assert_eq!(coverage.missing_lines, [2]);
        assert!(coverage.contexts.is_empty());
        assert!(coverage.has_no_contexts);
    }
}
