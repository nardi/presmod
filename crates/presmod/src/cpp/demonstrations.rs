//! Contains `create_cpp_demonstrations_section`, which divides a C/C++ test file into code
//! blocks, chapters and demonstrations, and `collect_demonstration_anchors`, which lists
//! the anchors of the demonstrations.
//!
//! The section supports the test macros of Catch2, doctest, GoogleTest and Boost.Test.
//! The scanner reads these macros without preprocessing, so a macro that the project
//! defines itself is not a test. The mapping to the poster is the following.
//!
//! - `TEST_CASE` and `SCENARIO` are a demonstration. If the test case has `SECTION`,
//!   `SUBCASE`, `GIVEN`, `WHEN` or `THEN` blocks at its top level, the test case is a
//!   chapter and each of these blocks is a demonstration.
//! - `TEST`, `TEST_F` and `TEST_P` are a demonstration in the chapter for their suite.
//!   Consecutive tests of the same suite are one chapter.
//! - `BOOST_AUTO_TEST_SUITE` and `BOOST_AUTO_TEST_SUITE_END` surround a chapter, and
//!   `BOOST_AUTO_TEST_CASE` and `BOOST_FIXTURE_TEST_CASE` are demonstrations.
//!
//! The comment above a macro is its documentation.

use ruff_text_size::TextSize;

use crate::code_blocks::read_code_block;
use crate::cpp::interface::read_cpp_module_docstring;
use crate::cpp_syntax::{CppFile, CppMacroCall, NESTED_MACROS};
use crate::docstrings::{Docstring, StringKind};
use crate::poster_model::{
    Chapter, ChapterHeading, ChapterItem, Demonstration, DemonstrationAnchor,
    DemonstrationsSection, IndentedCode, Numbering, PosterTestFile, TestFileItem,
    format_anchor_name,
};
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::titles::{GeneratedTitleReason, Title, select_title};
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// The role of a macro at the top level of a test file.
#[derive(Clone, Copy)]
enum MacroRole {
    /// A test case, with the index of the argument that is its name.
    Case(usize),
    /// A test with the suite as first argument and the name as second argument.
    SuiteTest,
    /// The start of a Boost.Test suite.
    SuiteStart,
    /// The end of a Boost.Test suite.
    SuiteEnd,
}

/// Returns the role of a macro, or `None` if the macro is not a test macro.
fn read_macro_role(name: &str) -> Option<MacroRole> {
    match name {
        "TEST_CASE" | "SCENARIO" | "BOOST_AUTO_TEST_CASE" | "BOOST_FIXTURE_TEST_CASE" => {
            Some(MacroRole::Case(0))
        }
        "TEST_CASE_METHOD" => Some(MacroRole::Case(1)),
        "TEST" | "TEST_F" | "TEST_P" | "TYPED_TEST" | "TYPED_TEST_P" => Some(MacroRole::SuiteTest),
        "BOOST_AUTO_TEST_SUITE" => Some(MacroRole::SuiteStart),
        "BOOST_AUTO_TEST_SUITE_END" => Some(MacroRole::SuiteEnd),
        _ => None,
    }
}

/// Returns an argument of a macro call without the quotes of a string literal, or `None`
/// if the call has no such argument or the argument is empty.
fn read_argument(call: &CppMacroCall, index: usize) -> Option<&str> {
    let argument = call.arguments.get(index)?.trim();
    let argument = argument
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(argument);
    (!argument.is_empty()).then_some(argument)
}

/// A step in the sequence of chapters and demonstrations of a test file.
enum TestEvent<'a> {
    /// The start of a chapter.
    ChapterStart {
        /// The name of the chapter.
        name: &'a str,
        /// The macro call that starts the chapter.
        call: &'a CppMacroCall,
        /// Whether the chapter has no macro of its own, as for the tests of a suite in
        /// GoogleTest. Such a chapter has no documentation.
        is_implicit: bool,
    },
    /// The end of the open chapter. For an explicit end, the pair contains the line before
    /// which the chapter code ends and the line after which the next code starts.
    ChapterEnd(Option<(u32, u32)>),
    /// A demonstration.
    Demonstration {
        /// The name of the chapter that contains the demonstration, if any.
        class_name: Option<&'a str>,
        /// The name of the demonstration.
        name: &'a str,
        /// The macro call of the demonstration.
        call: &'a CppMacroCall,
    },
}

/// Returns the blocks that a test case has at its top level, such as `SECTION` blocks.
fn read_direct_sections<'a>(file: &'a CppFile, case: &CppMacroCall) -> Vec<&'a CppMacroCall> {
    let mut sections: Vec<&CppMacroCall> = Vec::new();
    for call in file.macro_calls.iter().filter(|call| {
        call.nested
            && call.line > case.line
            && call.end_line <= case.end_line
            && NESTED_MACROS.contains(&call.name.as_str())
            && read_argument(call, 0).is_some()
    }) {
        // A block inside another block is part of the code of that block.
        if sections
            .last()
            .is_some_and(|previous| call.line <= previous.end_line)
        {
            continue;
        }
        sections.push(call);
    }
    sections
}

/// Returns the chapters and demonstrations of a test file in source order.
fn read_test_events(file: &CppFile) -> Vec<TestEvent<'_>> {
    let mut events = Vec::new();
    // The suite of the open chapter that GoogleTest tests create.
    let mut implicit_suite: Option<&str> = None;
    // The name of the open Boost.Test suite.
    let mut boost_suite: Option<&str> = None;
    for call in file.macro_calls.iter().filter(|call| !call.nested) {
        let Some(role) = read_macro_role(&call.name) else {
            continue;
        };
        match role {
            MacroRole::Case(index) => {
                let Some(name) = read_argument(call, index) else {
                    continue;
                };
                if implicit_suite.take().is_some() {
                    events.push(TestEvent::ChapterEnd(None));
                }
                let sections = read_direct_sections(file, call);
                if sections.is_empty() || boost_suite.is_some() {
                    events.push(TestEvent::Demonstration {
                        class_name: boost_suite,
                        name,
                        call,
                    });
                    continue;
                }
                events.push(TestEvent::ChapterStart {
                    name,
                    call,
                    is_implicit: false,
                });
                for section in sections {
                    if let Some(section_name) = read_argument(section, 0) {
                        events.push(TestEvent::Demonstration {
                            class_name: Some(name),
                            name: section_name,
                            call: section,
                        });
                    }
                }
                events.push(TestEvent::ChapterEnd(Some((call.end_line, call.end_line))));
            }
            MacroRole::SuiteTest => {
                let (Some(suite), Some(name)) = (read_argument(call, 0), read_argument(call, 1))
                else {
                    continue;
                };
                if implicit_suite != Some(suite) {
                    if implicit_suite.is_some() {
                        events.push(TestEvent::ChapterEnd(None));
                    }
                    events.push(TestEvent::ChapterStart {
                        name: suite,
                        call,
                        is_implicit: true,
                    });
                    implicit_suite = Some(suite);
                }
                events.push(TestEvent::Demonstration {
                    class_name: Some(suite),
                    name,
                    call,
                });
            }
            MacroRole::SuiteStart => {
                let Some(name) = read_argument(call, 0) else {
                    continue;
                };
                if implicit_suite.take().is_some() {
                    events.push(TestEvent::ChapterEnd(None));
                }
                events.push(TestEvent::ChapterStart {
                    name,
                    call,
                    is_implicit: false,
                });
                boost_suite = Some(name);
            }
            MacroRole::SuiteEnd => {
                if boost_suite.take().is_some() {
                    events.push(TestEvent::ChapterEnd(Some((call.line, call.end_line))));
                }
            }
        }
    }
    if implicit_suite.is_some() || boost_suite.is_some() {
        events.push(TestEvent::ChapterEnd(None));
    }
    events
}

/// Returns the anchors of the chapters and demonstrations in a test file.
///
/// The anchor of a demonstration in a chapter has the form `chapter.demonstration`.
pub fn collect_demonstration_anchors(file: &CppFile) -> Vec<String> {
    read_test_events(file)
        .iter()
        .filter_map(|event| match event {
            TestEvent::ChapterStart { name, .. } => Some(format_anchor_name(name).into_owned()),
            TestEvent::Demonstration {
                class_name, name, ..
            } => Some(
                format_anchor_name(&match class_name {
                    Some(class_name) => format!("{class_name}.{name}"),
                    None => (*name).to_owned(),
                })
                .into_owned(),
            ),
            TestEvent::ChapterEnd(_) => None,
        })
        .collect()
}

/// Returns the documentation above a macro call as a docstring.
fn read_call_docstring(call: &CppMacroCall) -> Option<Docstring<'_>> {
    Some(Docstring {
        text: call.docs.as_deref()?,
        indentation: 0,
        line: call.docs_line,
        kind: StringKind::Raw,
    })
}

/// Divides a C/C++ test file into code blocks, chapters and demonstrations.
struct CppTestReader<'a, 's> {
    /// The parsed file.
    source: &'a SourceFile,
    /// The scanned file.
    syntax: &'a CppFile,
    /// The file for the rule violations.
    file: ViolationFile,
    /// The sink for the rule violations.
    sink: &'s mut ViolationSink<'a>,
    /// The identifiers in the code blocks outside the demonstrations.
    setup_identifiers: Vec<String>,
}

impl<'a> CppTestReader<'a, '_> {
    /// Returns the byte offset of the start of a line, counted from 1.
    fn find_line_start(&self, line: u32) -> TextSize {
        self.source.offset_at(line as usize, 0)
    }

    /// Returns the byte offset after the end of a line, counted from 1.
    fn find_line_end(&self, line: u32) -> TextSize {
        self.source.line_end(self.find_line_start(line))
    }

    /// Returns the start of a macro call with its documentation, and not before `limit`.
    fn find_call_start(&self, call: &CppMacroCall, limit: TextSize) -> TextSize {
        let line = if call.docs_line > 0 {
            call.docs_line
        } else {
            call.line
        };
        self.find_line_start(line).max(limit)
    }

    /// Returns the identifiers in a byte range.
    fn collect_identifiers(&self, start: TextSize, end: TextSize) -> Vec<String> {
        let ranges = &self.syntax.identifiers;
        let first = ranges.partition_point(|range| range.0 < start.to_u32());
        ranges[first..]
            .iter()
            .take_while(|range| range.0 < end.to_u32())
            .map(|range| self.source.text[range.0 as usize..range.1 as usize].to_owned())
            .collect()
    }

    /// Returns the code between two offsets and adds its identifiers to the setup
    /// identifiers.
    fn read_code(&mut self, start: TextSize, end: TextSize) -> Option<IndentedCode<'a>> {
        let source = self.source;
        let code = read_code_block(source, start, end)?;
        let identifiers = self.collect_identifiers(start, end);
        self.setup_identifiers.extend(identifiers);
        Some(code)
    }

    /// Returns the title and the description from a docstring and reports `PMD004` or `PMD006`.
    fn select_reported_title(
        &mut self,
        docstring: Option<Docstring<'a>>,
        line: u32,
        name: &str,
    ) -> (Title<'a>, Option<Docstring<'a>>) {
        let (title, description) = select_title(docstring);
        if let Title::Generated { reason } = title {
            let rule = match reason {
                GeneratedTitleReason::MissingDocstring => Rule::MissingTestDocs,
                GeneratedTitleReason::NotOneSentence => Rule::GeneratedTitle,
            };
            self.sink.report(
                rule,
                self.file,
                ViolationLocation::Line(line),
                Some(name.to_owned().into()),
            );
        }
        (title, description)
    }

    /// Returns the byte range of the code of a demonstration.
    ///
    /// If the call opens a block on its first line and the block ends on a line that starts
    /// with a closing brace, the range contains the lines between the braces. Otherwise
    /// the range contains all lines of the call.
    fn find_body_range(&self, call: &CppMacroCall) -> (TextSize, TextSize) {
        let first = self.find_line_start(call.line);
        let last = self.find_line_start(call.end_line);
        let first_text =
            &self.source.text[first.to_usize()..self.source.line_end(first).to_usize()];
        let last_text = &self.source.text[last.to_usize()..self.source.line_end(last).to_usize()];
        if call.end_line > call.line
            && first_text.trim_end().ends_with('{')
            && last_text.trim_start().starts_with('}')
        {
            (self.source.line_end(first), last)
        } else {
            (first, self.source.line_end(last))
        }
    }

    /// Creates the demonstration for a macro call.
    fn create_demonstration(
        &mut self,
        class_name: Option<&'a str>,
        name: &'a str,
        call: &'a CppMacroCall,
    ) -> Demonstration<'a> {
        let (title, description) =
            self.select_reported_title(read_call_docstring(call), call.line, name);
        let (start, end) = self.find_body_range(call);
        Demonstration {
            anchor: DemonstrationAnchor {
                class_name,
                function_name: name,
            },
            line: call.line,
            title,
            description,
            body: read_code_block(self.source, start, end),
            statements: &[],
            identifiers: self.collect_identifiers(start, end),
        }
    }

    /// Creates the heading for a chapter.
    fn create_heading(
        &mut self,
        name: &'a str,
        call: &'a CppMacroCall,
        is_implicit: bool,
    ) -> ChapterHeading<'a> {
        let (title, introduction) = if is_implicit {
            (
                Title::Generated {
                    reason: GeneratedTitleReason::MissingDocstring,
                },
                None,
            )
        } else {
            self.select_reported_title(read_call_docstring(call), call.line, name)
        };
        ChapterHeading::TestClass {
            name,
            line: call.line,
            title,
            introduction,
        }
    }
}

/// Creates the demonstrations section for a C/C++ test file and reports `PMD003`, `PMD004`
/// and `PMD006`.
pub fn create_cpp_demonstrations_section<'a>(
    test_file: PosterTestFile<'a>,
    sink: &mut ViolationSink<'a>,
) -> DemonstrationsSection<'a> {
    let source = test_file.source;
    let file = ViolationFile::TestFile {
        test_file: test_file.index,
    };
    // The caller creates the section only for a file that the scanner has read.
    let syntax = source.cpp().expect("The test file is a C/C++ file.");
    let introduction = read_cpp_module_docstring(source);
    if introduction.is_none() {
        let line = syntax.includes.first().map_or(1, |include| include.line);
        sink.report(
            Rule::MissingTestModuleDocs,
            file,
            ViolationLocation::Line(line),
            None,
        );
    }
    for directive in &syntax.using_namespaces {
        sink.report(
            Rule::GlobTestImport,
            file,
            ViolationLocation::Line(directive.line),
            None,
        );
    }
    let mut reader = CppTestReader {
        source,
        syntax,
        file,
        sink,
        setup_identifiers: Vec::new(),
    };
    // The code starts after the documentation at the start of the file and after the
    // includes, which are not code that the poster shows.
    let preamble_line = syntax
        .includes
        .last()
        .map_or(0, |include| include.line)
        .max(syntax.module_docs_end_line);
    let mut position = if preamble_line == 0 {
        TextSize::new(0)
    } else {
        reader.find_line_end(preamble_line)
    };
    let mut items = Vec::new();
    // The chapter under construction. It has no heading if the demonstrations are not in a
    // chapter that a macro opens.
    let mut open_chapter: Option<Chapter<'a>> = None;
    for event in read_test_events(syntax) {
        match event {
            TestEvent::ChapterStart {
                name,
                call,
                is_implicit,
            } => {
                items.extend(open_chapter.take().map(TestFileItem::Chapter));
                let start = reader.find_call_start(call, position);
                items.extend(reader.read_code(position, start).map(TestFileItem::Code));
                let heading = reader.create_heading(name, call, is_implicit);
                open_chapter = Some(Chapter {
                    heading,
                    items: Vec::new(),
                });
                position = if is_implicit {
                    start
                } else {
                    reader.find_line_end(call.line)
                };
            }
            TestEvent::Demonstration {
                class_name,
                name,
                call,
            } => {
                let start = reader.find_call_start(call, position);
                let code = reader.read_code(position, start);
                let chapter = match &mut open_chapter {
                    Some(chapter) => {
                        chapter.items.extend(code.map(ChapterItem::Code));
                        chapter
                    }
                    None => {
                        items.extend(code.map(TestFileItem::Code));
                        open_chapter.insert(Chapter {
                            heading: ChapterHeading::Untitled,
                            items: Vec::new(),
                        })
                    }
                };
                chapter.items.push(ChapterItem::Demonstration(
                    reader.create_demonstration(class_name, name, call),
                ));
                position = reader.find_line_end(call.end_line);
            }
            TestEvent::ChapterEnd(lines) => {
                let finished = open_chapter.take().map(|mut chapter| {
                    if let Some((code_end_line, resume_line)) = lines {
                        let end = reader.find_line_start(code_end_line);
                        chapter
                            .items
                            .extend(reader.read_code(position, end).map(ChapterItem::Code));
                        position = reader.find_line_end(resume_line);
                    }
                    chapter
                });
                items.extend(finished.map(TestFileItem::Chapter));
            }
        }
    }
    items.extend(open_chapter.take().map(TestFileItem::Chapter));
    let end = TextSize::new(u32::try_from(source.text.len()).unwrap_or(u32::MAX));
    items.extend(reader.read_code(position, end).map(TestFileItem::Code));
    let chapter_count = items
        .iter()
        .filter(|item| matches!(item, TestFileItem::Chapter(_)))
        .count();
    let numbering = match chapter_count {
        0 => return DemonstrationsSection::NoTests,
        1 => Numbering::SingleChapter,
        _ => Numbering::MultipleChapters,
    };
    DemonstrationsSection::TestFile {
        introduction,
        numbering,
        items,
        setup_statements: Vec::new(),
        setup_identifiers: reader.setup_identifiers,
    }
}

#[cfg(test)]
mod tests {
    //! Tests for the test macros of C/C++ test files.

    use super::{collect_demonstration_anchors, create_cpp_demonstrations_section};
    use crate::cpp_syntax::scan_cpp;
    use crate::poster_model::{DemonstrationsSection, PosterTestFile};
    use crate::project_testing::{load_memory_project, render_markdown_poster};
    use crate::rules::Rule;
    use crate::settings::RuleLevels;
    use crate::violations::ViolationSink;

    /// The header that the test files include.
    const HEADER: &str = "/// Parses text.\n\n/// Parses `text`.\nint parse(const char* text);\n";

    /// Returns the anchors in a test file.
    fn list_anchors(text: &str) -> Vec<String> {
        collect_demonstration_anchors(&scan_cpp(text))
    }

    /// Returns the poster for `HEADER` with a test file, and the reported rules.
    fn render_poster(tests: &str) -> (String, Vec<Rule>) {
        let (markdown, violations) = render_markdown_poster(
            &[
                ("presmod.toml", "[cpp]\npackage = \"demo\"\n"),
                ("src/parser.h", HEADER),
                ("tests/test_parser.cc", tests),
            ],
            "demo.parser",
        );
        (
            markdown,
            violations.into_iter().map(|(rule, _)| rule).collect(),
        )
    }

    /// The function `create_cpp_demonstrations_section` creates a demonstration for each
    /// `TEST_CASE`, with the comment above the macro as its title.
    #[test]
    fn a_test_case_is_a_demonstration() {
        let (markdown, rules) = render_poster(
            "/// Demonstrations.\n\n#include \"parser.h\"\n\nint helper() { return 1; }\n\n/// Parses a word.\nTEST_CASE(\"words\") {\n    parse(\"a\");\n}\n",
        );
        assert!(
            markdown.contains("### 1. Parses a word {#words}"),
            "{markdown}"
        );
        assert!(markdown.contains("```cpp\nint helper() { return 1; }\n```"));
        assert!(markdown.contains("```cpp\nparse(\"a\");\n```"));
        assert!(!rules.contains(&Rule::MissingTestDocs), "{rules:?}");
    }

    /// A test case with `SECTION` blocks is a chapter, and a block inside another block is
    /// part of the code of the outer block.
    #[test]
    fn sections_are_demonstrations_in_a_chapter() {
        let tests = "/// Demonstrations.\n\n/// Sections.\nTEST_CASE(\"sections\") {\n    int x = 1;\n    /// First.\n    SECTION(\"one\") {\n        SECTION(\"inner\") { parse(\"b\"); }\n    }\n    SECTION(\"two\") { parse(\"c\"); }\n    SECTION() { parse(\"d\"); }\n}\n";
        let (markdown, _) = render_poster(tests);
        assert!(markdown.contains("### Sections {#sections}"), "{markdown}");
        assert!(markdown.contains("#### 1. First {#sections.one}"));
        assert!(markdown.contains("#### 2. Two {#sections.two}"));
        assert!(markdown.contains("```cpp\nint x = 1;\n```"));
        assert!(markdown.contains("SECTION(\"inner\") { parse(\"b\"); }"));
        assert_eq!(
            list_anchors(tests),
            ["sections", "sections.one", "sections.two"]
        );
    }

    /// The tests of GoogleTest form one chapter for each suite, and a test case ends the
    /// chapter of a suite.
    #[test]
    fn google_tests_form_a_chapter_for_each_suite() {
        let tests = "TEST(Suite, Alpha) {\n    parse(\"d\");\n}\nTEST(Suite, Beta) {\n    parse(\"e\");\n}\nTEST_F(Other, Gamma) {\n    parse(\"f\");\n}\nTEST_CASE(\"after suite\") {\n    parse(\"g\");\n}\n";
        let (markdown, rules) = render_poster(tests);
        assert!(markdown.contains("### 1. Suite {#Suite}"), "{markdown}");
        assert!(markdown.contains("#### 1.2. Beta {#Suite.Beta}"));
        assert!(markdown.contains("### 2. Other {#Other}"));
        assert!(markdown.contains("### 3.1. After suite {#after-suite}"));
        assert!(rules.contains(&Rule::MissingTestDocs));
        assert_eq!(
            list_anchors(tests),
            [
                "Suite",
                "Suite.Alpha",
                "Suite.Beta",
                "Other",
                "Other.Gamma",
                "after-suite"
            ]
        );
    }

    /// A Boost.Test suite is a chapter, and a case in the suite is a demonstration even if
    /// it has `SECTION` blocks.
    #[test]
    fn boost_suites_surround_a_chapter() {
        let tests = "/// Demonstrations.\n\n/// The suite.\nBOOST_AUTO_TEST_SUITE(Boost)\n\n/// Delta.\nBOOST_AUTO_TEST_CASE(delta) {\n    SECTION(\"s\") { parse(\"g\"); }\n}\n\nint after_case = 0;\n\nBOOST_AUTO_TEST_SUITE_END()\n\nint after_suite = 1;\nBOOST_AUTO_TEST_SUITE_END()\nTEST(Suite, Epsilon) {\n    parse(\"h\");\n}\nBOOST_AUTO_TEST_SUITE(Second)\nBOOST_AUTO_TEST_SUITE()\n";
        let (markdown, _) = render_poster(tests);
        assert!(markdown.contains("### 1. The suite {#Boost}"), "{markdown}");
        assert!(markdown.contains("#### 1.1. Delta {#Boost.delta}"));
        assert!(markdown.contains("int after_case = 0;"));
        assert!(markdown.contains("int after_suite = 1;"));
        assert!(markdown.contains("{#Suite.Epsilon}"));
        assert!(markdown.contains("{#Second}"));
        assert_eq!(
            list_anchors(tests),
            ["Boost", "Boost.delta", "Suite", "Suite.Epsilon", "Second"]
        );
    }

    /// A test case that a `BOOST_AUTO_TEST_SUITE` follows closes the chapter of a suite.
    #[test]
    fn a_boost_suite_ends_the_chapter_of_a_google_suite() {
        let tests = "TEST(Suite, Alpha) {\n    parse(\"d\");\n}\nBOOST_AUTO_TEST_SUITE(Boost)\nBOOST_AUTO_TEST_SUITE_END()\n";
        assert_eq!(list_anchors(tests), ["Suite", "Suite.Alpha", "Boost"]);
    }

    /// `TEST_CASE_METHOD` takes the name from the second argument, and a macro without a
    /// usable name is not a test.
    #[test]
    fn macros_without_a_name_are_not_tests() {
        let tests = "TEST_CASE_METHOD(Fixture, \"method\") {\n    parse(\"a\");\n}\nTEST_CASE() {\n}\nTEST_CASE(\"\") {\n}\nTEST(Suite) {\n}\nTEST(, Name) {\n}\nBOOST_AUTO_TEST_SUITE()\nSOMETHING_ELSE(\"x\") {\n}\n";
        assert_eq!(list_anchors(tests), ["method"]);
    }

    /// A file without a test macro has no tests, and a missing introduction is reported at
    /// the first include or at the first line.
    #[test]
    fn a_file_without_tests_has_no_demonstrations() {
        let (markdown, rules) =
            render_poster("#include \"parser.h\"\nint helper() { return 1; }\n");
        assert!(!markdown.contains("#### "), "{markdown}");
        assert!(rules.contains(&Rule::MissingTestModuleDocs), "{rules:?}");
        let (_, rules) = render_poster("int helper() { return 1; }\n");
        assert!(rules.contains(&Rule::MissingTestModuleDocs), "{rules:?}");
    }

    /// A `using namespace` directive in a test file is reported.
    #[test]
    fn a_using_directive_is_a_glob_import() {
        let (_, rules) = render_poster(
            "/// Demonstrations.\n\nusing namespace std;\n\n/// Words.\nTEST_CASE(\"words\") {\n    parse(\"a\");\n}\n",
        );
        assert!(rules.contains(&Rule::GlobTestImport), "{rules:?}");
    }

    /// A comment with more than one sentence above a macro is a generated title.
    #[test]
    fn a_title_with_two_sentences_is_reported() {
        let (_, rules) = render_poster(
            "/// Demonstrations.\n\n/// First. Second.\nTEST_CASE(\"words\") {\n    parse(\"a\");\n}\n",
        );
        assert!(rules.contains(&Rule::GeneratedTitle), "{rules:?}");
    }

    /// The function takes a section without a block body as the lines of the call.
    #[test]
    fn a_call_without_a_block_shows_all_its_lines() {
        let (markdown, _) = render_poster(
            "/// Demonstrations.\n\n/// Words.\nTEST_CASE(\"words\",\n          \"[tag]\")\n{\n    parse(\"a\");\n}\n",
        );
        assert!(markdown.contains("TEST_CASE(\"words\","), "{markdown}");
    }

    /// The function `create_cpp_demonstrations_section` returns `NoTests` for a file without
    /// a chapter.
    #[test]
    fn a_file_without_a_chapter_has_no_tests_section() {
        let project = load_memory_project(&[
            ("presmod.toml", "[cpp]\npackage = \"demo\"\n"),
            ("src/parser.h", HEADER),
            ("tests/test_parser.cc", "int helper() { return 1; }\n"),
        ]);
        let module = project.index.find_module("demo.parser").unwrap();
        let test_index = project.index.test_file(module).unwrap();
        let test_file = PosterTestFile {
            index: test_index,
            source: project.test_source(test_index).unwrap(),
        };
        let levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        let mut sink = ViolationSink::new(levels, levels);
        let section = create_cpp_demonstrations_section(test_file, &mut sink);
        assert!(matches!(section, DemonstrationsSection::NoTests));
    }
}
