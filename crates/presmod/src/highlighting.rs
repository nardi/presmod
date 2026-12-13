//! Contains `write_highlighted_python`, which writes Python code as HTML with a `span`
//! element for each token, and `write_escaped_html`.
//!
//! The pages highlight the code on the server, so that they need no highlighting
//! library. The token kinds come from the Ruff lexer, and the class names are the short
//! token names that Pygments uses, so that a Pygments stylesheet also applies.

use std::fmt::{self, Write};

use ruff_python_ast::token::TokenKind;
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

/// The names that Python defines in `builtins` and that code often calls.
const BUILTIN_NAMES: &[&str] = &[
    "abs",
    "all",
    "any",
    "bool",
    "bytes",
    "callable",
    "dict",
    "dir",
    "enumerate",
    "filter",
    "float",
    "frozenset",
    "getattr",
    "hasattr",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "map",
    "max",
    "min",
    "next",
    "object",
    "print",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "sorted",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "zip",
];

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
fn select_token_class(kind: TokenKind, text: &str, role: NameRole) -> Option<&'static str> {
    if let Some(class) = select_keyword_class(kind) {
        return Some(class);
    }
    let class = match kind {
        TokenKind::Identifier => match role {
            NameRole::Call if BUILTIN_NAMES.contains(&text) => "nb",
            NameRole::Function | NameRole::Call => "nf",
            NameRole::Class => "nc",
            NameRole::Module => "nn",
            NameRole::Decorator => "nd",
            NameRole::Plain if text == "self" || text == "cls" => "bp",
            NameRole::Plain if BUILTIN_NAMES.contains(&text) => "nb",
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

/// Writes Python code as HTML, with a `span` element and a Pygments class for each token.
///
/// The code does not need to be valid Python. The lexer continues after an error, so a
/// signature without a body is also highlighted.
pub fn write_highlighted_python<W: Write>(output: &mut W, code: &str) -> fmt::Result {
    let parsed = parse_unchecked(code, ParseOptions::from(Mode::Module));
    let mut position = TextSize::default();
    let mut role = NameRole::Plain;
    // Whether the current import statement starts with `from`. The names after its
    // `import` keyword are not modules.
    let mut is_from_import = false;
    let tokens = parsed.tokens();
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
        let name_role = if role == NameRole::Plain && is_call {
            NameRole::Call
        } else {
            role
        };
        match select_token_class(token.kind(), text, name_role) {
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
        write_highlighted_python(&mut output, code).unwrap();
        assert_write_errors_are_returned(|output| write_highlighted_python(output, code));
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
             <span class=\"n\">x</span><span class=\"p\">:</span> <span class=\"nb\">int</span>\
             <span class=\"p\">)</span> <span class=\"o\">-&gt;</span> <span class=\"nb\">str</span>"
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
