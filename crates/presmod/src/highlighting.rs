//! Contains `write_highlighted_code`, which writes code as HTML with a `span` element for
//! each token, with the highlighter for the language of the code block, and
//! `write_escaped_html`.
//!
//! The pages highlight the code on the server, so that they need no highlighting
//! library. The Python tokens come from the Ruff lexer, and the Rust tokens come from a
//! small lexer in this module. The class names are the short token names that Pygments
//! uses for each language, so that a Pygments stylesheet also applies.
//!
//! A name gets the class for its kind, such as a module or a class, when the code block
//! defines or imports it, or when `NameKinds` for the poster contains it.

use std::collections::HashMap;
use std::fmt::{self, Write};

use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_text_size::{Ranged, TextSize};

use crate::language::Language;

/// Writes `code` as HTML, with the highlighter for the language whose code fence tag is
/// `tag`. Code with a tag that no language uses is written as escaped text.
pub fn write_highlighted_code<W: Write>(
    output: &mut W,
    tag: &str,
    code: &str,
    names: &NameKinds,
) -> fmt::Result {
    match Language::from_code_fence_tag(tag) {
        Some(Language::Python) => write_highlighted_python(output, code, names),
        Some(Language::Rust) => write_highlighted_rust(output, code, names),
        None => write_escaped_html(output, code),
    }
}

/// Writes text with the characters `&`, `<`, `>`, `"` and `'` replaced by HTML entities.
pub fn write_escaped_html<W: Write>(output: &mut W, text: &str) -> fmt::Result {
    let mut start = 0;
    for (position, character) in text.char_indices() {
        let entity = match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#x27;",
            _ => continue,
        };
        output.write_str(&text[start..position])?;
        output.write_str(entity)?;
        start = position + 1;
    }
    output.write_str(&text[start..])
}

/// The functions that Python defines in `builtins`.
const BUILTIN_FUNCTIONS: &[&str] = &[
    "abs",
    "aiter",
    "all",
    "anext",
    "any",
    "ascii",
    "bin",
    "breakpoint",
    "callable",
    "chr",
    "compile",
    "delattr",
    "dir",
    "divmod",
    "eval",
    "exec",
    "format",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "locals",
    "max",
    "min",
    "next",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "repr",
    "round",
    "setattr",
    "sorted",
    "sum",
    "vars",
];

/// The classes that Python defines in `builtins`, without the exception classes. A name
/// that ends in `Error`, `Exception` or `Warning` is also a builtin class.
const BUILTIN_CLASSES: &[&str] = &[
    "bool",
    "bytearray",
    "bytes",
    "classmethod",
    "complex",
    "dict",
    "enumerate",
    "filter",
    "float",
    "frozenset",
    "int",
    "list",
    "map",
    "memoryview",
    "object",
    "property",
    "range",
    "reversed",
    "set",
    "slice",
    "staticmethod",
    "str",
    "super",
    "tuple",
    "type",
    "zip",
    "BaseException",
    "BaseExceptionGroup",
    "ExceptionGroup",
    "GeneratorExit",
    "KeyboardInterrupt",
    "StopAsyncIteration",
    "StopIteration",
    "SystemExit",
];

/// Returns whether `name` is a class in `builtins`.
fn is_builtin_class(name: &str) -> bool {
    BUILTIN_CLASSES.contains(&name)
        || ["Error", "Exception", "Warning"]
            .iter()
            .any(|suffix| name.ends_with(suffix) && name.chars().all(char::is_alphanumeric))
}

/// The kind of object that a name refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    /// A module.
    Module,
    /// A class.
    Class,
    /// A function.
    Function,
}

impl NameKind {
    /// Returns the Pygments class for a name of this kind.
    fn class(self) -> &'static str {
        match self {
            NameKind::Module => "nn",
            NameKind::Class => "nc",
            NameKind::Function => "nf",
        }
    }
}

/// Contains the kind of each name that a file defines or imports, for the names that
/// a code block uses without a definition or an import of its own.
#[derive(Default)]
pub struct NameKinds {
    /// The kind for each name.
    kinds: HashMap<String, NameKind>,
}

impl NameKinds {
    /// Sets the kind of `name`, in place of an earlier kind.
    pub fn insert(&mut self, name: &str, kind: NameKind) {
        self.kinds.insert(name.to_owned(), kind);
    }

    /// Returns the kind of `name`, if the table contains it.
    pub(crate) fn get(&self, name: &str) -> Option<NameKind> {
        self.kinds.get(name).copied()
    }
}

/// The role of an identifier, from the token before it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NameRole {
    /// A name without a special role.
    Plain,
    /// The name after `def`.
    Function,
    /// The name after `class`.
    Class,
    /// A module name in an import statement.
    Module,
    /// The name after `@`.
    Decorator,
    /// A name before `(`, which is a function call.
    Call,
    /// A name after `.` that is not called, which is an attribute and not a name in the
    /// scope of the code.
    Attribute,
}

/// Returns the Pygments class for a keyword token, or `None` for another token.
fn select_keyword_class(kind: TokenKind) -> Option<&'static str> {
    match kind {
        TokenKind::True | TokenKind::False | TokenKind::None => Some("kc"),
        TokenKind::Import | TokenKind::From => Some("kn"),
        TokenKind::Def | TokenKind::Class | TokenKind::Lambda => Some("kd"),
        TokenKind::And | TokenKind::Or | TokenKind::Not | TokenKind::In | TokenKind::Is => {
            Some("ow")
        }
        _ if kind.is_keyword() => Some("k"),
        _ => None,
    }
}

/// Returns the Pygments class for a token.
///
/// The kind from `kind_of_name` applies to a plain name and to a called name. A builtin
/// name without such a kind is a class or a builtin function.
fn select_token_class(
    kind: TokenKind,
    text: &str,
    role: NameRole,
    kind_of_name: Option<NameKind>,
) -> Option<&'static str> {
    if let Some(class) = select_keyword_class(kind) {
        return Some(class);
    }
    let is_scope_name = matches!(role, NameRole::Plain | NameRole::Call);
    if let (TokenKind::Identifier, true, Some(name_kind)) = (kind, is_scope_name, kind_of_name) {
        return Some(name_kind.class());
    }
    let class = match kind {
        TokenKind::Identifier => match role {
            NameRole::Plain | NameRole::Call if is_builtin_class(text) => "nc",
            NameRole::Plain | NameRole::Call if BUILTIN_FUNCTIONS.contains(&text) => "nb",
            NameRole::Function | NameRole::Call => "nf",
            NameRole::Attribute => "n",
            NameRole::Class => "nc",
            NameRole::Module => "nn",
            NameRole::Decorator => "nd",
            NameRole::Plain if text == "self" || text == "cls" => "bp",
            NameRole::Plain => "n",
        },
        TokenKind::Int => "mi",
        TokenKind::Float | TokenKind::Complex => "mf",
        TokenKind::String
        | TokenKind::FStringStart
        | TokenKind::FStringMiddle
        | TokenKind::FStringEnd
        | TokenKind::TStringStart
        | TokenKind::TStringMiddle
        | TokenKind::TStringEnd => "s",
        TokenKind::Comment => "c1",
        TokenKind::Lpar
        | TokenKind::Rpar
        | TokenKind::Lsqb
        | TokenKind::Rsqb
        | TokenKind::Lbrace
        | TokenKind::Rbrace
        | TokenKind::Colon
        | TokenKind::Comma
        | TokenKind::Semi
        | TokenKind::Dot => "p",
        _ if kind.is_operator() => "o",
        _ => return None,
    };
    Some(class)
}

/// Returns the kind of each name that `tokens` define with `def` or `class` or bind with
/// an `import` statement without `from`.
///
/// A name after `from ... import` has no kind, because the code block does not show
/// whether it is a module, a class or a function.
fn collect_local_name_kinds(code: &str, tokens: &[Token]) -> NameKinds {
    let mut names = NameKinds::default();
    let mut previous = TokenKind::Newline;
    // Whether the tokens are in an `import` statement without `from`, and whether the
    // next name in it is bound.
    let mut in_import = false;
    let mut binds_next = false;
    // Whether the statement starts with `from`.
    let mut in_from_import = false;
    for token in tokens {
        let kind = token.kind();
        let text = &code[token.range()];
        match kind {
            TokenKind::Identifier if previous == TokenKind::Def => {
                names.insert(text, NameKind::Function);
            }
            TokenKind::Identifier if previous == TokenKind::Class => {
                names.insert(text, NameKind::Class);
            }
            TokenKind::Identifier if in_import && binds_next => {
                names.insert(text, NameKind::Module);
                binds_next = false;
            }
            TokenKind::From => in_from_import = true,
            TokenKind::Import => {
                in_import = !in_from_import;
                binds_next = in_import;
            }
            // For `import a.b`, the bound name is `a`. For `import a as b`, the name after
            // `as` replaces it.
            TokenKind::As | TokenKind::Comma if in_import => binds_next = true,
            TokenKind::Newline | TokenKind::Semi => {
                in_import = false;
                in_from_import = false;
            }
            _ => {}
        }
        if !matches!(kind, TokenKind::Comment | TokenKind::NonLogicalNewline) {
            previous = kind;
        }
    }
    names
}

/// Writes Python code as HTML, with a `span` element and a Pygments class for each token.
///
/// `names` contains the kinds for the names that the code uses without a definition or
/// an import. The code does not need to be valid Python. The lexer continues after an
/// error, so a signature without a body is also highlighted.
pub(crate) fn write_highlighted_python<W: Write>(
    output: &mut W,
    code: &str,
    names: &NameKinds,
) -> fmt::Result {
    let parsed = parse_unchecked(code, ParseOptions::from(Mode::Module));
    let mut position = TextSize::default();
    let mut role = NameRole::Plain;
    // Whether the current import statement starts with `from`. The names after its
    // `import` keyword are not modules.
    let mut is_from_import = false;
    let tokens = parsed.tokens();
    let local_names = collect_local_name_kinds(code, tokens);
    for (index, token) in tokens.iter().enumerate() {
        let range = token.range();
        if range.start() < position || range.is_empty() {
            continue;
        }
        write_escaped_html(
            output,
            &code[usize::from(position)..usize::from(range.start())],
        )?;
        let text = &code[range];
        // A plain name before `(` is a called function. The roles from the token before
        // the name, such as the class name after `class`, have priority.
        let is_call = tokens
            .get(index + 1)
            .is_some_and(|next| next.kind() == TokenKind::Lpar);
        let is_attribute = index > 0 && tokens[index - 1].kind() == TokenKind::Dot;
        let name_role = match role {
            // A called attribute is a method.
            NameRole::Plain if is_attribute && is_call => NameRole::Function,
            NameRole::Plain if is_attribute => NameRole::Attribute,
            NameRole::Plain if is_call => NameRole::Call,
            _ => role,
        };
        let kind_of_name = if is_attribute {
            None
        } else {
            local_names.get(text).or_else(|| names.get(text))
        };
        match select_token_class(token.kind(), text, name_role, kind_of_name) {
            Some(class) => {
                write!(output, "<span class=\"{class}\">")?;
                write_escaped_html(output, text)?;
                output.write_str("</span>")?;
            }
            None => write_escaped_html(output, text)?,
        }
        role = match token.kind() {
            TokenKind::Def => NameRole::Function,
            TokenKind::Class => NameRole::Class,
            TokenKind::At => NameRole::Decorator,
            TokenKind::From => {
                is_from_import = true;
                NameRole::Module
            }
            TokenKind::Import if is_from_import => {
                is_from_import = false;
                NameRole::Plain
            }
            TokenKind::Import => NameRole::Module,
            // A dotted module path and a list of modules keep the module role.
            TokenKind::Identifier | TokenKind::Dot | TokenKind::Comma
                if role == NameRole::Module =>
            {
                NameRole::Module
            }
            _ => NameRole::Plain,
        };
        position = range.end();
    }
    write_escaped_html(output, &code[usize::from(position)..])
}

/// The keywords that Rust reserves, except those with their own class.
const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "continue", "crate", "dyn", "else", "extern", "for", "if",
    "in", "loop", "match", "move", "pub", "ref", "return", "super", "unsafe", "where", "while",
    "yield",
];

/// The keywords that start a declaration.
const RUST_DECLARATION_KEYWORDS: &[&str] = &[
    "const", "enum", "fn", "impl", "let", "mod", "mut", "static", "struct", "trait", "type",
    "union",
];

/// The primitive types of Rust.
const RUST_PRIMITIVE_TYPES: &[&str] = &[
    "bool", "char", "f32", "f64", "i8", "i16", "i32", "i64", "i128", "isize", "str", "u8", "u16",
    "u32", "u64", "u128", "usize",
];

/// Returns the length in bytes of the string literal that starts at the start of `text`,
/// or `None` if `text` does not start with one.
///
/// The literal can have the prefix `b`, `c`, `r`, `br` or `cr`. A raw string ends at a quote
/// followed by as many `#` characters as it starts with. An unterminated literal extends to
/// the end of `text`.
fn measure_rust_string(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut position = 0;
    while position < 2 && matches!(bytes.get(position), Some(b'b' | b'c' | b'r')) {
        position += 1;
    }
    let prefix = &text[..position];
    let is_raw = prefix.ends_with('r');
    let mut hashes = 0;
    if is_raw {
        while bytes.get(position) == Some(&b'#') {
            hashes += 1;
            position += 1;
        }
    }
    if bytes.get(position) != Some(&b'"') {
        return None;
    }
    position += 1;
    while position < bytes.len() {
        match bytes[position] {
            b'\\' if !is_raw => position += 2,
            b'"' => {
                let closing = &bytes[position + 1..];
                if closing.len() >= hashes && closing[..hashes].iter().all(|byte| *byte == b'#') {
                    return Some(position + 1 + hashes);
                }
                position += 1;
            }
            _ => position += 1,
        }
    }
    Some(text.len())
}

/// Returns the length in bytes of the character literal or lifetime that starts at the
/// start of `text`, and whether it is a lifetime.
fn measure_rust_quote(text: &str) -> (usize, bool) {
    let mut characters = text.char_indices().skip(1);
    match characters.next() {
        Some((_, '\\')) => {
            // An escape ends at the next quote.
            let end = text[2..].find('\'').map_or(text.len(), |offset| offset + 3);
            (end, false)
        }
        Some((_, first)) => {
            let after = 1 + first.len_utf8();
            if text[after..].starts_with('\'') {
                (after + 1, false)
            } else {
                let length = text[1..]
                    .find(|character: char| !(character.is_alphanumeric() || character == '_'))
                    .map_or(text.len(), |offset| offset + 1);
                (length, true)
            }
        }
        None => (1, false),
    }
}

/// Returns the length in bytes of the block comment that starts at the start of `text`.
///
/// Block comments nest in Rust. An unterminated comment extends to the end of `text`.
fn measure_rust_block_comment(text: &str) -> usize {
    let mut depth = 0;
    let mut position = 0;
    while position < text.len() {
        let rest = &text[position..];
        if rest.starts_with("/*") {
            depth += 1;
            position += 2;
        } else if rest.starts_with("*/") {
            depth -= 1;
            position += 2;
            if depth == 0 {
                return position;
            }
        } else {
            position += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    text.len()
}

/// Returns the length in bytes of the attribute that starts at the start of `text`, or
/// `None` if `text` does not start with `#[` or `#![`.
fn measure_rust_attribute(text: &str) -> Option<usize> {
    let opening = if text.starts_with("#![") {
        3
    } else if text.starts_with("#[") {
        2
    } else {
        return None;
    };
    let mut depth = 1;
    for (offset, character) in text[opening..].char_indices() {
        match character {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(opening + offset + 1);
                }
            }
            _ => {}
        }
    }
    Some(text.len())
}

/// Returns the length in bytes of the number literal that starts at the start of `text`,
/// and whether it is a float.
fn measure_rust_number(text: &str) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut position = 0;
    let mut is_float = false;
    while position < bytes.len() {
        let byte = bytes[position];
        let is_fraction =
            byte == b'.' && !is_float && bytes.get(position + 1).is_some_and(u8::is_ascii_digit);
        if is_fraction {
            is_float = true;
        }
        if byte.is_ascii_alphanumeric() || byte == b'_' || is_fraction {
            position += 1;
        } else {
            break;
        }
    }
    (position, is_float)
}

/// Writes Rust code as HTML, with a `span` element and a Pygments class for each token.
///
/// `names` contains the kinds for the names that the poster defines. The code does not need
/// to be valid Rust, so a signature without a body is also highlighted. The highlighter
/// reads tokens only. It does not parse the code, so it classifies a name by the token
/// before and after it.
pub(crate) fn write_highlighted_rust<W: Write>(
    output: &mut W,
    code: &str,
    names: &NameKinds,
) -> fmt::Result {
    let mut position = 0;
    // The last keyword or name that sets the class of the next name.
    let mut previous_word = "";
    while position < code.len() {
        let rest = &code[position..];
        let first = rest.chars().next().unwrap_or(' ');
        let (length, class) = if rest.starts_with("//") {
            (rest.find('\n').unwrap_or(rest.len()), Some("c1"))
        } else if rest.starts_with("/*") {
            (measure_rust_block_comment(rest), Some("cm"))
        } else if let Some(length) = measure_rust_attribute(rest) {
            (length, Some("nd"))
        } else if let Some(length) = measure_rust_string(rest) {
            (length, Some("s"))
        } else if first == '\'' {
            let (length, is_lifetime) = measure_rust_quote(rest);
            (length, Some(if is_lifetime { "nl" } else { "sc" }))
        } else if first.is_ascii_digit() {
            let (length, is_float) = measure_rust_number(rest);
            (length, Some(if is_float { "mf" } else { "mi" }))
        } else if first.is_alphabetic() || first == '_' {
            let length = rest
                .find(|character: char| !(character.is_alphanumeric() || character == '_'))
                .unwrap_or(rest.len());
            let word = &rest[..length];
            let after = rest[length..].trim_start_matches([' ', '\t']);
            let is_macro = after.starts_with('!') && !after.starts_with("!=");
            let class = if matches!(word, "true" | "false") {
                Some("kc")
            } else if word == "use" {
                Some("kn")
            } else if RUST_DECLARATION_KEYWORDS.contains(&word) {
                Some("kd")
            } else if RUST_KEYWORDS.contains(&word) {
                Some("k")
            } else if RUST_PRIMITIVE_TYPES.contains(&word) {
                Some("kt")
            } else if word == "self" || word == "Self" {
                Some("bp")
            } else if is_macro || previous_word == "fn" {
                Some("nf")
            } else if matches!(
                previous_word,
                "struct" | "enum" | "trait" | "union" | "type"
            ) {
                Some("nc")
            } else if let Some(kind) = names.get(word) {
                Some(kind.class())
            } else if word.starts_with(char::is_uppercase) {
                Some("nc")
            } else if after.starts_with('(') {
                Some("nf")
            } else {
                Some("n")
            };
            previous_word = word;
            (length, class)
        } else if matches!(first, '(' | ')' | '{' | '}' | '[' | ']' | ';' | ',' | '.') {
            (1, Some("p"))
        } else if "+-*/%^!&|<>=:?@~#$".contains(first) {
            (1, Some("o"))
        } else {
            (first.len_utf8(), None)
        };
        // Whitespace keeps the previous word, so `struct Name` still sees `struct`.
        if !first.is_alphanumeric() && first != '_' && !first.is_whitespace() {
            previous_word = "";
        }
        let text = &rest[..length];
        match class {
            Some(class) => {
                write!(output, "<span class=\"{class}\">")?;
                write_escaped_html(output, text)?;
                output.write_str("</span>")?;
            }
            None => write_escaped_html(output, text)?,
        }
        position += length;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Shows how the Python highlighter writes escaped HTML with classed spans.
    use super::{
        NameKind, NameKinds, write_escaped_html, write_highlighted_code, write_highlighted_python,
        write_highlighted_rust,
    };
    use crate::testing::assert_write_errors_are_returned;

    fn highlight(code: &str) -> String {
        let mut output = String::new();
        let names = NameKinds::default();
        write_highlighted_python(&mut output, code, &names).unwrap();
        assert_write_errors_are_returned(|output| write_highlighted_python(output, code, &names));
        output
    }

    /// `write_escaped_html` replaces the characters `<`, `>`, `&`, `"` and `'` with HTML entities.
    #[test]
    fn escaped_html_replaces_the_special_characters() {
        let mut output = String::new();
        write_escaped_html(&mut output, "a < b && c > \"d\" 'e'").unwrap();
        assert_eq!(
            output,
            "a &lt; b &amp;&amp; c &gt; &quot;d&quot; &#x27;e&#x27;"
        );
    }

    /// `write_highlighted_code` selects the highlighter from the code fence tag, and writes
    /// code with an unknown tag as escaped text.
    #[test]
    fn code_fence_tags_select_the_highlighter() {
        let names = NameKinds::default();
        let mut outputs = Vec::new();
        for tag in ["python", "rust", "text"] {
            let mut output = String::new();
            write_highlighted_code(&mut output, tag, "fn f() -> u8", &names).unwrap();
            outputs.push(output);
        }
        assert!(outputs[0].contains("<span class=\"n\">fn</span>"));
        assert!(outputs[1].contains("<span class=\"kd\">fn</span>"));
        assert_eq!(outputs[2], "fn f() -&gt; u8");
    }

    /// A function signature without a body gets classes for its keyword, name, and annotations.
    #[test]
    fn a_signature_without_body_is_highlighted() {
        assert_eq!(
            highlight("def f(x: int) -> str"),
            "<span class=\"kd\">def</span> <span class=\"nf\">f</span><span class=\"p\">(</span>\
             <span class=\"n\">x</span><span class=\"p\">:</span> <span class=\"nc\">int</span>\
             <span class=\"p\">)</span> <span class=\"o\">-&gt;</span> <span class=\"nc\">str</span>"
        );
    }

    /// Names get their class from the token before them, such as `from`, `@`, or `class`.
    #[test]
    fn names_have_roles_from_the_token_before_them() {
        let output = highlight(
            "from a.b import c\n@d\nclass E(self): pass  # note\nx = 1.5 if True else 'y'\n",
        );
        for expected in [
            "<span class=\"kn\">from</span> <span class=\"nn\">a</span><span class=\"p\">.</span><span class=\"nn\">b</span>",
            "<span class=\"kn\">import</span> <span class=\"n\">c</span>",
            "<span class=\"o\">@</span><span class=\"nd\">d</span>",
            "<span class=\"nc\">E</span>",
            "<span class=\"bp\">self</span>",
            "<span class=\"c1\"># note</span>",
            "<span class=\"mf\">1.5</span>",
            "<span class=\"kc\">True</span>",
            "<span class=\"s\">&#x27;y&#x27;</span>",
        ] {
            assert!(output.contains(expected), "{expected} is not in {output}");
        }
    }

    /// Calls get name classes, and `lambda` and `class` get keyword classes.
    #[test]
    fn calls_and_declarations_have_classes() {
        let output = highlight("g = lambda x: len(x) + h(x)\nclass C(B): pass\n");
        for expected in [
            "<span class=\"kd\">lambda</span>",
            "<span class=\"nb\">len</span><span class=\"p\">(</span>",
            "<span class=\"nf\">h</span><span class=\"p\">(</span>",
            "<span class=\"kd\">class</span> <span class=\"nc\">C</span>",
            "<span class=\"n\">g</span>",
        ] {
            assert!(output.contains(expected), "{expected} is not in {output}");
        }
    }

    /// Names get the class of their kind, from the name table, the definitions, and the imports.
    #[test]
    fn names_have_the_kinds_from_definitions_and_imports() {
        let mut names = NameKinds::default();
        names.insert("Node", NameKind::Class);
        names.insert("helper", NameKind::Function);
        let code = "import os.path, numpy as np\nfrom a import b; import c\ndef f(): pass\n\
                    class K: pass\nx = Node(helper, os, np, b, c, f, K, ValueError, x.len, x.run())\n";
        let mut output = String::new();
        write_highlighted_python(&mut output, code, &names).unwrap();
        for expected in [
            "<span class=\"nc\">Node</span>",
            "<span class=\"nf\">helper</span>",
            "<span class=\"nn\">os</span><span class=\"p\">,</span>",
            "<span class=\"nn\">np</span><span class=\"p\">,</span>",
            "<span class=\"n\">b</span><span class=\"p\">,</span>",
            "<span class=\"nn\">c</span><span class=\"p\">,</span>",
            "<span class=\"nf\">f</span><span class=\"p\">,</span>",
            "<span class=\"nc\">K</span><span class=\"p\">,</span>",
            "<span class=\"nc\">ValueError</span>",
            "<span class=\"p\">.</span><span class=\"n\">len</span>",
            "<span class=\"p\">.</span><span class=\"nf\">run</span>",
        ] {
            assert!(output.contains(expected), "{expected} is not in {output}");
        }
    }

    /// F-strings, numbers, and the `and` operator get their classes.
    #[test]
    fn f_strings_and_numbers_have_classes() {
        let output = highlight("f\"{a}\" + 2 and not b");
        assert!(output.contains("<span class=\"s\">f&quot;</span><span class=\"p\">{</span>"));
        assert!(output.contains("<span class=\"mi\">2</span>"));
        assert!(output.contains("<span class=\"ow\">and</span>"));
    }

    /// Text after the last token is written without a class.
    #[test]
    fn text_after_the_last_token_is_kept() {
        assert_eq!(highlight("x\n\n"), "<span class=\"n\">x</span>\n\n");
    }

    /// Returns the HTML that `write_highlighted_rust` writes for `code`.
    fn highlight_rust(code: &str) -> String {
        let mut output = String::new();
        let names = NameKinds::default();
        write_highlighted_rust(&mut output, code, &names).unwrap();
        assert_write_errors_are_returned(|output| write_highlighted_rust(output, code, &names));
        output
    }

    /// A function declaration has a keyword, a function name, types and punctuation.
    #[test]
    fn rust_declarations_have_classes_for_keywords_names_and_types() {
        assert_eq!(
            highlight_rust("pub fn area(side: f64) -> Square {\n    Square::new(side)\n}"),
            "<span class=\"k\">pub</span> <span class=\"kd\">fn</span> <span class=\"nf\">area</span><span class=\"p\">(</span><span class=\"n\">side</span><span class=\"o\">:</span> <span class=\"kt\">f64</span><span class=\"p\">)</span> <span class=\"o\">-</span><span class=\"o\">&gt;</span> <span class=\"nc\">Square</span> <span class=\"p\">{</span>\n    <span class=\"nc\">Square</span><span class=\"o\">:</span><span class=\"o\">:</span><span class=\"nf\">new</span><span class=\"p\">(</span><span class=\"n\">side</span><span class=\"p\">)</span>\n<span class=\"p\">}</span>"
        );
    }

    /// Comments, attributes, strings, characters and lifetimes have their own classes.
    #[test]
    fn rust_literals_comments_and_attributes_have_classes() {
        let html = highlight_rust(
            "#[test] // line\n/* a /* nested */ b */ \"a\\\"b\" r#\"raw \"x\"\"# b\"bytes\" 'c' '\\n' &'a str 12 3.5 1.max",
        );
        assert!(html.contains("<span class=\"nd\">#[test]</span>"), "{html}");
        assert!(html.contains("<span class=\"c1\">// line</span>"), "{html}");
        assert!(
            html.contains("<span class=\"cm\">/* a /* nested */ b */</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"s\">&quot;a\\&quot;b&quot;</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"s\">r#&quot;raw &quot;x&quot;&quot;#</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"s\">b&quot;bytes&quot;</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"sc\">&#x27;c&#x27;</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"sc\">&#x27;\\n&#x27;</span>"),
            "{html}"
        );
        assert!(html.contains("<span class=\"nl\">&#x27;a</span>"), "{html}");
        assert!(html.contains("<span class=\"mi\">12</span>"), "{html}");
        assert!(html.contains("<span class=\"mf\">3.5</span>"), "{html}");
    }

    /// Macros, `self`, booleans, `use` and declared type names have their own classes.
    #[test]
    fn rust_macros_and_special_names_have_classes() {
        let html = highlight_rust("use a::b;\nstruct Point;\nassert_eq!(self, true);\nx != y");
        assert!(html.contains("<span class=\"kn\">use</span>"), "{html}");
        assert!(html.contains("<span class=\"nc\">Point</span>"), "{html}");
        assert!(
            html.contains("<span class=\"nf\">assert_eq</span>"),
            "{html}"
        );
        assert!(html.contains("<span class=\"bp\">self</span>"), "{html}");
        assert!(html.contains("<span class=\"kc\">true</span>"), "{html}");
        assert!(html.contains("<span class=\"n\">x</span>"), "{html}");
    }

    /// A name after `struct`, `enum`, `trait`, `union` or `type` is a class even in lower case.
    #[test]
    fn rust_declared_type_names_are_classes() {
        let html = highlight_rust("struct point;\nenum shape {}\ntype alias = u8;");
        for name in ["point", "shape", "alias"] {
            assert!(
                html.contains(&format!("<span class=\"nc\">{name}</span>")),
                "{html}"
            );
        }
    }

    /// An attribute can contain nested brackets.
    #[test]
    fn rust_attributes_can_contain_brackets() {
        let html = highlight_rust("#[doc = include!(a[0])] x");
        assert!(
            html.contains("<span class=\"nd\">#[doc = include!(a[0])]</span>"),
            "{html}"
        );
    }

    /// A name that the poster defines has the class of its kind.
    #[test]
    fn rust_names_from_the_poster_have_their_kind() {
        let mut names = NameKinds::default();
        names.insert("tokenize", NameKind::Function);
        let mut output = String::new();
        write_highlighted_rust(&mut output, "tokenize", &names).unwrap();
        assert_eq!(output, "<span class=\"nf\">tokenize</span>");
    }

    /// Unterminated comments, strings, attributes and quotes extend to the end of the text.
    #[test]
    fn unterminated_rust_tokens_extend_to_the_end() {
        for code in [
            "/* open", "\"open", "r#\"open", "#[open", "'", "'\\", "#![open",
        ] {
            let html = highlight_rust(code);
            assert!(html.starts_with("<span"), "{code}: {html}");
        }
        assert_eq!(
            highlight_rust("é ü"),
            "<span class=\"n\">é</span> <span class=\"n\">ü</span>"
        );
        assert_eq!(highlight_rust("\u{2603}"), "\u{2603}");
    }
}
