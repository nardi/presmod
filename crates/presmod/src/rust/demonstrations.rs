//! Contains `create_rust_demonstrations_section`, which divides the `tests` module of a
//! Rust file into code blocks, chapters and demonstrations, and
//! `find_rust_demonstrated_items`, which finds the items that each demonstration uses.
//!
//! A function with a test attribute, such as `#[test]`, is a demonstration, and so is such a
//! function in a `proptest!` call. A module in the `tests` module is a chapter. The
//! section shows the module in source order, without the name and the delimiters of a
//! `proptest!` call. A test function owns the comment lines directly above it.

use std::collections::HashMap;

use proc_macro2::{Ident, LineColumn, TokenTree};
use ruff_text_size::{TextRange, TextSize};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, Item, ItemFn, ItemMacro, ItemMod, Meta, UseTree, Visibility};

use crate::code_blocks::{find_comment_start, read_code_block};
use crate::docstrings::Docstring;
use crate::index::{ModuleId, ProjectIndex};
use crate::poster_model::{
    Chapter, ChapterHeading, ChapterItem, Demonstration, DemonstrationAnchor,
    DemonstrationsSection, IndentedCode, ItemUse, Numbering, PosterTestFile, TestFileItem,
};
use crate::proptest_blocks::{ProptestFunction, read_proptest_block};
use crate::rules::Rule;
use crate::rust::interface::{
    find_rust_document, find_test_module, has_test_attribute, read_attribute_docstring,
};
use crate::rust_syntax::{find_item_bounds, find_start_line, is_inner_attribute};
use crate::sources::SourceFile;
use crate::summaries::DefinitionSummary;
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

/// The prefix of the entry for the name of a called method. An identifier cannot start
/// with this prefix.
const METHOD_PREFIX: &str = ".";

/// The prefix of the entry for a name that a `use` item imports.
const IMPORT_PREFIX: &str = "use ";

/// Adds the names of the variables that a format string captures, such as `name` in
/// `{name:>width$}`.
///
/// The text does not have to be a format string. A name in braces counts in each string
/// literal of a macro call, because the macro is not expanded.
fn collect_captured_names(text: &str, names: &mut Vec<String>) {
    let is_name_character = |character: char| character.is_alphanumeric() || character == '_';
    // Two braces are an escaped brace, which does not start a capture.
    for field in text.replace("{{", "").split('{').skip(1) {
        let Some((field, _)) = field.split_once('}') else {
            continue;
        };
        let (name, specification) = field.split_once(':').unwrap_or((field, ""));
        // A width or a precision with `$` is also a variable.
        let parameters = specification.split('$').rev().skip(1).filter_map(|part| {
            part.rsplit(|character| !is_name_character(character))
                .next()
        });
        names.extend(
            std::iter::once(name)
                .chain(parameters)
                .filter(|name| !name.starts_with(|first: char| first.is_ascii_digit()))
                .filter(|name| !name.is_empty() && name.chars().all(is_name_character))
                .map(str::to_owned),
        );
    }
}

/// Adds the last name of each path in a `use` tree, or `*` for a glob.
fn collect_imported_names(tree: &UseTree, names: &mut Vec<String>) {
    let name = match tree {
        UseTree::Path(path) => return collect_imported_names(&path.tree, names),
        UseTree::Group(group) => {
            for item in &group.items {
                collect_imported_names(item, names);
            }
            return;
        }
        UseTree::Name(name) => name.ident.to_string(),
        UseTree::Rename(rename) => rename.ident.to_string(),
        UseTree::Glob(_) => "*".to_owned(),
    };
    names.push(format!("{IMPORT_PREFIX}{name}"));
}

/// Collects the identifiers in a syntax tree, including the tokens in macro calls.
#[derive(Default)]
struct IdentifierCollector {
    /// The identifiers, which can repeat. The name of a called method also has an entry
    /// with `METHOD_PREFIX`.
    identifiers: Vec<String>,
}

impl IdentifierCollector {
    /// Adds the identifiers in the arguments and in the body of a function in a
    /// `proptest!` call.
    fn collect_function(&mut self, function: &ProptestFunction) {
        self.collect_tokens(function.arguments.clone());
        self.collect_tokens(function.body.clone());
    }

    /// Adds the identifiers in a token stream and in the groups in it.
    fn collect_tokens(&mut self, tokens: proc_macro2::TokenStream) {
        let mut follows_dot = false;
        for token in tokens {
            let is_dot = matches!(&token, TokenTree::Punct(punct) if punct.as_char() == '.');
            match token {
                TokenTree::Ident(identifier) => {
                    // A field name also follows a dot. The macro is not expanded, so a
                    // field counts as a method.
                    if follows_dot {
                        self.identifiers
                            .push(format!("{METHOD_PREFIX}{identifier}"));
                    }
                    self.identifiers.push(identifier.to_string());
                }
                TokenTree::Group(group) => self.collect_tokens(group.stream()),
                TokenTree::Literal(literal) => {
                    if let Ok(text) = syn::parse_str::<syn::LitStr>(&literal.to_string()) {
                        collect_captured_names(&text.value(), &mut self.identifiers);
                    }
                }
                TokenTree::Punct(_) => {}
            }
            follows_dot = is_dot;
        }
    }
}

impl<'ast> Visit<'ast> for IdentifierCollector {
    fn visit_ident(&mut self, identifier: &'ast proc_macro2::Ident) {
        self.identifiers.push(identifier.to_string());
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.identifiers
            .push(format!("{METHOD_PREFIX}{}", call.method));
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        for segment in &call.path.segments {
            self.identifiers.push(segment.ident.to_string());
        }
        self.collect_tokens(call.tokens.clone());
    }
}

/// Returns the position of the first token after the documentation of a function, which is
/// the start of an attribute or of the function header.
fn find_undocumented_start(function: &ItemFn) -> LineColumn {
    let is_documentation = |attribute: &Attribute| attribute.path().is_ident("doc");
    let documentation_end = function.attrs.iter().rposition(is_documentation);
    let first_attribute = documentation_end.map_or(0, |position| position + 1);
    let span = match (function.attrs.get(first_attribute), &function.vis) {
        (Some(attribute), _) => attribute.span(),
        (None, Visibility::Inherited) => function.sig.span(),
        (None, visibility) => visibility.span(),
    };
    span.start()
}

/// A test function, which is an item or a function in a `proptest!` call.
struct TestFunction<'f> {
    /// The attributes, which include the documentation comments.
    attributes: &'f [Attribute],
    /// The function name.
    name: &'f Ident,
    /// The start and the end of the function, with its attributes.
    bounds: (LineColumn, LineColumn),
    /// The start and the end of the code that the poster shows.
    code_bounds: (LineColumn, LineColumn),
    /// The identifiers that count as uses.
    identifiers: Vec<String>,
}

impl<'f> TestFunction<'f> {
    /// Creates the test function for an item. The poster shows its body without the braces.
    ///
    /// For a function with parameters, the poster shows the whole function without its
    /// documentation, because the header defines the names in the body. The attributes can
    /// contain the values of the parameters, as `#[case(1, 2)]` does for `rstest`.
    fn from_item(function: &'f ItemFn, bounds: (LineColumn, LineColumn)) -> Self {
        let brace = function.block.brace_token.span;
        let mut collector = IdentifierCollector::default();
        collector.visit_block(&function.block);
        let mut code_bounds = (brace.open().end(), brace.close().start());
        if !function.sig.inputs.is_empty() {
            for attribute in &function.attrs {
                if let Meta::List(list) = &attribute.meta {
                    collector.collect_tokens(list.tokens.clone());
                }
            }
            for argument in &function.sig.inputs {
                collector.visit_fn_arg(argument);
            }
            code_bounds = (find_undocumented_start(function), bounds.1);
        }
        TestFunction {
            attributes: &function.attrs,
            name: &function.sig.ident,
            bounds,
            code_bounds,
            identifiers: collector.identifiers,
        }
    }

    /// Creates the test function for a function in a `proptest!` call. The poster shows
    /// the whole function, because the strategies in its header define the names in the body.
    fn from_proptest(function: &'f ProptestFunction) -> Self {
        let mut collector = IdentifierCollector::default();
        collector.collect_function(function);
        TestFunction {
            attributes: &function.attributes,
            name: &function.name,
            bounds: (function.start, function.end),
            code_bounds: (function.header_start, function.end),
            identifiers: collector.identifiers,
        }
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
    /// The entries for the names that the `use` items import.
    imported_names: Vec<String>,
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
        self.find_comment_start(find_item_bounds(item).0, limit)
    }

    /// Returns the start of the comment lines directly above a position, or the start of
    /// its line if no comment is above it.
    fn find_comment_start(&self, position: LineColumn, limit: TextSize) -> TextSize {
        find_comment_start(self.source, self.find_offset(position), limit, '/')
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

    /// Returns the code of a test function that the poster shows.
    fn read_test_code(&self, function: &TestFunction<'_>) -> Option<IndentedCode<'a>> {
        let (start, end) = function.code_bounds;
        let start = self.find_offset(start);
        let line_start = self.source.line_start(start);
        let is_first_in_line = self
            .source
            .slice(TextRange::new(line_start, start))
            .trim()
            .is_empty();
        // The indentation of the first line is part of the code, so that all lines have the
        // same base indentation.
        let start = if is_first_in_line { line_start } else { start };
        self.read_code(start, self.find_offset(end))
    }

    /// Creates the demonstration for a test function.
    fn create_demonstration(
        &mut self,
        function: TestFunction<'_>,
        class_name: Option<&'a str>,
    ) -> Demonstration<'a> {
        let line = find_start_line(function.name.span());
        let docstring = read_attribute_docstring(self.source, function.attributes);
        let (title, description) =
            self.select_reported_title(docstring, line, &function.name.to_string());
        Demonstration {
            anchor: DemonstrationAnchor {
                class_name,
                function_name: self.find_text(function.name.span()),
            },
            line,
            title,
            description,
            body: self.read_test_code(&function),
            statements: &[],
            identifiers: function.identifiers,
        }
    }

    /// Returns the code between `position` and a test function, followed by its
    /// demonstration, and moves `position` to the end of the function.
    fn read_test_function(
        &mut self,
        function: TestFunction<'_>,
        class_name: Option<&'a str>,
        position: &mut TextSize,
    ) -> impl Iterator<Item = ChapterItem<'a>> + use<'a> {
        let (start, end) = function.bounds;
        let code = self.read_code(*position, self.find_comment_start(start, *position));
        *position = self.source.line_end(self.find_offset(end));
        let demonstration = self.create_demonstration(function, class_name);
        code.map(ChapterItem::Code)
            .into_iter()
            .chain([ChapterItem::Demonstration(demonstration)])
    }

    /// Returns the code and the demonstrations in a `proptest!` call, or `None` if the call
    /// contains no test function.
    ///
    /// The result does not contain the macro name and the delimiters, which are not
    /// complete code without the functions. The configuration attribute is a code block.
    fn read_proptest_call(
        &mut self,
        item: &Item,
        call: &ItemMacro,
        class_name: Option<&'a str>,
        position: &mut TextSize,
    ) -> Option<Vec<ChapterItem<'a>>> {
        let block = read_proptest_block(&call.mac)?;
        let test_attributes = &self.source.test_attributes;
        let is_test =
            |function: &ProptestFunction| has_test_attribute(&function.attributes, test_attributes);
        if !block.functions.iter().any(is_test) {
            return None;
        }
        let code = self.read_code(*position, self.find_item_start(item, *position));
        let mut items: Vec<ChapterItem<'a>> = code.map(ChapterItem::Code).into_iter().collect();
        *position = self.find_offset(block.delimiters.open().end());
        for attribute in &block.configuration {
            let arguments = attribute.parse_args().unwrap_or_default();
            self.setup_identifiers.collect_tokens(arguments);
        }
        for function in &block.functions {
            if is_test(function) {
                let function = TestFunction::from_proptest(function);
                items.extend(self.read_test_function(function, class_name, position));
            } else {
                self.setup_identifiers.collect_function(function);
            }
        }
        let end = self.find_offset(block.delimiters.close().start());
        items.extend(self.read_code(*position, end).map(ChapterItem::Code));
        *position = self.find_item_end(item);
        Some(items)
    }

    /// Returns the code between `position` and a test item, followed by the content of the
    /// item, and moves `position` to the end of the item. Returns `None` for an item that
    /// is not a test function and not a `proptest!` call with a test function.
    fn read_test_item(
        &mut self,
        item: &Item,
        class_name: Option<&'a str>,
        position: &mut TextSize,
    ) -> Option<Vec<ChapterItem<'a>>> {
        match item {
            Item::Fn(function)
                if has_test_attribute(&function.attrs, &self.source.test_attributes) =>
            {
                let function = TestFunction::from_item(function, find_item_bounds(item));
                let items = self.read_test_function(function, class_name, position);
                Some(items.collect())
            }
            Item::Macro(call) => self.read_proptest_call(item, call, class_name, position),
            _ => None,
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
            if let Some(test_items) = self.read_test_item(item, Some(name), &mut position) {
                items.extend(test_items);
                continue;
            }
            match item {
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
        match item {
            Item::Use(declaration) => {
                collect_imported_names(&declaration.tree, &mut self.imported_names);
            }
            _ => self.setup_identifiers.visit_item(item),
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
        imported_names: Vec::new(),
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
        if let Some(test_items) = reader.read_test_item(item, None, &mut position) {
            let mut test_items = test_items.into_iter().peekable();
            // The code before the first test function of a chapter is above the chapter.
            if open_chapter.is_none() {
                while let Some(ChapterItem::Code(code)) =
                    test_items.next_if(|item| matches!(item, ChapterItem::Code(_)))
                {
                    items.push(TestFileItem::Code(code));
                }
            }
            open_chapter
                .get_or_insert_with(|| Chapter {
                    heading: ChapterHeading::Untitled,
                    items: Vec::new(),
                })
                .items
                .extend(test_items);
            continue;
        }
        match item {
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
    let mut setup_identifiers = reader.setup_identifiers.identifiers;
    // A `tests` module without a test function still has content that the poster shows,
    // and its helpers and macro calls can use the items of the module.
    if introduction.is_none() && items.is_empty() && setup_identifiers.is_empty() {
        return DemonstrationsSection::NoTests;
    }
    // The imports are added last, because a module with only `use` items has no tests.
    setup_identifiers.append(&mut reader.imported_names);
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
///
/// A trait is also used by a call of one of its methods, if a `use` item imports the
/// trait or has a glob. The receiver type of the call is not resolved, so a method with
/// the same name on an unrelated type counts.
pub fn find_rust_demonstrated_items<'i>(
    index: &'i ProjectIndex,
    module: ModuleId,
    section: &DemonstrationsSection<'_>,
) -> HashMap<&'i str, ItemUse> {
    let definitions = &index.module(module).summary.definitions;
    let mut demonstrated: HashMap<&'i str, ItemUse> = HashMap::new();
    let setup_identifiers: &[String] = match section {
        DemonstrationsSection::TestFile {
            setup_identifiers, ..
        } => setup_identifiers,
        _ => &[],
    };
    // A `use` item in a function body adds the plain name of the trait to the identifiers.
    let is_imported = |name: &str| {
        setup_identifiers.iter().any(|entry| {
            entry
                .strip_prefix(IMPORT_PREFIX)
                .is_some_and(|imported| imported == name || imported == "*")
        })
    };
    let is_used = |definition: &DefinitionSummary, identifiers: &[String]| {
        identifiers.contains(&definition.name)
            || (is_imported(&definition.name)
                && definition.method_names.iter().any(|method| {
                    identifiers
                        .iter()
                        .any(|entry| entry.strip_prefix(METHOD_PREFIX) == Some(method.as_str()))
                }))
    };
    for (position, demonstration) in section.demonstrations().enumerate() {
        let position = u16::try_from(position).unwrap_or(u16::MAX);
        for definition in definitions {
            if is_used(definition, &demonstration.identifiers) {
                demonstrated
                    .entry(&definition.name)
                    .or_default()
                    .demonstrations
                    .push(position);
            }
        }
    }
    for definition in definitions {
        if is_used(definition, setup_identifiers) {
            demonstrated
                .entry(&definition.name)
                .or_default()
                .in_setup_code = true;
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

    /// A test function in a `proptest!` call is a demonstration with its title, and the
    /// poster shows its strategies.
    #[test]
    fn a_property_test_is_a_demonstration() {
        let files = [
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Contains `double`, which doubles a number.

/// Returns the number times two.
pub fn double(number: u32) -> u32 {
    number * 2
}

#[cfg(test)]
mod tests {
    //! Demonstrations for `double`.

    use crate::double;

    proptest::proptest! {
        #[test]
        fn is_even(number in 0u32..1000) {
            proptest::prop_assert_eq!(double(number) % 2, 0);
        }
    }
}
",
            ),
        ];
        let (markdown, violations) = render_markdown_poster(&files, "demo");
        assert_eq!(
            violations,
            [(Rule::MissingTestDocs, Some("is_even".to_owned()))]
        );
        assert!(markdown.contains("Demonstrated in: [all](#demonstrations)"));
        assert!(
            markdown.ends_with(
                "Demonstrations for [`double`](#double).

```rust
use crate::double;
```

### 1. Is even {#is_even}

```rust
fn is_even(number in 0u32..1000) {
    proptest::prop_assert_eq!(double(number) % 2, 0);
}
```
"
            ),
            "{markdown}"
        );
    }

    /// A function with parameters has its header and the attributes after its documentation on
    /// the poster, because they contain the names and the values that the body uses.
    #[test]
    fn a_test_function_with_parameters_has_its_header_on_the_poster() {
        for (header, shown) in [
            (
                "/// Squares a side.\n#[rstest]\n#[case(sides(), 16)]\nfn is_product(#[case] side: u32, #[case] area: u32) {",
                "#[rstest]\n#[case(sides(), 16)]\nfn is_product(#[case] side: u32, #[case] area: u32) {",
            ),
            (
                "#[test_case(sides(), 16)]\n/// Squares a side.\nfn is_product(side: u32, area: u32) {",
                "fn is_product(side: u32, area: u32) {",
            ),
            (
                "#[test_case(sides(), 16)]\n/// Squares a side.\npub fn is_product(side: u32, area: u32) {",
                "pub fn is_product(side: u32, area: u32) {",
            ),
        ] {
            let (markdown, violations) = render(&format!(
                "#[cfg(test)]\nmod tests {{\n//! Shows squares.\n\n{header}\n    assert_eq!(square(side), area);\n}}\n}}\n"
            ));
            assert!(
                markdown.contains(&format!(
                    "Squares a side {{#is_product}}\n\n```rust\n{shown}\n    assert_eq!(square(side), area);\n}}\n```\n"
                )),
                "{markdown}"
            );
            // The attribute calls `sides`, so both functions have a demonstration.
            assert_eq!(violations, []);
        }
    }

    /// The configuration, the helpers and the comments in a `proptest!` call are code blocks,
    /// and the wrapper lines are not shown.
    #[test]
    fn a_proptest_call_is_divided_into_code_and_demonstrations() {
        let (markdown, violations) = render(
            "#[cfg(test)]
mod tests {
    //! Shows squares.

    use crate::shapes::{sides, square};

    /// There are four sides.
    #[test]
    fn there_are_four() {
        assert!(true);
    }

    // Properties.
    #[cfg(feature = \"slow\")]
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(sides()))]

        /// A square is a product. It has no other factor.
        #[test]
        pub fn is_product(mut side in 0..9,) {
            assert_eq!(square(side), side * side);
        }

        // Not a test.
        fn helper(side in 0..9) {}

        /// A strategy uses the function.
        ///
        /// The body does not.
        #[test]
        fn is_small(area in square(2)..square(3)) -> Result<(), TestCaseError> {
            Ok(())
        }

        // The end.
    }

    const LAST: u32 = 1;
}
",
        );
        assert_eq!(
            violations,
            [(Rule::GeneratedTitle, Some("is_product".to_owned()))]
        );
        assert!(
            markdown.ends_with(
                "### 1. There are four sides {#there_are_four}

```rust
assert!(true);
```

```rust
#![proptest_config(ProptestConfig::with_cases(sides()))]
```

### 2. Is product {#is_product}

A square is a product. It has no other factor.

```rust
pub fn is_product(mut side in 0..9,) {
    assert_eq!(square(side), side * side);
}
```

```rust
// Not a test.
fn helper(side in 0..9) {}
```

### 3. A strategy uses the function {#is_small}

The body does not.

```rust
fn is_small(area in square(2)..square(3)) -> Result<(), TestCaseError> {
    Ok(())
}
```

```rust
// The end.
```

```rust
const LAST: u32 = 1;
```
"
            ),
            "{markdown}"
        );
        assert!(
            markdown.contains("Demonstrated in: [2](#is_product), [3](#is_small)"),
            "{markdown}"
        );
    }

    /// A `proptest!` call in a chapter adds its demonstrations to the chapter.
    #[test]
    fn a_property_test_in_a_chapter_has_the_chapter_in_its_anchor() {
        let (markdown, violations) = render(
            "#[cfg(test)]\nmod tests {\n    //! Shows squares.\n\n    /// Squares.\n    mod squares {\n        use crate::shapes::{sides, square};\n\n        proptest! { #[test] fn is_product(side in 0..sides()) { square(side); } }\n    }\n}\n",
        );
        assert!(
            markdown.ends_with(
                "### Squares {#squares}\n\n```rust\nuse crate::shapes::{sides, square};\n```\n\n#### 1. Is product {#squares.is_product}\n\n```rust\nfn is_product(side in 0..sides()) { square(side); }\n```\n"
            ),
            "{markdown}"
        );
        assert_eq!(
            violations,
            [(Rule::MissingTestDocs, Some("is_product".to_owned()))]
        );
    }

    /// A `proptest!` call without a readable test function stays one code block, and its
    /// identifiers count as uses.
    #[test]
    fn a_proptest_call_without_test_functions_is_a_code_block() {
        for call in [
            "proptest!(|(side in 0..sides())| { square(side); });",
            "proptest! {\n    fn helper(side in 0..sides()) { square(side); }\n}",
        ] {
            let (markdown, violations) = render(&format!(
                "#[cfg(test)]\nmod tests {{\n//! Shows squares.\n\n{call}\n}}\n"
            ));
            assert!(
                markdown.ends_with(&format!("Shows squares.\n\n```rust\n{call}\n```\n")),
                "{markdown}"
            );
            assert_eq!(violations, []);
        }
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

    /// Returns the names that `PMC001` reports for a crate root with `items` and a `tests`
    /// module with `body`.
    fn list_undemonstrated_names(items: &str, body: &str) -> Vec<String> {
        let library = format!(
            "//! Demo.\n\n{items}\n#[cfg(test)]\nmod tests {{\n    //! Demonstrations.\n\n{body}\n}}\n"
        );
        let files = [
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", library.as_str()),
        ];
        render_markdown_poster(&files, "demo")
            .1
            .into_iter()
            .filter(|(rule, _)| *rule == Rule::UndemonstratedItem)
            .filter_map(|(_, subject)| subject)
            .collect()
    }

    /// An inline capture in a format string is a use, also as a width or a precision.
    #[test]
    fn a_format_capture_is_a_use() {
        let items = "/// A.\npub const FILTER: u32 = 1;\n/// B.\npub const WIDTH: usize = 2;\n";
        for (text, expected) in [
            ("{FILTER:>WIDTH$}", Vec::new()),
            ("{FILTER:.WIDTH$?}", Vec::new()),
            ("{{FILTER}} {0} {}", vec!["FILTER", "WIDTH"]),
            ("{FILTER", vec!["FILTER", "WIDTH"]),
        ] {
            let body =
                format!("    #[test]\n    fn formats() {{\n        format!(\"{text}\");\n    }}");
            assert_eq!(list_undemonstrated_names(items, &body), expected, "{text}");
        }
    }

    /// One use of a name counts for each `cfg` alternative with that name.
    #[test]
    fn a_use_counts_for_each_alternative_of_a_name() {
        let items = "/// A.\n#[cfg(unix)]\npub fn start() {}\n/// B.\n#[cfg(not(unix))]\npub fn start() {}\n";
        let body = "    #[test]\n    fn starts() {\n        start();\n    }";
        assert_eq!(list_undemonstrated_names(items, body), Vec::<String>::new());
    }

    /// A method call is a use of an imported trait that has a method with that name.
    #[test]
    fn a_method_call_is_a_use_of_an_imported_trait() {
        let items = "/// A.\npub trait Area {\n    /// The unit.\n    const UNIT: u32;\n    /// The area.\n    fn area(&self) -> u32;\n}\n";
        for (import, call, is_used) in [
            ("use crate::{Area, Square};", "square.area();", true),
            ("use crate::Area as _;", "square.area();", true),
            ("use super::*;", "assert_eq!(square.area(), 4);", true),
            ("use crate::Square;", "square.area();", false),
            ("use crate::Area;", "square.sides();", false),
            ("use crate::Area;", "area();", false),
        ] {
            let test = format!(
                "    {import}\n\n    #[test]\n    fn measures() {{\n        {call}\n    }}"
            );
            let helper = format!(
                "    {import}\n\n    fn measure() {{\n        {call}\n    }}\n\n    #[test]\n    fn runs() {{}}"
            );
            for body in [test, helper] {
                let names = list_undemonstrated_names(items, &body);
                assert_eq!(names.is_empty(), is_used, "{body}");
            }
        }
    }
}
