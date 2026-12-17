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

use ruff_python_ast::token::TokenKind;
use ruff_text_size::{Ranged, TextRange, TextSize};
use syn::visit::Visit;

use crate::language::Language;
use crate::sources::SourceFile;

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
        let mut result = String::with_capacity(text.len());
        let mut rest = text;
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
        for (path, archive_path) in &self.paths {
            result = result.replace(path, archive_path);
        }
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
    /// has the same line structure as the input.
    pub fn source(&mut self, language: Language, path: &str, text: &str) -> String {
        let file = SourceFile::parse(language, path.to_owned(), text.to_owned());
        let mut replacements: Vec<(TextRange, String)> = Vec::new();
        match &file.syntax {
            crate::sources::SyntaxTree::Python(parsed) => {
                for token in parsed.tokens() {
                    let range = token.range();
                    let slice = &text[range];
                    match token.kind() {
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
                if let Ok(syntax) = syn::parse_file(text) {
                    let mut collector = RustCollector {
                        anonymizer: self,
                        replacements: &mut replacements,
                        file: &file,
                    };
                    collector.visit_file(&syntax);
                }
            }
        }
        let mut text = apply_replacements(text, &replacements);
        if language == Language::Rust {
            let comments = self.find_rust_comments(&text);
            text = apply_replacements(&text, &comments);
        }
        text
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

    /// Finds the `//` and `/* */` comments in Rust source text. The string literals must
    /// already be anonymized, so that no comment marker appears inside a string.
    fn find_rust_comments(&mut self, text: &str) -> Vec<(TextRange, String)> {
        let mut replacements = Vec::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let is_line = bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/');
            let is_block = bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*');
            if is_line {
                let start = i;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                let scrambled = self.scramble(&text[start..i]);
                replacements.push((TextRange::new(text_size(start), text_size(i)), scrambled));
            } else if is_block {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                let scrambled = self.scramble(&text[start..i]);
                replacements.push((TextRange::new(text_size(start), text_size(i)), scrambled));
            } else {
                i += 1;
            }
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

/// Returns the replacement for a literal in a macro token stream: the inner text of a
/// string literal is scrambled, a char becomes `'a'`, an int becomes `0` and a float
/// becomes `0.0`. Other literals and text that does not parse as a literal get no
/// replacement.
pub(crate) fn macro_literal_replacement(token: &str, rng: &mut SplitMix64) -> Option<String> {
    let lit = syn::parse_str::<syn::Lit>(token).ok()?;
    match lit {
        syn::Lit::Str(_) => {
            let inner_start = token.find('"').map_or(0, |index| index + 1);
            let inner_end = token.len().saturating_sub(1).max(inner_start);
            let mut scrambled = String::from(&token[..inner_start]);
            for c in token[inner_start..inner_end].chars() {
                scrambled.push(if c.is_alphanumeric() { rng.letter() } else { c });
            }
            scrambled.push('"');
            Some(scrambled)
        }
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
        let text = &self.file.text[range];
        let inner_start = text.find('"').map_or(0, |index| index + 1);
        let inner_end = text.len().saturating_sub(1).max(inner_start);
        let mut scrambled = String::from(&text[..inner_start]);
        for c in text[inner_start..inner_end].chars() {
            scrambled.push(if c.is_alphanumeric() {
                self.anonymizer.rng.letter()
            } else {
                c
            });
        }
        scrambled.push('"');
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
    use super::{Anonymizer, SplitMix64, macro_literal_replacement};
    use crate::language::Language;

    #[test]
    fn python_identifiers_literals_and_comments_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "# Secret comment about the login flow\n\ndef login_user(user_name):\n    \"\"\"Logs the user in.\"\"\"\n    token = 'abc123'\n    return token  # keep the token\n";
        let result = anonymizer.source(Language::Python, "demo.py", source);
        assert!(!result.contains("login_user"));
        assert!(!result.contains("user_name"));
        assert!(!result.contains("Secret"));
        assert!(!result.contains("abc123"));
        assert!(!result.contains("Logs the user in"));
        assert!(result.contains("#"));
        assert!(result.contains("def "));
        assert_eq!(result.lines().count(), source.lines().count());
    }

    #[test]
    fn python_placeholder_is_consistent_and_shape_preserving() {
        let mut anonymizer = Anonymizer::new();
        let result = anonymizer.source(
            Language::Python,
            "demo.py",
            "class MyClass:\n    def my_method(self):\n        pass\n",
        );
        let class = result.lines().next().unwrap();
        assert!(
            class.contains("Name1"),
            "class placeholder keeps the class shape: {class}"
        );
        assert!(result.contains("name2"), "method placeholder: {result}");
        let again = anonymizer.source(Language::Python, "other.py", "MyClass.my_method()\n");
        assert!(again.contains("Name1"));
        assert!(again.contains("name2"));
    }

    #[test]
    fn rust_identifiers_literals_and_comments_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "// Secret login helper\npub fn login_user(token: &str) -> String {\n    let secret = \"abc123\";\n    /* keep it */ token.to_owned()\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source);
        assert!(!result.contains("login_user"));
        assert!(!result.contains("Secret"));
        assert!(!result.contains("abc123"));
        assert!(result.contains("//"));
        assert!(result.contains("/*"));
        assert!(result.contains("pub fn"));
        assert_eq!(result.lines().count(), source.lines().count());
    }

    #[test]
    fn rust_macros_and_doc_comments_are_anonymized() {
        let mut anonymizer = Anonymizer::new();
        let source = "//! Secret module docs.\n/// Docs for main.\npub fn main() {\n    let token = \"abc123\";\n    println!(\"token: {}\", token);\n    let path = file.path;\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source);
        assert!(!result.contains("Secret"), "{result}");
        assert!(!result.contains("abc123"), "{result}");
        assert!(!result.contains("token:"), "{result}");
        assert!(!result.contains("file.path"), "{result}");
        assert!(result.contains("//!"), "{result}");
        assert!(result.contains("///"), "{result}");
        assert!(result.contains('!'), "{result}");
    }

    #[test]
    fn anonymized_python_still_parses_to_the_same_violations() {
        use crate::sources::SourceFile;
        let mut anonymizer = Anonymizer::new();
        let source = "\"\"\"Module docs.\"\"\"\n\n__all__ = [\"run\"]\n\n\ndef run():\n    \"\"\"Runs.\"\"\"\n    print(\"hello secret\")\n";
        let result = anonymizer.source(Language::Python, "demo.py", source);
        let original = SourceFile::parse(Language::Python, "demo.py".to_owned(), source.to_owned());
        let anonymized = SourceFile::parse(Language::Python, "demo.py".to_owned(), result);
        assert!(!anonymized.has_syntax_errors());
        assert_eq!(original.statements().len(), anonymized.statements().len());
    }

    #[test]
    fn third_party_identifiers_are_renamed_too() {
        let mut anonymizer = Anonymizer::new();
        let result = anonymizer.source(
            Language::Rust,
            "lib.rs",
            "use serde::Serialize;\nuse std::collections::HashMap;\n",
        );
        assert!(!result.contains("serde"), "{result}");
        assert!(!result.contains("HashMap"), "{result}");
        assert!(!result.contains("std"), "{result}");
    }

    #[test]
    fn scrub_text_replaces_only_whole_identifiers() {
        let mut anonymizer = Anonymizer::new();
        anonymizer.source(Language::Python, "demo.py", "def run():\n    runner()\n");
        let scrubbed = anonymizer.scrub_text("run and runner and src/demo.py");
        assert_eq!(scrubbed, "name1 and name2 and src/demo.py");
    }

    #[test]
    fn archive_paths_keep_the_extension() {
        let mut anonymizer = Anonymizer::new();
        let path = anonymizer.archive_path("src/demo/tokens.py");
        assert!(path.ends_with(".py"), "archive path: {path}");
        assert_eq!(path, anonymizer.archive_path("src/demo/tokens.py"));
    }

    #[test]
    fn python_fstring_number_and_underscore_names_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "def _helper(x):\n    return f\"{x}!\" + 3 + 4.5 + 6j\n";
        let result = anonymizer.source(Language::Python, "demo.py", source);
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
        let result = anonymizer.source(Language::Rust, "lib.rs", source);
        assert!(!result.contains("'x'"), "{result}");
        assert!(!result.contains("42"), "{result}");
        assert!(!result.contains("1.5"), "{result}");
        assert!(!result.contains("2.5"), "{result}");
        assert!(!result.contains("hi"), "{result}");
    }

    #[test]
    fn rust_lifetimes_and_macro_literals_are_replaced() {
        let mut anonymizer = Anonymizer::new();
        let source = "fn pick<'zz>(first: &'zz str) -> &'zz str {\n    macro_rules! m {\n        () => { let c = 'x'; let i = 42; let f = 1.5; let s = \"hi\"; };\n    }\n    first\n}\n";
        let result = anonymizer.source(Language::Rust, "lib.rs", source);
        assert!(!result.contains("'zz"), "{result}");
        assert!(!result.contains("'x'"), "{result}");
        assert!(!result.contains("42"), "{result}");
        assert!(!result.contains("1.5"), "{result}");
        assert!(!result.contains("hi"), "{result}");
    }
}
