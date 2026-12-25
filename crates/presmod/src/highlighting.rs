//! Contains `write_highlighted_code`, which writes code as HTML with a `span` element for
//! each token, with the highlighter for the language of the code block, and
//! `write_escaped_html`.
//!
//! The pages highlight the code on the server, so that they need no highlighting
//! library. The Python tokens come from the Ruff lexer, and the Rust tokens come from the
//! lexer in `ra_ap_rustc_lexer`. The C/C++ tokens come from the lexer of the C/C++ scanner, and the JavaScript/TypeScript
//! tokens come from `lex_js`. The class names are the short token names that Pygments
//! uses for each language, so that a Pygments stylesheet also applies.
//!
//! A name gets the class for its kind, such as a module or a class, when the code block
//! defines or imports it, or when `NameKinds` for the poster contains it.

use std::collections::HashMap;
use std::fmt::{self, Write};

use ra_ap_rustc_lexer::{FrontmatterAllowed, LiteralKind, TokenKind as RustTokenKind, tokenize};
use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_text_size::{Ranged, TextSize};

use crate::cpp_syntax::{CPP_KEYWORDS, LexemeKind, is_cpp_float_literal, lex_cpp};
use crate::js_syntax::{JsLexemeKind, lex_js};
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
        Some(Language::Cpp) => write_highlighted_cpp(output, code, names),
        Some(Language::TypeScript) => write_highlighted_js(output, code, names),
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

/// Returns the Pygments class for a Rust token that is not a name, or `None` for a token
/// that has no class.
fn select_rust_token_class(kind: RustTokenKind) -> Option<&'static str> {
    match kind {
        RustTokenKind::LineComment { .. } => Some("c1"),
        RustTokenKind::BlockComment { .. } => Some("cm"),
        RustTokenKind::Literal { kind, .. } => Some(match kind {
            LiteralKind::Int { .. } => "mi",
            LiteralKind::Float { .. } => "mf",
            LiteralKind::Char { .. } | LiteralKind::Byte { .. } => "sc",
            _ => "s",
        }),
        RustTokenKind::Lifetime { .. }
        | RustTokenKind::RawLifetime
        | RustTokenKind::UnknownPrefixLifetime => Some("nl"),
        RustTokenKind::OpenParen
        | RustTokenKind::CloseParen
        | RustTokenKind::OpenBrace
        | RustTokenKind::CloseBrace
        | RustTokenKind::OpenBracket
        | RustTokenKind::CloseBracket
        | RustTokenKind::Semi
        | RustTokenKind::Comma
        | RustTokenKind::Dot => Some("p"),
        RustTokenKind::At
        | RustTokenKind::Pound
        | RustTokenKind::Tilde
        | RustTokenKind::Question
        | RustTokenKind::Colon
        | RustTokenKind::Dollar
        | RustTokenKind::Eq
        | RustTokenKind::Bang
        | RustTokenKind::Lt
        | RustTokenKind::Gt
        | RustTokenKind::Minus
        | RustTokenKind::And
        | RustTokenKind::Or
        | RustTokenKind::Plus
        | RustTokenKind::Star
        | RustTokenKind::Slash
        | RustTokenKind::Caret
        | RustTokenKind::Percent => Some("o"),
        _ => None,
    }
}

/// Returns the Pygments class for a Rust word.
///
/// `following` is the text after the word, and `previous_word` is the last keyword or name
/// that sets the class of the next name.
fn select_rust_word_class(
    word: &str,
    following: &str,
    previous_word: &str,
    names: &NameKinds,
) -> &'static str {
    let following = following.trim_start_matches([' ', '\t']);
    let is_macro = following.starts_with('!') && !following.starts_with("!=");
    if matches!(word, "true" | "false") {
        "kc"
    } else if word == "use" {
        "kn"
    } else if RUST_DECLARATION_KEYWORDS.contains(&word) {
        "kd"
    } else if RUST_KEYWORDS.contains(&word) {
        "k"
    } else if RUST_PRIMITIVE_TYPES.contains(&word) {
        "kt"
    } else if word == "self" || word == "Self" {
        "bp"
    } else if is_macro || previous_word == "fn" {
        "nf"
    } else if matches!(
        previous_word,
        "struct" | "enum" | "trait" | "union" | "type"
    ) {
        "nc"
    } else if let Some(kind) = names.get(word) {
        kind.class()
    } else if word.starts_with(char::is_uppercase) {
        "nc"
    } else if following.starts_with('(') {
        "nf"
    } else {
        "n"
    }
}

/// Writes Rust code as HTML, with a `span` element and a Pygments class for each token.
///
/// `names` contains the kinds for the names that the poster defines. The code does not need
/// to be valid Rust, so a signature without a body is also highlighted. The highlighter
/// reads tokens only. It does not parse the code, so it classifies a name by the token
/// before and after it. An attribute is one token for the highlighter, from the `#` to
/// the `]` that closes it.
pub(crate) fn write_highlighted_rust<W: Write>(
    output: &mut W,
    code: &str,
    names: &NameKinds,
) -> fmt::Result {
    let mut position = 0;
    // The last keyword or name that sets the class of the next name.
    let mut previous_word = "";
    let mut tokens = tokenize(code, FrontmatterAllowed::No);
    while let Some(token) = tokens.next() {
        let mut end = position + token.len as usize;
        let is_word = matches!(
            token.kind,
            RustTokenKind::Ident
                | RustTokenKind::RawIdent
                | RustTokenKind::ForcedKeywordIdent
                | RustTokenKind::UnknownPrefix
        );
        let class = if is_word {
            let word = &code[position..end];
            let class = select_rust_word_class(word, &code[end..], previous_word, names);
            previous_word = word;
            Some(class)
        } else if token.kind == RustTokenKind::Pound
            && (code[position..].starts_with("#[") || code[position..].starts_with("#!["))
        {
            // Consumes the tokens up to the bracket that closes the attribute. A bracket
            // in a string or a comment is not a token of its own, so it does not count.
            let mut depth = 0;
            for inner in tokens.by_ref() {
                end += inner.len as usize;
                match inner.kind {
                    RustTokenKind::OpenBracket => depth += 1,
                    RustTokenKind::CloseBracket => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            Some("nd")
        } else {
            select_rust_token_class(token.kind)
        };
        // Whitespace keeps the previous word, so `struct Name` still sees `struct`.
        if !is_word && token.kind != RustTokenKind::Whitespace {
            previous_word = "";
        }
        let text = &code[position..end];
        match class {
            Some(class) => {
                write!(output, "<span class=\"{class}\">")?;
                write_escaped_html(output, text)?;
                output.write_str("</span>")?;
            }
            None => write_escaped_html(output, text)?,
        }
        position = end;
    }
    Ok(())
}

/// The C/C++ keywords that start a declaration or set a storage class or a qualifier.
const CPP_DECLARATION_KEYWORDS: &[&str] = &[
    "class",
    "const",
    "constexpr",
    "consteval",
    "constinit",
    "enum",
    "explicit",
    "extern",
    "friend",
    "inline",
    "mutable",
    "namespace",
    "register",
    "static",
    "struct",
    "template",
    "thread_local",
    "typedef",
    "typename",
    "union",
    "using",
    "virtual",
    "volatile",
];

/// The C/C++ keywords that name a type.
const CPP_TYPE_KEYWORDS: &[&str] = &[
    "auto", "bool", "char", "char8_t", "char16_t", "char32_t", "double", "float", "int", "long",
    "short", "signed", "unsigned", "void", "wchar_t",
];

/// Returns the Pygments class for a C/C++ word.
///
/// `following` is the text after the word, and `previous_word` is the last word that sets
/// the class of the next name.
fn select_cpp_word_class(
    word: &str,
    following: &str,
    previous_word: &str,
    names: &NameKinds,
) -> &'static str {
    let following = following.trim_start_matches([' ', '\t']);
    if matches!(word, "true" | "false" | "nullptr") {
        "kc"
    } else if CPP_DECLARATION_KEYWORDS.contains(&word) {
        "kd"
    } else if CPP_TYPE_KEYWORDS.contains(&word) {
        "kt"
    } else if word == "this" {
        "bp"
    } else if CPP_KEYWORDS.contains(&word) {
        "k"
    } else if matches!(previous_word, "class" | "struct" | "union" | "enum") {
        "nc"
    } else if previous_word == "namespace" || following.starts_with("::") {
        "nn"
    } else if let Some(kind) = names.get(word) {
        kind.class()
    } else if following.starts_with('(') {
        "nf"
    } else if word.starts_with(char::is_uppercase) {
        "nc"
    } else {
        "n"
    }
}

/// Writes C/C++ code as HTML, with a `span` element and a Pygments class for each token.
///
/// `names` contains the kinds for the names that the poster defines. The code does not need
/// to be valid C/C++, so a declaration without a body is also highlighted. The highlighter
/// reads tokens only. It does not parse the code, so it classifies a name by the word
/// before it and the text after it. A preprocessor directive is one token, from the `#` to
/// the end of its last line.
pub(crate) fn write_highlighted_cpp<W: Write>(
    output: &mut W,
    code: &str,
    names: &NameKinds,
) -> fmt::Result {
    let mut position = 0;
    // The last word that sets the class of the next name.
    let mut previous_word = "";
    for lexeme in lex_cpp(code) {
        // The lexer skips whitespace, so the text between two lexemes is whitespace.
        write_escaped_html(output, &code[position..lexeme.start])?;
        let text = &code[lexeme.start..lexeme.end];
        let class = match lexeme.kind {
            LexemeKind::Identifier => {
                let class = select_cpp_word_class(text, &code[lexeme.end..], previous_word, names);
                previous_word = text;
                class
            }
            kind => {
                previous_word = "";
                match kind {
                    LexemeKind::Number if is_cpp_float_literal(text) => "mf",
                    LexemeKind::Number => "mi",
                    LexemeKind::String => "s",
                    LexemeKind::Character => "sc",
                    LexemeKind::Directive => "cp",
                    LexemeKind::Comment if text.starts_with("//") => "c1",
                    LexemeKind::Comment => "cm",
                    _ if text.len() == 1 && "()[]{};,.".contains(text) => "p",
                    _ => "o",
                }
            }
        };
        write!(output, "<span class=\"{class}\">")?;
        write_escaped_html(output, text)?;
        output.write_str("</span>")?;
        position = lexeme.end;
    }
    write_escaped_html(output, &code[position..])
}

/// Returns the Pygments class for a JavaScript/TypeScript keyword.
fn select_js_keyword_class(word: &str) -> &'static str {
    match word {
        "true" | "false" | "null" | "undefined" => "kc",
        "import" | "export" | "from" => "kn",
        "const" | "let" | "var" | "function" | "class" | "interface" | "type" | "enum"
        | "namespace" => "kd",
        "string" | "number" | "boolean" | "bigint" | "symbol" | "object" | "any" | "unknown"
        | "never" | "void" => "kt",
        "this" | "super" => "bp",
        _ => "k",
    }
}

/// Writes JavaScript/TypeScript code as HTML, with a `span` element and a Pygments class
/// for each token.
///
/// `names` contains the kinds for the names that the poster defines. The code can be a
/// fragment, such as a signature without a body.
pub(crate) fn write_highlighted_js<W: Write>(
    output: &mut W,
    code: &str,
    names: &NameKinds,
) -> fmt::Result {
    let mut position = 0;
    // The keyword directly before the current token, which sets the class of a name.
    let mut previous_word = "";
    for lexeme in lex_js(code) {
        write_escaped_html(output, &code[position..lexeme.start])?;
        let text = &code[lexeme.start..lexeme.end];
        let following = code[lexeme.end..].trim_start_matches([' ', '\t']);
        let class = match lexeme.kind {
            JsLexemeKind::Keyword => Some(select_js_keyword_class(text)),
            JsLexemeKind::Identifier => Some(
                if matches!(
                    previous_word,
                    "class" | "interface" | "type" | "enum" | "extends" | "implements" | "new"
                ) {
                    "nc"
                } else if let Some(kind) = names.get(text) {
                    kind.class()
                } else if previous_word == "function" || following.starts_with('(') {
                    "nf"
                } else if text.starts_with(char::is_uppercase) {
                    "nc"
                } else {
                    "n"
                },
            ),
            JsLexemeKind::Number if text.contains(['.', 'e']) && !text.starts_with("0x") => {
                Some("mf")
            }
            JsLexemeKind::Number => Some("mi"),
            JsLexemeKind::String => Some("s"),
            JsLexemeKind::Template => Some("sb"),
            JsLexemeKind::RegularExpression => Some("sr"),
            JsLexemeKind::JsxText => None,
            JsLexemeKind::Punctuation if text.len() == 1 && "()[]{};,.:".contains(text) => {
                Some("p")
            }
            JsLexemeKind::Punctuation => Some("o"),
            JsLexemeKind::Comment if text.starts_with("//") => Some("c1"),
            JsLexemeKind::Comment => Some("cm"),
        };
        previous_word = match lexeme.kind {
            JsLexemeKind::Keyword => text,
            _ => "",
        };
        match class {
            Some(class) => {
                write!(output, "<span class=\"{class}\">")?;
                write_escaped_html(output, text)?;
                output.write_str("</span>")?;
            }
            None => write_escaped_html(output, text)?,
        }
        position = lexeme.end;
    }
    write_escaped_html(output, &code[position..])
}

#[cfg(test)]
mod tests {
    //! Shows how the Python highlighter writes escaped HTML with classed spans.
    use super::{
        NameKind, NameKinds, write_escaped_html, write_highlighted_code, write_highlighted_cpp,
        write_highlighted_js, write_highlighted_python, write_highlighted_rust,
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
        for tag in ["python", "rust", "text", "cpp"] {
            let mut output = String::new();
            write_highlighted_code(&mut output, tag, "fn f() -> u8", &names).unwrap();
            outputs.push(output);
        }
        assert!(outputs[0].contains("<span class=\"n\">fn</span>"));
        assert!(outputs[1].contains("<span class=\"kd\">fn</span>"));
        assert_eq!(outputs[2], "fn f() -&gt; u8");
        assert!(outputs[3].contains("<span class=\"o\">-</span>"));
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

    /// Returns the HTML that `write_highlighted_cpp` writes for `code`.
    fn highlight_cpp(code: &str) -> String {
        let mut output = String::new();
        let names = NameKinds::default();
        write_highlighted_cpp(&mut output, code, &names).unwrap();
        assert_write_errors_are_returned(|output| write_highlighted_cpp(output, code, &names));
        output
    }

    /// `write_highlighted_js` gives keywords, names, numbers and strings their classes.
    #[test]
    fn javascript_keywords_names_and_literals_have_classes() {
        let code = "const size: number = count(\"a\", 1.5);";
        let names = NameKinds::default();
        let mut output = String::new();
        write_highlighted_js(&mut output, code, &names).unwrap();
        assert_write_errors_are_returned(|output| write_highlighted_js(output, code, &names));
        assert!(output.starts_with("<span class=\"kd\">const</span>"));
        assert!(output.contains("<span class=\"kt\">number</span>"));
        assert!(output.contains("<span class=\"nf\">count</span>"));
        assert!(output.contains("<span class=\"s\">&quot;a&quot;</span>"));
        assert!(output.contains("<span class=\"mf\">1.5</span>"));
    }

    /// `write_highlighted_js` gives each other kind of JavaScript/TypeScript token its class.
    #[test]
    fn javascript_tokens_have_classes() {
        let code = "import x from \"a\"; // line\n/* block */ if (true) { this.value = new Foo(0x1F + Bar) }\nconst t = `text`; const r = /a+/; const j = <p>words</p>;";
        let mut output = String::new();
        write_highlighted_js(&mut output, code, &NameKinds::default()).unwrap();
        for part in [
            "<span class=\"kn\">import</span>",
            "<span class=\"c1\">// line</span>",
            "<span class=\"cm\">/* block */</span>",
            "<span class=\"k\">if</span>",
            "<span class=\"kc\">true</span>",
            "<span class=\"bp\">this</span>",
            "<span class=\"o\">=</span>",
            "<span class=\"nc\">Foo</span>",
            "<span class=\"mi\">0x1F</span>",
            "<span class=\"nc\">Bar</span>",
            "<span class=\"sb\">`text`</span>",
            "<span class=\"sr\">/a+/</span>",
            "words",
        ] {
            assert!(output.contains(part), "{part} not in {output}");
        }
    }

    /// `write_highlighted_cpp` gives a declaration keywords, types, a function name and
    /// punctuation their classes.
    #[test]
    fn cpp_declarations_have_classes_for_keywords_types_and_names() {
        assert_eq!(
            highlight_cpp("static int add(int a);"),
            "<span class=\"kd\">static</span> <span class=\"kt\">int</span> \
             <span class=\"nf\">add</span><span class=\"p\">(</span>\
             <span class=\"kt\">int</span> <span class=\"n\">a</span>\
             <span class=\"p\">)</span><span class=\"p\">;</span>"
        );
    }

    /// `write_highlighted_cpp` gives classes to classes, namespaces, constants and `this`.
    #[test]
    fn cpp_class_namespace_and_constant_names_have_classes() {
        let html = highlight_cpp(
            "namespace demo { class Tool : Base {}; }\nauto x = std::move(this) ? true : nullptr;\nreturn x;",
        );
        assert!(html.contains("<span class=\"nn\">demo</span>"), "{html}");
        assert!(html.contains("<span class=\"nc\">Tool</span>"), "{html}");
        assert!(html.contains("<span class=\"nc\">Base</span>"), "{html}");
        assert!(html.contains("<span class=\"nn\">std</span>"), "{html}");
        assert!(html.contains("<span class=\"bp\">this</span>"), "{html}");
        assert!(html.contains("<span class=\"kc\">nullptr</span>"), "{html}");
        assert!(html.contains("<span class=\"kc\">true</span>"), "{html}");
        assert!(html.contains("<span class=\"k\">return</span>"), "{html}");
    }

    /// `write_highlighted_cpp` gives classes to comments, literals and preprocessor lines.
    #[test]
    fn cpp_comments_literals_and_directives_have_classes() {
        let html = highlight_cpp(
            "#include <vector>\n// line\n/* block */\nconst char* s = \"a<b\"; char c = 'x'; int i = 4; double d = 1.5;",
        );
        assert!(
            html.starts_with("<span class=\"cp\">#include &lt;vector&gt;</span>"),
            "{html}"
        );
        assert!(html.contains("<span class=\"c1\">// line</span>"), "{html}");
        assert!(
            html.contains("<span class=\"cm\">/* block */</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"s\">&quot;a&lt;b&quot;</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"sc\">&#x27;x&#x27;</span>"),
            "{html}"
        );
        assert!(html.contains("<span class=\"mi\">4</span>"), "{html}");
        assert!(html.contains("<span class=\"mf\">1.5</span>"), "{html}");
        assert!(html.contains("<span class=\"o\">*</span>"), "{html}");
    }

    /// `write_highlighted_cpp` gives the kind from the poster to a name, and writes the
    /// text after the last token.
    #[test]
    fn cpp_names_from_the_poster_have_their_kind() {
        let mut names = NameKinds::default();
        names.insert("tokens", NameKind::Module);
        let mut output = String::new();
        write_highlighted_cpp(&mut output, "tokens\n", &names).unwrap();
        assert_eq!(output, "<span class=\"nn\">tokens</span>\n");
    }
}
