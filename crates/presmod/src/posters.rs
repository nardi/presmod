//! Contains the poster types, which borrow from the parsed files and the project index,
//! and `create_poster`, which creates the poster for one source module.
//!
//! A poster contains the content of each section, but no rendered text. The renderers in
//! `markdown.rs` and `html.rs` write the text from these types, so the poster types
//! contain the decisions that both renderers share: which sections a poster has, which
//! demonstrations refer to an entry, and which rule violation explains a missing part.

use crate::coverage::{CoverageReport, LineCoverage};
use crate::docstrings::is_one_sentence;
use crate::frontend::{
    create_demonstrations_section, create_interface_section, find_demonstrated_items,
    has_inline_tests, read_module_docstring,
};
use crate::index::{ModuleId, ProjectIndex, TestFileState};
use crate::language::Language;
use crate::layout::ProjectFile;
use crate::poster_model::{
    CoverageState, DemonstrationsSection, EntryOrigin, InterfaceEntry, InterfaceSection, Poster,
    PosterKind, PosterTestFile,
};
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// The files and the data that a poster is created from.
pub struct PosterInputs<'a> {
    /// The project index.
    pub index: &'a ProjectIndex,
    /// The module.
    pub module: ModuleId,
    /// The parsed source module.
    pub source: &'a SourceFile,
    /// The parsed test file, which must be present when the module has a test file of its own.
    pub test_source: Option<&'a SourceFile>,
    /// The coverage report, if the command received one.
    pub coverage: Option<&'a CoverageReport>,
}

/// Creates the poster for a module and reports the rule violations in its files.
///
/// The rule violations that depend on the rendered docstrings, `PMD007` and `PMD008`, are
/// reported by the markdown renderer.
pub fn create_poster<'a>(inputs: &PosterInputs<'a>, sink: &mut ViolationSink<'a>) -> Poster<'a> {
    let PosterInputs {
        index,
        module,
        source,
        test_source,
        ..
    } = *inputs;
    let file = ViolationFile::SourceModule { module };
    let is_rust = source.language() == Language::Rust;
    let overview = read_module_docstring(source);
    match &overview {
        // A virtual module has no file, so it has nothing to document.
        None if index.is_virtual(module) => {}
        None => sink.report(Rule::MissingModuleDocs, file, ViolationLocation::File, None),
        Some(docstring) if !is_one_sentence(docstring.split_first_paragraph().0) => sink.report(
            Rule::MultiSentenceSummary,
            file,
            ViolationLocation::Line(docstring.line),
            None,
        ),
        Some(_) => {}
    }
    let test_file = index
        .test_file(module)
        .zip(test_source)
        .map(|(test_index, source)| PosterTestFile {
            index: test_index,
            source,
        });
    let mut interface = create_interface_section(index, module, source, sink);
    let has_definitions = match &interface {
        InterfaceSection::Declared(entries) => entries
            .iter()
            .any(|entry| matches!(entry.origin, EntryOrigin::Definition(_))),
        _ => false,
    };
    let demonstrations = match (&index.module(module).test_file, test_file) {
        (TestFileState::Shared { others }, _) => {
            sink.report(Rule::SharedTestFile, file, ViolationLocation::File, None);
            DemonstrationsSection::SharedTestFile { others }
        }
        // A Rust module is its own test file, so a missing `tests` module is the same
        // violation as a missing test file.
        (TestFileState::Found { .. }, Some(test_file)) if is_rust => {
            if has_inline_tests(source) {
                create_demonstrations_section(test_file, sink)
            } else if has_definitions {
                sink.report(Rule::MissingTestModule, file, ViolationLocation::File, None);
                DemonstrationsSection::MissingTestModule {
                    expected_path: None,
                }
            } else {
                DemonstrationsSection::NotNeeded
            }
        }
        (TestFileState::Found { .. }, Some(test_file)) => {
            create_demonstrations_section(test_file, sink)
        }
        (TestFileState::Missing { expected_path }, _) if has_definitions => {
            sink.report(Rule::MissingTestModule, file, ViolationLocation::File, None);
            DemonstrationsSection::MissingTestModule {
                expected_path: Some(expected_path),
            }
        }
        _ => DemonstrationsSection::NotNeeded,
    };
    if let InterfaceSection::Declared(entries) = &mut interface {
        complete_definitions(inputs, entries, test_file, &demonstrations, sink);
    }
    let kind = if index.is_package(module) {
        PosterKind::Package {
            table_of_contents: index.contents(module),
        }
    } else {
        PosterKind::Module
    };
    Poster {
        module,
        module_levels: sink.module_levels,
        source,
        test_file,
        kind,
        overview,
        interface,
        demonstrations,
    }
}

/// Adds the demonstrations and the coverage to the entries for defined items, and
/// reports `PMC001` and `PMC002`.
///
/// `PMC001` and `PMC002` need the module's own test file. Without one, `PMT001` or `PMT004`
/// already explains the missing demonstrations.
fn complete_definitions<'a>(
    inputs: &PosterInputs<'a>,
    entries: &mut [InterfaceEntry<'a>],
    test_file: Option<PosterTestFile<'a>>,
    demonstrations: &DemonstrationsSection<'a>,
    sink: &mut ViolationSink<'a>,
) {
    let Some(test_file) = test_file else {
        return;
    };
    let file = ViolationFile::SourceModule {
        module: inputs.module,
    };
    let mut demonstrated =
        find_demonstrated_items(inputs.index, inputs.module, test_file.index, demonstrations);
    for entry in entries {
        let EntryOrigin::Definition(definition) = &mut entry.origin else {
            continue;
        };
        let name_use = demonstrated.remove(entry.name).unwrap_or_default();
        definition.demonstrations = name_use.demonstrations;
        if definition.demonstrations.is_empty() && !name_use.in_setup_code {
            sink.report(
                Rule::UndemonstratedItem,
                file,
                ViolationLocation::Line(definition.line),
                Some(entry.name.into()),
            );
        }
        let Some(coverage) = inputs.coverage else {
            continue;
        };
        let source = inputs.source;
        let first_line = source.line_number(definition.full_range.start());
        let last_line = source.line_number(definition.full_range.end());
        // A definition that a companion file declares, such as a `cdef` in a `.pxd` file,
        // is measured in the companion, so the coverage report is tried for each file
        // of the logical module. The implementation files of a C/C++ module are not tried,
        // because a declaration in a header is not measured in the implementation file.
        let companions: &[ProjectFile] = if source.language() == Language::Cpp {
            &[]
        } else {
            &inputs.index.layout.source_modules[inputs.module.index()].companions
        };
        let measured = companions.iter().map(|companion| &companion.path).fold(
            coverage.measure_lines(&source.path, first_line, last_line, &test_file.source.path),
            |result, path| match result {
                LineCoverage::FileNotMeasured => {
                    coverage.measure_lines(path, first_line, last_line, &test_file.source.path)
                }
                measured => measured,
            },
        );
        definition.coverage = match measured {
            LineCoverage::FileNotMeasured => CoverageState::NotMeasured,
            LineCoverage::NoStatements => CoverageState::NoStatements,
            LineCoverage::Measured {
                statements,
                executed,
            } => {
                if executed == 0 {
                    sink.report(
                        Rule::UncoveredItem,
                        file,
                        ViolationLocation::Line(definition.line),
                        Some(entry.name.into()),
                    );
                }
                CoverageState::Measured(
                    u8::try_from(u64::from(executed) * 100 / u64::from(statements)).unwrap_or(100),
                )
            }
        };
    }
}

#[cfg(test)]
mod tests {
    //! Shows how posters group demonstrations into chapters and report undemonstrated items.
    use super::{PosterInputs, create_poster};
    use crate::coverage::CoverageReport;
    use crate::poster_model::CoverageState;
    use crate::poster_model::EntryOrigin;
    use crate::poster_model::InterfaceEntry;
    use crate::poster_model::InterfaceSection;
    use crate::poster_model::Numbering;
    use crate::poster_model::Poster;
    use crate::project_testing::{DEMO_FILES, load_memory_project};
    use crate::rules::Rule;
    use crate::settings::RuleLevels;
    use crate::violations::ViolationSink;

    /// Creates the poster for `demo.tokens` with `test_file` as its test file and calls
    /// `check` with the poster and the reported rules.
    fn check_tokens_poster(test_file: &str, check: impl FnOnce(&Poster<'_>, &[Rule])) {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| *path != "tests/test_tokens.py");
        files.push(("tests/test_tokens.py", test_file));
        let project = load_memory_project(&files);
        let module = project.index.find_module("demo.tokens").unwrap();
        let inputs = PosterInputs {
            index: &project.index,
            module,
            source: project.module_source(module).unwrap(),
            test_source: project.test_source(project.index.test_file(module).unwrap()),
            coverage: None,
        };
        let levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        let mut sink = ViolationSink::new(levels, levels);
        let poster = create_poster(&inputs, &mut sink);
        let rules: Vec<Rule> = sink
            .violations
            .iter()
            .map(|violation| violation.rule)
            .collect();
        check(&poster, &rules);
    }

    /// Test functions alone make a single chapter, and a test class next to them makes several.
    #[test]
    fn a_test_class_next_to_test_functions_makes_several_chapters() {
        check_tokens_poster(
            "\"\"\"Doc.\"\"\"\n\nVALUE = 1\n\n\ndef test_a():\n    \"\"\"A.\"\"\"\n",
            |poster, _| {
                assert_eq!(poster.demonstrations.numbering(), Numbering::SingleChapter);
                assert_eq!(poster.demonstrations.chapters().count(), 1);
            },
        );
        check_tokens_poster(
            "\"\"\"Doc.\"\"\"\n\n\nclass TestWords:\n    def test_a(self):\n        \"\"\"A.\"\"\"\n\n\ndef test_b():\n    \"\"\"B.\"\"\"\n",
            |poster, _| {
                assert_eq!(
                    poster.demonstrations.numbering(),
                    Numbering::MultipleChapters
                );
                assert_eq!(poster.demonstrations.demonstrations().count(), 2);
            },
        );
    }

    /// A header declaration is not measured in the implementation file of its C/C++ module.
    #[test]
    fn a_cpp_declaration_is_not_measured_in_the_implementation_file() {
        let project = load_memory_project(&[
            ("presmod.toml", "[cpp]\npackage = \"demo\"\n"),
            (
                "src/parser.h",
                "/// Parses a number.\nint parse(int number);\n",
            ),
            (
                "src/parser.cc",
                "#include \"parser.h\"\nint parse(int number) { return number; }\n",
            ),
            (
                "tests/test_parser.cc",
                "TEST_CASE(\"parses\") {\n    parse(1);\n}\n",
            ),
        ]);
        let module = project.index.find_module("demo.parser").unwrap();
        let report = CoverageReport::parse(
            r#"{"files": {"src/parser.cc": {"executed_lines": [2], "missing_lines": []}}}"#,
        )
        .unwrap();
        let inputs = PosterInputs {
            index: &project.index,
            module,
            source: project.module_source(module).unwrap(),
            test_source: project.test_source(project.index.test_file(module).unwrap()),
            coverage: Some(&report),
        };
        let levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        let mut sink = ViolationSink::new(levels, levels);
        let poster = create_poster(&inputs, &mut sink);
        let is_not_measured = |entry: &InterfaceEntry<'_>| {
            matches!(
                &entry.origin,
                EntryOrigin::Definition(definition)
                    if definition.coverage == CoverageState::NotMeasured
            )
        };
        assert!(matches!(
            &poster.interface,
            InterfaceSection::Declared(entries)
                if entries.len() == 1 && entries.iter().all(is_not_measured)
        ));
    }

    /// A definition without a demonstration is reported as an undemonstrated item.
    #[test]
    fn a_name_without_a_demonstration_is_reported() {
        check_tokens_poster(
            "\"\"\"Doc.\"\"\"\n\n\ndef test_a():\n    \"\"\"A.\"\"\"\n",
            |poster, rules| {
                assert!(rules.contains(&Rule::UndemonstratedItem), "{rules:?}");
                let is_undemonstrated = |entry: &InterfaceEntry<'_>| {
                    matches!(
                        &entry.origin,
                        EntryOrigin::Definition(definition) if definition.demonstrations.is_empty()
                    )
                };
                assert!(matches!(
                    &poster.interface,
                    InterfaceSection::Declared(entries) if entries.iter().all(is_undemonstrated)
                ));
            },
        );
    }

    /// A summary with two sentences is reported, and a summary split over lines is not.
    #[test]
    fn a_summary_of_several_sentences_is_reported() {
        use super::Rule::{MissingModuleDocs, MultiSentenceSummary};
        let rules_for = |text: &str| {
            let mut files = DEMO_FILES.to_vec();
            files.retain(|(path, _)| *path != "src/demo/tokens.py");
            files.push(("src/demo/tokens.py", text));
            let (_, violations) =
                crate::project_testing::render_markdown_poster(&files, "demo.tokens");
            violations
                .into_iter()
                .map(|(rule, _)| rule)
                .filter(|rule| [MultiSentenceSummary, MissingModuleDocs].contains(rule))
                .collect::<Vec<Rule>>()
        };
        assert_eq!(
            rules_for("\"\"\"Splits text. Each word is a token.\"\"\"\n\n__all__ = []\n"),
            [Rule::MultiSentenceSummary]
        );
        assert_eq!(
            rules_for(
                "\"\"\"Splits text\ninto tokens.\n\nEach word is a token.\"\"\"\n\n__all__ = []\n"
            ),
            []
        );
        assert_eq!(rules_for("__all__ = []\n"), [Rule::MissingModuleDocs]);
    }
}
