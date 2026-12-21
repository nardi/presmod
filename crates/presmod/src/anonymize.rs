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

use crate::cython::is_cython_path;
use crate::language::Language;
use crate::sources::SourceFile;

/// The words that the Cython scanner needs to find declarations. The Python tokenizer
/// reads them as identifiers, so the anonymizer keeps them in `.pyx` and `.pxd` files.
const CYTHON_KEYWORDS: &[&str] = &[
    "cimport", "cdef", "cpdef", "ctypedef", "extern", "typedef", "public", "readonly", "api",
    "packed", "inline", "nogil", "noexcept", "struct", "union", "enum",
];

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
            // The anonymizer does not read C/C++ files, so it refuses them.
            crate::sources::SyntaxTree::Cpp(_) => return None,
        }
        let mut text = apply_replacements(text, &replacements);
        if language == Language::Rust {
            let comments = self.find_rust_comments(&text);
            text = apply_replacements(&text, &comments);
        }
        Some(text)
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

    /// The anonymizer returns no text for a C/C++ file, because it does not read that language.
    #[test]
    fn a_cpp_file_is_not_anonymized() {
        let mut anonymizer = Anonymizer::new();
        assert!(
            anonymizer
                .source(Language::Cpp, "demo.cc", "int secret();\n")
                .is_none()
        );
    }
}
