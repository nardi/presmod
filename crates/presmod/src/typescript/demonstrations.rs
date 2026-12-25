//! Contains `create_typescript_demonstrations_section`, which divides a test file into
//! code blocks, chapters and demonstrations, and `collect_demonstration_anchors`, which
//! lists the anchors of the demonstrations.
//!
//! A `describe` call is a chapter, and a `test` or `it` call is a demonstration. The title
//! of a test is the comment above the call, or else the string in the call.

use ruff_text_size::TextSize;

use crate::code_blocks::read_code_block;
use crate::js_syntax::{JsFile, JsTestCall, JsTestKind};
use crate::poster_model::{
    Chapter, ChapterHeading, ChapterItem, Demonstration, DemonstrationAnchor,
    DemonstrationsSection, IndentedCode, Numbering, PosterTestFile, TestFileItem,
    format_anchor_name,
};
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::titles::{GeneratedTitleReason, Title, select_title};
use crate::typescript::interface::{create_docstring, read_typescript_module_docstring};
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// Returns the demonstrations in a chapter, including those in nested chapters.
fn list_tests(chapter: &JsTestCall) -> Vec<&JsTestCall> {
    chapter
        .children
        .iter()
        .flat_map(|child| match child.kind {
            JsTestKind::Test => vec![child],
            JsTestKind::Chapter => list_tests(child),
        })
        .collect()
}

/// Returns the anchors of the chapters and demonstrations in a test file.
///
/// The anchor of a demonstration in a chapter has the form `chapter.demonstration`.
pub fn collect_demonstration_anchors(file: &JsFile) -> Vec<String> {
    let mut anchors = Vec::new();
    for call in &file.tests {
        match call.kind {
            JsTestKind::Test => anchors.push(format_anchor_name(&call.name).into_owned()),
            JsTestKind::Chapter => {
                anchors.push(format_anchor_name(&call.name).into_owned());
                anchors.extend(list_tests(call).iter().map(|test| {
                    format_anchor_name(&format!("{}.{}", call.name, test.name)).into_owned()
                }));
            }
        }
    }
    anchors
}

/// Divides a test file into code blocks, chapters and demonstrations.
struct TypeScriptTestReader<'a, 's> {
    /// The parsed file.
    source: &'a SourceFile,
    /// The facts from the syntax tree.
    syntax: &'a JsFile,
    /// The file for the rule violations.
    file: ViolationFile,
    /// The sink for the rule violations.
    sink: &'s mut ViolationSink<'a>,
    /// The identifiers in the code blocks outside the demonstrations.
    setup_identifiers: Vec<String>,
}

impl<'a> TypeScriptTestReader<'a, '_> {
    /// Returns the byte offset of the start of a line, counted from 1.
    fn find_line_start(&self, line: u32) -> TextSize {
        self.source.offset_at(line as usize, 0)
    }

    /// Returns the byte offset after the end of a line, counted from 1.
    fn find_line_end(&self, line: u32) -> TextSize {
        self.source.line_end(self.find_line_start(line))
    }

    /// Returns the start of a test call with its comment, and not before `limit`.
    fn find_call_start(&self, call: &JsTestCall, limit: TextSize) -> TextSize {
        let line = call.docs.as_ref().map_or(call.line, |docs| docs.line);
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

    /// Returns the title and the description of a call, and reports `PMD004` or `PMD006`.
    fn select_reported_title(
        &mut self,
        call: &'a JsTestCall,
    ) -> (Title<'a>, Option<crate::docstrings::Docstring<'a>>) {
        let (title, description) = match (&call.docs, &call.title) {
            (None, Some(title)) => (Title::Docstring(title), None),
            (docs, _) => select_title(docs.as_ref().map(create_docstring)),
        };
        if let Title::Generated { reason } = title {
            let rule = match reason {
                GeneratedTitleReason::MissingDocstring => Rule::MissingTestDocs,
                GeneratedTitleReason::NotOneSentence => Rule::GeneratedTitle,
            };
            self.sink.report(
                rule,
                self.file,
                ViolationLocation::Line(call.line),
                Some(call.name.as_str().into()),
            );
        }
        (title, description)
    }

    /// Creates the demonstration for a test call.
    fn create_demonstration(
        &mut self,
        class_name: Option<&'a str>,
        call: &'a JsTestCall,
    ) -> Demonstration<'a> {
        let (title, description) = self.select_reported_title(call);
        let (start, end) = match call.body {
            Some((start, end)) => (TextSize::new(start), TextSize::new(end)),
            None => (
                self.find_line_start(call.line),
                self.find_line_end(call.end_line),
            ),
        };
        Demonstration {
            anchor: DemonstrationAnchor {
                class_name,
                function_name: &call.name,
            },
            line: call.line,
            title,
            description,
            body: read_code_block(self.source, start, end),
            statements: &[],
            identifiers: self.collect_identifiers(start, end),
        }
    }

    /// Adds the demonstration for `call` to `items`, after the code before the call.
    fn add_demonstration(
        &mut self,
        items: &mut Vec<ChapterItem<'a>>,
        class_name: Option<&'a str>,
        call: &'a JsTestCall,
        position: &mut TextSize,
    ) {
        let start = self.find_call_start(call, *position);
        items.extend(self.read_code(*position, start).map(ChapterItem::Code));
        items.push(ChapterItem::Demonstration(
            self.create_demonstration(class_name, call),
        ));
        *position = self.find_line_end(call.end_line);
    }

    /// Creates the chapter for a `describe` call. A nested chapter is reported, and its
    /// demonstrations are part of the outer chapter.
    fn create_chapter(&mut self, call: &'a JsTestCall, position: &mut TextSize) -> Chapter<'a> {
        let (title, introduction) = self.select_reported_title(call);
        for child in &call.children {
            if child.kind == JsTestKind::Chapter {
                self.sink.report(
                    Rule::NestedChapter,
                    self.file,
                    ViolationLocation::Line(child.line),
                    Some(child.name.as_str().into()),
                );
            }
        }
        let mut items = Vec::new();
        if let Some((body_start, _)) = call.body {
            *position = TextSize::new(body_start);
        }
        for test in list_tests(call) {
            self.add_demonstration(&mut items, Some(&call.name), test, position);
        }
        if let Some((_, body_end)) = call.body {
            let end = TextSize::new(body_end);
            items.extend(self.read_code(*position, end).map(ChapterItem::Code));
        }
        *position = self.find_line_end(call.end_line);
        Chapter {
            heading: ChapterHeading::TestClass {
                name: &call.name,
                line: call.line,
                title,
                introduction,
            },
            items,
        }
    }
}

/// Creates the demonstrations section for a test file and reports `PMD003`, `PMD004`,
/// `PMD006` and `PMT005`.
pub fn create_typescript_demonstrations_section<'a>(
    test_file: PosterTestFile<'a>,
    sink: &mut ViolationSink<'a>,
) -> DemonstrationsSection<'a> {
    let source = test_file.source;
    let file = ViolationFile::TestFile {
        test_file: test_file.index,
    };
    // The caller creates the section only for a file that the parser has read.
    let syntax = source
        .typescript()
        .expect("The test file is a JavaScript/TypeScript file.");
    let introduction = read_typescript_module_docstring(source);
    if introduction.is_none() {
        sink.report(
            Rule::MissingTestModuleDocs,
            file,
            ViolationLocation::Line(1),
            None,
        );
    }
    let mut reader = TypeScriptTestReader {
        source,
        syntax,
        file,
        sink,
        setup_identifiers: Vec::new(),
    };
    // The code starts after the documentation and the imports at the start of the file,
    // which are not code that the poster shows.
    let mut position = match syntax.preamble_end_line {
        0 => TextSize::new(0),
        line => reader.find_line_end(line),
    };
    let mut items = Vec::new();
    // The tests outside a `describe` call, which form a chapter without a heading.
    let mut untitled: Vec<ChapterItem<'a>> = Vec::new();
    let close = |items: &mut Vec<TestFileItem<'a>>, untitled: &mut Vec<ChapterItem<'a>>| {
        if !untitled.is_empty() {
            items.push(TestFileItem::Chapter(Chapter {
                heading: ChapterHeading::Untitled,
                items: std::mem::take(untitled),
            }));
        }
    };
    for call in &syntax.tests {
        match call.kind {
            JsTestKind::Test => {
                if untitled.is_empty() {
                    let start = reader.find_call_start(call, position);
                    items.extend(reader.read_code(position, start).map(TestFileItem::Code));
                    position = start;
                }
                reader.add_demonstration(&mut untitled, None, call, &mut position);
            }
            JsTestKind::Chapter => {
                close(&mut items, &mut untitled);
                let start = reader.find_call_start(call, position);
                items.extend(reader.read_code(position, start).map(TestFileItem::Code));
                position = start;
                items.push(TestFileItem::Chapter(
                    reader.create_chapter(call, &mut position),
                ));
            }
        }
    }
    close(&mut items, &mut untitled);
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
    //! Tests for the chapters and demonstrations of JavaScript and TypeScript test files.

    use super::{collect_demonstration_anchors, create_typescript_demonstrations_section};
    use crate::js_syntax::parse_js;
    use crate::poster_model::{DemonstrationsSection, Numbering, PosterTestFile};
    use crate::project::Project;
    use crate::project_testing::{load_memory_project, render_markdown_poster};
    use crate::rules::Rule;
    use crate::violations::ViolationSink;

    /// The project file that selects TypeScript with the package `demo`.
    const PROJECT: (&str, &str) = ("presmod.toml", "[typescript]\npackage = \"demo\"\n");

    /// The source module that the test files check.
    const MODULE: (&str, &str) = (
        "src/a.ts",
        "/** Shapes. */\n\n/** Draws. */\nexport function draw() {}\n",
    );

    /// Returns the project with the test file `src/a.test.ts` that has the content `tests`.
    fn load_project_with_tests(tests: &str) -> Project {
        load_memory_project(&[PROJECT, MODULE, ("src/a.test.ts", tests)])
    }

    /// Returns the markdown poster of `demo.a` and its rules for the test file `tests`.
    fn render_tests(tests: &str) -> (String, Vec<Rule>) {
        let (markdown, violations) =
            render_markdown_poster(&[PROJECT, MODULE, ("src/a.test.ts", tests)], "demo.a");
        (
            markdown,
            violations.into_iter().map(|(rule, _)| rule).collect(),
        )
    }

    /// Returns the demonstrations section of the test file `path` and its rules.
    fn create_section<'a>(
        project: &'a Project,
        path: &str,
    ) -> (DemonstrationsSection<'a>, Vec<Rule>) {
        let index = project.index.layout.find_test_file_path(path).unwrap();
        let source = project.test_source(index).unwrap();
        let levels = project.settings.lint.levels_for(path).unwrap();
        let mut sink = ViolationSink::new(levels, levels);
        let section =
            create_typescript_demonstrations_section(PosterTestFile { index, source }, &mut sink);
        let rules = sink
            .violations
            .iter()
            .map(|violation| violation.rule)
            .collect();
        (section, rules)
    }

    /// Returns the setup identifiers of a demonstrations section, or none for a section without tests.
    fn list_setup_identifiers(section: &DemonstrationsSection<'_>) -> Vec<String> {
        let mut identifiers = Vec::new();
        if let DemonstrationsSection::TestFile {
            setup_identifiers, ..
        } = section
        {
            identifiers = setup_identifiers.clone();
        }
        identifiers
    }

    /// A `describe` call is a chapter, and a `test` call in it is a demonstration with its comment as title.
    #[test]
    fn a_describe_call_is_a_chapter_with_its_tests() {
        let (markdown, rules) = render_tests(
            r#"/** Tests for `draw`. */

import { draw } from "./a";

/** Draws shapes. */
describe("drawing", () => {
    /** Draws a circle. */
    test("circle", () => {
        draw();
    });

    const extra = 1;
});
"#,
        );
        assert!(markdown.contains("{#drawing}"), "{markdown}");
        assert!(
            markdown.contains("Draws a circle {#drawing.circle}"),
            "{markdown}"
        );
        assert!(markdown.contains("const extra = 1;"), "{markdown}");
        assert!(!markdown.contains("import { draw }"), "{markdown}");
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// A test outside a `describe` call is in a chapter without a heading.
    #[test]
    fn a_test_outside_a_chapter_has_no_heading() {
        let tests = r#"/** Tests. */

/** Draws a square. */
test("square", () => {
    draw();
});
"#;
        let (markdown, rules) = render_tests(tests);
        assert!(markdown.contains("Draws a square {#square}"), "{markdown}");
        assert!(rules.is_empty(), "{rules:?}");
        let project = load_project_with_tests(tests);
        let (section, _) = create_section(&project, "src/a.test.ts");
        assert!(matches!(
            section,
            DemonstrationsSection::TestFile {
                numbering: Numbering::SingleChapter,
                ..
            }
        ));
    }

    /// A test without a comment takes its title from the string in the call.
    #[test]
    fn a_test_without_a_comment_takes_the_string_as_title() {
        let (markdown, rules) = render_tests(
            r#"/** Tests. */

test("the circle", () => {
    draw();
});
"#,
        );
        assert!(markdown.contains("the circle {#the-circle}"), "{markdown}");
        assert!(!rules.contains(&Rule::MissingTestDocs), "{rules:?}");
    }

    /// A test with no comment and no string title reports `PMD004` and has a generated title.
    #[test]
    fn a_test_without_a_title_reports_missing_test_docs() {
        let (_, rules) = render_tests(
            r#"/** Tests. */

test(() => {
    draw();
});
"#,
        );
        assert!(rules.contains(&Rule::MissingTestDocs), "{rules:?}");
    }

    /// A comment with two sentences in the first paragraph reports `PMD006` and has a generated title.
    #[test]
    fn a_title_with_two_sentences_reports_generated_title() {
        let (_, rules) = render_tests(
            r#"/** Tests. */

/** Draws a circle. It is round. */
test("circle", () => {
    draw();
});
"#,
        );
        assert!(rules.contains(&Rule::GeneratedTitle), "{rules:?}");
    }

    /// A test with no braces around its body has the line of the call as its code.
    #[test]
    fn a_test_without_a_block_body_shows_its_call() {
        let (markdown, _) = render_tests(
            r#"/** Tests. */

/** Draws a line. */
test("line", () => draw());
"#,
        );
        assert!(markdown.contains("draw()"), "{markdown}");
    }

    /// A `describe` call in a `describe` call reports `PMD003`, and its tests belong to the outer chapter.
    #[test]
    fn a_nested_chapter_reports_nested_chapter() {
        let tests = r#"/** Tests. */

describe("outer", () => {
    test("one", () => {
        draw();
    });

    describe("inner", () => {
        test("two", () => {
            draw();
        });
    });
});
"#;
        let (_, rules) = render_tests(tests);
        assert!(rules.contains(&Rule::NestedChapter), "{rules:?}");
        let file = parse_js("src/a.test.ts", tests);
        assert_eq!(
            collect_demonstration_anchors(&file),
            ["outer", "outer.one", "outer.two"]
        );
    }

    /// The anchors of a test file are the tests and the chapters, with the chapter before its tests.
    #[test]
    fn the_anchors_of_a_test_file_list_chapters_and_tests() {
        let file = parse_js(
            "src/a.test.ts",
            "test(\"solo\", () => {});\ndescribe(\"group\", () => {\n    test(\"a circle\", () => {});\n});\n",
        );
        assert_eq!(
            collect_demonstration_anchors(&file),
            ["solo", "group", "group.a-circle"]
        );
    }

    /// The code between the tests is in the section, and the imports at the start are not.
    #[test]
    fn the_code_between_tests_is_in_the_section() {
        let (markdown, rules) = render_tests(
            r#"/** Tests. */

import { draw } from "./a";

const shared = draw;

/** Draws. */
test("draws", () => {
    shared();
});
"#,
        );
        assert!(markdown.contains("const shared = draw;"), "{markdown}");
        assert!(!markdown.contains("import { draw }"), "{markdown}");
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// A test file without a module comment reports `PMT005`.
    #[test]
    fn a_test_file_without_a_module_comment_reports_missing_module_docs() {
        let project = load_project_with_tests("test(\"draws\", () => {});\n");
        let (_, rules) = create_section(&project, "src/a.test.ts");
        assert!(rules.contains(&Rule::MissingTestModuleDocs), "{rules:?}");
    }

    /// A test file without a test call has no demonstrations section.
    #[test]
    fn a_test_file_without_tests_has_no_section() {
        let project = load_project_with_tests("/** Tests. */\n\nconst value = 1;\n");
        let (section, rules) = create_section(&project, "src/a.test.ts");
        assert!(matches!(section, DemonstrationsSection::NoTests));
        assert!(list_setup_identifiers(&section).is_empty());
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// Two chapters in a test file give the chapters a numbering.
    #[test]
    fn two_chapters_have_multiple_chapter_numbering() {
        let project = load_project_with_tests(
            "/** Tests. */\n\ndescribe(\"one\", () => {\n    test(\"a\", () => {});\n});\n\ndescribe(\"two\", () => {\n    test(\"b\", () => {});\n});\n",
        );
        let (section, _) = create_section(&project, "src/a.test.ts");
        assert!(matches!(
            section,
            DemonstrationsSection::TestFile {
                numbering: Numbering::MultipleChapters,
                ..
            }
        ));
    }

    /// Identifiers in code outside the tests are the setup identifiers of the section.
    #[test]
    fn identifiers_outside_the_tests_are_setup_identifiers() {
        let project = load_project_with_tests(
            "/** Tests. */\n\nconst setup = makeFixture();\n\ntest(\"draws\", () => {\n    draw();\n});\n",
        );
        let (section, _) = create_section(&project, "src/a.test.ts");
        assert!(list_setup_identifiers(&section).contains(&"makeFixture".to_owned()));
    }

    /// A test file whose code starts at the top of the file has its code from the first line.
    #[test]
    fn a_test_file_without_a_preamble_starts_its_code_at_the_top() {
        let project = load_project_with_tests("helper();\n\ntest(\"draws\", () => {});\n");
        let (section, rules) = create_section(&project, "src/a.test.ts");
        assert!(matches!(section, DemonstrationsSection::TestFile { .. }));
        assert!(rules.contains(&Rule::MissingTestModuleDocs), "{rules:?}");
    }

    /// Two `test` calls outside a `describe` call share one chapter without a heading.
    #[test]
    fn consecutive_tests_outside_a_chapter_share_a_chapter() {
        let project = load_project_with_tests(
            "/** Tests. */\n\n/** Draws a square. */\ntest(\"square\", () => {\n    draw();\n});\n\n/** Draws a line. */\ntest(\"line\", () => {\n    draw();\n});\n",
        );
        let (section, _) = create_section(&project, "src/a.test.ts");
        assert!(matches!(
            section,
            DemonstrationsSection::TestFile {
                numbering: Numbering::SingleChapter,
                ..
            }
        ));
        let (markdown, _) = render_tests(
            "/** Tests. */\n\n/** Draws a square. */\ntest(\"square\", () => {\n    draw();\n});\n\n/** Draws a line. */\ntest(\"line\", () => {\n    draw();\n});\n",
        );
        assert!(markdown.contains("Draws a square {#square}"), "{markdown}");
        assert!(markdown.contains("Draws a line {#line}"), "{markdown}");
    }

    /// A `describe` call with a callback that has no braces is a chapter without a body.
    #[test]
    fn a_chapter_with_an_expression_callback_has_no_body() {
        let (markdown, rules) = render_tests(
            "/** Tests. */\n\n/** Checks. */\ndescribe(\"checks\", () => check());\n\n/** Draws. */\ntest(\"draws\", () => {\n    draw();\n});\n",
        );
        assert!(markdown.contains("{#checks}"), "{markdown}");
        assert!(rules.is_empty(), "{rules:?}");
    }
}
