//! Contains `RustSyntax`, the syntax tree and the documentation for one Rust file, and
//! `parse_rust_file`, which creates it.
//!
//! The bodies of functions outside test code are removed before the parse, because only
//! the bodies of tests are read and the bodies take about 40% of the parse time. The
//! `syn` parser does not recover from errors, so a file with a syntax error outside a
//! removed body has an empty syntax tree and the flag `has_errors`. A syntax error
//! inside a removed body is not found. The documentation is stored as cleaned text,
//! because a `Docstring` borrows its text from the file and the comment markers of the
//! source would remain in a slice of it.

use std::str::FromStr;

use proc_macro2::{Delimiter, Group, LineColumn, Span, TokenStream, TokenTree};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, Expr, ExprLit, Fields, Item, Lit, Meta, Safety, Signature, Visibility};

use crate::proptest_blocks::read_proptest_block;

/// The documentation that starts at one line, without comment markers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RustDocument {
    /// The line of the first documentation comment, counted from 1.
    pub line: u32,
    /// Whether the documentation describes the enclosing item, as `//!` does.
    pub is_inner: bool,
    /// The text, without the comment markers and the common indentation.
    pub text: String,
}

/// The syntax tree and the documentation for one Rust file.
pub struct RustSyntax {
    /// The syntax tree, which is empty if the file has a syntax error. The functions
    /// outside test code have an empty body with the original brace spans.
    pub file: syn::File,
    /// Whether the parser reported a syntax error.
    pub has_errors: bool,
    /// The documentation, sorted by line.
    documents: Vec<RustDocument>,
}

impl RustSyntax {
    /// Returns the documentation that starts at `line`, counted from 1.
    pub fn find_document(&self, line: u32) -> Option<&RustDocument> {
        self.documents
            .binary_search_by_key(&line, |document| document.line)
            .ok()
            .map(|index| &self.documents[index])
    }
}

/// Returns the text of a documentation attribute, or `None` for another attribute.
fn read_documentation_line(attribute: &Attribute) -> Option<String> {
    let Meta::NameValue(name_value) = &attribute.meta else {
        return None;
    };
    if !name_value.path.is_ident("doc") {
        return None;
    }
    let Expr::Lit(ExprLit {
        lit: Lit::Str(text),
        ..
    }) = &name_value.value
    else {
        return None;
    };
    Some(text.value())
}

/// Returns whether an attribute is an inner attribute, as in `#![doc = ""]`.
pub fn is_inner_attribute(attribute: &Attribute) -> bool {
    matches!(attribute.style, syn::AttrStyle::Inner(_))
}

/// Returns the line, counted from 1, at which a span starts.
pub fn find_start_line(span: Span) -> u32 {
    u32::try_from(span.start().line).unwrap_or(u32::MAX)
}

/// Returns the start and the end of an item, with its outer attributes.
///
/// The result is the same as the span from `Spanned::span`. That function converts the
/// whole item to tokens, so this function reads the first and the last token from the
/// fields of the common item kinds instead.
pub fn find_item_bounds(item: &Item) -> (LineColumn, LineColumn) {
    let (attributes, first, last) = match item {
        Item::Fn(function) => (
            &function.attrs,
            find_visibility_span(&function.vis)
                .or(function.modifiers.defaultness.map(|token| token.span))
                .unwrap_or_else(|| find_signature_start(&function.sig)),
            function.block.brace_token.span.close(),
        ),
        Item::Struct(item_struct) => (
            &item_struct.attrs,
            find_visibility_span(&item_struct.vis).unwrap_or(item_struct.struct_token.span),
            // A struct without named fields ends with a semicolon.
            match &item_struct.fields {
                Fields::Named(fields) => fields.brace_token.span.close(),
                _ => item_struct
                    .semi_token
                    .map_or_else(|| item.span(), |semi| semi.span),
            },
        ),
        Item::Enum(item_enum) => (
            &item_enum.attrs,
            find_visibility_span(&item_enum.vis).unwrap_or(item_enum.enum_token.span),
            item_enum.brace_token.span.close(),
        ),
        Item::Mod(module) => (
            &module.attrs,
            find_visibility_span(&module.vis)
                .or(module.unsafety.map(|token| token.span))
                .unwrap_or(module.mod_token.span),
            // A module without content ends with a semicolon.
            match &module.content {
                Some((brace, _)) => brace.span.close(),
                None => module.semi.map_or_else(|| item.span(), |semi| semi.span),
            },
        ),
        Item::Use(item_use) => (
            &item_use.attrs,
            find_visibility_span(&item_use.vis).unwrap_or(item_use.use_token.span),
            item_use.semi_token.span,
        ),
        Item::Impl(implementation) => (
            &implementation.attrs,
            implementation
                .modifiers
                .defaultness
                .map(|token| token.span)
                .or(implementation.unsafety.map(|token| token.span))
                .unwrap_or(implementation.impl_token.span),
            implementation.brace_token.span.close(),
        ),
        Item::Const(constant) => (
            &constant.attrs,
            find_visibility_span(&constant.vis)
                .or(constant.modifiers.defaultness.map(|token| token.span))
                .unwrap_or(constant.const_token.span),
            constant.semi_token.span,
        ),
        Item::Static(item_static) => (
            &item_static.attrs,
            find_visibility_span(&item_static.vis).unwrap_or(item_static.static_token.span),
            item_static.semi_token.span,
        ),
        Item::Type(alias) => (
            &alias.attrs,
            find_visibility_span(&alias.vis).unwrap_or(alias.type_token.span),
            alias.semi_token.span,
        ),
        _ => return find_spanned_bounds(item),
    };
    let start = attributes
        .iter()
        .find(|attribute| !is_inner_attribute(attribute))
        .map_or(first, |attribute| attribute.pound_token.span);
    (start.start(), last.end())
}

/// Returns the start and the end of an item from all its tokens.
fn find_spanned_bounds(item: &Item) -> (LineColumn, LineColumn) {
    let span = item.span();
    (span.start(), span.end())
}

/// Returns the span of a visibility, or `None` for the inherited visibility.
fn find_visibility_span(visibility: &Visibility) -> Option<Span> {
    match visibility {
        Visibility::Public(token) => Some(token.span),
        Visibility::Restricted(restricted) => Some(restricted.pub_token.span),
        Visibility::Inherited => None,
    }
}

/// Returns the span of the first token in a function signature.
fn find_signature_start(signature: &Signature) -> Span {
    signature
        .constness
        .map(|token| token.span)
        .or(signature.asyncness.map(|token| token.span))
        // Only a function in an `extern` block can be `safe`, and such a function is not an
        // `Item::Fn`.
        .or(match &signature.safety {
            Safety::Unsafe(token) => Some(token.span),
            _ => None,
        })
        .or(signature.abi.as_ref().map(|abi| abi.extern_token.span))
        .unwrap_or(signature.fn_token.span)
}

/// A line of documentation with its position.
struct DocumentationLine {
    /// The line of the comment, counted from 1.
    line: u32,
    /// Whether the attribute is an inner attribute.
    is_inner: bool,
    /// The text of the attribute value.
    text: String,
}

/// Collects the documentation attributes of all nodes in a file, including the functions
/// in `proptest!` calls.
#[derive(Default)]
struct DocumentationCollector {
    /// The documentation lines in source order.
    lines: Vec<DocumentationLine>,
}

impl DocumentationCollector {
    /// Adds the line of an attribute if it is a documentation attribute.
    fn collect_line(&mut self, attribute: &Attribute) {
        if let Some(text) = read_documentation_line(attribute) {
            self.lines.push(DocumentationLine {
                line: find_start_line(attribute.span()),
                is_inner: is_inner_attribute(attribute),
                text,
            });
        }
    }
}

impl<'ast> Visit<'ast> for DocumentationCollector {
    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        self.collect_line(attribute);
        syn::visit::visit_attribute(self, attribute);
    }

    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        syn::visit::visit_item_macro(self, item);
        let functions = read_proptest_block(&item.mac).map_or(Vec::new(), |block| block.functions);
        for attribute in functions.iter().flat_map(|function| &function.attributes) {
            self.collect_line(attribute);
        }
    }
}

/// Removes the leading whitespace that all non-blank lines share.
///
/// The width is a number of characters, so that a line with a multi-byte whitespace
/// character, such as a no-break space, is never cut inside a character.
fn remove_common_indentation(lines: &[String]) -> String {
    let width = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.chars()
                .take_while(|character| character.is_whitespace())
                .count()
        })
        .min()
        .unwrap_or(0);
    let cleaned: Vec<&str> = lines
        .iter()
        .map(|line| {
            line.char_indices()
                .nth(width)
                .map_or("", |(index, _)| &line[index..])
        })
        .collect();
    cleaned.join("\n").trim().to_owned()
}

/// Groups the documentation lines that follow each other into documents.
fn group_documentation(lines: Vec<DocumentationLine>) -> Vec<RustDocument> {
    let mut documents: Vec<RustDocument> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    let mut last_line = 0;
    let finish = |documents: &mut Vec<RustDocument>, texts: &mut Vec<String>| {
        if let Some(first) = documents.last_mut() {
            first.text = remove_common_indentation(texts);
        }
        texts.clear();
    };
    for line in lines {
        let continues = documents
            .last()
            .is_some_and(|document| document.is_inner == line.is_inner)
            && line.line == last_line + 1;
        if !continues {
            finish(&mut documents, &mut texts);
            documents.push(RustDocument {
                line: line.line,
                is_inner: line.is_inner,
                text: String::new(),
            });
        }
        // A block comment can span several lines, which `last_line` accounts for.
        let line_count = u32::try_from(line.text.matches('\n').count()).unwrap_or(0);
        last_line = line.line + line_count;
        texts.extend(line.text.split('\n').map(str::to_owned));
    }
    finish(&mut documents, &mut texts);
    documents.retain(|document| !document.text.is_empty());
    documents
}

/// The kind of an item, as far as it matters for the removal of function bodies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    /// A function, whose body is removed.
    Function,
    /// A module, an implementation or a trait, whose content is searched for functions.
    Container,
    /// Any other item, which stays as it is.
    Other,
}

/// Returns whether a token is an identifier with the text `name`.
fn is_identifier(token: &TokenTree, name: &str) -> bool {
    matches!(token, TokenTree::Ident(identifier) if identifier == name)
}

/// Returns whether a token is the punctuation character `character`.
fn is_punctuation(token: &TokenTree, character: char) -> bool {
    matches!(token, TokenTree::Punct(punct) if punct.as_char() == character)
}

/// Returns whether a token stream contains the identifier `test` at any depth, as in
/// `#[test]`, `#[tokio::test]` and `#[cfg(test)]`.
fn mentions_test(stream: TokenStream) -> bool {
    stream.into_iter().any(|token| match token {
        TokenTree::Group(group) => mentions_test(group.stream()),
        token => is_identifier(&token, "test"),
    })
}

/// Returns the kind of an item from the first token after its attributes and modifiers.
fn find_item_kind(token: &TokenTree) -> Option<ItemKind> {
    const MODIFIERS: [&str; 7] = [
        "pub", "const", "async", "unsafe", "safe", "extern", "default",
    ];
    match token {
        // The ABI string after `extern` and the restriction after `pub` are modifiers.
        TokenTree::Literal(_) => None,
        TokenTree::Group(group) if group.delimiter() == Delimiter::Parenthesis => None,
        _ if MODIFIERS.iter().any(|name| is_identifier(token, name)) => None,
        _ if is_identifier(token, "fn") => Some(ItemKind::Function),
        _ if ["mod", "impl", "trait"]
            .iter()
            .any(|name| is_identifier(token, name)) =>
        {
            Some(ItemKind::Container)
        }
        _ => Some(ItemKind::Other),
    }
}

/// Returns the items in `stream` with an empty body for each function outside test code.
///
/// The tokens of an item are read up to its first brace group or semicolon. A brace
/// group between `<` and `>` is a const argument, not a body. A brace group after the
/// trailing comma of a `where` clause is a body. The content of a module,
/// an implementation or a trait is searched in the same way. An item with an attribute
/// that mentions `test` stays as it is, together with its content. The new brace group
/// has the span of the removed body, so the spans of the item do not change.
fn remove_function_bodies(stream: TokenStream) -> TokenStream {
    let mut tokens = Vec::new();
    let mut kind = None;
    let mut is_test = false;
    let mut previous: Option<TokenTree> = None;
    // The number of `<` that the header of the item has not closed with `>` yet.
    let mut angle_depth = 0_usize;
    let mut iterator = stream.into_iter().peekable();
    while let Some(token) = iterator.next() {
        let is_attribute = kind.is_none() && is_punctuation(&token, '#');
        if is_attribute {
            tokens.push(token);
            if let Some(bang) = iterator.next_if(|next| is_punctuation(next, '!')) {
                tokens.push(bang);
            }
            if let Some(TokenTree::Group(group)) = iterator.next() {
                is_test |= mentions_test(group.stream());
                tokens.push(TokenTree::Group(group));
            }
            continue;
        }
        if kind.is_none() {
            kind = find_item_kind(&token);
        }
        let is_argument = angle_depth > 0;
        let token = match token {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace && !is_argument => {
                let replacement = match kind {
                    Some(ItemKind::Function) if !is_test => TokenStream::new(),
                    Some(ItemKind::Container) if !is_test => remove_function_bodies(group.stream()),
                    _ => group.stream(),
                };
                let mut new_group = Group::new(Delimiter::Brace, replacement);
                new_group.set_span(group.span());
                kind = None;
                is_test = false;
                previous = None;
                angle_depth = 0;
                tokens.push(TokenTree::Group(new_group));
                continue;
            }
            token if is_punctuation(&token, ';') => {
                kind = None;
                is_test = false;
                angle_depth = 0;
                token
            }
            token => token,
        };
        if is_punctuation(&token, '<') {
            angle_depth += 1;
        } else if is_punctuation(&token, '>')
            && !previous
                .as_ref()
                .is_some_and(|token| is_punctuation(token, '-'))
        {
            // The `>` in `->` does not close an angle bracket.
            angle_depth = angle_depth.saturating_sub(1);
        }
        previous = Some(token.clone());
        tokens.push(token);
    }
    tokens.into_iter().collect()
}

/// Parses `text` as a Rust file.
pub fn parse_rust_file(text: &str) -> RustSyntax {
    // The reduced parse fails for a file with a shebang or a frontmatter, which
    // `syn::parse_file` removes before the parse. Such a file is parsed in full.
    let reduced = TokenStream::from_str(text)
        .ok()
        .and_then(|stream| syn::parse2::<syn::File>(remove_function_bodies(stream)).ok());
    let (file, has_errors) = match reduced.map_or_else(|| syn::parse_file(text), Ok) {
        Ok(file) => (file, false),
        Err(_) => (
            syn::File {
                frontmatter: None,
                shebang: None,
                attrs: Vec::new(),
                items: Vec::new(),
            },
            true,
        ),
    };
    let mut collector = DocumentationCollector::default();
    collector.visit_file(&file);
    RustSyntax {
        documents: group_documentation(collector.lines),
        file,
        has_errors,
    }
}

#[cfg(test)]
mod tests {
    //! Shows how Rust documentation comments are grouped and how syntax errors are handled.
    use super::{
        RustDocument, RustSyntax, find_item_bounds, find_start_line, is_inner_attribute,
        parse_rust_file,
    };
    use proc_macro2::Span;
    use syn::Item;
    use syn::spanned::Spanned;

    /// Parses `text` and returns the syntax.
    fn parse(text: &str) -> RustSyntax {
        parse_rust_file(text)
    }

    /// Consecutive documentation comment lines form one document, and blank comment lines become paragraph breaks.
    #[test]
    fn documentation_comments_are_grouped_by_line() {
        let syntax = parse("//! Module.\n//!\n//! More.\n\n/// Item.\n/// Second.\nfn f() {}\n");
        assert_eq!(syntax.find_document(1).unwrap().text, "Module.\n\nMore.");
        assert!(syntax.find_document(1).unwrap().is_inner);
        assert_eq!(
            syntax.find_document(5).unwrap(),
            &RustDocument {
                line: 5,
                is_inner: false,
                text: "Item.\nSecond.".to_owned()
            }
        );
        assert!(syntax.find_document(2).is_none());
    }

    /// A no-break space in the indentation of a documentation line does not cause a panic.
    #[test]
    fn a_multi_byte_indentation_is_removed_by_characters() {
        let syntax = parse("/// \u{a0}\u{a0}Wide.\n/// \u{a0}\u{a0}Wide.\nfn f() {}\n");
        assert_eq!(syntax.find_document(1).unwrap().text, "Wide.\nWide.");
    }

    /// A documentation attribute whose value is a macro call creates no document.
    #[test]
    fn a_documentation_value_that_is_not_a_literal_is_skipped() {
        let syntax = parse("#[doc = concat!(\"Built\", \" text.\")]\nfn f() {}\n");
        assert!(!syntax.has_errors);
        assert!(syntax.find_document(1).is_none());
    }

    /// A file with a syntax error outside a function body has errors and no items.
    #[test]
    fn a_syntax_error_gives_an_empty_tree() {
        let syntax = parse("fn f( {");
        assert!(syntax.has_errors);
        assert!(syntax.file.items.is_empty());
    }

    /// Adds the name, the statement count and the brace span of each function body in
    /// `items` to `bodies`, with the bodies in modules, implementations and traits.
    fn collect_function_bodies(items: &[Item], bodies: &mut Vec<(String, usize, Span)>) {
        for item in items {
            match item {
                Item::Fn(function) => bodies.push((
                    function.sig.ident.to_string(),
                    function.block.stmts.len(),
                    function.block.brace_token.span.join(),
                )),
                Item::Mod(module) => {
                    if let Some((_, content)) = &module.content {
                        collect_function_bodies(content, bodies);
                    }
                }
                Item::Impl(implementation) => {
                    for item in &implementation.items {
                        if let syn::ImplItem::Fn(function) = item {
                            bodies.push((
                                function.sig.ident.to_string(),
                                function.block.stmts.len(),
                                function.block.brace_token.span.join(),
                            ));
                        }
                    }
                }
                Item::Trait(item_trait) => {
                    for item in &item_trait.items {
                        if let syn::TraitItem::Fn(syn::TraitItemFn {
                            sig,
                            default: Some(block),
                            ..
                        }) = item
                        {
                            bodies.push((
                                sig.ident.to_string(),
                                block.stmts.len(),
                                block.brace_token.span.join(),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The functions outside test code have an empty body with the original brace spans,
    /// and the tests and const arguments keep their content.
    #[test]
    fn function_bodies_outside_tests_are_removed() {
        let text = "#![allow(dead_code)]\n\
/// Docs.\n#[inline]\npub(crate) const unsafe extern \"C\" fn source() { let a = 1; a; }\n\
struct S;\nimpl S { pub fn method(&self) -> u8 { 1 } }\n\
trait T { fn provided(&self) -> u8 { 2 } fn required(&self); }\n\
mod inner { fn nested() { 3; } }\n\
struct Wrapper<const N: usize>;\nfn constant() -> Wrapper<{ 1 + 1 }> { Wrapper }\n\
const VALUE: u8 = { 4 };\nmacro_rules! m { () => { 5 } }\n\
#[test]\nfn single() { 6; }\n\
#[cfg(test)]\nmod tests {\n    fn helper() { 7; }\n}\n";
        let mut bodies = Vec::new();
        collect_function_bodies(&parse(text).file.items, &mut bodies);
        let full = syn::parse_file(text).unwrap();
        let mut full_bodies = Vec::new();
        collect_function_bodies(&full.items, &mut full_bodies);
        let statement_counts: Vec<(&str, usize)> = bodies
            .iter()
            .map(|(name, count, _)| (name.as_str(), *count))
            .collect();
        assert_eq!(
            statement_counts,
            [
                ("source", 0),
                ("method", 0),
                ("provided", 0),
                ("nested", 0),
                ("constant", 0),
                ("single", 1),
                ("helper", 1),
            ]
        );
        for ((_, _, span), (_, _, full_span)) in bodies.iter().zip(&full_bodies) {
            assert_eq!(
                (span.start(), span.end()),
                (full_span.start(), full_span.end())
            );
        }
        let syntax = parse(text);
        assert!(!syntax.has_errors);
        assert_eq!(syntax.find_document(2).unwrap().text, "Docs.");
        // The const argument `{ 1 + 1 }` in the return type keeps its expression.
        assert!(matches!(
            &syntax.file.items[6],
            Item::Fn(constant) if format!("{:?}", constant.sig.output).contains("BinOp::Add")
        ));
    }

    /// A function with a `where` clause that ends with a comma has its body removed,
    /// and the item after it keeps its content.
    #[test]
    fn a_where_clause_with_a_trailing_comma_does_not_hide_the_next_item() {
        let text = "pub fn first<T>(value: T) -> T\nwhere\n    T: Copy,\n{\n    value\n}\n\n\
fn second<F>(function: F) -> u8\nwhere\n    F: Fn() -> u8,\n    T: Wrapper<{ 1 + 1 }>,\n{\n    function()\n}\n\n\
#[cfg(test)]\nmod tests {\n    //! Tests.\n\n    fn helper() { 1; }\n}\n";
        let syntax = parse(text);
        assert!(!syntax.has_errors);
        let mut bodies = Vec::new();
        collect_function_bodies(&syntax.file.items, &mut bodies);
        let statement_counts: Vec<(&str, usize)> = bodies
            .iter()
            .map(|(name, count, _)| (name.as_str(), *count))
            .collect();
        assert_eq!(
            statement_counts,
            [("first", 0), ("second", 0), ("helper", 1)]
        );
        assert!(syntax.find_document(18).is_some());
    }

    /// A syntax error in a removed body is not found, and a file with a shebang or a
    /// byte order mark is parsed as well.
    #[test]
    fn removed_bodies_and_shebangs_are_parsed() {
        let syntax = parse("fn f() { let = ; }\nfn g() {}\n");
        assert!(!syntax.has_errors);
        assert_eq!(syntax.file.items.len(), 2);
        let syntax = parse("#!/usr/bin/env run\nfn f() { 1; }\n");
        assert!(!syntax.has_errors);
        assert!(matches!(
            &syntax.file.items[0],
            Item::Fn(function) if function.block.stmts.len() == 1
        ));
        let syntax = parse("\u{feff}/// Docs.\nfn f() {}\n");
        assert_eq!(syntax.find_document(1).unwrap().text, "Docs.");
    }

    /// The documentation of a function in a `proptest!` call is found at its line.
    #[test]
    fn functions_in_proptest_calls_have_documentation() {
        let syntax = parse(
            "/// Outer.\nproptest! {\n    /// First.\n    /// Second.\n    #[test]\n    fn f(x in 0..5) {}\n}\n\n/// Last.\nfn g() {}\n",
        );
        assert_eq!(syntax.find_document(1).unwrap().text, "Outer.");
        assert_eq!(syntax.find_document(3).unwrap().text, "First.\nSecond.");
        assert_eq!(syntax.find_document(9).unwrap().text, "Last.");
    }

    /// An inner attribute starts with `#!`, and a span starts at the line of its first token.
    #[test]
    fn inner_attributes_and_start_lines_are_found() {
        let file = syn::parse_file("#![forbid(unsafe_code)]\n").unwrap();
        assert!(is_inner_attribute(&file.attrs[0]));
        let function: syn::ItemFn = syn::parse_str("\n\n#[inline]\nfn f() {}\n").unwrap();
        assert!(!is_inner_attribute(&function.attrs[0]));
        assert_eq!(find_start_line(function.attrs[0].span()), 3);
        assert_eq!(find_start_line(function.sig.ident.span()), 4);
    }

    /// The bounds of each item kind start at the first outer attribute and end at the last
    /// token, as the span of all tokens does.
    #[test]
    fn item_bounds_match_the_span_of_all_tokens() {
        let text = "#![allow(dead_code)]\n\
/// Docs.\n#[inline]\npub(crate) const unsafe fn f() {}\nasync fn g() {}\n\
unsafe fn h() {}\nextern \"C\" fn i() {}\nfn j() {}\n\
struct A;\npub struct B(u8);\nstruct C { x: u8 }\nstruct D<T> where T: Copy { x: T }\n\
enum E { X }\npub enum F { Y }\n\
mod m;\npub mod n { #![allow(unused)] }\nmod o {}\n\
use std::fmt;\npub use std::io;\n\
impl A {}\nunsafe impl Send for A {}\n\
const K: u8 = 1;\npub const L: u8 = 2;\nstatic S: u8 = 3;\npub static T: u8 = 4;\n\
type U = u8;\npub type V = u8;\nmacro_rules! w { () => {} }\nextern crate core;\n";
        let file = syn::parse_file(text).unwrap();
        for item in &file.items {
            let span = item.span();
            assert_eq!(find_item_bounds(item), (span.start(), span.end()));
        }
    }
}
