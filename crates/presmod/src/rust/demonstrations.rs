//! Contains `create_rust_demonstrations_section`, which divides the `tests` module of a
//! Rust file into code blocks, chapters and demonstrations, and
//! `find_rust_demonstrated_items`, which finds the items that each demonstration uses.
//!
//! A test function with the attribute `#[test]` is a demonstration. A module in the
//! `tests` module is a chapter. The section shows the whole module in source order, and
//! a test function owns the comment lines directly above it.

use std::collections::HashMap;

use proc_macro2::TokenTree;
use ruff_text_size::{TextRange, TextSize};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Item, ItemFn, ItemMod};

use crate::code_blocks::{find_comment_start, read_code_block};
use crate::docstrings::Docstring;
use crate::index::{ModuleId, ProjectIndex};
use crate::poster_model::{
    Chapter, ChapterHeading, ChapterItem, Demonstration, DemonstrationAnchor,
    DemonstrationsSection, IndentedCode, ItemUse, Numbering, PosterTestFile, TestFileItem,
};
use crate::rules::Rule;
use crate::rust::interface::{
    find_rust_document, find_test_module, is_test_function, read_attribute_docstring,
};
use crate::rust_syntax::{find_item_bounds, find_start_line, is_inner_attribute};
use crate::sources::SourceFile;
use crate::titles::{GeneratedTitleReason, Title, select_title};
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// Returns the documentation in the attributes of a module, which is the outer
/// documentation if the module has it and the inner documentation otherwise.
fn read_chapter_docstring<'a>(source: &'a SourceFile, module: &ItemMod) -> Option<Docstring<'a>> {
    read_attribute_docstring(source, &module.attrs).or_else(|| read_inner_docstring(source, module))
}

/// Returns the inner documentation of a module, which `//!` comments in the module write.
fn read_inner_docstring<'a>(source: &'a SourceFile, module: &ItemMod) -> Option<Docstring<'a>> {
    module
        .attrs
        .iter()
        .filter(|attribute| is_inner_attribute(attribute))
        .map(|attribute| find_start_line(attribute.span()))
        .find_map(|line| find_rust_document(source, line))
}

/// Collects the identifiers in a syntax tree, including the tokens in macro calls.
#[derive(Default)]
struct IdentifierCollector {
    /// The identifiers, which can repeat.
    identifiers: Vec<String>,
}

impl IdentifierCollector {
    /// Adds the identifiers in a token stream and in the groups in it.
    fn collect_tokens(&mut self, tokens: proc_macro2::TokenStream) {
        for token in tokens {
            match token {
                TokenTree::Ident(identifier) => self.identifiers.push(identifier.to_string()),
                TokenTree::Group(group) => self.collect_tokens(group.stream()),
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for IdentifierCollector {
    fn visit_ident(&mut self, identifier: &'ast proc_macro2::Ident) {
        self.identifiers.push(identifier.to_string());
    }

    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        for segment in &call.path.segments {
            self.identifiers.push(segment.ident.to_string());
        }
        self.collect_tokens(call.tokens.clone());
    }
}

/// Divides the `tests` module of one Rust file into code blocks, chapters and
/// demonstrations.
struct RustTestReader<'a, 's> {
    /// The parsed file.
    source: &'a SourceFile,
    /// The file for the rule violations.
    file: ViolationFile,
    /// The sink for the rule violations.
    sink: &'s mut ViolationSink<'a>,
    /// The identifiers in the items that are part of a code block, except `use` items.
    setup_identifiers: IdentifierCollector,
}

impl<'a> RustTestReader<'a, '_> {
    /// Returns the byte offset of a position.
    fn find_offset(&self, position: proc_macro2::LineColumn) -> TextSize {
        self.source.offset_at(position.line, position.column)
    }

    /// Returns the source text of a span on one line.
    fn find_text(&self, span: proc_macro2::Span) -> &'a str {
        let range = TextRange::new(self.find_offset(span.start()), self.find_offset(span.end()));
        self.source.slice(range)
    }

    /// Returns the start of the lines that belong to an item.
    fn find_item_start(&self, item: &Item, limit: TextSize) -> TextSize {
        let start = self.find_offset(find_item_bounds(item).0);
        find_comment_start(self.source, start, limit, '/')
    }

    /// Returns the offset after the line on which an item ends.
    fn find_item_end(&self, item: &Item) -> TextSize {
        self.source
            .line_end(self.find_offset(find_item_bounds(item).1))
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

    /// Returns the body of a function as code, without the braces.
    fn read_body(&self, function: &ItemFn) -> Option<IndentedCode<'a>> {
        let span = function.block.brace_token.span;
        let start = self.find_offset(span.open().end());
        let end = self.find_offset(span.close().start());
        read_code_block(self.source, start, end)
    }

    /// Creates the demonstration for a test function.
    fn create_demonstration(
        &mut self,
        function: &'a ItemFn,
        class_name: Option<&'a str>,
    ) -> Demonstration<'a> {
        let name = function.sig.ident.to_string();
        let line = find_start_line(function.sig.ident.span());
        let docstring = read_attribute_docstring(self.source, &function.attrs);
        let (title, description) = self.select_reported_title(docstring, line, &name);
        let mut collector = IdentifierCollector::default();
        collector.visit_block(&function.block);
        Demonstration {
            anchor: DemonstrationAnchor {
                class_name,
                function_name: self.find_text(function.sig.ident.span()),
            },
            line,
            title,
            description,
            body: self.read_body(function),
            statements: &[],
            identifiers: collector.identifiers,
        }
    }

    /// Creates the chapter for a module and reports `PMT005` for each nested chapter.
    fn create_chapter(
        &mut self,
        module: &'a ItemMod,
        content: &'a (syn::token::Brace, Vec<Item>),
    ) -> Chapter<'a> {
        let name = self.find_text(module.ident.span());
        let line = find_start_line(module.ident.span());
        let docstring = read_chapter_docstring(self.source, module);
        let (title, introduction) = self.select_reported_title(docstring, line, name);
        let mut items = Vec::new();
        let (brace, body) = content;
        let mut position = self
            .source
            .line_end(self.find_offset(brace.span.open().end()));
        // The inner documentation comments are the introduction, not code.
        if let Some(last) = module
            .attrs
            .iter()
            .rfind(|attribute| is_inner_attribute(attribute))
        {
            position = position.max(self.source.line_end(self.find_offset(last.span().end())));
        }
        for item in body {
            match item {
                _ if is_test_function(item) => {
                    let Item::Fn(function) = item else { continue };
                    let start = self.find_item_start(item, position);
                    items.extend(self.read_code(position, start).map(ChapterItem::Code));
                    items.push(ChapterItem::Demonstration(
                        self.create_demonstration(function, Some(name)),
                    ));
                    position = self.find_item_end(item);
                }
                Item::Mod(nested) if nested.content.is_some() => {
                    let start = self.find_item_start(item, position);
                    items.extend(self.read_code(position, start).map(ChapterItem::Code));
                    position = self.find_item_end(item);
                    self.sink.report(
                        Rule::NestedChapter,
                        self.file,
                        ViolationLocation::Line(find_start_line(nested.ident.span())),
                        Some(nested.ident.to_string().into()),
                    );
                }
                _ => self.collect_setup_item(item),
            }
        }
        let end = self.find_offset(brace.span.close().start());
        items.extend(self.read_code(position, end).map(ChapterItem::Code));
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

    /// Adds the identifiers in an item of a code block to the setup identifiers. A `use`
    /// item only imports names, so it does not count as a use.
    fn collect_setup_item(&mut self, item: &Item) {
        if !matches!(item, Item::Use(_)) {
            self.setup_identifiers.visit_item(item);
        }
    }

    /// Returns the code between two offsets.
    fn read_code(&self, start: TextSize, end: TextSize) -> Option<IndentedCode<'a>> {
        read_code_block(self.source, start, end)
    }
}

/// Creates the demonstrations section for the `tests` module and reports `PMD003`,
/// `PMD004`, `PMD006` and `PMT005`.
pub fn create_rust_demonstrations_section<'a>(
    test_file: PosterTestFile<'a>,
    sink: &mut ViolationSink<'a>,
) -> DemonstrationsSection<'a> {
    let source = test_file.source;
    let file = ViolationFile::TestFile {
        test_file: test_file.index,
    };
    let items: &'a [Item] = source
        .rust()
        .map_or(&[], |syntax| syntax.file.items.as_slice());
    // The caller creates the section only for a source file that has a `tests` module.
    let module = find_test_module(items).expect("The source file has a `tests` module.");
    let mut reader = RustTestReader {
        source,
        file,
        sink,
        setup_identifiers: IdentifierCollector::default(),
    };
    let module_line = find_start_line(module.ident.span());
    let introduction = read_inner_docstring(source, module);
    if introduction.is_none() {
        reader.sink.report(
            Rule::MissingTestModuleDocs,
            file,
            ViolationLocation::Line(module_line),
            None,
        );
    }
    // The module returned by `find_test_module` always has a body.
    let (brace, body) = module
        .content
        .as_ref()
        .expect("A `tests` module from `find_test_module` has a body.");
    let mut position = reader
        .source
        .line_end(reader.find_offset(brace.span.open().end()));
    if let Some(last) = module
        .attrs
        .iter()
        .rfind(|attribute| is_inner_attribute(attribute))
    {
        position = position.max(
            reader
                .source
                .line_end(reader.find_offset(last.span().end())),
        );
    }
    let mut items = Vec::new();
    // The chapter for the test functions since the last chapter or code block.
    let mut open_chapter: Option<Chapter<'a>> = None;
    for item in body {
        match item {
            _ if is_test_function(item) => {
                let Item::Fn(function) = item else { continue };
                let start = reader.find_item_start(item, position);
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
                position = reader.find_item_end(item);
            }
            Item::Mod(
                chapter_module @ ItemMod {
                    content: Some(content),
                    ..
                },
            ) => {
                let start = reader.find_item_start(item, position);
                items.extend(open_chapter.take().map(TestFileItem::Chapter));
                items.extend(reader.read_code(position, start).map(TestFileItem::Code));
                items.push(TestFileItem::Chapter(
                    reader.create_chapter(chapter_module, content),
                ));
                position = reader.find_item_end(item);
            }
            _ => reader.collect_setup_item(item),
        }
    }
    items.extend(open_chapter.take().map(TestFileItem::Chapter));
    let end = reader.find_offset(brace.span.close().start());
    items.extend(reader.read_code(position, end).map(TestFileItem::Code));
    let chapter_count = items
        .iter()
        .filter(|item| matches!(item, TestFileItem::Chapter(_)))
        .count();
    let setup_identifiers = reader.setup_identifiers.identifiers;
    // A `tests` module without a test function still has content that the poster shows,
    // and its helpers and macro calls can use the items of the module.
    if introduction.is_none() && items.is_empty() && setup_identifiers.is_empty() {
        return DemonstrationsSection::NoTests;
    }
    let numbering = match chapter_count {
        0 | 1 => Numbering::SingleChapter,
        _ => Numbering::MultipleChapters,
    };
    DemonstrationsSection::TestFile {
        introduction,
        numbering,
        items,
        setup_statements: Vec::new(),
        setup_identifiers,
    }
}

/// Returns where the demonstrations section uses each item in `module`.
///
/// A demonstration uses an item when its body contains an identifier with the name of
/// the item. The same holds for the items in the code blocks between the demonstrations,
/// such as helper functions and constants. The comparison does not resolve the
/// identifier, so a local variable with the name of an item counts as a use.
pub fn find_rust_demonstrated_items<'i>(
    index: &'i ProjectIndex,
    module: ModuleId,
    section: &DemonstrationsSection<'_>,
) -> HashMap<&'i str, ItemUse> {
    let definitions = &index.module(module).summary.definitions;
    let mut demonstrated: HashMap<&'i str, ItemUse> = HashMap::new();
    for (position, demonstration) in section.demonstrations().enumerate() {
        let position = u16::try_from(position).unwrap_or(u16::MAX);
        for definition in definitions {
            if demonstration.identifiers.contains(&definition.name) {
                demonstrated
                    .entry(&definition.name)
                    .or_default()
                    .demonstrations
                    .push(position);
            }
        }
    }
    if let DemonstrationsSection::TestFile {
        setup_identifiers, ..
    } = section
    {
        for definition in definitions {
            if setup_identifiers.contains(&definition.name) {
                demonstrated
                    .entry(&definition.name)
                    .or_default()
                    .in_setup_code = true;
            }
        }
    }
    demonstrated
}

#[cfg(test)]
mod tests {
    //! Shows how the `tests` module of a Rust file becomes the demonstrations of its poster.

    use super::{create_rust_demonstrations_section, find_rust_demonstrated_items};
    use crate::poster_model::{DemonstrationsSection, ItemUse, Numbering, PosterTestFile};
    use crate::project_testing::{load_memory_project, render_markdown_poster};
    use crate::rules::{Rule, RuleLevel, Severity};
    use crate::settings::RuleLevels;
    use crate::violations::ViolationSink;

    /// Returns the files of a crate whose module `shapes` has the given `tests` module.
    fn shapes_files(tests: &str) -> Vec<(&str, String)> {
        vec![
            ("Cargo.toml", "[package]\nname = \"demo\"\n".to_owned()),
            ("src/lib.rs", "//! Shapes.\n\npub mod shapes;\n".to_owned()),
            (
                "src/shapes.rs",
                format!(
                    "//! Describes shapes.\n\n/// Returns the area of a square.\npub fn square(side: u32) -> u32 {{\n    side * side\n}}\n\n/// Returns the sides.\npub fn sides() -> u32 {{\n    4\n}}\n\n{tests}"
                ),
            ),
        ]
    }

    /// Renders the poster for `demo.shapes` with the given `tests` module.
    fn render(tests: &str) -> (String, Vec<(Rule, Option<String>)>) {
        let files = shapes_files(tests);
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (*path, text.as_str()))
            .collect();
        render_markdown_poster(&borrowed, "demo.shapes")
    }

    /// A test function with a doc comment is a demonstration with its code and title.
    #[test]
    fn a_documented_test_function_is_a_demonstration() {
        let (markdown, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// A square has the product of its sides as area.\n    #[test]\n    fn the_area_is_the_product() {\n        assert_eq!(square(3), 9);\n    }\n}\n",
        );
        assert!(
            markdown.contains("A square has the product of its sides as area"),
            "{markdown}"
        );
        assert!(markdown.contains("assert_eq!(square(3), 9);"), "{markdown}");
        assert!(
            !violations.iter().any(|(rule, _)| matches!(
                rule,
                Rule::MissingTestDocs | Rule::MissingTestModuleDocs | Rule::GeneratedTitle
            )),
            "{violations:?}"
        );
    }

    /// A test function without a doc comment violates `PMD004`, and a `tests` module without
    /// inner documentation violates `PMD003`.
    #[test]
    fn missing_documentation_is_reported() {
        let (_, violations) = render(
            "#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn the_area_is_the_product() {\n        assert_eq!(square(3), 9);\n    }\n}\n",
        );
        assert!(
            violations.contains(&(Rule::MissingTestModuleDocs, None)),
            "{violations:?}"
        );
        assert!(
            violations.contains(&(
                Rule::MissingTestDocs,
                Some("the_area_is_the_product".to_owned())
            )),
            "{violations:?}"
        );
    }

    /// A module that has public items and no `tests` module violates `PMT001`.
    #[test]
    fn a_file_without_tests_is_reported() {
        let (_, violations) = render("");
        assert!(
            violations.contains(&(Rule::MissingTestModule, None)),
            "{violations:?}"
        );
    }

    /// An item that no demonstration uses violates `PMC001`, and the used item does not.
    #[test]
    fn an_item_that_no_test_uses_is_reported() {
        let (_, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// A square has the product of its sides as area.\n    #[test]\n    fn the_area_is_the_product() {\n        assert_eq!(square(3), 9);\n    }\n}\n",
        );
        assert_eq!(
            violations
                .iter()
                .filter(|(rule, _)| *rule == Rule::UndemonstratedItem)
                .collect::<Vec<_>>(),
            [&(Rule::UndemonstratedItem, Some("sides".to_owned()))]
        );
    }

    /// A `mod` in the `tests` module is a chapter, and a `mod` inside a chapter violates `PMT005`.
    #[test]
    fn nested_modules_are_chapters() {
        let (markdown, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// Squares.\n    mod squares {\n        use super::*;\n\n        /// A square has the product of its sides as area.\n        #[test]\n        fn the_area_is_the_product() {\n            assert_eq!(square(3), 9);\n        }\n\n        mod deeper {}\n    }\n}\n",
        );
        assert!(markdown.contains("### Squares"), "{markdown}");
        assert!(
            violations
                .iter()
                .any(|(rule, _)| *rule == Rule::NestedChapter),
            "{violations:?}"
        );
    }

    /// A chapter with inner documentation does not show that documentation as code.
    #[test]
    fn a_chapter_with_inner_documentation_shows_no_documentation_as_code() {
        let (markdown, _) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// Squares.\n    mod squares {\n        //! Squares of the sides.\n\n        use super::*;\n\n        /// A square has the product of its sides as area.\n        #[test]\n        fn the_area_is_the_product() {\n            assert_eq!(square(3), 9);\n        }\n    }\n}\n",
        );
        assert!(
            !markdown.contains("//! Squares of the sides."),
            "{markdown}"
        );
        assert!(markdown.contains("assert_eq!(square(3), 9);"), "{markdown}");
    }

    /// Two `mod` chapters in the `tests` module are both shown.
    #[test]
    fn two_chapters_are_both_shown() {
        let (markdown, _) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// Squares.\n    mod squares {\n        use super::*;\n\n        /// A square has the product of its sides as area.\n        #[test]\n        fn the_area_is_the_product() {\n            assert_eq!(square(3), 9);\n        }\n    }\n\n    /// Corners.\n    mod corners {\n        use super::*;\n\n        /// There are four sides.\n        #[test]\n        fn there_are_four() {\n            assert_eq!(sides(), 4);\n        }\n    }\n}\n",
        );
        assert!(
            markdown.contains("A square has the product of its sides as area"),
            "{markdown}"
        );
        assert!(markdown.contains("There are four sides"), "{markdown}");
    }

    /// Two test functions in a row are both shown as demonstrations.
    #[test]
    fn consecutive_test_functions_are_both_shown() {
        let (markdown, _) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// A square has the product of its sides as area.\n    #[test]\n    fn the_area_is_the_product() {\n        assert_eq!(square(3), 9);\n    }\n\n    /// There are four sides.\n    #[test]\n    fn there_are_four() {\n        assert_eq!(sides(), 4);\n    }\n}\n",
        );
        assert!(
            markdown.contains("A square has the product of its sides as area"),
            "{markdown}"
        );
        assert!(markdown.contains("There are four sides"), "{markdown}");
    }

    /// A function that a helper in the `tests` module calls counts as demonstrated, but a `use` item does not.
    #[test]
    fn a_helper_in_the_tests_module_demonstrates_the_function() {
        let (_, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    fn count_sides() -> u32 {\n        sides()\n    }\n\n    mod chapter {\n        //! Shows chapters.\n\n        const AREA: u32 = 4;\n\n        /// A square has four sides.\n        #[test]\n        fn the_sides_are_four() {\n            assert_eq!(super::count_sides(), AREA);\n        }\n    }\n}\n",
        );
        assert_eq!(
            violations
                .iter()
                .filter(|(rule, _)| *rule == Rule::UndemonstratedItem)
                .collect::<Vec<_>>(),
            [&(Rule::UndemonstratedItem, Some("square".to_owned()))]
        );
        let (_, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::{sides, square};\n\n    /// A test does not use the items.\n    #[test]\n    fn nothing_is_used() {\n        assert!(true);\n    }\n}\n",
        );
        assert_eq!(
            violations
                .iter()
                .filter(|(rule, _)| *rule == Rule::UndemonstratedItem)
                .count(),
            2
        );
    }

    /// A function that a test calls outside a macro counts as demonstrated.
    #[test]
    fn a_call_outside_a_macro_demonstrates_the_function() {
        let (_, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// A square and the sides add up.\n    #[test]\n    fn the_sum_is_thirteen() {\n        let total = square(3) + sides();\n        assert_eq!(total, 13);\n    }\n}\n",
        );
        assert!(
            !violations.contains(&(Rule::UndemonstratedItem, Some("sides".to_owned()))),
            "{violations:?}"
        );
    }

    /// A test function with two sentences in its documentation gets a generated title.
    #[test]
    fn a_documentation_with_two_sentences_is_not_a_title() {
        let (_, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// A square has area. It is the product of the sides.\n    #[test]\n    fn the_area_is_the_product() {\n        assert_eq!(square(3), 9);\n    }\n}\n",
        );
        assert!(
            violations.contains(&(
                Rule::GeneratedTitle,
                Some("the_area_is_the_product".to_owned())
            )),
            "{violations:?}"
        );
    }

    /// A `tests` module with one test function has one demonstration, which uses the item that it calls.
    #[test]
    fn the_section_and_the_demonstrated_names_follow_the_test_functions() {
        let files = shapes_files(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use super::*;\n\n    /// A square has the product of its sides as area.\n    #[test]\n    fn the_area_is_the_product() {\n        assert_eq!(square(3), 9);\n    }\n}\n",
        );
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (*path, text.as_str()))
            .collect();
        let project = load_memory_project(&borrowed);
        let module = project.index.find_module("demo.shapes").unwrap();
        let test_file = project.index.test_file(module).unwrap();
        let levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut sink = ViolationSink::new(levels, levels);
        let section = create_rust_demonstrations_section(
            PosterTestFile {
                index: test_file,
                source: project.test_source(test_file).unwrap(),
            },
            &mut sink,
        );
        assert!(sink.violations.is_empty(), "{:?}", sink.violations);
        assert_eq!(section.numbering(), Numbering::SingleChapter);
        assert_eq!(section.demonstrations().count(), 1);
        let demonstrated = find_rust_demonstrated_items(&project.index, module, &section);
        assert_eq!(
            demonstrated["square"],
            ItemUse {
                demonstrations: vec![0],
                in_setup_code: false
            }
        );
        assert!(!demonstrated.contains_key("sides"));
    }

    /// A `tests` module without an ordinary test function keeps its introduction and its code.
    #[test]
    fn a_tests_module_with_only_macro_tests_keeps_its_content() {
        let (markdown, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    use crate::shapes::square;\n\n    property_tests! {\n        fn is_product(side in 0..9) {\n            assert_eq!(square(side), side * side);\n        }\n    }\n}\n",
        );
        assert!(
            markdown.contains(
                "## Demonstrations {#demonstrations}\n\nShows squares.\n\n```rust\nuse crate::shapes::square;\n\nproperty_tests! {\n"
            ),
            "{markdown}"
        );
        assert!(!markdown.contains("Demonstrated in"), "{markdown}");
        assert_eq!(
            violations,
            [(Rule::UndemonstratedItem, Some("sides".to_owned()))]
        );
    }

    /// A `tests` module without content has no demonstrations section on the poster.
    #[test]
    fn an_empty_tests_module_has_no_section() {
        let (markdown, violations) = render("#[cfg(test)]\nmod tests {}\n");
        assert!(!markdown.contains("## Demonstrations"), "{markdown}");
        assert_eq!(violations.len(), 3, "{violations:?}");
    }

    /// An item that a helper in the `tests` module calls is used in the setup code and in no demonstration.
    #[test]
    fn a_helper_marks_its_items_as_used_in_the_setup_code() {
        let files = shapes_files(
            "#[cfg(test)]\nmod tests {\n    //! Shows sides.\n\n    use super::*;\n\n    fn count_sides() -> u32 {\n        sides()\n    }\n\n    /// A square has four sides.\n    #[test]\n    fn the_sides_are_four() {\n        assert_eq!(count_sides(), 4);\n    }\n}\n",
        );
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (*path, text.as_str()))
            .collect();
        let project = load_memory_project(&borrowed);
        let module = project.index.find_module("demo.shapes").unwrap();
        let test_file = project.index.test_file(module).unwrap();
        let levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut sink = ViolationSink::new(levels, levels);
        let section = create_rust_demonstrations_section(
            PosterTestFile {
                index: test_file,
                source: project.test_source(test_file).unwrap(),
            },
            &mut sink,
        );
        assert!(matches!(
            &section,
            DemonstrationsSection::TestFile { setup_identifiers, .. }
                if setup_identifiers.iter().any(|identifier| identifier == "sides")
        ));
        let demonstrated = find_rust_demonstrated_items(&project.index, module, &section);
        assert_eq!(
            demonstrated["sides"],
            ItemUse {
                demonstrations: Vec::new(),
                in_setup_code: true
            }
        );
    }
}
