//! Contains `read_proptest_block`, which finds the functions in a `proptest!` call, and
//! `ProptestBlock` and `ProptestFunction`, which describe the call.
//!
//! The arguments of these functions have the form `name in strategy`, so `syn` does not
//! parse them as items. The parser reads the tokens of the call and expands no macro.
//! This module is separate from the Rust frontend, because `rust_syntax` also needs it to
//! collect the documentation of the functions.

use proc_macro2::extra::DelimSpan;
use proc_macro2::{Ident, LineColumn, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Macro, ReturnType, Token, Visibility, braced, parenthesized};

/// A function in a `proptest!` call.
pub struct ProptestFunction {
    /// The attributes, which include the documentation comments.
    pub attributes: Vec<Attribute>,
    /// The function name.
    pub name: Ident,
    /// The tokens between the parentheses of the argument list.
    pub arguments: TokenStream,
    /// The tokens between the braces of the body.
    pub body: TokenStream,
    /// The position of the first token, which can be the start of an attribute.
    pub start: LineColumn,
    /// The position of the first token after the attributes.
    pub header_start: LineColumn,
    /// The position after the closing brace of the body.
    pub end: LineColumn,
}

impl Parse for ProptestFunction {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let start = input.span().start();
        let attributes = input.call(Attribute::parse_outer)?;
        let header_start = input.span().start();
        input.parse::<Visibility>()?;
        input.parse::<Token![fn]>()?;
        let name = input.parse()?;
        let arguments;
        parenthesized!(arguments in input);
        input.parse::<ReturnType>()?;
        let body;
        let brace = braced!(body in input);
        Ok(ProptestFunction {
            attributes,
            name,
            arguments: arguments.parse()?,
            body: body.parse()?,
            start,
            header_start,
            end: brace.span.close().end(),
        })
    }
}

/// The content of a `proptest!` call.
pub struct ProptestBlock {
    /// The inner attributes at the start, such as `#![proptest_config(...)]`.
    pub configuration: Vec<Attribute>,
    /// The functions in source order.
    pub functions: Vec<ProptestFunction>,
    /// The delimiters around the content.
    pub delimiters: DelimSpan,
}

/// Returns the content of a `proptest!` or `proptest::proptest!` call, or `None` for a
/// call to another macro and for content that is not a list of functions, such as a
/// closure.
pub fn read_proptest_block(call: &Macro) -> Option<ProptestBlock> {
    // The check also accepts the path `::proptest::proptest`.
    let segments = &call.path.segments;
    if segments.len() > 2 || segments.iter().any(|segment| segment.ident != "proptest") {
        return None;
    }
    let parse_content = |input: ParseStream<'_>| {
        let configuration = input.call(Attribute::parse_inner)?;
        let mut functions = Vec::new();
        while !input.is_empty() {
            functions.push(input.parse()?);
        }
        Ok(ProptestBlock {
            configuration,
            functions,
            delimiters: *call.delimiter.span(),
        })
    };
    call.parse_body_with(parse_content).ok()
}

#[cfg(test)]
mod tests {
    //! Shows which `proptest!` calls are read as a list of functions.

    use super::{ProptestBlock, ProptestFunction, read_proptest_block};

    /// Reads the content of the macro call in `text`.
    fn read(text: &str) -> Option<ProptestBlock> {
        let item: syn::ItemMacro = syn::parse_str(text).unwrap();
        read_proptest_block(&item.mac)
    }

    /// A block has its configuration and its functions, whatever the form of the arguments.
    #[test]
    fn a_block_contains_functions_with_each_form_of_argument() {
        let block = read(
            "proptest! {
    #![proptest_config(ProptestConfig::with_cases(9))]

    /// Adds.
    #[test]
    fn adds(mut first in 0..9, (second, _) in pairs(), third: u8,) {}

    pub(crate) fn returns() -> Result<(), TestCaseError> { Ok(()) }
}",
        )
        .unwrap();
        assert_eq!(block.configuration.len(), 1);
        assert_eq!(block.delimiters.open().start().line, 1);
        let functions: Vec<(String, usize)> = block
            .functions
            .iter()
            .map(|function| (function.name.to_string(), function.attributes.len()))
            .collect();
        assert_eq!(
            functions,
            [("adds".to_owned(), 2), ("returns".to_owned(), 0)]
        );
    }

    /// The positions of a function are its positions in the source text.
    #[test]
    fn a_function_has_its_source_positions() {
        let block =
            read("proptest! {\n    #[test]\n    pub fn f(x in 0..5) {\n        x;\n    }\n}");
        let function: &ProptestFunction = &block.unwrap().functions[0];
        assert_eq!((function.start.line, function.start.column), (2, 4));
        assert_eq!(
            (function.header_start.line, function.header_start.column),
            (3, 4)
        );
        assert_eq!((function.end.line, function.end.column), (5, 5));
        assert_eq!(function.arguments.to_string(), "x in 0 .. 5");
        assert_eq!(function.body.to_string(), "x ;");
    }

    /// The macro path is `proptest` or `proptest::proptest`, and the block can be empty.
    #[test]
    fn only_the_proptest_macro_is_read() {
        assert!(read("proptest! {}").unwrap().functions.is_empty());
        assert!(read("proptest::proptest! {}").is_some());
        assert!(read("::proptest::proptest!();").is_some());
        assert!(read("other::proptest! {}").is_none());
        assert!(read("proptest::proptest::proptest! {}").is_none());
        assert!(read("property_tests! {}").is_none());
    }

    /// The closure form and incomplete functions are not a list of functions.
    #[test]
    fn other_content_is_not_read() {
        for content in [
            "|(x in 0..5)| { f(x); }",
            "ProptestConfig::with_cases(9), |(x in 0..5)| {}",
            "#[test]",
            "fn f",
            "fn f(x in 0..5);",
            "fn f(x in 0..5) {} struct S;",
        ] {
            assert!(
                read(&format!("proptest!({content});")).is_none(),
                "{content}"
            );
        }
    }
}
