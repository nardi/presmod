//! Contains `write_highlighted_python`, which writes Python code as HTML with a `span`
//! element for each token, and `write_escaped_html`.
//!
//! The pages highlight the code on the server, so that they need no highlighting
//! library. The token kinds come from the Ruff lexer, and the class names are the short
//! token names that Pygments uses, so that a Pygments stylesheet also applies.
//!
//! A name gets the class for its kind, such as a module or a class, when the code block
//! defines or imports it, or when `NameKinds` for the poster contains it.

use std::collections::HashMap;
use std::fmt::{self, Write};

use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_text_size::{Ranged, TextSize};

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
pub fn write_highlighted_python<W: Write>(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::assert_write_errors_are_returned;

    fn highlight(code: &str) -> String {
        let mut output = String::new();
        let names = NameKinds::default();
        write_highlighted_python(&mut output, code, &names).unwrap();
        assert_write_errors_are_returned(|output| write_highlighted_python(output, code, &names));
        output
    }

    #[test]
    fn escaped_html_replaces_the_special_characters() {
        let mut output = String::new();
        write_escaped_html(&mut output, "a < b && c > \"d\" 'e'").unwrap();
        assert_eq!(
            output,
            "a &lt; b &amp;&amp; c &gt; &quot;d&quot; &#x27;e&#x27;"
        );
    }

    #[test]
    fn a_signature_without_body_is_highlighted() {
        assert_eq!(
            highlight("def f(x: int) -> str"),
            "<span class=\"kd\">def</span> <span class=\"nf\">f</span><span class=\"p\">(</span>\
             <span class=\"n\">x</span><span class=\"p\">:</span> <span class=\"nc\">int</span>\
             <span class=\"p\">)</span> <span class=\"o\">-&gt;</span> <span class=\"nc\">str</span>"
        );
    }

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

    #[test]
    fn f_strings_and_numbers_have_classes() {
        let output = highlight("f\"{a}\" + 2 and not b");
        assert!(output.contains("<span class=\"s\">f&quot;</span><span class=\"p\">{</span>"));
        assert!(output.contains("<span class=\"mi\">2</span>"));
        assert!(output.contains("<span class=\"ow\">and</span>"));
    }

    #[test]
    fn text_after_the_last_token_is_kept() {
        assert_eq!(highlight("x\n\n"), "<span class=\"n\">x</span>\n\n");
    }
}
