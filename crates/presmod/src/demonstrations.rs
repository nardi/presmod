//! Contains `create_demonstrations_section`, which divides a test file into code blocks,
//! chapters and demonstrations, and `find_demonstrated_names`, which finds the
//! definitions that each demonstration refers to.
//!
//! The demonstrations section shows the whole test file in source order. A test item
//! owns its decorators and the comment lines directly above it, so these lines are not
//! part of a code block. Every other line between the test items is part of a code block.

use std::collections::HashMap;

use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_text_size::{Ranged, TextLen, TextSize};

use crate::checks::{ViolationFile, ViolationLocation, ViolationSink};
use crate::definition_order::report_late_definitions;
use crate::docstrings::{read_body_docstring, string_statement};
use crate::imports::{ImportBinding, ImportSummary};
use crate::index::{ModuleId, NameTarget, ProjectIndex, is_test_class_name, is_test_function_name};
use crate::posters::{
    Chapter, ChapterHeading, ChapterItem, Demonstration, DemonstrationAnchor,
    DemonstrationsSection, IndentedCode, Numbering, PosterTestFile, TestFileItem,
};
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::titles::{GeneratedTitleReason, Title, select_title};

/// A statement in a test file or a test class, by its role on the poster.
enum TestStatement<'a> {
    /// A test function.
    Function(&'a StmtFunctionDef),
    /// A test class.
    Class(&'a StmtClassDef),
    /// A statement that is part of a code block.
    Code,
}

/// Returns the role of a statement on the poster.
fn classify_statement(statement: &Stmt) -> TestStatement<'_> {
    match statement {
        Stmt::FunctionDef(function) if is_test_function_name(function.name.as_str()) => {
            TestStatement::Function(function)
        }
        Stmt::ClassDef(class) if is_test_class_name(class.name.as_str()) => {
            TestStatement::Class(class)
        }
        _ => TestStatement::Code,
    }
}

/// Returns the number of whitespace characters at the start of a line.
fn measure_line_indentation(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Divides one test file into code blocks, chapters and demonstrations.
struct TestFileReader<'a, 's> {
    /// The parsed test file.
    source: &'a SourceFile,
    /// The file for the rule violations.
    file: ViolationFile,
    /// The sink for the rule violations.
    sink: &'s mut ViolationSink<'a>,
}

impl<'a> TestFileReader<'a, '_> {
    /// Returns the code between two offsets, without the blank lines at the start and the
    /// whitespace at the end, or `None` if it contains only whitespace.
    fn read_code(&self, start: TextSize, end: TextSize) -> Option<IndentedCode<'a>> {
        if start >= end {
            return None;
        }
        let text = &self.source.text[start.to_usize()..end.to_usize()];
        let content = text.trim();
        if content.is_empty() {
            return None;
        }
        // The code starts at the start of its first line that is not blank.
        let leading = &text[..text.len() - text.trim_start().len()];
        let first_line_start = leading.rfind('\n').map_or(0, |index| index + 1);
        let text = text[first_line_start..].trim_end();
        let indentation = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(measure_line_indentation)
            .min()
            .unwrap_or(0);
        Some(IndentedCode {
            text,
            indentation: u16::try_from(indentation).unwrap_or(u16::MAX),
        })
    }

    /// Returns the start of the first line that belongs to a test item: its first
    /// decorator, or a comment line directly above it. The result is not before `limit`.
    fn find_item_start(&self, statement: &impl Ranged, limit: TextSize) -> TextSize {
        let mut start = self.source.line_start(statement.range().start());
        while start > limit {
            // A comment line starts after the end of the previous statement, so the loop
            // does not move before `limit`.
            let previous_start = self.source.line_start(start - TextSize::new(1));
            let previous_line = &self.source.text[previous_start.to_usize()..start.to_usize()];
            if !previous_line.trim_start().starts_with('#') {
                break;
            }
            start = previous_start;
        }
        start
    }

    /// Returns the offset after the line on which a statement ends.
    fn find_item_end(&self, statement: &impl Ranged) -> TextSize {
        self.source.line_end(statement.range().end())
    }

    /// Returns the title and the description from a docstring and reports `PM009` or `PM010`.
    fn select_reported_title(
        &mut self,
        body: &'a [Stmt],
        line: u32,
        name: &'a str,
    ) -> (Title<'a>, Option<crate::docstrings::Docstring<'a>>) {
        let (title, description) = select_title(read_body_docstring(self.source, body));
        if let Title::Generated { reason } = title {
            let rule = match reason {
                GeneratedTitleReason::MissingDocstring => Rule::MissingTestDocstring,
                GeneratedTitleReason::NotOneSentence => Rule::GeneratedTitle,
            };
            self.sink.report(
                rule,
                self.file,
                ViolationLocation::Line(line),
                Some(name.into()),
            );
        }
        (title, description)
    }

    /// Creates the demonstration for a test function.
    fn create_demonstration(
        &mut self,
        function: &'a StmtFunctionDef,
        class_name: Option<&'a str>,
    ) -> Demonstration<'a> {
        let name = function.name.as_str();
        let line = self.source.line_number(function.name.range().start());
        let (title, description) = self.select_reported_title(&function.body, line, name);
        let has_docstring = function.body.first().and_then(string_statement).is_some();
        let statements = if has_docstring {
            &function.body[1..]
        } else {
            &function.body[..]
        };
        let body = match (statements.first(), statements.last()) {
            (Some(first), Some(last)) => {
                let def_line = self.source.line_number(function.range().start());
                let first_start = first.range().start();
                let start = if self.source.line_number(first_start) == def_line {
                    // The body is on the line of the `def` statement.
                    first_start
                } else if has_docstring {
                    // Comment lines between the docstring and the first statement stay.
                    self.find_item_end(&function.body[0])
                } else {
                    self.source.line_start(first_start)
                };
                let code = self.read_code(start, last.range().end());
                code.map(|code| IndentedCode {
                    text: code.text,
                    indentation: u16::try_from(
                        (first_start - self.source.line_start(first_start)).to_usize(),
                    )
                    .unwrap_or(u16::MAX)
                    .min(code.indentation),
                })
            }
            _ => None,
        };
        Demonstration {
            anchor: DemonstrationAnchor {
                class_name,
                function_name: name,
            },
            line,
            title,
            description,
            body,
            statements,
        }
    }

    /// Creates the chapter for a test class and reports `PM011` for each nested test class.
    fn create_class_chapter(&mut self, class: &'a StmtClassDef) -> Chapter<'a> {
        let name = class.name.as_str();
        let line = self.source.line_number(class.name.range().start());
        let (title, introduction) = self.select_reported_title(&class.body, line, name);
        let mut items = Vec::new();
        let has_docstring = class.body.first().and_then(string_statement).is_some();
        let statements = if has_docstring {
            &class.body[1..]
        } else {
            &class.body[..]
        };
        let mut position = match (has_docstring, statements.first()) {
            (true, _) => self.find_item_end(&class.body[0]),
            (false, Some(first)) => self.source.line_start(first.range().start()),
            (false, None) => self.find_item_end(class),
        };
        for statement in statements {
            match classify_statement(statement) {
                TestStatement::Function(function) => {
                    let start = self.find_item_start(statement, position);
                    items.extend(self.read_code(position, start).map(ChapterItem::Code));
                    items.push(ChapterItem::Demonstration(
                        self.create_demonstration(function, Some(name)),
                    ));
                    position = self.find_item_end(statement);
                }
                TestStatement::Class(nested) => {
                    let nested_line = self.source.line_number(nested.name.range().start());
                    self.sink.report(
                        Rule::NestedTestClass,
                        self.file,
                        ViolationLocation::Line(nested_line),
                        Some(nested.name.as_str().into()),
                    );
                }
                TestStatement::Code => {}
            }
        }
        items.extend(
            self.read_code(position, class.range().end())
                .map(ChapterItem::Code),
        );
        Chapter {
            heading: ChapterHeading::TestClass {
                name,
                line,
                title,
                introduction,
            },
            items,
        }
    }
}

/// Creates the demonstrations section for a test file and reports `PM008` to `PM011` and
/// `PM019`.
pub fn create_demonstrations_section<'a>(
    test_file: PosterTestFile<'a>,
    sink: &mut ViolationSink<'a>,
) -> DemonstrationsSection<'a> {
    let source = test_file.source;
    let file = ViolationFile::TestFile {
        test_file: test_file.index,
    };
    report_late_definitions(source, file, sink);
    let mut reader = TestFileReader { source, file, sink };
    let statements = source.statements();
    let introduction = read_body_docstring(source, statements);
    let statements = match introduction {
        Some(_) => &statements[1..],
        None => {
            reader.sink.report(
                Rule::MissingTestFileDocstring,
                file,
                ViolationLocation::File,
                None,
            );
            statements
        }
    };
    let mut position = match introduction {
        Some(_) => reader.find_item_end(&source.statements()[0]),
        None => TextSize::new(0),
    };
    let mut items = Vec::new();
    // The chapter for the test functions since the last test class or code block.
    let mut open_chapter: Option<Chapter<'a>> = None;
    for statement in statements {
        match classify_statement(statement) {
            TestStatement::Function(function) => {
                let start = reader.find_item_start(statement, position);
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
                    reader.create_demonstration(function, None),
                ));
                position = reader.find_item_end(statement);
            }
            TestStatement::Class(class) => {
                let start = reader.find_item_start(statement, position);
                items.extend(open_chapter.take().map(TestFileItem::Chapter));
                items.extend(reader.read_code(position, start).map(TestFileItem::Code));
                items.push(TestFileItem::Chapter(reader.create_class_chapter(class)));
                position = reader.find_item_end(statement);
            }
            TestStatement::Code => {}
        }
    }
    items.extend(open_chapter.take().map(TestFileItem::Chapter));
    items.extend(
        reader
            .read_code(position, source.text.text_len())
            .map(TestFileItem::Code),
    );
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
    }
}

/// Finds the targets of the names and attribute expressions in a demonstration body.
struct ReferenceCollector<'i, 'r> {
    /// The project index.
    index: &'i ProjectIndex,
    /// The imports in the test file.
    imports: &'i [ImportSummary],
    /// The module whose definitions count.
    module: ModuleId,
    /// The names of the definitions that the body refers to.
    names: &'r mut Vec<&'i str>,
}

impl<'i> ReferenceCollector<'i, '_> {
    /// Returns the target of a name or attribute expression and records each definition
    /// in the module that the expression or a prefix of it takes from the module itself.
    fn resolve_expression(&mut self, expression: &Expr) -> Option<NameTarget<'i>> {
        let (target, is_direct) = match expression {
            Expr::Name(name) => {
                let name = name.id.as_str();
                let target = self.index.resolve_import_binding(self.imports, name, 0)?;
                (target, self.is_imported_from_module(name))
            }
            Expr::Attribute(attribute) => {
                let value = self.resolve_expression(&attribute.value)?;
                let target = self.index.resolve_member(value, attribute.attr.as_str());
                let is_direct = value == NameTarget::Module(self.module)
                    && self
                        .index
                        .find_definition(self.module, attribute.attr.as_str())
                        .is_some();
                (target, is_direct)
            }
            // The base of an attribute chain, such as a call, can contain other references.
            _ => {
                walk_expr(self, expression);
                return None;
            }
        };
        if let NameTarget::Definition { module, name } = target
            && is_direct
            && module == self.module
            && !self.names.contains(&name)
        {
            self.names.push(name);
        }
        Some(target)
    }

    /// Returns whether the test file binds `name` with an import from the module itself,
    /// as in `from demo.tokens import tokenize`, and not through a package that re-exports
    /// it.
    fn is_imported_from_module(&self, name: &str) -> bool {
        let module_path = self.index.module_path(self.module);
        // A later import replaces an earlier one, so the search starts at the end.
        let binding = self
            .imports
            .iter()
            .rev()
            .map(|import| &import.binding)
            .find(|binding| binding.bound_name() == Some(name));
        match binding {
            Some(ImportBinding::Name {
                module,
                name: imported,
                ..
            }) => module == module_path && self.index.find_definition(self.module, imported).is_some(),
            Some(_) => false,
            None => self.imports.iter().any(|import| {
                matches!(&import.binding, ImportBinding::Star { module } if module == module_path)
            }),
        }
    }
}

impl<'b> Visitor<'b> for ReferenceCollector<'_, '_> {
    fn visit_expr(&mut self, expression: &'b Expr) {
        match expression {
            Expr::Name(_) | Expr::Attribute(_) => {
                self.resolve_expression(expression);
            }
            _ => walk_expr(self, expression),
        }
    }
}

/// Returns the demonstrations that refer to each definition in `module`, as indexes in
/// the demonstration order.
///
/// A demonstration refers to a definition when its body contains a name or attribute
/// expression that resolves to it through an import from the module itself. An import
/// through a package that re-exports the definition does not count.
pub fn find_demonstrated_names<'i>(
    index: &'i ProjectIndex,
    module: ModuleId,
    test_file: usize,
    section: &DemonstrationsSection<'_>,
) -> HashMap<&'i str, Vec<u16>> {
    let imports = &index.test_summaries[test_file].imports;
    let mut demonstrated: HashMap<&'i str, Vec<u16>> = HashMap::new();
    let mut names = Vec::new();
    for (position, demonstration) in section.demonstrations().enumerate() {
        names.clear();
        let mut collector = ReferenceCollector {
            index,
            imports,
            module,
            names: &mut names,
        };
        collector.visit_body(demonstration.statements);
        let position = u16::try_from(position).unwrap_or(u16::MAX);
        for name in &names {
            demonstrated.entry(name).or_default().push(position);
        }
    }
    demonstrated
}

#[cfg(test)]
mod tests {
    use crate::project::testing::{DEMO_FILES, render_markdown_poster};
    use crate::rules::Rule;

    /// Returns the markdown poster for `demo.tokens` with `test_file` as its test file.
    fn render_with_test_file(test_file: &str) -> (String, Vec<(Rule, Option<String>)>) {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| *path != "tests/test_tokens.py");
        files.push(("tests/test_tokens.py", test_file));
        render_markdown_poster(&files, "demo.tokens")
    }

    #[test]
    fn a_body_on_the_def_line_and_an_empty_body_are_shown() {
        let (markdown, _) = render_with_test_file(
            "\"\"\"Doc.\"\"\"\n\n\ndef test_inline(): assert True\n\n\ndef test_empty():\n    \"\"\"Only a docstring.\"\"\"\n",
        );
        assert!(
            markdown.ends_with(
                "### 1. Inline {#test_inline}\n\n```python\nassert True\n```\n\n### 2. Only a docstring {#test_empty}\n"
            ),
            "{markdown}"
        );
    }

    #[test]
    fn test_classes_without_a_docstring_are_chapters() {
        let (markdown, _) = render_with_test_file(
            "\"\"\"Doc.\"\"\"\n\n\nclass TestWords:\n    x = 1\n\n    def test_a(self):\n        \"\"\"A.\"\"\"\n        assert self.x\n\n\nclass TestBroken:\n",
        );
        assert!(
            markdown.ends_with(
                "### 1. Words {#TestWords}\n\n```python\nx = 1\n```\n\n#### 1.1. A {#TestWords.test_a}\n\n```python\nassert self.x\n```\n\n### 2. Broken {#TestBroken}\n"
            ),
            "{markdown}"
        );
    }

    #[test]
    fn a_test_file_without_tests_has_no_demonstrations() {
        let (markdown, _) = render_with_test_file("\"\"\"Doc.\"\"\"\n\nvalue = 1\n");
        assert!(!markdown.contains("## Demonstrations"), "{markdown}");
    }

    #[test]
    fn comments_directly_above_a_test_are_not_shown() {
        let (markdown, _) = render_with_test_file(
            "\"\"\"Doc.\"\"\"\nimport pytest  # A comment.\n# About the test.\ndef test_a():\n    \"\"\"A.\"\"\"\n    assert pytest\n",
        );
        assert!(
            markdown.contains("```python\nimport pytest  # A comment.\n```"),
            "{markdown}"
        );
        assert!(!markdown.contains("About the test"), "{markdown}");
        let (markdown, _) = render_with_test_file(
            "\"\"\"Doc.\"\"\"\n# About the test.\ndef test_a():\n    \"\"\"A.\"\"\"\n    assert True\n",
        );
        assert!(!markdown.contains("About the test"), "{markdown}");
    }

    #[test]
    fn only_imports_from_the_module_itself_are_demonstrations() {
        let undemonstrated = |test_file: &str| {
            let (_, violations) = render_with_test_file(test_file);
            violations
                .into_iter()
                .filter(|(rule, _)| *rule == Rule::UndemonstratedName)
                .count()
        };
        assert_eq!(
            undemonstrated(
                "\"\"\"Doc.\"\"\"\n\nfrom demo import tokenize\n\n\ndef test_a():\n    \"\"\"A.\"\"\"\n    assert tokenize(\"a\")\n"
            ),
            1
        );
        assert_eq!(
            undemonstrated(
                "\"\"\"Doc.\"\"\"\n\nimport demo\n\n\ndef test_a():\n    \"\"\"A.\"\"\"\n    assert demo.tokenize(\"a\")\n"
            ),
            1
        );
        assert_eq!(
            undemonstrated(
                "\"\"\"Doc.\"\"\"\n\nfrom demo import tokens\nfrom demo.tokens import *\n\n\ndef test_a():\n    \"\"\"A.\"\"\"\n    assert tokens.tokenize(\"a\")\n\n\ndef test_b():\n    \"\"\"B.\"\"\"\n    assert tokenize(\"a\")\n"
            ),
            0
        );
    }
}
