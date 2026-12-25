//! Anonymizes source code for a problem report.
//!
//! The anonymizer replaces identifiers with shape-preserving placeholders, string and
//! number literals with typed placeholders, and comment text with random letters. The
//! mapping from original names to placeholders lives only in memory and is never written
//! to the report, so the archive cannot be de-anonymized from its own contents.
//!
//! Structure is preserved: whitespace, newlines, comment delimiters and quote
//! characters stay as they are, so the anonymized file parses the same way and the rule
//! violations and posters are the same as for the original file.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

use ra_ap_rustc_lexer::{FrontmatterAllowed, TokenKind as RustTokenKind, tokenize};
use ruff_python_ast::token::TokenKind;
use ruff_text_size::{Ranged, TextRange, TextSize};
use syn::visit::Visit;

use crate::cpp_syntax::{CPP_KEYWORDS, LexemeKind, NESTED_MACROS, is_cpp_float_literal, lex_cpp};
use crate::cython::is_cython_path;
use crate::js_syntax::{JsLexemeKind, lex_js};
use crate::language::Language;
use crate::sources::SourceFile;

/// The words that the Cython scanner needs to find declarations. The Python tokenizer
/// reads them as identifiers, so the anonymizer keeps them in `.pyx` and `.pxd` files.
const CYTHON_KEYWORDS: &[&str] = &[
    "cimport", "cdef", "cpdef", "ctypedef", "extern", "typedef", "public", "readonly", "api",
    "packed", "inline", "nogil", "noexcept", "struct", "union", "enum",
];

/// The names that declare tests in JavaScript/TypeScript, and their modifiers.
const JS_TEST_NAMES: &[&str] = &[
    "describe",
    "suite",
    "test",
    "it",
    "only",
    "skip",
    "todo",
    "each",
    "concurrent",
];

/// Returns `literal` with each escape sequence replaced by the letter `a`, so that the
/// replacement of letters cannot create an invalid escape sequence.
fn remove_escapes(literal: &str) -> String {
    let mut result = String::with_capacity(literal.len());
    let mut characters = literal.chars();
    while let Some(character) = characters.next() {
        match character {
            // A backslash before a line break continues the string, so the line stays.
            '\\' => result.push(match characters.next() {
                Some('\n') => '\n',
                _ => 'a',
            }),
            other => result.push(other),
        }
    }
    result
}

/// Returns whether `word` must stay as it is in a C/C++ file. These are the keywords of C
/// and C++, and the names of the test macros that the scanner recognizes.
fn is_cpp_reserved_word(word: &str) -> bool {
    CPP_KEYWORDS.contains(&word)
        || NESTED_MACROS.contains(&word)
        || matches!(
            word,
            "TEST_CASE"
                | "SCENARIO"
                | "TEST_CASE_METHOD"
                | "TEST"
                | "TEST_F"
                | "TEST_P"
                | "TYPED_TEST"
                | "TYPED_TEST_P"
                | "BOOST_AUTO_TEST_CASE"
                | "BOOST_FIXTURE_TEST_CASE"
                | "BOOST_AUTO_TEST_SUITE"
                | "BOOST_AUTO_TEST_SUITE_END"
        )
}

/// Returns the replacement for a number literal. A floating point literal becomes `0.0`
/// and any other literal becomes `0`. The suffix is removed.
fn replace_cpp_number(number: &str) -> &'static str {
    if is_cpp_float_literal(number) {
        "0.0"
    } else {
        "0"
    }
}

/// Replaces each occurrence of `needle` in `text` that has no letter or digit directly
/// before or after it. A short `needle` is left alone, because it can be a part of a word.
fn replace_delimited(text: &str, needle: &str, replacement: &str) -> String {
    if needle.len() < 4 {
        return text.to_owned();
    }
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(needle) {
        let (before, from) = rest.split_at(index);
        let after = &from[needle.len()..];
        let delimited =
            !before.ends_with(char::is_alphanumeric) && !after.starts_with(char::is_alphanumeric);
        result.push_str(before);
        result.push_str(if delimited { replacement } else { needle });
        rest = after;
    }
    result.push_str(rest);
    result
}

/// Returns whether `name` has only uppercase letters, digits and underscores, with at
/// least two characters and one letter. C and C++ code uses such names for macros and
/// constants.
fn is_constant_name(name: &str) -> bool {
    name.len() >= 2
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && name.bytes().any(|byte| byte.is_ascii_uppercase())
}

/// A small random number generator, so that comment text does not need a dependency.
pub(crate) struct SplitMix64(u64);

impl SplitMix64 {
    fn new() -> Self {
        let seed = RandomState::new().build_hasher().finish();
        SplitMix64(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Returns a random lowercase letter.
    fn letter(&mut self) -> char {
        (b'a' + (self.next() % 26) as u8) as char
    }
}

/// Replaces names, literals and comments in source code. The name mapping is kept only
/// in this value, never in the report.
pub struct Anonymizer {
    names: HashMap<String, String>,
    paths: HashMap<String, String>,
    counter: usize,
    rng: SplitMix64,
}

impl Default for Anonymizer {
    fn default() -> Self {
        Anonymizer {
            names: HashMap::new(),
            paths: HashMap::new(),
            counter: 0,
            rng: SplitMix64::new(),
        }
    }
}

impl Anonymizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the placeholder for the identifier `name`, creating it on first use. The
    /// placeholder keeps the shape of the name: dunder, private, class or plain.
    fn placeholder(&mut self, name: &str) -> String {
        if let Some(placeholder) = self.names.get(name) {
            return placeholder.clone();
        }
        self.counter += 1;
        let number = self.counter;
        let placeholder = if name.len() > 4 && name.starts_with("__") && name.ends_with("__") {
            // Magic dunders such as `__all__` and `__init__` are part of the language,
            // not of the code being protected, so they stay as they are.
            name.to_owned()
        } else if name.starts_with('_') {
            format!("_name{number}")
        } else if is_constant_name(name) {
            format!("NAME{number}")
        } else if name.chars().next().is_some_and(char::is_uppercase) {
            format!("Name{number}")
        } else {
            format!("name{number}")
        };
        self.names.insert(name.to_owned(), placeholder.clone());
        placeholder
    }

    /// Returns a random lowercase letter, for comment text in files without a parser.
    pub(crate) fn random_letter(&mut self) -> char {
        self.rng.letter()
    }

    /// Replaces the original identifiers and file paths in `text`, such as the captured
    /// rule violations, with their placeholders. Only whole identifiers are replaced,
    /// so a name that is a prefix of a longer word is left alone.
    pub fn scrub_text(&self, text: &str) -> String {
        // The paths are replaced first, longest first, because a path contains
        // identifiers that the second step would change.
        let mut paths: Vec<(&String, &String)> = self.paths.iter().collect();
        paths.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        let mut text = text.to_owned();
        for (path, archive_path) in paths {
            text = text.replace(path.as_str(), archive_path);
        }
        // The expected path of a test file contains the stem of its module, as in
        // `tests/test_parser.cc`. No registered path matches it, so the stems are replaced too.
        for (path, archive_path) in &self.paths {
            let stem_of = |path: &str| {
                std::path::Path::new(path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_owned)
            };
            if let (Some(stem), Some(archive_stem)) = (stem_of(path), stem_of(archive_path)) {
                text = replace_delimited(&text, &stem, &archive_stem);
            }
        }
        let mut result = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(index) = rest.find(|c: char| c.is_alphabetic() || c == '_') {
            let (before, from) = rest.split_at(index);
            result.push_str(before);
            let end = from
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(from.len());
            let (word, tail) = from.split_at(end);
            if let Some(placeholder) = self.names.get(word) {
                result.push_str(placeholder);
            } else {
                result.push_str(word);
            }
            rest = tail;
        }
        result.push_str(rest);
        result
    }

    /// Returns the archive path for the project-relative `path`, keeping the extension.
    pub fn archive_path(&mut self, path: &str) -> String {
        if let Some(archive_path) = self.paths.get(path) {
            return archive_path.clone();
        }
        self.counter += 1;
        let extension = std::path::Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("txt");
        let archive_path = format!("source_{}.{extension}", self.counter);
        self.paths.insert(path.to_owned(), archive_path.clone());
        archive_path
    }

    /// Returns `text` with the identifiers, literals and comments replaced. The result
    /// has the same line structure as the input. Returns `None` for a Rust file that does
    /// not parse, because its literals and identifiers cannot be found, so the file
    /// cannot be anonymized safely.
    pub fn source(&mut self, language: Language, path: &str, text: &str) -> Option<String> {
        let file = SourceFile::parse(language, path.to_owned(), text.to_owned());
        let mut replacements: Vec<(TextRange, String)> = Vec::new();
        match &file.syntax {
            crate::sources::SyntaxTree::Python(parsed) => {
                let is_cython = is_cython_path(path);
                for token in parsed.tokens() {
                    let range = token.range();
                    let slice = &text[range];
                    match token.kind() {
                        TokenKind::Identifier if is_cython && CYTHON_KEYWORDS.contains(&slice) => {}
                        TokenKind::Identifier => {
                            let placeholder = self.placeholder(slice);
                            replacements.push((range, placeholder));
                        }
                        TokenKind::String => {
                            replacements.push((range, self.anonymize_string_token(slice)));
                        }
                        TokenKind::FStringStart | TokenKind::TStringStart => {
                            replacements.push((range, anonymize_string_start(slice)));
                        }
                        TokenKind::FStringMiddle | TokenKind::TStringMiddle => {
                            replacements.push((range, self.scramble(slice)));
                        }
                        TokenKind::Int => replacements.push((range, "0".to_owned())),
                        TokenKind::Float => replacements.push((range, "0.0".to_owned())),
                        TokenKind::Complex => replacements.push((range, "0j".to_owned())),
                        TokenKind::Comment => {
                            replacements.push((range, self.anonymize_comment(slice)));
                        }
                        _ => {}
                    }
                }
            }
            crate::sources::SyntaxTree::Rust(_) => {
                // Parses the whole file, because `RustSyntax` removes the bodies of the
                // functions outside test code, and the literals there need anonymizing.
                let syntax = syn::parse_file(text).ok()?;
                let mut collector = RustCollector {
                    anonymizer: self,
                    replacements: &mut replacements,
                    file: &file,
                };
                collector.visit_file(&syntax);
            }
            crate::sources::SyntaxTree::Cpp(_) => {
                self.collect_cpp_replacements(text, 0, false, &mut replacements);
            }
            crate::sources::SyntaxTree::TypeScript(syntax) => {
                // The lexer cannot classify all tokens of a file with a syntax error.
                if syntax.has_errors {
                    return None;
                }
                self.collect_js_replacements(text, &mut replacements);
            }
        }
        let mut text = apply_replacements(text, &replacements);
        if language == Language::Rust {
            let comments = self.find_rust_comments(&text);
            text = apply_replacements(&text, &comments);
        }
        Some(text)
    }

    /// Collects the replacements for the identifiers, literals and comments in the
    /// JavaScript/TypeScript text `text`. The names of the test functions stay, so that
    /// the anonymized file contains the same tests.
    fn collect_js_replacements(&mut self, text: &str, replacements: &mut Vec<(TextRange, String)>) {
        for lexeme in lex_js(text) {
            let slice = &text[lexeme.start..lexeme.end];
            let replacement = match lexeme.kind {
                JsLexemeKind::Identifier if JS_TEST_NAMES.contains(&slice) => None,
                JsLexemeKind::Identifier => Some(self.placeholder(slice)),
                JsLexemeKind::Number => Some("0".to_owned()),
                JsLexemeKind::String => Some(self.anonymize_string_token(&remove_escapes(slice))),
                JsLexemeKind::Template => Some(self.scramble(&remove_escapes(slice))),
                JsLexemeKind::RegularExpression => Some("/a/".to_owned()),
                JsLexemeKind::JsxText | JsLexemeKind::Comment => Some(self.scramble(slice)),
                JsLexemeKind::Keyword | JsLexemeKind::Punctuation => None,
            };
            if let Some(replacement) = replacement {
                let range = TextRange::new(text_size(lexeme.start), text_size(lexeme.end));
                replacements.push((range, replacement));
            }
        }
    }

    /// Collects the replacements for the identifiers, literals and comments in the C/C++
    /// text `text`. The ranges start at the offset `base` in the file. A word that
    /// `is_cpp_reserved_word` accepts stays as it is. The identifiers stay as they are
    /// when `keep_identifiers` is true, as in a `#pragma` directive.
    fn collect_cpp_replacements(
        &mut self,
        text: &str,
        base: usize,
        keep_identifiers: bool,
        replacements: &mut Vec<(TextRange, String)>,
    ) {
        let lexemes = lex_cpp(text);
        for (index, lexeme) in lexemes.iter().enumerate() {
            let slice = &text[lexeme.start..lexeme.end];
            let next = lexemes.get(index + 1);
            let replacement = match lexeme.kind {
                // The prefix of a character literal, as in `u8'a'`, is part of the literal.
                LexemeKind::Identifier
                    if keep_identifiers
                        || is_cpp_reserved_word(slice)
                        || (matches!(slice, "L" | "u" | "U" | "u8")
                            && next.is_some_and(|following| {
                                following.kind == LexemeKind::Character
                                    && following.start == lexeme.end
                            })) =>
                {
                    None
                }
                LexemeKind::Identifier => Some(self.placeholder(slice)),
                LexemeKind::Number => Some(replace_cpp_number(slice).to_owned()),
                // The linkage string of `extern "C"` is a part of the syntax.
                LexemeKind::String
                    if matches!(slice, "\"C\"" | "\"C++\"")
                        && index > 0
                        && text[lexemes[index - 1].start..lexemes[index - 1].end] == *"extern" =>
                {
                    None
                }
                LexemeKind::String => Some(self.scramble_cpp_string(slice)),
                LexemeKind::Character if slice.len() > 1 && slice.ends_with('\'') => {
                    Some("'a'".to_owned())
                }
                LexemeKind::Character | LexemeKind::Comment => Some(self.scramble(slice)),
                LexemeKind::Directive => {
                    self.collect_cpp_directive(slice, base + lexeme.start, replacements);
                    None
                }
                LexemeKind::Punctuation => None,
            };
            if let Some(replacement) = replacement {
                let range =
                    TextRange::new(text_size(base + lexeme.start), text_size(base + lexeme.end));
                replacements.push((range, replacement));
            }
        }
    }

    /// Collects the replacements for a preprocessor directive that starts at the offset
    /// `base`. The name of the directive stays. The path of an `#include` is replaced
    /// by `collect_cpp_include`, and the rest is read as ordinary C/C++ text.
    fn collect_cpp_directive(
        &mut self,
        directive: &str,
        base: usize,
        replacements: &mut Vec<(TextRange, String)>,
    ) {
        let after_hash = directive.trim_start_matches('#');
        let name_start = directive.len() - after_hash.trim_start().len();
        let name_length = after_hash
            .trim_start()
            .find(|character: char| !character.is_ascii_alphanumeric() && character != '_')
            .unwrap_or(after_hash.trim_start().len());
        let name_end = name_start + name_length;
        let name = &directive[name_start..name_end];
        let body = &directive[name_end..];
        let is_include = matches!(name, "include" | "include_next" | "import");
        if is_include && self.collect_cpp_include(body, base + name_end, replacements) {
            return;
        }
        self.collect_cpp_replacements(body, base + name_end, name == "pragma", replacements);
    }

    /// Collects the replacement for the path in the `#include` body `body`, which starts
    /// at the offset `base`. Returns false when the body has no quoted or bracketed path,
    /// as in an include that a macro names. A path in angle brackets without a
    /// directory, such as `<vector>` or `<stdio.h>`, names a standard header and stays.
    fn collect_cpp_include(
        &mut self,
        body: &str,
        base: usize,
        replacements: &mut Vec<(TextRange, String)>,
    ) -> bool {
        let trimmed = body.trim_start();
        let leading = body.len() - trimmed.len();
        let closing = match trimmed.chars().next() {
            Some('"') => '"',
            Some('<') => '>',
            _ => return false,
        };
        let Some(length) = trimmed[1..].find(closing) else {
            return false;
        };
        let path = &trimmed[1..=length];
        if closing == '"' || path.contains('/') {
            let start = base + leading + 1;
            let range = TextRange::new(text_size(start), text_size(start + path.len()));
            let anonymized = self.anonymize_include_path(path);
            replacements.push((range, anonymized));
        }
        let rest_start = leading + length + 2;
        self.collect_cpp_replacements(
            &trimmed[length + 2..],
            base + rest_start,
            false,
            replacements,
        );
        true
    }

    /// Replaces each directory and file name in an include path with its placeholder.
    /// The extension of the file name stays, because it tells a header from a source file.
    fn anonymize_include_path(&mut self, path: &str) -> String {
        let segments: Vec<&str> = path.split('/').collect();
        let last = segments.len() - 1;
        let mut anonymized = Vec::with_capacity(segments.len());
        for (index, segment) in segments.into_iter().enumerate() {
            let is_special = matches!(segment, "" | "." | "..");
            anonymized.push(match segment.rsplit_once('.') {
                Some((stem, extension)) if index == last && !stem.is_empty() && !is_special => {
                    format!("{}.{extension}", self.placeholder(stem))
                }
                _ if is_special => segment.to_owned(),
                _ => self.placeholder(segment),
            });
        }
        anonymized.join("/")
    }

    /// Replaces each alphanumeric character in the text of a C/C++ string literal with a
    /// random letter. The prefix, the quotes, the delimiter of a raw string and the
    /// character after a backslash stay, so the result is a literal of the same kind.
    fn scramble_cpp_string(&mut self, literal: &str) -> String {
        let first_quote = literal.find('"').unwrap_or_default();
        let is_raw = literal[..first_quote].ends_with('R');
        let delimiter_end = literal[first_quote + 1..].find('(');
        let (body_start, closing) = match delimiter_end {
            Some(offset) if is_raw => (
                first_quote + 2 + offset,
                format!("){}\"", &literal[first_quote + 1..first_quote + 1 + offset]),
            ),
            _ => (first_quote + 1, "\"".to_owned()),
        };
        let has_closing =
            literal.len() >= body_start + closing.len() && literal.ends_with(&closing);
        let body_end = if has_closing {
            literal.len() - closing.len()
        } else {
            literal.len()
        };
        let mut scrambled = literal[..body_start.min(literal.len())].to_owned();
        let mut after_backslash = false;
        for character in literal[body_start.min(body_end)..body_end].chars() {
            let keeps = after_backslash || !character.is_alphanumeric();
            scrambled.push(if keeps { character } else { self.rng.letter() });
            after_backslash = !is_raw && character == '\\' && !after_backslash;
        }
        scrambled.push_str(&literal[body_end..]);
        scrambled
    }

    /// Replaces the content of a string token, keeping the prefix and the quotes.
    fn anonymize_string_token(&mut self, token: &str) -> String {
        let quote_start = token.find(['"', '\'']).unwrap_or(token.len());
        let (prefix, rest) = token.split_at(quote_start);
        let quote_len = if rest.starts_with("\"\"\"") || rest.starts_with("'''") {
            3
        } else {
            1
        };
        let (open, middle_and_close) = rest.split_at(quote_len);
        let close = &middle_and_close[middle_and_close.len().saturating_sub(quote_len)..];
        let middle = &middle_and_close[..middle_and_close.len().saturating_sub(quote_len)];
        // A string that is exactly an identifier, such as a name in `__all__`, gets the
        // same placeholder as the identifier, so that the anonymized file keeps the
        // same names in strings and in code.
        let inner = if middle.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !middle.chars().next().is_some_and(|c| c.is_numeric())
            && !middle.is_empty()
        {
            self.placeholder(middle)
        } else {
            let mut scrambled = String::with_capacity(middle.len());
            for c in middle.chars() {
                scrambled.push(if c.is_alphanumeric() {
                    self.rng.letter()
                } else {
                    c
                });
            }
            scrambled
        };
        format!("{prefix}{open}{inner}{close}")
    }

    /// Replaces the inner text of a comment, keeping the `#` and the whitespace.
    fn anonymize_comment(&mut self, comment: &str) -> String {
        let mut result = String::with_capacity(comment.len());
        for c in comment.chars() {
            result.push(if c.is_alphanumeric() {
                self.rng.letter()
            } else {
                c
            });
        }
        result
    }

    /// Replaces each alphanumeric character with a random letter, keeping the rest.
    fn scramble(&mut self, text: &str) -> String {
        text.chars()
            .map(|c| {
                if c.is_alphanumeric() {
                    self.rng.letter()
                } else {
                    c
                }
            })
            .collect()
    }

    /// Finds the `//` and `/* */` comments in Rust source text. The lexer reads strings and
    /// nested block comments, so a comment marker inside a string is not a comment.
    fn find_rust_comments(&mut self, text: &str) -> Vec<(TextRange, String)> {
        let mut replacements = Vec::new();
        let mut start = 0;
        for token in tokenize(text, FrontmatterAllowed::No) {
            let end = start + token.len as usize;
            if matches!(
                token.kind,
                RustTokenKind::LineComment { .. } | RustTokenKind::BlockComment { .. }
            ) {
                let scrambled = self.scramble(&text[start..end]);
                replacements.push((TextRange::new(text_size(start), text_size(end)), scrambled));
            }
            start = end;
        }
        replacements
    }
}

/// Keeps the quote of an f-string or t-string start token, and replaces the prefix
/// with `f`.
fn anonymize_string_start(token: &str) -> String {
    let quote_start = token.find(['"', '\'']).unwrap_or(token.len());
    format!("f{}", &token[quote_start..])
}

/// Replaces each alphanumeric character in the text of a string literal with a random
/// letter. The prefix, the quotes, the `#` characters of a raw string and the suffix
/// stay as they are, so the result is a literal of the same kind.
fn scramble_string_literal(literal: &str, rng: &mut SplitMix64) -> String {
    // The first quote opens the literal and the last quote closes it, because neither a
    // prefix nor a suffix contains a quote.
    let (Some(first_quote), Some(last_quote)) = (literal.find('"'), literal.rfind('"')) else {
        return literal.to_owned();
    };
    let inner_start = first_quote + 1;
    let inner_end = last_quote.max(inner_start);
    let mut scrambled = String::from(&literal[..inner_start]);
    for character in literal[inner_start..inner_end].chars() {
        scrambled.push(if character.is_alphanumeric() {
            rng.letter()
        } else {
            character
        });
    }
    scrambled.push_str(&literal[inner_end..]);
    scrambled
}

/// Returns the replacement for a literal in a macro token stream: the inner text of a
/// string literal is scrambled, a char becomes `'a'`, an int becomes `0` and a float
/// becomes `0.0`. Other literals and text that does not parse as a literal get no
/// replacement.
pub(crate) fn macro_literal_replacement(token: &str, rng: &mut SplitMix64) -> Option<String> {
    let lit = syn::parse_str::<syn::Lit>(token).ok()?;
    match lit {
        syn::Lit::Str(_) => Some(scramble_string_literal(token, rng)),
        syn::Lit::Char(_) => Some("'a'".to_owned()),
        syn::Lit::Int(_) => Some("0".to_owned()),
        syn::Lit::Float(_) => Some("0.0".to_owned()),
        _ => None,
    }
}

/// Applies the replacements, which must not overlap, to `text`.
fn text_size(offset: usize) -> TextSize {
    TextSize::try_from(offset).unwrap_or_default()
}

fn apply_replacements(text: &str, replacements: &[(TextRange, String)]) -> String {
    let mut sorted: Vec<&(TextRange, String)> = replacements.iter().collect();
    sorted.sort_by_key(|(range, _)| range.start());
    let mut result = String::with_capacity(text.len());
    let mut position = TextSize::default();
    for (range, replacement) in sorted {
        if range.start() < position {
            continue;
        }
        result.push_str(&text[usize::from(position)..usize::from(range.start())]);
        result.push_str(replacement);
        position = range.end();
    }
    result.push_str(&text[usize::from(position)..]);
    result
}

/// Collects the identifier and literal spans of a Rust syntax tree.
struct RustCollector<'a> {
    anonymizer: &'a mut Anonymizer,
    replacements: &'a mut Vec<(TextRange, String)>,
    file: &'a SourceFile,
}

impl<'ast> Visit<'ast> for RustCollector<'_> {
    fn visit_ident(&mut self, ident: &'ast proc_macro2::Ident) {
        let range = self.span_range(ident.span());
        // The `doc` identifier of a `//!` or `///` comment has a span that covers the
        // whole comment line; the comment scanner handles those instead.
        if !self.file.text[range].starts_with('/') {
            let placeholder = self.anonymizer.placeholder(&ident.to_string());
            self.replacements.push((range, placeholder));
        }
        syn::visit::visit_ident(self, ident);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // The default visitor does not descend into the token stream of a macro, so the
        // identifiers and literals in `format!(...)` and friends are collected here.
        self.visit_token_stream(&mac.tokens);
        syn::visit::visit_macro(self, mac);
    }

    fn visit_lifetime(&mut self, lifetime: &'ast syn::Lifetime) {
        let range = self.span_range(lifetime.span());
        let letter = self.anonymizer.rng.letter();
        self.replacements.push((range, format!("'{letter}")));
        syn::visit::visit_lifetime(self, lifetime);
    }

    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        let range = self.span_range(lit.span());
        let scrambled = scramble_string_literal(&self.file.text[range], &mut self.anonymizer.rng);
        self.replacements.push((range, scrambled));
        syn::visit::visit_lit_str(self, lit);
    }

    fn visit_lit_char(&mut self, lit: &'ast syn::LitChar) {
        let range = self.span_range(lit.span());
        self.replacements.push((range, "'a'".to_owned()));
        syn::visit::visit_lit_char(self, lit);
    }

    fn visit_lit_int(&mut self, lit: &'ast syn::LitInt) {
        let range = self.span_range(lit.span());
        self.replacements.push((range, "0".to_owned()));
        syn::visit::visit_lit_int(self, lit);
    }

    fn visit_lit_float(&mut self, lit: &'ast syn::LitFloat) {
        let range = self.span_range(lit.span());
        self.replacements.push((range, "0.0".to_owned()));
        syn::visit::visit_lit_float(self, lit);
    }
}

impl RustCollector<'_> {
    /// Converts a `proc_macro2` span to a byte range in the source text.
    fn span_range(&self, span: proc_macro2::Span) -> TextRange {
        let start = span.start();
        let end = span.end();
        let start = self.file.offset_at(start.line, start.column);
        let end = self.file.offset_at(end.line, end.column);
        TextRange::new(start, end)
    }

    /// Walks the token stream of a macro invocation, replacing identifiers and
    /// literals.
    fn visit_token_stream(&mut self, tokens: &proc_macro2::TokenStream) {
        for tree in tokens.clone() {
            match tree {
                proc_macro2::TokenTree::Ident(ident) => {
                    let range = self.span_range(ident.span());
                    let placeholder = self.anonymizer.placeholder(&ident.to_string());
                    self.replacements.push((range, placeholder));
                }
                proc_macro2::TokenTree::Literal(literal) => {
                    let range = self.span_range(literal.span());
                    if let Some(replacement) =
                        macro_literal_replacement(&self.file.text[range], &mut self.anonymizer.rng)
                    {
                        self.replacements.push((range, replacement));
                    }
                }
                proc_macro2::TokenTree::Group(group) => {
                    self.visit_token_stream(&group.stream());
                }
                proc_macro2::TokenTree::Punct(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Shows how the anonymizer renames and scrubs text.
    use super::{Anonymizer, SplitMix64, macro_literal_replacement};
    use crate::language::Language;

    /// Python identifiers literals and comments are replaced.
    #[test]
    fn python_identifiers_literals_and_comments_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "# Secret comment about the login flow\n\ndef login_user(user_name):\n    \"\"\"Logs the user in.\"\"\"\n    token = 'abc123'\n    return token  # keep the token\n";
        let result = anonymizer
            .source(Language::Python, "demo.py", source)
            .unwrap();
        assert!(!result.contains("login_user"));
        assert!(!result.contains("user_name"));
        assert!(!result.contains("Secret"));
        assert!(!result.contains("abc123"));
        assert!(!result.contains("Logs the user in"));
        assert!(result.contains("#"));
        assert!(result.contains("def "));
        assert_eq!(result.lines().count(), source.lines().count());
    }

    /// Python placeholder is consistent and shape preserving.
    #[test]
    fn python_placeholder_is_consistent_and_shape_preserving() {
        let mut anonymizer = Anonymizer::new();
        let result = anonymizer
            .source(
                Language::Python,
                "demo.py",
                "class MyClass:\n    def my_method(self):\n        pass\n",
            )
            .unwrap();
        let class = result.lines().next().unwrap();
        assert!(
            class.contains("Name1"),
            "class placeholder keeps the class shape: {class}"
        );
        assert!(result.contains("name2"), "method placeholder: {result}");
        let again = anonymizer
            .source(Language::Python, "other.py", "MyClass.my_method()\n")
            .unwrap();
        assert!(again.contains("Name1"));
        assert!(again.contains("name2"));
    }

    /// Rust identifiers literals and comments are replaced.
    #[test]
    fn rust_identifiers_literals_and_comments_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "// Secret login helper\npub fn login_user(token: &str) -> String {\n    let secret = \"abc123\";\n    /* keep it */ token.to_owned()\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        assert!(!result.contains("login_user"));
        assert!(!result.contains("Secret"));
        assert!(!result.contains("abc123"));
        assert!(result.contains("//"));
        assert!(result.contains("/*"));
        assert!(result.contains("pub fn"));
        assert_eq!(result.lines().count(), source.lines().count());
    }

    /// A comment marker in a Rust string literal does not start a comment.
    #[test]
    fn rust_comment_markers_in_strings_are_not_comments() {
        let mut anonymizer = Anonymizer::new();
        let source = "fn f() {\n    let url = \"http://x.y\"; let copy = url;\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        let line = result.lines().nth(1).unwrap();
        let words: Vec<&str> = line
            .split(|character: char| !character.is_alphanumeric() && character != '_')
            .filter(|word| !word.is_empty())
            .collect();
        // The first name and the last name are the two uses of `url`.
        assert_eq!(words[1], words[words.len() - 1]);
    }

    /// A raw string with a multi-byte character keeps its delimiters.
    #[test]
    fn rust_raw_strings_keep_their_delimiters() {
        let mut anonymizer = Anonymizer::new();
        let source = "fn f() {\n    let a = r#\"x \u{2013} y\"#;\n    let b = format!(r##\"\u{2013} {}\"##, a);\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        assert!(syn::parse_file(&result).is_ok());
        assert!(result.contains("r#\""));
        assert!(result.contains("\"##"));
        assert!(result.contains('\u{2013}'));
    }

    /// A doc comment that ends in a multi-byte character is anonymized.
    #[test]
    fn rust_doc_comments_with_multi_byte_characters_are_anonymized() {
        let mut anonymizer = Anonymizer::new();
        let source = "/// Secret dash \u{2013}\nfn f() {}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        assert!(!result.contains("Secret"));
        assert!(result.starts_with("///"));
    }

    /// A Rust block comment can contain a nested block comment.
    #[test]
    fn nested_rust_block_comments_are_anonymized() {
        let mut anonymizer = Anonymizer::new();
        let source = "/* outer /* inner */ secret */\nfn f() {}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        assert!(!result.contains("secret"));
    }

    /// Rust macros and doc comments are anonymized.
    #[test]
    fn rust_macros_and_doc_comments_are_anonymized() {
        let mut anonymizer = Anonymizer::new();
        let source = "//! Secret module docs.\n/// Docs for main.\npub fn main() {\n    let token = \"abc123\";\n    println!(\"token: {}\", token);\n    let path = file.path;\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        assert!(!result.contains("Secret"), "{result}");
        assert!(!result.contains("abc123"), "{result}");
        assert!(!result.contains("token:"), "{result}");
        assert!(!result.contains("file.path"), "{result}");
        assert!(result.contains("//!"), "{result}");
        assert!(result.contains("///"), "{result}");
        assert!(result.contains('!'), "{result}");
    }

    /// Anonymized python still parses to the same violations.
    #[test]
    fn anonymized_python_still_parses_to_the_same_violations() {
        use crate::sources::SourceFile;
        let mut anonymizer = Anonymizer::new();
        let source = "\"\"\"Module docs.\"\"\"\n\n__all__ = [\"run\"]\n\n\ndef run():\n    \"\"\"Runs.\"\"\"\n    print(\"hello secret\")\n";
        let result = anonymizer
            .source(Language::Python, "demo.py", source)
            .unwrap();
        let original = SourceFile::parse(Language::Python, "demo.py".to_owned(), source.to_owned());
        let anonymized = SourceFile::parse(Language::Python, "demo.py".to_owned(), result);
        assert!(!anonymized.has_syntax_errors());
        assert_eq!(original.statements().len(), anonymized.statements().len());
    }

    /// Third party identifiers are renamed too.
    #[test]
    fn third_party_identifiers_are_renamed_too() {
        let mut anonymizer = Anonymizer::new();
        let result = anonymizer
            .source(
                Language::Rust,
                "lib.rs",
                "use serde::Serialize;\nuse std::collections::HashMap;\n",
            )
            .unwrap();
        assert!(!result.contains("serde"), "{result}");
        assert!(!result.contains("HashMap"), "{result}");
        assert!(!result.contains("std"), "{result}");
    }

    /// Scrub text replaces only whole identifiers.
    #[test]
    fn scrub_text_replaces_only_whole_identifiers() {
        let mut anonymizer = Anonymizer::new();
        anonymizer
            .source(Language::Python, "demo.py", "def run():\n    runner()\n")
            .unwrap();
        let scrubbed = anonymizer.scrub_text("run and runner and src/demo.py");
        assert_eq!(scrubbed, "name1 and name2 and src/demo.py");
    }

    /// A path in the text is replaced as a whole before the identifiers, so that no part
    /// of it stays in the output.
    #[test]
    fn scrub_text_replaces_paths_before_identifiers() {
        let mut anonymizer = Anonymizer::new();
        anonymizer
            .source(
                Language::Python,
                "src/acme_billing/ledger.py",
                "acme_billing = 1\n",
            )
            .unwrap();
        let archive_path = anonymizer.archive_path("src/acme_billing/ledger.py");
        let scrubbed = anonymizer.scrub_text("src/acme_billing/ledger.py:3 acme_billing");
        assert_eq!(scrubbed, format!("{archive_path}:3 name1"));
    }

    /// The stem of a module is replaced in the expected path of its test file, but only
    /// where no letter or digit touches it, and never for a stem of fewer than four letters.
    #[test]
    fn scrub_text_replaces_module_stems() {
        let mut anonymizer = Anonymizer::new();
        let archive_path = anonymizer.archive_path("src/secret_parser.h");
        anonymizer.archive_path("src/io.h");
        let archive_stem = archive_path.trim_end_matches(".h");
        let scrubbed = anonymizer
            .scrub_text("tests/test_secret_parser.cc and secret_parsers and io and my_io_test");
        assert_eq!(
            scrubbed,
            format!("tests/test_{archive_stem}.cc and secret_parsers and io and my_io_test"),
        );
    }

    /// The Cython keywords stay in a Cython file but not in a Python file.
    #[test]
    fn cython_keywords_are_kept_in_cython_files() {
        let source = "from libc.stdlib cimport malloc\ncdef public int counter\n";
        let mut anonymizer = Anonymizer::new();
        let cython = anonymizer
            .source(Language::Python, "a.pyx", source)
            .unwrap();
        assert!(cython.starts_with("from name"), "{cython}");
        assert!(cython.contains(" cimport name"), "{cython}");
        assert!(cython.contains("\ncdef public name"), "{cython}");
        let python = anonymizer
            .source(Language::Python, "a.py", "cdef = 1\n")
            .unwrap();
        assert!(!python.contains("cdef"), "{python}");
    }

    /// A Rust file that does not parse cannot be anonymized.
    #[test]
    fn invalid_rust_is_not_anonymized() {
        let mut anonymizer = Anonymizer::new();
        assert_eq!(
            anonymizer.source(Language::Rust, "lib.rs", "fn secret( {"),
            None
        );
    }

    /// Archive paths keep the extension.
    #[test]
    fn archive_paths_keep_the_extension() {
        let mut anonymizer = Anonymizer::new();
        let path = anonymizer.archive_path("src/demo/tokens.py");
        assert!(path.ends_with(".py"), "archive path: {path}");
        assert_eq!(path, anonymizer.archive_path("src/demo/tokens.py"));
    }

    /// Python fstring number and underscore names are replaced.
    #[test]
    fn python_fstring_number_and_underscore_names_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "def _helper(x):\n    return f\"{x}!\" + 3 + 4.5 + 6j\n";
        let result = anonymizer
            .source(Language::Python, "demo.py", source)
            .unwrap();
        assert!(!result.contains("_helper"), "{result}");
        assert!(result.contains("_name"), "{result}");
        assert!(!result.contains("4.5"), "{result}");
        assert!(!result.contains("6j"), "{result}");
        assert!(result.contains("f\""), "{result}");
    }

    /// A macro literal gets its replacement, and an unparseable literal or a keyword gets none.
    #[test]
    fn a_macro_literal_gets_a_replacement_by_kind() {
        let mut rng = SplitMix64::new();
        assert_eq!(
            macro_literal_replacement("\"hi\"", &mut rng).unwrap().len(),
            4
        );
        assert_eq!(
            macro_literal_replacement("'x'", &mut rng),
            Some("'a'".to_owned())
        );
        assert_eq!(
            macro_literal_replacement("42", &mut rng),
            Some("0".to_owned())
        );
        assert_eq!(
            macro_literal_replacement("1.5", &mut rng),
            Some("0.0".to_owned())
        );
        assert_eq!(macro_literal_replacement("true", &mut rng), None);
        assert_eq!(macro_literal_replacement("1.2.3", &mut rng), None);
    }

    /// Rust char int float and bool literals are replaced.
    #[test]
    fn rust_char_int_float_and_bool_literals_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "fn f() {
    let c = 'x';
    let i = 42;
    let f = 1.5;
    let b = true;
    macro_rules! m { () => { let j = 7; let g = 2.5; let s = \"hi\"; }; }
}
";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        assert!(!result.contains("'x'"), "{result}");
        assert!(!result.contains("42"), "{result}");
        assert!(!result.contains("1.5"), "{result}");
        assert!(!result.contains("2.5"), "{result}");
        assert!(!result.contains("hi"), "{result}");
    }

    /// Rust lifetimes and macro literals are replaced.
    #[test]
    fn rust_lifetimes_and_macro_literals_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "fn pick<'zz>(first: &'zz str) -> &'zz str {\n    macro_rules! m {\n        () => { let c = 'x'; let i = 42; let f = 1.5; let s = \"hi\"; };\n    }\n    first\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source).unwrap();
        assert!(!result.contains("'zz"), "{result}");
        assert!(!result.contains("'x'"), "{result}");
        assert!(!result.contains("42"), "{result}");
        assert!(!result.contains("1.5"), "{result}");
        assert!(!result.contains("hi"), "{result}");
    }

    /// Returns the anonymized text of the C/C++ source `source`.
    fn anonymize_cpp(source: &str) -> String {
        Anonymizer::new()
            .source(Language::Cpp, "demo.cc", source)
            .unwrap()
    }

    /// The function `Anonymizer::source` replaces the identifiers, strings, numbers and
    /// comments in a C/C++ file and keeps the keywords.
    #[test]
    fn cpp_identifiers_literals_and_comments_are_replaced() {
        let source = "// Secret helper\nint login_user(const char* token) {\n    /* keep */ return 42 + 0x1F;\n}\nconst char* path = \"/etc/secret\";\ndouble ratio = 1.5e3f;\nchar letter = 'x';\n";
        let result = anonymize_cpp(source);
        for secret in [
            "Secret",
            "login_user",
            "token",
            "keep",
            "42",
            "0x1F",
            "etc",
            "1.5",
            "'x'",
        ] {
            assert!(!result.contains(secret), "{secret} in {result}");
        }
        assert!(result.starts_with("// "), "{result}");
        assert!(
            result.contains("int name1(const char* name2) {"),
            "{result}"
        );
        assert!(result.contains("return 0 + 0;"), "{result}");
        assert!(result.contains("double name4 = 0.0;"), "{result}");
        assert!(result.contains("char name5 = 'a';"), "{result}");
        assert_eq!(result.lines().count(), source.lines().count());
    }

    /// The function `Anonymizer::source` keeps the test macros and the linkage string in
    /// a C/C++ file, and gives a constant name a constant placeholder.
    #[test]
    fn cpp_test_macros_and_linkage_are_kept() {
        let source = "extern \"C\" int run();\nextern \"C++\" int walk();\nextern \"Fortran\" int jump();\nTEST_CASE(\"words\") { SECTION(\"a\") {} }\n#define MAX_SIZE 10\n";
        let result = anonymize_cpp(source);
        assert!(result.starts_with("extern \"C\" int name1();"), "{result}");
        assert!(result.contains("extern \"C++\" int name2();"), "{result}");
        assert!(!result.contains("Fortran"), "{result}");
        assert!(result.contains("TEST_CASE(\""), "{result}");
        assert!(result.contains("SECTION(\""), "{result}");
        assert!(result.contains("#define NAME4 0"), "{result}");
    }

    /// The function `Anonymizer::source` keeps the prefix of a string and the delimiter
    /// of a raw string in a C/C++ file, and the characters after a backslash.
    #[test]
    fn cpp_string_prefixes_raw_strings_and_escapes_are_kept() {
        let result = anonymize_cpp(
            "auto a = u8\"secret\\n\";\nauto b = R\"tag(secret \\ text)tag\";\nauto c = L'x';\nauto d = \"open\n",
        );
        assert!(result.contains("u8\""), "{result}");
        assert!(result.contains("\\n\";"), "{result}");
        assert!(result.contains("R\"tag("), "{result}");
        assert!(result.contains(" \\ "), "{result}");
        assert!(result.contains(")tag\";"), "{result}");
        assert!(result.contains("= L'a';"), "{result}");
        assert!(
            !result.contains("secret") && !result.contains("open"),
            "{result}"
        );
    }

    /// The function `Anonymizer::source` replaces a literal that has no closing quote in a
    /// C/C++ file, up to the end of its line.
    #[test]
    fn unterminated_cpp_literals_are_replaced() {
        let result = anonymize_cpp("char a = 'secret\nauto b = \"secret\nauto c = R\"(secret\n");
        assert!(!result.contains("secret"), "{result}");
        assert_eq!(result.lines().count(), 3);
    }

    /// The function `Anonymizer::source` replaces the paths in the `#include` directives
    /// of a C/C++ file, and keeps the standard headers and the extensions.
    #[test]
    fn cpp_include_paths_are_replaced_except_standard_headers() {
        let result = anonymize_cpp(
            "#include <vector>\n#  include <stdio.h>\n#include \"secret.hpp\" // note\n#include <boost/secret/tool.hpp>\n#include \"../up/./x\"\n#include \".hidden\"\n#include MACRO\n#include <broken\n",
        );
        assert!(result.contains("#include <vector>\n"), "{result}");
        assert!(result.contains("#  include <stdio.h>\n"), "{result}");
        assert!(
            !result.contains("secret") && !result.contains("boost"),
            "{result}"
        );
        assert!(!result.contains("note"), "{result}");
        assert!(result.contains(".hpp\" // "), "{result}");
        assert!(result.contains("\"../name"), "{result}");
        assert!(result.contains("/./name"), "{result}");
        assert!(result.contains("#include NAME"), "{result}");
        assert!(result.contains("#include <name"), "{result}");
    }

    /// The function `Anonymizer::source` replaces the names in a macro definition and in
    /// a condition, and keeps the identifiers in a `#pragma`.
    #[test]
    fn cpp_directives_are_anonymized_except_pragma_words() {
        let result = anonymize_cpp(
            "#ifndef SECRET_H\n#define SECRET_H\n#pragma once\n#pragma comment(lib, \"secret\")\n#define ADD(a, b) \\\n    ((a) + (b))\n#if defined(FEATURE) && 1\n#endif\n#\n",
        );
        assert!(
            result.starts_with("#ifndef NAME1\n#define NAME1\n"),
            "{result}"
        );
        assert!(result.contains("#pragma once\n"), "{result}");
        assert!(result.contains("#pragma comment(lib, \""), "{result}");
        assert!(!result.contains("secret"), "{result}");
        assert!(result.contains("#define NAME"), "{result}");
        assert!(result.contains("\\\n"), "{result}");
        assert!(result.contains("#if defined(NAME"), "{result}");
        assert!(result.ends_with("#endif\n#\n"), "{result}");
    }

    /// The function `Anonymizer::source` gives a name the same placeholder in code and in an
    /// include path.
    #[test]
    fn cpp_placeholders_are_consistent() {
        let result =
            anonymize_cpp("#include \"parser.h\"\nint parser;\nint parser2;\nint parser;\n");
        assert!(
            result.starts_with("#include \"name1.h\"\nint name1;\nint name2;\nint name1;\n"),
            "{result}"
        );
    }

    /// The function `Anonymizer::source` makes a number literal an integer or a floating
    /// point literal, by its form.
    #[test]
    fn cpp_numbers_keep_their_kind() {
        let result = anonymize_cpp("auto n = {7, 0b101, 1'000ul, 0x1p3, 2e5, .5, 0xE};\n");
        assert_eq!(result, "auto name1 = {0, 0, 0, 0.0, 0.0, 0.0, 0};\n");
    }

    /// The function `Anonymizer::source` keeps the structure of a C/C++ file, so the
    /// anonymized file has the same declarations, includes and test macro calls.
    #[test]
    fn anonymized_cpp_still_scans_to_the_same_structure() {
        let source = "#include \"a.h\"\nnamespace secret {\nint add(int x, int y);\nclass Tool {};\n}\nTEST_CASE(\"adds\") { add(1, 2); }\n";
        let before = crate::cpp_syntax::scan_cpp(source);
        let after = crate::cpp_syntax::scan_cpp(&anonymize_cpp(source));
        assert_eq!(before.declarations.len(), after.declarations.len());
        assert_eq!(before.includes.len(), after.includes.len());
        assert_eq!(before.macro_calls.len(), after.macro_calls.len());
        assert_eq!(after.macro_calls[0].name, "TEST_CASE");
    }

    /// The function `Anonymizer::source` replaces the names, literals and comments in a
    /// TypeScript file and keeps the keywords and the test functions.
    #[test]
    fn typescript_identifiers_literals_and_comments_are_replaced() {
        let source = "// Secret helper\nexport function loginUser(token: string) {\n  return token + `tail ${42}` + /etc/.source + 'pass\\n\\\ncontinued';\n}\nconst view = <p>hidden words</p>;\ntest(\"logs in\", () => loginUser(\"abc\"));\n";
        let result = Anonymizer::new()
            .source(Language::TypeScript, "demo.tsx", source)
            .unwrap();
        for secret in [
            "Secret",
            "loginUser",
            "token",
            "tail",
            "42",
            "etc",
            "pass",
            "hidden",
            "logs",
            "abc",
        ] {
            assert!(!result.contains(secret), "{secret} in {result}");
        }
        assert!(result.contains("export function "), "{result}");
        assert!(result.contains("test(\""), "{result}");
        assert_eq!(result.lines().count(), source.lines().count());
    }

    /// The function `Anonymizer::source` returns no text for a TypeScript file with a
    /// syntax error.
    #[test]
    fn typescript_with_a_syntax_error_is_not_anonymized() {
        let result =
            Anonymizer::new().source(Language::TypeScript, "demo.ts", "const secret = ;\n");
        assert_eq!(result, None);
    }
}
