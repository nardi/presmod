//! Contains `scan_cpp`, which reads the declarations, the `#include` directives and the
//! documentation comments of a C/C++ source file, and the types that it returns.
//!
//! The scanner is a single pass that does not preprocess. It never reads a system header
//! and never expands a macro. It reads the declarations in namespaces and `extern "C"`
//! blocks, skips function bodies by counting braces, and treats a class as one item
//! without its members. Preprocessor conditions are not evaluated, so every branch is
//! read, and the scanner restores its scopes at `#else` so that two branches that open
//! different scopes do not leave a scope open. A project needs no compiler setup for
//! this reason, and the price is that the scanner can misread code in which a macro opens
//! a scope or defines a declaration.

use crate::summaries::DefinitionKindName;

/// The kind of a declaration at namespace level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CppKind {
    /// A function declaration or definition.
    Function,
    /// A `class`, `struct`, `union` or `enum`.
    Type,
    /// A `typedef` or a `using` alias.
    Alias,
    /// A variable declaration or definition, which is not `const` or `constexpr`.
    Variable,
    /// A `const` or `constexpr` variable.
    Constant,
}

impl CppKind {
    /// Returns the kind of definition in the project summaries.
    pub const fn definition_kind(self) -> DefinitionKindName {
        match self {
            CppKind::Function => DefinitionKindName::Function,
            CppKind::Type => DefinitionKindName::Class,
            CppKind::Alias | CppKind::Variable | CppKind::Constant => DefinitionKindName::Attribute,
        }
    }
}

/// A declaration or definition at namespace level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CppDeclaration {
    /// The declared name, without the qualifier of an out-of-line definition.
    pub name: String,
    /// The kind of the declaration.
    pub kind: CppKind,
    /// The text from the start of the declaration to the first `;` or `{`, with collapsed
    /// whitespace.
    pub signature: String,
    /// The text of the documentation comment above the declaration.
    pub docs: Option<String>,
    /// The line of the first line of the documentation comment, counted from 1, or 0
    /// when the declaration has no documentation comment.
    pub docs_line: u32,
    /// The enclosing namespaces joined with `::`, or an empty string.
    pub namespace: String,
    /// The qualifier of an out-of-line definition, as in `Parser` for `Parser::run`.
    pub owner: Option<String>,
    /// Whether the declaration has internal linkage: it is `static`, or it is in an
    /// anonymous namespace or in a namespace named `detail` or `internal`.
    pub private: bool,
    /// Whether the declaration defines the name, which is the case for a function with a
    /// body and for a variable with an initializer.
    pub is_definition: bool,
    /// The line of the first token, counted from 1.
    pub line: u32,
    /// The line of the closing brace or semicolon, counted from 1.
    pub end_line: u32,
    /// The byte offset at which the declaration starts.
    pub start: u32,
    /// The byte offset after the end of the declaration.
    pub end: u32,
}

/// An `#include` directive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CppInclude {
    /// The header name between the quotes or the angle brackets.
    pub target: String,
    /// Whether the name is in angle brackets, as in `<vector>`.
    pub angle: bool,
    /// The line, counted from 1.
    pub line: u32,
}

/// A `using namespace` directive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CppUsingNamespace {
    /// The namespace, as in `std::literals`.
    pub namespace: String,
    /// The line, counted from 1.
    pub line: u32,
}

/// A call of an uppercase macro at namespace level, or a nested call of a macro that
/// opens a test section, such as `TEST_CASE("name") { ... }` and `SECTION("name")`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CppMacroCall {
    /// The macro name.
    pub name: String,
    /// The arguments, split at the commas outside nested brackets, with collapsed
    /// whitespace.
    pub arguments: Vec<String>,
    /// The docs above the call.
    pub docs: Option<String>,
    /// The line of the first line of the docs, counted from 1, or 0 when the call has no
    /// docs.
    pub docs_line: u32,
    /// The line of the macro name, counted from 1.
    pub line: u32,
    /// The line of the closing brace, or of the closing parenthesis for a call without a
    /// body, counted from 1.
    pub end_line: u32,
    /// Whether the call is inside the body of another call or of a function.
    pub nested: bool,
}

/// The result of `scan_cpp` for one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CppFile {
    /// The text of the first comment block that is not a license header and not the
    /// documentation of the first declaration.
    pub module_docs: Option<String>,
    /// The first line of the module docs, counted from 1, or 0 without module docs.
    pub module_docs_line: u32,
    /// The last line of the module docs, counted from 1, or 0 without module docs.
    pub module_docs_end_line: u32,
    /// The declarations at namespace level, in source order.
    pub declarations: Vec<CppDeclaration>,
    /// The `#include` directives, in source order.
    pub includes: Vec<CppInclude>,
    /// The `using namespace` directives at namespace level, in source order.
    pub using_namespaces: Vec<CppUsingNamespace>,
    /// The macro calls that can be test cases, in source order.
    pub macro_calls: Vec<CppMacroCall>,
    /// The byte ranges of the identifiers outside comments, strings and directives, in
    /// source order. The list is empty unless the file has a macro call.
    pub identifiers: Vec<(u32, u32)>,
    /// Whether the file has an unterminated comment or string, or an unmatched `}`.
    pub has_errors: bool,
}

/// The macros that open a test section inside a test case.
pub const NESTED_MACROS: [&str; 6] = ["SECTION", "SUBCASE", "GIVEN", "WHEN", "THEN", "AND_THEN"];

/// The words before a `(` that do not name a function.
const NOT_FUNCTION_NAMES: [&str; 9] = [
    "__attribute__",
    "__declspec",
    "alignas",
    "decltype",
    "noexcept",
    "requires",
    "typeof",
    "asm",
    "static_assert",
];

/// The start words of a license header comment, in lowercase.
const LICENSE_MARKERS: [&str; 5] = [
    "copyright",
    "spdx-license-identifier",
    "licensed under",
    "permission is hereby granted",
    "all rights reserved",
];

/// The kind of a lexical token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    /// An identifier or a keyword.
    Ident,
    /// A number literal.
    Number,
    /// A string literal, which includes raw strings.
    Text,
    /// A character literal.
    Char,
    /// A punctuation character, or the pair `::`.
    Punct,
    /// A preprocessor directive, which spans all of its continuation lines.
    Directive,
}

/// A lexical token.
#[derive(Clone, Copy, Debug)]
struct Token {
    /// The kind of the token.
    kind: TokenKind,
    /// The byte offset at which the token starts.
    start: u32,
    /// The byte offset after the end of the token.
    end: u32,
    /// The line of the start, counted from 1.
    line: u32,
}

/// A comment, as the lexer finds it.
#[derive(Clone, Copy, Debug)]
struct Comment {
    /// The byte offset at which the comment starts.
    start: u32,
    /// The byte offset after the end of the comment.
    end: u32,
    /// The line of the start, counted from 1.
    line: u32,
    /// The line of the end, counted from 1.
    end_line: u32,
    /// Whether only whitespace precedes the comment on its line.
    standalone: bool,
}

/// A run of comments that documents the code below it.
struct CommentBlock {
    /// The line of the first comment, counted from 1.
    line: u32,
    /// The line on which the block ends, counted from 1.
    end_line: u32,
    /// The text without the comment markers.
    text: String,
}

/// The tokens and comments of a file.
struct Lexed {
    /// The tokens in source order.
    tokens: Vec<Token>,
    /// The comments in source order.
    comments: Vec<Comment>,
    /// Whether the file has an unterminated comment or string.
    has_errors: bool,
}

/// Returns whether `byte` can be a part of an identifier.
fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

/// Returns the number of the line that follows each line break in `text`, as a count.
fn count_lines(text: &[u8]) -> u32 {
    u32::try_from(text.iter().filter(|byte| **byte == b'\n').count()).unwrap_or(u32::MAX)
}

/// Returns the offset after the raw string that starts at `quote`, or `None` when the
/// string has no valid opening delimiter or no closing delimiter.
fn find_raw_string_end(bytes: &[u8], quote: usize) -> Option<usize> {
    let open = bytes[quote + 1..]
        .iter()
        .take(17)
        .position(|byte| *byte == b'(')?;
    let delimiter = &bytes[quote + 1..quote + 1 + open];
    let mut closing = vec![b')'];
    closing.extend_from_slice(delimiter);
    closing.push(b'"');
    let body = quote + 2 + open;
    let position = bytes[body..]
        .windows(closing.len())
        .position(|window| window == closing.as_slice())?;
    Some(body + position + closing.len())
}

/// Returns the offset after the end of a directive that starts at `start`.
///
/// A directive ends at a line break that no backslash precedes. A block comment inside
/// the directive can span lines, and a line comment ends the directive. A `//` inside a
/// string, as in `#include "a//b.h"`, does not start a comment.
fn find_directive_end(bytes: &[u8], start: usize) -> usize {
    let mut position = start;
    let mut in_string = false;
    while position < bytes.len() {
        match bytes[position] {
            // A backslash continues the directive over a line break, also after a carriage
            // return.
            b'\\' if bytes[position + 1..].starts_with(b"\r\n") => position += 2,
            b'\\' => position += 1,
            b'\n' => return position,
            b'"' => in_string = !in_string,
            b'/' if !in_string && bytes.get(position + 1) == Some(&b'*') => {
                let close = bytes[position + 2..]
                    .windows(2)
                    .position(|window| window == b"*/");
                position = close.map_or(bytes.len(), |offset| position + 2 + offset + 1);
            }
            b'/' if !in_string && bytes.get(position + 1) == Some(&b'/') => {
                // A line comment can continue on the next line after a backslash.
                while position < bytes.len()
                    && !(bytes[position] == b'\n' && !is_continued(bytes, position))
                {
                    position += 1;
                }
                return position;
            }
            _ => {}
        }
        position += 1;
    }
    bytes.len()
}

/// Returns whether the line break at `position` is preceded by a backslash.
fn is_continued(bytes: &[u8], position: usize) -> bool {
    let before = &bytes[..position];
    let before = before.strip_suffix(b"\r").unwrap_or(before);
    before.ends_with(b"\\")
}

/// Reads the tokens and the comments of `text`.
fn lex(text: &str) -> Lexed {
    let bytes = text.as_bytes();
    let mut lexed = Lexed {
        tokens: Vec::new(),
        comments: Vec::new(),
        has_errors: false,
    };
    let mut position = 0;
    let mut line = 1u32;
    // Whether only whitespace and comments precede the position on its line.
    let mut line_is_clean = true;
    // Whether only whitespace precedes the position on its line.
    let mut line_is_blank = true;
    while position < bytes.len() {
        let byte = bytes[position];
        let start = position;
        let start_line = line;
        match byte {
            b'\n' => {
                line += 1;
                position += 1;
                line_is_clean = true;
                line_is_blank = true;
                continue;
            }
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => {
                position += 1;
                continue;
            }
            b'/' if bytes.get(position + 1) == Some(&b'/') => {
                // A line comment continues over a backslash at the end of the line.
                let mut end = position;
                while end < bytes.len() && !(bytes[end] == b'\n' && !is_continued(bytes, end)) {
                    end += 1;
                }
                line += count_lines(&bytes[position..end]);
                lexed.comments.push(Comment {
                    start: position as u32,
                    end: end as u32,
                    line: start_line,
                    end_line: line,
                    standalone: line_is_blank,
                });
                position = end;
                line_is_blank = false;
                continue;
            }
            b'/' if bytes.get(position + 1) == Some(&b'*') => {
                let end = match text[position + 2..].find("*/") {
                    Some(offset) => position + 2 + offset + 2,
                    None => {
                        lexed.has_errors = true;
                        bytes.len()
                    }
                };
                line += count_lines(&bytes[position..end]);
                lexed.comments.push(Comment {
                    start: position as u32,
                    end: end as u32,
                    line: start_line,
                    end_line: line,
                    standalone: line_is_blank,
                });
                position = end;
                line_is_blank = false;
                continue;
            }
            b'#' if line_is_clean => {
                let end = find_directive_end(bytes, position);
                line += count_lines(&bytes[position..end]);
                lexed.tokens.push(Token {
                    kind: TokenKind::Directive,
                    start: position as u32,
                    end: end as u32,
                    line: start_line,
                });
                position = end;
                continue;
            }
            _ => {}
        }
        line_is_clean = false;
        line_is_blank = false;
        let kind = if byte.is_ascii_digit()
            || (byte == b'.' && bytes.get(position + 1).is_some_and(u8::is_ascii_digit))
        {
            position += 1;
            while position < bytes.len() {
                let next = bytes[position];
                let digit_separator = next == b'\''
                    && bytes
                        .get(position + 1)
                        .is_some_and(|after| after.is_ascii_alphanumeric());
                let exponent_sign = matches!(next, b'+' | b'-')
                    && matches!(bytes[position - 1], b'e' | b'E' | b'p' | b'P');
                if is_identifier_byte(next) || next == b'.' || digit_separator || exponent_sign {
                    position += 1;
                } else {
                    break;
                }
            }
            TokenKind::Number
        } else if is_identifier_byte(byte) {
            while position < bytes.len() && is_identifier_byte(bytes[position]) {
                position += 1;
            }
            let word = &text[start..position];
            let is_prefix = matches!(
                word,
                "L" | "u" | "U" | "u8" | "R" | "LR" | "uR" | "UR" | "u8R"
            );
            if is_prefix && bytes.get(position) == Some(&b'"') {
                let raw = word.ends_with('R');
                let end = if raw {
                    find_raw_string_end(bytes, position)
                } else {
                    None
                };
                match end {
                    Some(end) => {
                        line += count_lines(&bytes[position..end]);
                        position = end;
                        TokenKind::Text
                    }
                    None => {
                        position = find_quoted_end(bytes, position, b'"', &mut lexed.has_errors);
                        TokenKind::Text
                    }
                }
            } else {
                TokenKind::Ident
            }
        } else if byte == b'"' {
            position = find_quoted_end(bytes, position, b'"', &mut lexed.has_errors);
            TokenKind::Text
        } else if byte == b'\'' {
            position = find_quoted_end(bytes, position, b'\'', &mut lexed.has_errors);
            TokenKind::Char
        } else if byte == b':' && bytes.get(position + 1) == Some(&b':') {
            position += 2;
            TokenKind::Punct
        } else {
            // A multi-byte character outside a string is part of an identifier, so a
            // punctuation character is one ASCII byte.
            position += 1;
            TokenKind::Punct
        };
        lexed.tokens.push(Token {
            kind,
            start: start as u32,
            end: position as u32,
            line: start_line,
        });
        line += count_lines(&bytes[start..position]);
    }
    lexed
}

/// The keywords of C and C++, and the word `defined` of the preprocessor.
pub(crate) const CPP_KEYWORDS: &[&str] = &[
    "alignas",
    "alignof",
    "and",
    "and_eq",
    "asm",
    "auto",
    "bitand",
    "bitor",
    "bool",
    "break",
    "case",
    "catch",
    "char",
    "char8_t",
    "char16_t",
    "char32_t",
    "class",
    "compl",
    "concept",
    "const",
    "const_cast",
    "consteval",
    "constexpr",
    "constinit",
    "continue",
    "co_await",
    "co_return",
    "co_yield",
    "decltype",
    "default",
    "defined",
    "delete",
    "do",
    "double",
    "dynamic_cast",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "false",
    "final",
    "float",
    "for",
    "friend",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "not",
    "not_eq",
    "nullptr",
    "operator",
    "or",
    "or_eq",
    "override",
    "private",
    "protected",
    "public",
    "register",
    "reinterpret_cast",
    "requires",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "static_cast",
    "struct",
    "switch",
    "template",
    "this",
    "thread_local",
    "throw",
    "true",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "unsigned",
    "using",
    "virtual",
    "void",
    "volatile",
    "wchar_t",
    "while",
    "xor",
    "xor_eq",
    "_Alignas",
    "_Alignof",
    "_Atomic",
    "_Bool",
    "_Complex",
    "_Generic",
    "_Noreturn",
    "_Static_assert",
    "_Thread_local",
];

/// Returns whether the number literal `number` is a floating point literal, which has a
/// fraction or an exponent. A hexadecimal literal has an exponent after `p` and not `e`.
pub(crate) fn is_cpp_float_literal(number: &str) -> bool {
    let lower = number.to_ascii_lowercase();
    let exponent = if lower.starts_with("0x") { 'p' } else { 'e' };
    lower.contains('.') || lower.contains(exponent)
}

/// The kind of a lexeme that `lex_cpp` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LexemeKind {
    /// An identifier or a keyword.
    Identifier,
    /// A number literal.
    Number,
    /// A string literal, which includes the prefix and a raw string.
    String,
    /// A character literal.
    Character,
    /// A punctuation character, or the pair `::`.
    Punctuation,
    /// A preprocessor directive, which spans all of its continuation lines.
    Directive,
    /// A `//` or `/* */` comment.
    Comment,
}

/// A token or comment with its byte range in the source text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lexeme {
    /// The kind of the lexeme.
    pub kind: LexemeKind,
    /// The byte offset at which the lexeme starts.
    pub start: usize,
    /// The byte offset after the end of the lexeme.
    pub end: usize,
}

/// Returns the tokens and comments of `text` in source order. Whitespace between the
/// lexemes is not a lexeme. An unterminated string, character or block comment ends at
/// the end of its line or file.
pub(crate) fn lex_cpp(text: &str) -> Vec<Lexeme> {
    let lexed = lex(text);
    let mut lexemes: Vec<Lexeme> = lexed
        .tokens
        .iter()
        .map(|token| Lexeme {
            kind: match token.kind {
                TokenKind::Ident => LexemeKind::Identifier,
                TokenKind::Number => LexemeKind::Number,
                TokenKind::Text => LexemeKind::String,
                TokenKind::Char => LexemeKind::Character,
                TokenKind::Punct => LexemeKind::Punctuation,
                TokenKind::Directive => LexemeKind::Directive,
            },
            start: token.start as usize,
            end: token.end as usize,
        })
        .collect();
    lexemes.extend(lexed.comments.iter().map(|comment| Lexeme {
        kind: LexemeKind::Comment,
        start: comment.start as usize,
        end: comment.end as usize,
    }));
    lexemes.sort_by_key(|lexeme| lexeme.start);
    lexemes
}

/// Returns the offset after the literal that starts with the quote at `start`.
///
/// A backslash escapes the next byte. A line break ends an unterminated literal and sets
/// `has_errors`, so the scanner recovers at the next line.
fn find_quoted_end(bytes: &[u8], start: usize, quote: u8, has_errors: &mut bool) -> usize {
    let mut position = start + 1;
    while position < bytes.len() {
        match bytes[position] {
            b'\\' => position += 1,
            byte if byte == quote => return position + 1,
            b'\n' => break,
            _ => {}
        }
        position += 1;
    }
    *has_errors = true;
    position.min(bytes.len())
}

/// Returns the text of a comment without its markers.
///
/// The text of a block comment loses the `/*`, the `*/`, the `*` at the start of each
/// line and the common indentation.
fn strip_comment_markers(comment: &str) -> String {
    let lines: Vec<&str> = if let Some(inner) = comment.strip_prefix("/*") {
        let inner = inner.strip_suffix("*/").unwrap_or(inner);
        let inner = inner.strip_prefix(['*', '!']).unwrap_or(inner);
        inner
            .lines()
            .map(|line| {
                let trimmed = line.trim_start();
                trimmed
                    .strip_prefix('*')
                    .map_or(line, |rest| rest.strip_prefix(' ').unwrap_or(rest))
            })
            .collect()
    } else {
        let inner = comment.strip_prefix("//").unwrap_or(comment);
        let inner = inner.strip_prefix(['/', '!']).unwrap_or(inner);
        vec![inner.strip_prefix(' ').unwrap_or(inner)]
    };
    lines.join("\n")
}

/// Returns the text of `lines` without the common indentation, the divider lines and the
/// blank lines at the start and at the end.
fn clean_comment_lines(lines: &[String]) -> String {
    let is_divider = |line: &str| {
        let trimmed = line.trim();
        trimmed.len() >= 3
            && trimmed
                .chars()
                .all(|c| matches!(c, '-' | '=' | '*' | '#' | '/'))
    };
    let kept: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| !is_divider(line))
        .collect();
    let indent = kept
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    let text: Vec<&str> = kept
        .iter()
        .map(|line| line.get(indent..).unwrap_or("").trim_end())
        .collect();
    text.join("\n").trim().to_owned()
}

/// Joins the standalone comments of `lexed` into blocks.
///
/// Adjacent line comments form one block. A block comment is a block of its own. A
/// comment that follows code on its line is not part of any block, so a note at the end
/// of a line does not become documentation.
fn collect_comment_blocks(text: &str, comments: &[Comment]) -> Vec<CommentBlock> {
    let mut blocks: Vec<CommentBlock> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut open: Option<(u32, u32)> = None;
    let finish =
        |blocks: &mut Vec<CommentBlock>, lines: &mut Vec<String>, open: &mut Option<(u32, u32)>| {
            if let Some((line, end_line)) = open.take() {
                blocks.push(CommentBlock {
                    line,
                    end_line,
                    text: clean_comment_lines(lines),
                });
            }
            lines.clear();
        };
    for comment in comments.iter().filter(|comment| comment.standalone) {
        let source = &text[comment.start as usize..comment.end as usize];
        let is_line_comment = source.starts_with("//");
        let continues = is_line_comment
            && open.is_some_and(|(_, end_line)| end_line + 1 == comment.line)
            && lines.last().is_some();
        if !continues {
            finish(&mut blocks, &mut lines, &mut open);
            open = Some((comment.line, comment.end_line));
        }
        if let Some((_, end_line)) = open.as_mut() {
            *end_line = comment.end_line;
        }
        let stripped = strip_comment_markers(source);
        lines.extend(stripped.split('\n').map(str::to_owned));
        if !is_line_comment {
            finish(&mut blocks, &mut lines, &mut open);
        }
    }
    finish(&mut blocks, &mut lines, &mut open);
    blocks
}

/// Returns whether the text of a comment block is a license header.
fn is_license_block(block: &str) -> bool {
    let lowercase = block.to_lowercase();
    lowercase
        .lines()
        .take(6)
        .any(|line| LICENSE_MARKERS.iter().any(|marker| line.contains(marker)))
}

/// Returns `text` with each run of whitespace replaced by one space.
fn collapse_whitespace(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !result.is_empty() {
            result.push(' ');
        }
        result.push_str(word);
    }
    result
}

/// The open scope at namespace level.
#[derive(Clone, Debug)]
struct Scope {
    /// The namespace name, or an empty string for an anonymous namespace and for an
    /// `extern "C"` block.
    name: String,
    /// Whether the scope is an anonymous namespace or a namespace for internal names.
    private: bool,
    /// Whether the scope is a namespace, and not an `extern "C"` block.
    is_namespace: bool,
}

/// A saved state of the scopes at an `#if` directive.
struct ConditionState {
    /// The scopes when the condition opened.
    scopes: Vec<Scope>,
}

/// The state of the parser, which reads the tokens at namespace level.
struct Parser<'t> {
    /// The source text.
    text: &'t str,
    /// The tokens of the file.
    tokens: Vec<Token>,
    /// The comment blocks of the file.
    blocks: Vec<CommentBlock>,
    /// The open scopes.
    scopes: Vec<Scope>,
    /// The scopes at each open `#if` directive.
    conditions: Vec<ConditionState>,
    /// The result.
    file: CppFile,
}

impl<'t> Parser<'t> {
    /// Returns the text of a token.
    fn token_text(&self, index: usize) -> &'t str {
        let token = self.tokens[index];
        &self.text[token.start as usize..token.end as usize]
    }

    /// Returns whether the token at `index` is the punctuation `punct`.
    fn is_punct(&self, index: usize, punct: &str) -> bool {
        self.tokens[index].kind == TokenKind::Punct && self.token_text(index) == punct
    }

    /// Returns whether the token at `index` is the identifier `word`.
    fn is_word(&self, index: usize, word: &str) -> bool {
        self.tokens[index].kind == TokenKind::Ident && self.token_text(index) == word
    }

    /// Returns the documentation comment of the code that starts on `line`.
    fn find_docs(&self, line: u32) -> Option<&CommentBlock> {
        self.blocks
            .iter()
            .find(|block| block.end_line + 1 == line)
            .filter(|block| !block.text.is_empty())
    }

    /// Returns the namespaces of the open scopes joined with `::`.
    fn current_namespace(&self) -> String {
        let names: Vec<&str> = self
            .scopes
            .iter()
            .filter(|scope| scope.is_namespace && !scope.name.is_empty())
            .map(|scope| scope.name.as_str())
            .collect();
        names.join("::")
    }

    /// Returns the index after the `}` that closes the `{` at `open`, and records the
    /// macros that open a test section inside the braces.
    fn skip_braces(&mut self, open: usize) -> usize {
        let mut depth = 0usize;
        let mut index = open;
        while index < self.tokens.len() {
            if self.is_punct(index, "{") {
                depth += 1;
            } else if self.is_punct(index, "}") {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            } else if self.tokens[index].kind == TokenKind::Ident
                && NESTED_MACROS.contains(&self.token_text(index))
                && index + 1 < self.tokens.len()
                && self.is_punct(index + 1, "(")
            {
                // The call reads its own body, so the loop continues after it.
                index = self.read_macro_call(index, true);
                continue;
            }
            index += 1;
        }
        index
    }

    /// Reads the macro call that starts at the identifier `name` and records it.
    ///
    /// The call has a body when a `{` follows the closing parenthesis. The result is the
    /// index of the token after the call, or after the body.
    fn read_macro_call(&mut self, name: usize, nested: bool) -> usize {
        let open = name + 1;
        let mut depth = 0usize;
        let mut index = open;
        let mut arguments = Vec::new();
        let mut argument_start = self.tokens[open].end as usize;
        while index < self.tokens.len() {
            if self.is_punct(index, "(") || self.is_punct(index, "[") || self.is_punct(index, "{") {
                depth += 1;
            } else if self.is_punct(index, ")")
                || self.is_punct(index, "]")
                || self.is_punct(index, "}")
            {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if depth == 1 && self.is_punct(index, ",") {
                arguments.push(collapse_whitespace(
                    &self.text[argument_start..self.tokens[index].start as usize],
                ));
                argument_start = self.tokens[index].end as usize;
            }
            index += 1;
        }
        let close = index.min(self.tokens.len() - 1);
        let last =
            collapse_whitespace(&self.text[argument_start..self.tokens[close].start as usize]);
        if !last.is_empty() || !arguments.is_empty() {
            arguments.push(last);
        }
        let line = self.tokens[name].line;
        // The call is stored before its body is read, so that the calls in the body
        // follow it in source order.
        let slot = self.file.macro_calls.len();
        let docs = self.find_docs(line);
        let docs_line = docs.map_or(0, |block| block.line);
        let docs = docs.map(|block| block.text.clone());
        self.file.macro_calls.push(CppMacroCall {
            name: self.token_text(name).to_owned(),
            arguments,
            docs,
            docs_line,
            line,
            end_line: self.tokens[close].line,
            nested,
        });
        let mut end = close + 1;
        if end < self.tokens.len() && self.is_punct(end, "{") {
            end = self.skip_braces(end);
            self.file.macro_calls[slot].end_line = self.tokens[end - 1].line;
        }
        end
    }
}

/// Returns the declarations, includes and comments of the C/C++ source `text`.
///
/// The scan collects the byte ranges of the identifiers when the file has a macro call,
/// because a test file needs them for the names that its demonstrations use.
pub fn scan_cpp(text: &str) -> CppFile {
    let lexed = lex(text);
    let blocks = collect_comment_blocks(text, &lexed.comments);
    let mut parser = Parser {
        text,
        tokens: lexed.tokens,
        blocks,
        scopes: Vec::new(),
        conditions: Vec::new(),
        file: CppFile {
            has_errors: lexed.has_errors,
            ..CppFile::default()
        },
    };
    parser.read_namespace_level();
    parser.assign_module_docs();
    if !parser.file.macro_calls.is_empty() {
        parser.file.identifiers = parser
            .tokens
            .iter()
            .filter(|token| token.kind == TokenKind::Ident)
            .map(|token| (token.start, token.end))
            .collect();
    }
    parser.file
}

impl Parser<'_> {
    /// Reads the tokens at namespace level and records the declarations.
    fn read_namespace_level(&mut self) {
        let mut statement: Vec<usize> = Vec::new();
        // The nesting of parentheses and brackets in the statement.
        let mut depth = 0usize;
        // Whether the statement has a body of a type, which a semicolon ends.
        let mut has_block = false;
        let mut index = 0;
        while index < self.tokens.len() {
            let token = self.tokens[index];
            match token.kind {
                TokenKind::Directive => {
                    self.read_directive(index);
                    index += 1;
                    continue;
                }
                TokenKind::Punct => {}
                _ => {
                    statement.push(index);
                    index += 1;
                    continue;
                }
            }
            let punct = self.token_text(index);
            match punct {
                "(" | "[" => depth += 1,
                ")" | "]" => {
                    depth = depth.saturating_sub(1);
                    statement.push(index);
                    index += 1;
                    if depth == 0 && self.ends_macro_call(&statement, index) {
                        self.finish_macro_call(&statement);
                        statement.clear();
                        has_block = false;
                    }
                    continue;
                }
                ";" if depth == 0 => {
                    self.finish_statement(&statement, index, has_block);
                    statement.clear();
                    has_block = false;
                    index += 1;
                    continue;
                }
                "{" if depth == 0 => {
                    let (next, clear) = self.read_block(&mut statement, index);
                    has_block = !clear;
                    if clear {
                        statement.clear();
                    }
                    index = next;
                    continue;
                }
                "}" if depth == 0 => {
                    if !statement.is_empty() {
                        self.finish_statement(&statement, index, has_block);
                        statement.clear();
                        has_block = false;
                    }
                    if self.scopes.pop().is_none() {
                        self.file.has_errors = true;
                    }
                    index += 1;
                    continue;
                }
                _ => {}
            }
            statement.push(index);
            index += 1;
        }
        // A macro call at the end of the file, such as `BOOST_AUTO_TEST_SUITE_END()`,
        // has no token after it.
        if let Some(last) = statement.last().copied() {
            self.finish_statement(&statement, last, has_block);
        }
    }
}

/// A function name that `find_function_name` found.
struct FunctionName {
    /// The position of the first token of the qualified name in the statement.
    position: usize,
    /// The name without the qualifier.
    name: String,
    /// The qualifier, as in `Parser` for `Parser::run`.
    owner: Option<String>,
}

/// Returns whether `word` is the name of a macro: uppercase letters, digits and
/// underscores, with at least two characters.
fn is_macro_name(word: &str) -> bool {
    word.len() >= 2
        && word
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && word.bytes().any(|byte| byte.is_ascii_uppercase())
}

impl Parser<'_> {
    /// Records an `#include`, or saves or restores the scopes for a condition.
    fn read_directive(&mut self, index: usize) {
        let token = self.tokens[index];
        let text = self.text[token.start as usize..token.end as usize]
            .trim_start_matches('#')
            .trim_start();
        let word_end = text
            .find(|character: char| !character.is_ascii_alphanumeric() && character != '_')
            .unwrap_or(text.len());
        let (word, rest) = text.split_at(word_end);
        match word {
            "include" => {
                let rest = rest.trim();
                let (angle, closing) = match rest.chars().next() {
                    Some('"') => (false, '"'),
                    Some('<') => (true, '>'),
                    _ => return,
                };
                if let Some(length) = rest[1..].find(closing) {
                    self.file.includes.push(CppInclude {
                        target: rest[1..=length].to_owned(),
                        angle,
                        line: token.line,
                    });
                }
            }
            "if" | "ifdef" | "ifndef" => self.conditions.push(ConditionState {
                scopes: self.scopes.clone(),
            }),
            // Each branch starts with the scopes that the condition found.
            "else" | "elif" | "elifdef" | "elifndef" => {
                if let Some(state) = self.conditions.last() {
                    self.scopes.clone_from(&state.scopes);
                }
            }
            "endif" => {
                self.conditions.pop();
            }
            _ => {}
        }
    }

    /// Returns the position in `statement` after a `template <...>` prefix, or 0 when
    /// the statement has no prefix. The second value is true for `template <>`.
    fn skip_template_prefix(&self, statement: &[usize]) -> (usize, bool) {
        let mut position = 0;
        let mut empty = false;
        while position + 1 < statement.len()
            && self.is_word(statement[position], "template")
            && self.is_punct(statement[position + 1], "<")
        {
            let mut angle = 0usize;
            let mut paren = 0usize;
            let mut length = 0;
            for (offset, token) in statement[position + 1..].iter().enumerate() {
                if self.is_punct(*token, "(") {
                    paren += 1;
                } else if self.is_punct(*token, ")") {
                    paren = paren.saturating_sub(1);
                } else if paren == 0 && self.is_punct(*token, "<") {
                    angle += 1;
                } else if paren == 0 && self.is_punct(*token, ">") {
                    angle -= 1;
                    if angle == 0 {
                        length = offset + 1;
                        break;
                    }
                }
            }
            if length == 0 {
                return (statement.len(), false);
            }
            empty = length == 2;
            position += 1 + length;
        }
        (position, empty)
    }

    /// Returns the position of the first `(` at depth 0 in `tokens`, if any.
    fn find_first_paren(&self, tokens: &[usize]) -> Option<usize> {
        let mut depth = 0usize;
        for (position, token) in tokens.iter().enumerate() {
            if self.is_punct(*token, "[") {
                depth += 1;
            } else if self.is_punct(*token, "]") {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && self.is_punct(*token, "(") {
                return Some(position);
            }
        }
        None
    }

    /// Returns whether `tokens` contain an `=` at depth 0 that starts an initializer.
    ///
    /// An `=` in the name of an `operator=` or after the parameter list of a function is
    /// not an initializer, so the search stops at the first `(` at depth 0.
    fn has_initializer(&self, tokens: &[usize]) -> bool {
        let end = self.find_first_paren(tokens).unwrap_or(tokens.len());
        let mut depth = 0usize;
        tokens[..end].iter().enumerate().any(|(position, token)| {
            if self.is_punct(*token, "[") {
                depth += 1;
            } else if self.is_punct(*token, "]") {
                depth = depth.saturating_sub(1);
            }
            depth == 0
                && self.is_punct(*token, "=")
                && !tokens[..position]
                    .iter()
                    .any(|earlier| self.is_word(*earlier, "operator"))
        })
    }

    /// Finds the name of the function that `tokens` declare.
    fn find_function_name(&self, tokens: &[usize]) -> Option<FunctionName> {
        let mut depth = 0usize;
        let mut position = 0;
        while position < tokens.len() {
            let token = tokens[position];
            if self.is_punct(token, "[") {
                depth += 1;
            } else if self.is_punct(token, "]") || self.is_punct(token, ")") {
                depth = depth.saturating_sub(1);
            } else if self.is_punct(token, "(") {
                if depth == 0
                    && position > 0
                    && let Some(found) = self.read_name_before(tokens, position)
                {
                    return Some(found);
                }
                depth += 1;
            }
            position += 1;
        }
        None
    }

    /// Returns the function name that ends before the `(` at `paren`, if the tokens
    /// before it can be a name.
    fn read_name_before(&self, tokens: &[usize], paren: usize) -> Option<FunctionName> {
        let previous = tokens[paren - 1];
        let mut first = paren - 1;
        let mut name = if self.tokens[previous].kind == TokenKind::Ident {
            let word = self.token_text(previous);
            if NOT_FUNCTION_NAMES.contains(&word) {
                return None;
            }
            if word == "operator"
                && paren + 1 < tokens.len()
                && self.is_punct(tokens[paren + 1], ")")
            {
                "operator()".to_owned()
            } else if first > 0 && self.is_word(tokens[first - 1], "operator") {
                first -= 1;
                format!("operator {word}")
            } else {
                word.to_owned()
            }
        } else {
            // An operator name, such as `operator==`, has punctuation after the keyword.
            let keyword = (paren.saturating_sub(3)..paren - 1)
                .rev()
                .find(|candidate| self.is_word(tokens[*candidate], "operator"))?;
            first = keyword;
            let symbol: String = tokens[keyword + 1..paren]
                .iter()
                .map(|token| self.token_text(*token))
                .collect();
            format!("operator{symbol}")
        };
        if first > 0 && self.is_punct(tokens[first - 1], "~") {
            first -= 1;
            name.insert(0, '~');
        }
        let name_start = first;
        // Each `Qualifier::` before the name belongs to the owner.
        while first >= 2 && self.is_punct(tokens[first - 1], "::") {
            first = self.find_qualifier_start(tokens, first - 2);
        }
        let owner = (first < name_start).then(|| {
            let start = self.tokens[tokens[first]].start as usize;
            let end = self.tokens[tokens[name_start - 1]].start as usize;
            self.text[start..end].replace(char::is_whitespace, "")
        });
        Some(FunctionName {
            position: first,
            name,
            owner,
        })
    }

    /// Returns the position of the first token of the qualifier part that ends at `last`.
    ///
    /// A part is an identifier, possibly with template arguments after it.
    fn find_qualifier_start(&self, tokens: &[usize], last: usize) -> usize {
        let mut position = last;
        if self.is_punct(tokens[position], ">") {
            let mut angle = 0usize;
            loop {
                if self.is_punct(tokens[position], ">") {
                    angle += 1;
                } else if self.is_punct(tokens[position], "<") {
                    angle -= 1;
                }
                if angle == 0 || position == 0 {
                    break;
                }
                position -= 1;
            }
            position = position.saturating_sub(1);
        }
        position
    }

    /// Returns whether the statement `statement`, which ends before the token at `next`,
    /// is a complete call of an uppercase macro without a semicolon.
    fn ends_macro_call(&self, statement: &[usize], next: usize) -> bool {
        statement.len() >= 3
            && self.tokens[statement[0]].kind == TokenKind::Ident
            && is_macro_name(self.token_text(statement[0]))
            && self.is_punct(statement[1], "(")
            && next < self.tokens.len()
            && matches!(
                self.tokens[next].kind,
                TokenKind::Ident | TokenKind::Directive
            )
    }

    /// Records the macro call in `statement`, which has no body.
    fn finish_macro_call(&mut self, statement: &[usize]) {
        self.read_macro_call(statement[0], false);
    }

    /// Returns whether `head` starts the declaration of a `class`, `struct`, `union` or
    /// `enum`.
    ///
    /// A parenthesis in the head is only allowed in an attribute, as in
    /// `struct alignas(16) Vector`, because a function that returns a type, as in
    /// `struct stat *get()`, has a parenthesis after its name.
    fn is_type_head(&self, head: &[usize]) -> bool {
        let has_keyword = head.iter().take(4).any(|token| {
            matches!(
                self.token_text(*token),
                "class" | "struct" | "union" | "enum"
            )
        });
        let attribute_only = match self.find_first_paren(head) {
            None => true,
            Some(paren) => {
                paren > 0 && NOT_FUNCTION_NAMES.contains(&self.token_text(head[paren - 1]))
            }
        };
        has_keyword && attribute_only
    }

    /// Reads the block that opens at the `{` at `open` and records what the statement
    /// before it declares.
    ///
    /// The result is the index after the block. The second value is true when the block
    /// ends the statement, and false when the statement continues after the block, as in
    /// `struct Point { int x; } origin;`. In the second case the statement receives the
    /// closing brace as its last token.
    fn read_block(&mut self, statement: &mut Vec<usize>, open: usize) -> (usize, bool) {
        let (prefix, _) = self.skip_template_prefix(statement);
        let head: Vec<usize> = statement[prefix..].to_vec();
        let first_word = head.first().map(|token| self.token_text(*token));
        let is_namespace = first_word == Some("namespace")
            || (first_word == Some("inline")
                && head
                    .get(1)
                    .is_some_and(|token| self.is_word(*token, "namespace")));
        if is_namespace {
            self.open_namespace(&head);
            return (open + 1, true);
        }
        if head.len() == 2
            && first_word == Some("extern")
            && self.tokens[head[1]].kind == TokenKind::Text
        {
            self.scopes.push(Scope {
                name: String::new(),
                private: false,
                is_namespace: false,
            });
            return (open + 1, true);
        }
        let has_paren = self.find_first_paren(&head).is_some();
        // A brace after a constructor initializer, as in `Point() : x{0} {`, is the
        // initializer of a member and not the body.
        let after_colon = has_paren
            && head.iter().any(|token| self.is_punct(*token, ":"))
            && head.last().is_some_and(|last| {
                self.tokens[*last].kind == TokenKind::Ident || self.is_punct(*last, ">")
            });
        let continues = self.is_type_head(&head)
            || self.has_initializer(&head)
            || after_colon
            || first_word == Some("typedef")
            || (!has_paren && head.len() >= 2);
        if continues {
            let next = self.skip_braces(open);
            statement.push(next - 1);
            return (next, false);
        }
        if has_paren {
            let macro_name = self
                .find_function_name(&head)
                .filter(|found| found.position == 0 && found.owner.is_none())
                .filter(|found| is_macro_name(&found.name));
            if macro_name.is_some() {
                return (self.read_macro_call(head[0], false), true);
            }
            let next = self.skip_braces(open);
            self.record_function(statement, prefix, open, next - 1);
            return (next, true);
        }
        (self.skip_braces(open), true)
    }

    /// Opens the scope of the namespace that `head` declares.
    fn open_namespace(&mut self, head: &[usize]) {
        let names: Vec<&str> = head
            .iter()
            .filter(|token| self.tokens[**token].kind == TokenKind::Ident)
            .map(|token| self.token_text(*token))
            .filter(|word| !matches!(*word, "inline" | "namespace"))
            .collect();
        let name = names.join("::");
        let private = name.is_empty()
            || names
                .iter()
                .any(|word| matches!(*word, "detail" | "internal"));
        self.scopes.push(Scope {
            name,
            private,
            is_namespace: true,
        });
    }

    /// Returns whether a scope that is open has internal linkage.
    fn in_private_scope(&self) -> bool {
        self.scopes.iter().any(|scope| scope.private)
    }

    /// Records the declaration that spans `statement`, which ends at the token `last`.
    ///
    /// The signature ends at the byte offset `stop`.
    fn record(
        &mut self,
        statement: &[usize],
        parts: (CppKind, String, Option<String>),
        is_definition: bool,
        stop: u32,
        last: usize,
    ) {
        let (kind, name, owner) = parts;
        let first = self.tokens[statement[0]];
        let before_name = statement
            .iter()
            .take_while(|token| self.token_text(**token) != name)
            .any(|token| self.is_word(*token, "static"));
        let docs = self.find_docs(first.line);
        let docs_line = docs.map_or(0, |block| block.line);
        let docs = docs.map(|block| block.text.clone());
        let declaration = CppDeclaration {
            name,
            kind,
            signature: collapse_whitespace(&self.text[first.start as usize..stop as usize]),
            docs,
            docs_line,
            namespace: self.current_namespace(),
            owner,
            private: before_name || self.in_private_scope(),
            is_definition,
            line: first.line,
            end_line: self.tokens[last].line,
            start: first.start,
            end: self.tokens[last].end,
        };
        self.file.declarations.push(declaration);
    }

    /// Records the function that the statement before the `{` at `open` defines.
    fn record_function(&mut self, statement: &[usize], prefix: usize, open: usize, close: usize) {
        let head = &statement[prefix..];
        let Some(found) = self.find_function_name(head) else {
            return;
        };
        let stop = self.tokens[open].start;
        self.record(
            statement,
            (CppKind::Function, found.name, found.owner),
            true,
            stop,
            close,
        );
    }

    /// Records what a statement that ends at the token `end` declares. The token is the
    /// `;` or the `}` that closes the scope.
    fn finish_statement(&mut self, statement: &[usize], end: usize, has_block: bool) {
        let (prefix, is_specialization) = self.skip_template_prefix(statement);
        if is_specialization || prefix >= statement.len() {
            return;
        }
        let mut head: Vec<usize> = statement[prefix..].to_vec();
        let stop = self.tokens[end].start;
        let word = self.token_text(head[0]);
        match word {
            "static_assert" | "friend" | "namespace" => return,
            "using" => {
                self.finish_using(statement, &head, end);
                return;
            }
            "typedef" => {
                let name = self.find_typedef_name(&head);
                if let Some(name) = name {
                    self.record(statement, (CppKind::Alias, name, None), true, stop, end);
                }
                return;
            }
            "extern" if head.len() > 2 && self.tokens[head[1]].kind == TokenKind::Text => {
                head.drain(..2);
            }
            _ => {}
        }
        if self.is_type_head(&head) {
            // A type without a body is a forward declaration, or a use in a declaration
            // such as `struct stat buffer;`.
            if has_block {
                if let Some(name) = self.find_type_name(&head) {
                    self.record(statement, (CppKind::Type, name, None), true, stop, end);
                }
                return;
            }
            let word_count = head
                .iter()
                .filter(|token| {
                    self.tokens[**token].kind == TokenKind::Ident
                        && !matches!(
                            self.token_text(**token),
                            "class" | "struct" | "union" | "enum"
                        )
                })
                .count();
            if word_count <= 1 {
                return;
            }
        }
        if let Some(paren) = self.find_first_paren(&head)
            && !self.has_initializer(&head[..paren])
        {
            self.finish_function_statement(statement, &head, end, stop);
            return;
        }
        self.finish_variable(statement, &head, end, stop);
    }

    /// Records a `using` alias, or a `using namespace` directive.
    fn finish_using(&mut self, statement: &[usize], head: &[usize], end: usize) {
        let stop = self.tokens[end].start;
        if head.len() > 1 && self.is_word(head[1], "namespace") {
            let start = self.tokens[head[1]].end as usize;
            self.file.using_namespaces.push(CppUsingNamespace {
                namespace: collapse_whitespace(&self.text[start..stop as usize]),
                line: self.tokens[head[0]].line,
            });
        } else if head.len() > 2
            && self.tokens[head[1]].kind == TokenKind::Ident
            && self.is_punct(head[2], "=")
        {
            let name = self.token_text(head[1]).to_owned();
            self.record(statement, (CppKind::Alias, name, None), true, stop, end);
        }
    }

    /// Returns the name that a `typedef` declares.
    fn find_typedef_name(&self, head: &[usize]) -> Option<String> {
        // The name of a function pointer type is the identifier after `*` in the first
        // parentheses, as in `typedef int (*callback)(int)`.
        if let Some(paren) = self.find_first_paren(head)
            && let Some(star) = head[paren..]
                .iter()
                .position(|token| self.is_punct(*token, "*"))
            && let Some(name) = head.get(paren + star + 1)
            && self.tokens[*name].kind == TokenKind::Ident
        {
            return Some(self.token_text(*name).to_owned());
        }
        head.iter()
            .rev()
            .find(|token| self.tokens[**token].kind == TokenKind::Ident)
            .map(|token| self.token_text(*token).to_owned())
    }

    /// Returns the name of a `class`, `struct`, `union` or `enum` in `head`.
    fn find_type_name(&self, head: &[usize]) -> Option<String> {
        let keyword = head.iter().position(|token| {
            matches!(
                self.token_text(*token),
                "class" | "struct" | "union" | "enum"
            )
        })?;
        // The name is the last identifier before the base list, the `final` keyword or
        // the body. Export macros and attributes can precede it.
        let mut name = None;
        for token in &head[keyword + 1..] {
            let word = self.token_text(*token);
            if self.is_punct(*token, ":")
                || self.is_punct(*token, "<")
                || self.is_punct(*token, "}")
            {
                break;
            }
            if self.tokens[*token].kind == TokenKind::Ident && !matches!(word, "class" | "final") {
                name = Some(word.to_owned());
            }
        }
        name
    }

    /// Records the function declaration in `head`, which ends with a semicolon.
    fn finish_function_statement(
        &mut self,
        statement: &[usize],
        head: &[usize],
        end: usize,
        stop: u32,
    ) {
        let Some(found) = self.find_function_name(head) else {
            return;
        };
        if found.position == 0 && found.owner.is_none() && is_macro_name(&found.name) {
            self.finish_macro_call(head);
            return;
        }
        if found.position == 0 && found.owner.is_none() {
            return;
        }
        self.record(
            statement,
            (CppKind::Function, found.name, found.owner),
            false,
            stop,
            end,
        );
    }

    /// Records the variable that `head` declares, if it declares one.
    fn finish_variable(&mut self, statement: &[usize], head: &[usize], end: usize, stop: u32) {
        let mut depth = 0usize;
        let mut name = None;
        let mut position_of_name = 0;
        for (position, token) in head.iter().enumerate() {
            // Brackets and template arguments can contain commas and colons.
            if self.is_punct(*token, "[") || self.is_punct(*token, "<") {
                depth += 1;
            } else if self.is_punct(*token, "]") || self.is_punct(*token, ">") {
                depth = depth.saturating_sub(1);
            } else if depth == 0
                && (self.is_punct(*token, "=")
                    || self.is_punct(*token, ",")
                    || self.is_punct(*token, ":"))
            {
                break;
            } else if depth == 0 && self.tokens[*token].kind == TokenKind::Ident {
                name = Some(self.token_text(*token));
                position_of_name = position;
            }
        }
        let Some(name) = name.filter(|_| position_of_name > 0) else {
            return;
        };
        let is_constant = head[..position_of_name]
            .iter()
            .any(|token| matches!(self.token_text(*token), "const" | "constexpr"));
        let kind = if is_constant {
            CppKind::Constant
        } else {
            CppKind::Variable
        };
        let is_definition = head.iter().any(|token| self.is_punct(*token, "="))
            && !head.iter().any(|token| self.is_word(*token, "extern"));
        self.record(
            statement,
            (kind, name.to_owned(), None),
            is_definition,
            stop,
            end,
        );
    }

    /// Sets the module docs to the first comment block that is not a license header and
    /// not the documentation of the first declaration.
    fn assign_module_docs(&mut self) {
        let first_declaration = self
            .file
            .declarations
            .iter()
            .map(|declaration| declaration.line)
            .chain(self.file.macro_calls.iter().map(|call| call.line))
            .min();
        let first_include = self.file.includes.iter().map(|include| include.line).min();
        let limit = first_declaration
            .into_iter()
            .chain(first_include)
            .min()
            .unwrap_or(u32::MAX);
        let found = self
            .blocks
            .iter()
            .filter(|block| block.line < limit)
            .filter(|block| first_declaration != Some(block.end_line + 1))
            .find(|block| !block.text.is_empty() && !is_license_block(&block.text));
        if let Some(block) = found {
            self.file.module_docs = Some(block.text.clone());
            self.file.module_docs_line = block.line;
            self.file.module_docs_end_line = block.end_line;
        }
    }
}

#[cfg(test)]
mod tests {
    //! Shows which declarations, directives, comments and macro calls the scanner reads.
    use super::{
        CPP_KEYWORDS, CppDeclaration, CppFile, CppInclude, CppKind, CppMacroCall,
        CppUsingNamespace, Lexeme, LexemeKind, NESTED_MACROS, is_cpp_float_literal, lex_cpp,
        scan_cpp,
    };
    use crate::summaries::DefinitionKindName;

    /// Returns the names and kinds of the declarations that `scan_cpp` finds in `text`.
    fn scan_names(text: &str) -> Vec<(String, CppKind)> {
        scan_cpp(text)
            .declarations
            .into_iter()
            .map(|declaration| (declaration.name, declaration.kind))
            .collect()
    }

    /// Returns the names of the declarations that `scan_cpp` finds in `text`.
    fn scan_name_list(text: &str) -> Vec<String> {
        scan_names(text).into_iter().map(|(name, _)| name).collect()
    }

    /// `scan_cpp` reads functions, types, aliases, variables and constants.
    #[test]
    fn scan_cpp_reads_each_kind_of_declaration() {
        let text = "\
int add(int left, int right);
class Widget { int member; };
struct Point { int x; } origin;
enum class Color : int { Red, Green };
union Number { int whole; float real; };
typedef unsigned long size_type;
typedef int (*callback)(int);
typedef struct Node { int value; } Node;
using Index = unsigned;
const int limit = 3;
constexpr double ratio = 0.5;
extern int counter;
int total = 0;
int table[4] = {1, 2, 3, 4};
Point corner{1, 2};
";
        assert_eq!(
            scan_names(text),
            vec![
                ("add".to_owned(), CppKind::Function),
                ("Widget".to_owned(), CppKind::Type),
                ("Point".to_owned(), CppKind::Type),
                ("Color".to_owned(), CppKind::Type),
                ("Number".to_owned(), CppKind::Type),
                ("size_type".to_owned(), CppKind::Alias),
                ("callback".to_owned(), CppKind::Alias),
                ("Node".to_owned(), CppKind::Alias),
                ("Index".to_owned(), CppKind::Alias),
                ("limit".to_owned(), CppKind::Constant),
                ("ratio".to_owned(), CppKind::Constant),
                ("counter".to_owned(), CppKind::Variable),
                ("total".to_owned(), CppKind::Variable),
                ("table".to_owned(), CppKind::Variable),
                ("corner".to_owned(), CppKind::Variable),
            ]
        );
    }

    /// `CppKind::definition_kind` maps each kind to a kind of definition in the summaries.
    #[test]
    fn cpp_kind_maps_to_a_definition_kind() {
        assert_eq!(
            CppKind::Function.definition_kind(),
            DefinitionKindName::Function
        );
        assert_eq!(CppKind::Type.definition_kind(), DefinitionKindName::Class);
        for kind in [CppKind::Alias, CppKind::Variable, CppKind::Constant] {
            assert_eq!(kind.definition_kind(), DefinitionKindName::Attribute);
        }
    }

    /// `scan_cpp` stores the signature, the line range and the docs of a `CppDeclaration`, and
    /// whether a function has a body.
    #[test]
    fn scan_cpp_records_signature_and_position() {
        let text = "\
// Adds two numbers.
// The sum can overflow.
template <typename T>
inline T add(T left,
             T right) {
    return left + right;
}

int declared(int);
";
        let file = scan_cpp(text);
        let function: &CppDeclaration = &file.declarations[0];
        assert_eq!(function.name, "add");
        assert_eq!(
            function.signature,
            "template <typename T> inline T add(T left, T right)"
        );
        assert_eq!(
            function.docs.as_deref(),
            Some("Adds two numbers.\nThe sum can overflow.")
        );
        assert!(function.is_definition);
        assert_eq!((function.line, function.end_line), (3, 7));
        assert_eq!(
            &text[function.start as usize..function.start as usize + 8],
            "template"
        );
        assert!(text[..function.end as usize].ends_with('}'));
        let declared = &file.declarations[1];
        assert!(!declared.is_definition);
        assert_eq!(declared.docs, None);
    }

    /// `scan_cpp` reads the names of namespaces and marks the internal ones as private.
    #[test]
    fn scan_cpp_tracks_namespaces() {
        let text = "\
namespace outer::inner {
void visible();
static void hidden();
namespace detail { void helper(); }
namespace { void local(); }
inline namespace v1 { void versioned(); }
}
void top();
";
        let file = scan_cpp(text);
        let found: Vec<(&str, &str, bool)> = file
            .declarations
            .iter()
            .map(|declaration| {
                (
                    declaration.name.as_str(),
                    declaration.namespace.as_str(),
                    declaration.private,
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("visible", "outer::inner", false),
                ("hidden", "outer::inner", true),
                ("helper", "outer::inner::detail", true),
                ("local", "outer::inner", true),
                ("versioned", "outer::inner::v1", false),
                ("top", "", false),
            ]
        );
        assert!(!file.has_errors);
    }

    /// `scan_cpp` reads declarations in an `extern "C"` block and a linkage specification.
    #[test]
    fn scan_cpp_reads_extern_c() {
        let text = "\
#ifdef __cplusplus
extern \"C\" {
#endif
int c_function(int);
#ifdef __cplusplus
}
#endif
extern \"C\" int single(void);
extern \"C++\" { void other(); }
";
        let file = scan_cpp(text);
        let names: Vec<&str> = file.declarations.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["c_function", "single", "other"]);
        assert!(!file.has_errors);
    }

    /// `scan_cpp` restores the scopes at an `#else` so that branches do not nest.
    #[test]
    fn scan_cpp_restores_scopes_at_each_branch() {
        let text = "\
#if defined(A)
namespace first {
#elif defined(B)
namespace second {
#else
namespace third {
#endif
void inside();
}
void outside();
";
        let file = scan_cpp(text);
        assert_eq!(file.declarations[0].namespace, "third");
        assert_eq!(file.declarations[1].namespace, "");
        assert!(!file.has_errors);
    }

    /// `scan_cpp` reads out-of-line definitions, destructors and operators.
    #[test]
    fn scan_cpp_reads_member_definitions() {
        let text = "\
Parser::Parser(int size) : size_(size), data_{1, 2} {
}
Parser::~Parser() {}
bool Parser::operator==(const Parser& other) const { return true; }
Parser& Parser::operator=(const Parser&) = default;
int Parser::operator()(int) { return 1; }
Parser::operator bool() const { return true; }
std::vector<int> Outer<int>::Inner::make() { return {}; }
";
        let file = scan_cpp(text);
        let found: Vec<(&str, Option<&str>)> = file
            .declarations
            .iter()
            .map(|declaration| (declaration.name.as_str(), declaration.owner.as_deref()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("Parser", Some("Parser")),
                ("~Parser", Some("Parser")),
                ("operator==", Some("Parser")),
                ("operator=", Some("Parser")),
                ("operator()", Some("Parser")),
                ("operator bool", Some("Parser")),
                ("make", Some("Outer<int>::Inner")),
            ]
        );
    }

    /// `scan_cpp` skips function bodies, braces in strings and the members of types.
    #[test]
    fn scan_cpp_skips_bodies_and_literals() {
        let text = r#"
void first() {
    const char* brace = "}";
    char quote = '"';
    auto raw = R"x( } " // /* )x";
    if (true) { /* } */ }
    // }
}
class Widget {
public:
    void member() { }
};
void second();
"#;
        assert_eq!(scan_name_list(text), vec!["first", "Widget", "second"]);
        assert!(!scan_cpp(text).has_errors);
    }

    /// `scan_cpp` ignores forward declarations, `friend`, `static_assert` and aliases of
    /// names.
    #[test]
    fn scan_cpp_ignores_statements_without_a_declaration() {
        let text = "\
class Forward;
struct Other;
static_assert(sizeof(int) == 4, \"size\");
using std::string;
namespace alias = std::chrono;
template <> struct Specialized<int> { };
template <typename T> struct Generic { };
struct stat buffer;
foo(1);
;
";
        assert_eq!(scan_name_list(text), vec!["Generic", "buffer"]);
    }

    /// `scan_cpp` stores a `using namespace` directive as a `CppUsingNamespace`.
    #[test]
    fn scan_cpp_finds_using_namespace() {
        let text = "using namespace std::literals;\nusing namespace\n    other;\n";
        let file = scan_cpp(text);
        let usings: &[CppUsingNamespace] = &file.using_namespaces;
        let found: Vec<(&str, u32)> = usings
            .iter()
            .map(|using| (using.namespace.as_str(), using.line))
            .collect();
        assert_eq!(found, vec![("std::literals", 1), ("other", 2)]);
    }

    /// `scan_cpp` stores each `#include` directive as a `CppInclude` and ignores other
    /// directives.
    #[test]
    fn scan_cpp_reads_includes() {
        let text = "\
#pragma once
#include <vector>
#  include \"a//b.h\" // comment
#include MACRO_NAME
#include \"broken.h
#define LONG(x) \\
    do { x; } while (0)
#define C /* spans
  lines */ 1
#include \"after.h\"
";
        let file = scan_cpp(text);
        let includes: &[CppInclude] = &file.includes;
        let found: Vec<(&str, bool, u32)> = includes
            .iter()
            .map(|include| (include.target.as_str(), include.angle, include.line))
            .collect();
        assert_eq!(
            found,
            vec![
                ("vector", true, 2),
                ("a//b.h", false, 3),
                ("after.h", false, 10)
            ]
        );
    }

    /// `scan_cpp` stores the module docs in the `CppFile` and skips a license header.
    #[test]
    fn scan_cpp_reads_module_docs() {
        let text = "\
/* Copyright 2024 Someone.
 * All rights reserved. */

/**
 * Parses numbers.
 *
 *   Indented text.
 */
#include <string>

/// Parses one number.
int parse(const std::string& text);
";
        let file: CppFile = scan_cpp(text);
        assert_eq!(
            file.module_docs.as_deref(),
            Some("Parses numbers.\n\n  Indented text.")
        );
        assert_eq!(
            file.declarations[0].docs.as_deref(),
            Some("Parses one number.")
        );
        assert_eq!((file.module_docs_line, file.module_docs_end_line), (4, 8));
        assert_eq!(file.declarations[0].docs_line, 11);
    }

    /// `scan_cpp` does not take the docs of the first declaration as module docs.
    #[test]
    fn scan_cpp_keeps_declaration_docs_apart() {
        let adjacent = "// The function.\nvoid run();\n";
        let file = scan_cpp(adjacent);
        assert_eq!(file.module_docs, None);
        assert_eq!(file.declarations[0].docs.as_deref(), Some("The function."));
        let separate = "//! The module.\n\n// The function.\nvoid run();\n";
        let file = scan_cpp(separate);
        assert_eq!(file.module_docs.as_deref(), Some("The module."));
        assert_eq!(file.declarations[0].docs.as_deref(), Some("The function."));
        let license = "// SPDX-License-Identifier: MIT\n";
        assert_eq!(scan_cpp(license).module_docs, None);
        let divider = "// ------\n// Title\n// ------\n\nvoid run();\n";
        assert_eq!(scan_cpp(divider).module_docs.as_deref(), Some("Title"));
    }

    /// `scan_cpp` does not use a comment at the end of a line as documentation.
    #[test]
    fn scan_cpp_ignores_trailing_comments_as_docs() {
        let text = "int first; // trailing\nint second;\n";
        let file = scan_cpp(text);
        assert_eq!(file.declarations[1].docs, None);
        assert_eq!(file.module_docs, None);
    }

    /// `scan_cpp` stores a `CppMacroCall` for each macro call with or without a body, and for
    /// each nested section.
    #[test]
    fn scan_cpp_reads_macro_calls() {
        let text = r#"
// Checks the sum.
TEST_CASE("sum", "[math]") {
    SECTION("small") { CHECK(1 + 1 == 2); }
    SECTION("large") {
        SUBCASE("deep") { }
    }
}
TEST(Suite, Name) { EXPECT_EQ(1, 1); }
BOOST_AUTO_TEST_SUITE(group)
BOOST_AUTO_TEST_CASE(case_one) { }
BOOST_AUTO_TEST_SUITE_END()
"#;
        let file = scan_cpp(text);
        let calls: &[CppMacroCall] = &file.macro_calls;
        let found: Vec<(&str, Vec<&str>, bool)> = calls
            .iter()
            .map(|call| {
                (
                    call.name.as_str(),
                    call.arguments.iter().map(String::as_str).collect(),
                    call.nested,
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("TEST_CASE", vec!["\"sum\"", "\"[math]\""], false),
                ("SECTION", vec!["\"small\""], true),
                ("SECTION", vec!["\"large\""], true),
                ("SUBCASE", vec!["\"deep\""], true),
                ("TEST", vec!["Suite", "Name"], false),
                ("BOOST_AUTO_TEST_SUITE", vec!["group"], false),
                ("BOOST_AUTO_TEST_CASE", vec!["case_one"], false),
                ("BOOST_AUTO_TEST_SUITE_END", vec![], false),
            ]
        );
        let case = file
            .macro_calls
            .iter()
            .find(|call| call.name == "TEST_CASE")
            .unwrap();
        assert_eq!(case.docs.as_deref(), Some("Checks the sum."));
        assert_eq!((case.line, case.end_line), (3, 8));
        assert_eq!(case.docs_line, 2);
        assert!(file.declarations.is_empty());
    }

    /// `scan_cpp` reads a macro call that has no semicolon and a macro declaration.
    #[test]
    fn scan_cpp_reads_macro_declarations() {
        let text =
            "DECLARE_THING(first)\nint after();\nREGISTER(second);\nEXPORT_API void tagged();\n";
        let file = scan_cpp(text);
        let macros: Vec<&str> = file
            .macro_calls
            .iter()
            .map(|call| call.name.as_str())
            .collect();
        assert_eq!(macros, vec!["DECLARE_THING", "REGISTER"]);
        assert_eq!(scan_name_list(text), vec!["after", "tagged"]);
    }

    /// `scan_cpp` collects identifiers only when the file has a macro call.
    #[test]
    fn scan_cpp_collects_identifiers_for_macro_calls() {
        let text = "int value = other(1.5e+3, 0x1'F) + \"str\"[0]; // note\n";
        assert!(scan_cpp(text).identifiers.is_empty());
        let text = "CASE(\"a\") { int value = other(1.5e+3, 0x1'F) + \"str\"[0]; } // note\n";
        let file = scan_cpp(text);
        let words: Vec<&str> = file
            .identifiers
            .iter()
            .map(|(start, end)| &text[*start as usize..*end as usize])
            .collect();
        assert_eq!(words, vec!["CASE", "int", "value", "other"]);
    }

    /// `scan_cpp` reports an unterminated comment, string and unmatched brace.
    #[test]
    fn scan_cpp_reports_errors() {
        assert!(scan_cpp("/* open").has_errors);
        assert!(scan_cpp("const char* text = \"open;\nint after;\n").has_errors);
        assert!(scan_cpp("char c = 'x\n").has_errors);
        assert!(scan_cpp("}\n").has_errors);
        assert!(scan_cpp("auto s = R\"x(open").has_errors);
        // The unterminated string ends at the line break, so the declaration continues.
        let file = scan_cpp("const char* text = \"open;\nint after;\n");
        assert_eq!(file.declarations.last().unwrap().name, "text");
    }

    /// `scan_cpp` reads prefixed strings, raw strings with a delimiter and bad prefixes.
    #[test]
    fn scan_cpp_reads_string_prefixes() {
        let text = "\
const wchar_t* wide = L\"}\";
const char* utf = u8\"}\";
const char* raw = R\"--( ) \" )--\";
const char* broken = R\"no-open-paren\";
const char* last = LR\"(}\n)\";
int after;
";
        let names = scan_name_list(text);
        assert_eq!(names, vec!["wide", "utf", "raw", "broken", "last", "after"]);
    }

    /// `scan_cpp` reads a directive at the end of a file, with a carriage return, and a
    /// string with escapes.
    #[test]
    fn scan_cpp_reads_unusual_line_endings() {
        let text =
            "#define A \\\r\n  1\r\nint kept = 0;\r\nconst char* s = \"a\\\"}\";\n#define B 2";
        assert_eq!(scan_name_list(text), vec!["kept", "s"]);
        assert_eq!(
            scan_name_list("TEST_CASE(f(1), x) { }"),
            Vec::<String>::new()
        );
        let call = &scan_cpp("CHECK_THAT(call(1), x);").macro_calls[0];
        assert_eq!(call.arguments, vec!["call(1)", "x"]);
    }

    /// `scan_cpp` reads line comments that continue over a backslash.
    #[test]
    fn scan_cpp_reads_continued_comments() {
        let text =
            "// first \\\nsecond\nint value;\n#define A \\\n  1 // end \\\n  more\nint other;\n";
        let names = scan_name_list(text);
        assert_eq!(names, vec!["value", "other"]);
    }

    /// `scan_cpp` reads constructor initializers and brace initializers.
    #[test]
    fn scan_cpp_reads_initializers() {
        let text = "\
Widget::Widget() : a{1}, b(2), c{} {}
std::map<int, int> table = {{1, 2}, {3, 4}};
auto lambda = [](int x) { return x; };
int after;
";
        assert_eq!(
            scan_name_list(text),
            vec!["Widget", "table", "lambda", "after"]
        );
    }

    /// `scan_cpp` reads attributes, exported types and aligned types.
    #[test]
    fn scan_cpp_reads_attributes() {
        let text = "\
struct alignas(16) Vector { float x; };
struct __attribute__((packed)) Packed { char c; };
struct EXPORT Exported final : Base<int> { };
__attribute__((visibility(\"default\"))) void exposed();
struct stat* lookup(const char* path) { return nullptr; }
";
        assert_eq!(
            scan_name_list(text),
            vec!["Vector", "Packed", "Exported", "exposed", "lookup"]
        );
    }

    /// `scan_cpp` reads statements at the end of a file and a block without a head.
    #[test]
    fn scan_cpp_reads_unusual_blocks() {
        assert_eq!(scan_name_list("{ int ignored; }\nint kept;"), vec!["kept"]);
        assert_eq!(scan_name_list("int unfinished"), vec!["unfinished"]);
        assert_eq!(
            scan_name_list("void f() { namespace }\nint kept;"),
            vec!["f", "kept"]
        );
        assert_eq!(
            scan_name_list("template <typename T\nint x;"),
            Vec::<String>::new()
        );
        assert_eq!(scan_name_list("MACRO_BLOCK { }\nint kept;"), vec!["kept"]);
        assert_eq!(scan_name_list("int a, b;\nstatic int c;"), vec!["a", "c"]);
        assert_eq!(scan_name_list("foo;\nint kept;"), vec!["kept"]);
        assert_eq!(
            scan_name_list("decltype(auto) value;\nint kept;"),
            vec!["kept"]
        );
        assert_eq!(scan_name_list("decltype(x) { }\nint kept;"), vec!["kept"]);
        assert_eq!(
            scan_name_list("namespace a { int x }\nint kept;"),
            vec!["x", "kept"]
        );
        assert_eq!(scan_name_list("void f() { if (x) {"), vec!["f"]);
        assert_eq!(scan_name_list("[[nodiscard]] int f();"), vec!["f"]);
        assert_eq!(scan_name_list("int g(int (*callback)(int));"), vec!["g"]);
        assert_eq!(
            scan_name_list("template <typename T = std::vector<int>, int N = (1)>\nvoid t();"),
            vec!["t"]
        );
        // A function pointer variable is not a declaration that the scanner reads.
        assert_eq!(scan_name_list("int (*pointer)(int);"), Vec::<String>::new());
    }

    /// A block macro in `NESTED_MACROS` is a nested call, and the other macros are not.
    #[test]
    fn nested_macros_are_marked_as_nested() {
        for name in NESTED_MACROS {
            let file = scan_cpp(&format!(
                "TEST_CASE(\"a\") {{\n    {name}(\"b\") {{}}\n}}\n"
            ));
            let nested: Vec<bool> = file.macro_calls.iter().map(|call| call.nested).collect();
            assert_eq!(nested, [false, true], "{name}");
        }
    }

    /// `lex_cpp` returns the tokens and the comments in source order, as `Lexeme` values
    /// with a `LexemeKind`, and does not return the whitespace.
    #[test]
    fn lexemes_have_kinds_and_ranges_in_source_order() {
        let text = "int x = 1; // note\n#define A 2\n";
        let lexemes = lex_cpp(text);
        let kinds: Vec<LexemeKind> = lexemes.iter().map(|lexeme| lexeme.kind).collect();
        assert_eq!(
            kinds,
            [
                LexemeKind::Identifier,
                LexemeKind::Identifier,
                LexemeKind::Punctuation,
                LexemeKind::Number,
                LexemeKind::Punctuation,
                LexemeKind::Comment,
                LexemeKind::Directive,
            ]
        );
        assert_eq!(
            lexemes[5],
            Lexeme {
                kind: LexemeKind::Comment,
                start: 11,
                end: 18
            }
        );
        let kinds: Vec<LexemeKind> = lex_cpp("\"s\" 'c'")
            .iter()
            .map(|lexeme| lexeme.kind)
            .collect();
        assert_eq!(kinds, [LexemeKind::String, LexemeKind::Character]);
    }

    /// `CPP_KEYWORDS` contains the keywords of C and C++, and `is_cpp_float_literal`
    /// tells a floating point literal from an integer literal by its fraction or exponent.
    #[test]
    fn keywords_and_float_literals_are_recognized() {
        assert!(CPP_KEYWORDS.contains(&"constexpr"));
        assert!(CPP_KEYWORDS.contains(&"_Bool"));
        assert!(!CPP_KEYWORDS.contains(&"vector"));
        for float in ["1.5", "2E5", ".5", "0x1p3", "1.5f"] {
            assert!(is_cpp_float_literal(float), "{float}");
        }
        for integer in ["7", "0xE", "0b101", "1'000ul"] {
            assert!(!is_cpp_float_literal(integer), "{integer}");
        }
    }
}
