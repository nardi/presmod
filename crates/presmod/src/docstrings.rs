//! Contains `Docstring`, a docstring as a slice of the source, and the functions that
//! read docstrings from the syntax tree and split them into paragraphs and sentences.
//!
//! A docstring keeps its original indentation in the source. `write_cleaned_docstring`
//! removes the indentation when a renderer writes the docstring, with the rules of
//! `inspect.cleandoc`.

use ruff_python_ast::{Expr, Stmt, StringFlags, StringLiteral};
use ruff_text_size::{Ranged, TextSize};

use crate::sources::SourceFile;

/// The kind of string literal that contains a docstring.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StringKind {
    /// A raw string, as in `r"""..."""`, in which Python decodes no escape sequences.
    Raw,
    /// A string in which Python decodes the escape sequences.
    Regular,
}

/// A docstring as a slice of the source, with the indentation that the renderer removes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Docstring<'a> {
    /// The docstring text with its original indentation, without leading and trailing
    /// whitespace.
    pub text: &'a str,
    /// The number of columns that the renderer removes from each line.
    pub indentation: u16,
    /// The line of the first character in `text`, counted from 1.
    pub line: u32,
    /// The kind of string literal.
    pub kind: StringKind,
}

/// Returns the docstring at the start of a module, class or function body.
pub fn read_body_docstring<'a>(source: &'a SourceFile, body: &'a [Stmt]) -> Option<Docstring<'a>> {
    let literal = string_statement(body.first()?)?;
    read_docstring(source, literal)
}

/// Returns the string literal in an expression statement, if the statement is one.
///
/// For an implicit concatenation, the result is the first part.
pub fn string_statement(statement: &Stmt) -> Option<&StringLiteral> {
    let Stmt::Expr(expression) = statement else {
        return None;
    };
    let Expr::StringLiteral(string) = expression.value.as_ref() else {
        return None;
    };
    string.value.as_slice().first()
}

/// Returns the docstring in a string literal, or `None` if it contains only whitespace.
pub fn read_docstring<'a>(
    source: &'a SourceFile,
    literal: &StringLiteral,
) -> Option<Docstring<'a>> {
    let range = literal.range();
    let start = range.start() + literal.flags.opener_len();
    let end = range.end() - literal.flags.closer_len();
    let content = &source.text[start.to_usize()..end.to_usize()];
    let trimmed_start = content.trim_start();
    let text = trimmed_start.trim_end();
    if text.is_empty() {
        return None;
    }
    let offset =
        start + TextSize::new(u32::try_from(content.len() - trimmed_start.len()).unwrap_or(0));
    let kind = if literal.flags.prefix().is_raw() {
        StringKind::Raw
    } else {
        StringKind::Regular
    };
    Some(Docstring {
        text,
        indentation: measure_indentation(text),
        line: source.line_number(offset),
        kind,
    })
}

/// Returns the smallest indentation for the second and later lines that are not blank.
fn measure_indentation(text: &str) -> u16 {
    text.lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .map_or(0, |width| u16::try_from(width).unwrap_or(u16::MAX))
}

/// Writes the docstring text without its indentation into `output`.
///
/// The function removes up to `indentation` whitespace characters from the start of each
/// line, as `inspect.cleandoc` does. It does not add a line break at the end.
pub fn write_cleaned_docstring(docstring: &Docstring<'_>, output: &mut String) {
    for (index, line) in docstring.text.split('\n').enumerate() {
        if index > 0 {
            output.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let width = line.len() - line.trim_start().len();
        let removed = width.min(usize::from(docstring.indentation));
        output.push_str(&line[removed..]);
    }
}

impl<'a> Docstring<'a> {
    /// Returns the first paragraph and the docstring that contains the other paragraphs.
    ///
    /// The first paragraph is a slice of the source, which can contain line breaks and
    /// indentation. The rest is `None` when the docstring has one paragraph.
    pub fn split_first_paragraph(&self) -> (&'a str, Option<Docstring<'a>>) {
        let text = self.text;
        let mut position = 0;
        for (line, segment) in (self.line..).zip(text.split_inclusive('\n')) {
            if segment.trim().is_empty() {
                let paragraph = text[..position].trim_end();
                let rest_start = position + segment.len();
                let rest = &text[rest_start..];
                let content = rest.trim_start();
                // The rest starts at the start of its first line, so that the line keeps its
                // indentation for `write_cleaned_docstring`.
                let skipped = &rest[..rest.len() - content.len()];
                let line_start = skipped.rfind('\n').map_or(0, |index| index + 1);
                let blank_lines = skipped[..line_start].matches('\n').count();
                let rest_line = line + 1 + u32::try_from(blank_lines).unwrap_or(0);
                return (
                    paragraph,
                    Some(Docstring {
                        text: rest[line_start..].trim_end(),
                        indentation: self.indentation,
                        line: rest_line,
                        kind: self.kind,
                    }),
                );
            }
            position += segment.len();
        }
        (text, None)
    }
}

/// Writes `text` with each run of whitespace replaced by one space.
pub fn write_collapsed_whitespace(text: &str, output: &mut String) {
    for (index, word) in text.split_whitespace().enumerate() {
        if index > 0 {
            output.push(' ');
        }
        output.push_str(word);
    }
}

/// Returns `text` with each run of whitespace replaced by one space.
pub fn collapse_whitespace(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    write_collapsed_whitespace(text, &mut output);
    output
}

/// Returns whether a paragraph is one sentence.
///
/// A paragraph is one sentence when it ends with `.`, `?` or `!` and contains no other
/// sentence end. A sentence end is one of these characters followed by whitespace,
/// outside code spans.
pub fn is_one_sentence(paragraph: &str) -> bool {
    let paragraph = paragraph.trim();
    if !paragraph.ends_with(['.', '?', '!']) {
        return false;
    }
    let bytes = paragraph.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'`' {
            let run = count_backticks(&bytes[index..]);
            // A code span ends at the next run with the same length. A run without such a
            // closing run is literal text, as in CommonMark.
            index += run;
            if let Some(end) = find_closing_backticks(&bytes[index..], run) {
                index += end;
            }
            continue;
        }
        let at_sentence_end = matches!(byte, b'.' | b'?' | b'!')
            && bytes.get(index + 1).is_some_and(u8::is_ascii_whitespace);
        if at_sentence_end {
            return false;
        }
        index += 1;
    }
    true
}

/// Returns the number of backticks at the start of `bytes`.
fn count_backticks(bytes: &[u8]) -> usize {
    bytes.iter().take_while(|byte| **byte == b'`').count()
}

/// Returns the offset after the first run of exactly `length` backticks in `bytes`.
fn find_closing_backticks(bytes: &[u8], length: usize) -> Option<usize> {
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'`' {
            let run = count_backticks(&bytes[index..]);
            index += run;
            if run == length {
                return Some(index);
            }
        } else {
            index += 1;
        }
    }
    None
}

/// Returns the docstring summary, which is the first paragraph with collapsed whitespace.
pub fn create_summary(docstring: &Docstring<'_>) -> String {
    collapse_whitespace(docstring.split_first_paragraph().0)
}

#[cfg(test)]
mod tests {
    //! Shows how docstrings are read, cleaned, split into paragraphs and checked for sentences.
    use super::{
        Docstring, StringKind, collapse_whitespace, create_summary, is_one_sentence,
        read_body_docstring, read_docstring, string_statement, write_cleaned_docstring,
        write_collapsed_whitespace,
    };
    use crate::language::Language;
    use crate::sources::SourceFile;

    fn module_docstring(source: &str) -> (SourceFile, Option<(String, u16, u32, StringKind)>) {
        let file = SourceFile::parse(Language::Python, "a.py".to_owned(), source.to_owned());
        let docstring = read_body_docstring(&file, file.statements()).map(|docstring| {
            (
                docstring.text.to_owned(),
                docstring.indentation,
                docstring.line,
                docstring.kind,
            )
        });
        (file, docstring)
    }

    /// A docstring holds the text between the quotes, and a raw docstring keeps its backslashes.
    #[test]
    fn a_docstring_is_a_slice_without_the_quotes() {
        let (_, docstring) = module_docstring("\n\"\"\"  Summary.\n\n    Details.\n    \"\"\"\n");
        assert_eq!(
            docstring,
            Some((
                "Summary.\n\n    Details.".to_owned(),
                4,
                2,
                StringKind::Regular
            ))
        );
        let (_, raw) = module_docstring("r'''\n  $\\frac{a}{b}$'''");
        assert_eq!(
            raw,
            Some(("$\\frac{a}{b}$".to_owned(), 0, 2, StringKind::Raw))
        );
    }

    /// A blank or missing docstring gives `None`, and only the first string literal counts.
    #[test]
    fn empty_and_missing_docstrings_are_none() {
        assert_eq!(module_docstring("\"\"\"  \"\"\"").1, None);
        assert_eq!(module_docstring("x = 1").1, None);
        assert_eq!(module_docstring("x").1, None);
        assert_eq!(module_docstring("").1, None);
        assert_eq!(module_docstring("\"a\" \"b\"").1.unwrap().0, "a");
    }

    /// Cleaning a docstring removes the common indentation from its lines.
    #[test]
    fn cleaning_removes_the_common_indentation() {
        let file = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "def f():\n    \"\"\"Title.\n\n    Text\n      indented.\r\n    \"\"\"\n".to_owned(),
        );
        let function = file.statements()[0].as_function_def_stmt().unwrap();
        let docstring = read_body_docstring(&file, &function.body).unwrap();
        let mut output = String::new();
        write_cleaned_docstring(&docstring, &mut output);
        assert_eq!(output, "Title.\n\nText\n  indented.");
        let (title, rest) = docstring.split_first_paragraph();
        assert_eq!(title, "Title.");
        let rest = rest.unwrap();
        assert_eq!(rest.line, 4);
        output.clear();
        write_cleaned_docstring(&rest, &mut output);
        assert_eq!(output, "Text\n  indented.");
    }

    /// The first paragraph ends at the first blank line, and its summary joins the lines with spaces.
    #[test]
    fn the_first_paragraph_ends_at_a_blank_line() {
        let docstring = Docstring {
            text: "One\n    two.\n   \n\n    Rest\n    more.",
            indentation: 4,
            line: 10,
            kind: StringKind::Regular,
        };
        let (paragraph, rest) = docstring.split_first_paragraph();
        assert_eq!(paragraph, "One\n    two.");
        let rest = rest.unwrap();
        assert_eq!(rest.text, "    Rest\n    more.");
        assert_eq!(rest.line, 14);
        assert_eq!(create_summary(&docstring), "One two.");
        let single = Docstring {
            text: "Only.",
            ..docstring
        };
        assert_eq!(single.split_first_paragraph(), ("Only.", None));
    }

    /// `is_one_sentence` reads `e.g.` as a sentence break, but ignores periods inside code spans.
    #[test]
    fn sentences_end_at_punctuation_before_whitespace() {
        assert!(is_one_sentence("Words become tokens."));
        assert!(is_one_sentence("Does `a. b` work?"));
        assert!(is_one_sentence("Version 1.2 works!"));
        assert!(!is_one_sentence("Input, e.g. a line, works."));
        assert!(!is_one_sentence("No final stop"));
        assert!(!is_one_sentence("One. Two."));
        assert!(is_one_sentence("Code ``a `b` c. d`` ends."));
        assert!(!is_one_sentence("Open `code. span."));
    }

    /// `collapse_whitespace` replaces each run of white space with one space and trims the ends.
    #[test]
    fn whitespace_collapses_to_single_spaces() {
        assert_eq!(collapse_whitespace(" a \n  b\tc "), "a b c");
    }

    /// A string statement contains a string literal, and the literal of an implicit concatenation is its first part.
    #[test]
    fn string_statements_contain_their_first_literal() {
        let file = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "\"a\" \"b\"\nx = 1\n42\n'c'\n".to_owned(),
        );
        let statements = file.statements();
        let literal_value = |position: usize| {
            string_statement(&statements[position]).map(|literal| literal.value.to_string())
        };
        assert_eq!(literal_value(0), Some("a".to_owned()));
        assert_eq!(literal_value(1), None);
        assert_eq!(literal_value(2), None);
        assert_eq!(literal_value(3), Some("c".to_owned()));
    }

    /// A docstring has the text between the quotes of its literal, and a literal with only whitespace has no docstring.
    #[test]
    fn literals_with_only_whitespace_have_no_docstring() {
        let file = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "'''  \n  Text.  '''\n\"   \"\nr\"raw\"\n".to_owned(),
        );
        let statements = file.statements();
        let read = |position: usize| {
            let literal = string_statement(&statements[position]).unwrap();
            read_docstring(&file, literal)
        };
        let text = read(0).unwrap();
        assert_eq!(text.text, "Text.");
        assert_eq!(text.line, 2);
        assert_eq!(text.kind, StringKind::Regular);
        assert_eq!(read(1), None);
        let raw = read(2).unwrap();
        assert_eq!(raw.text, "raw");
        assert_eq!(raw.kind, StringKind::Raw);
    }

    /// Collapsing whitespace appends each word to the output, with one space between the words.
    #[test]
    fn collapsed_whitespace_is_appended_to_the_output() {
        let mut output = String::from("Start: ");
        write_collapsed_whitespace("  a \n b\t", &mut output);
        assert_eq!(output, "Start: a b");
        write_collapsed_whitespace(" \n ", &mut output);
        assert_eq!(output, "Start: a b");
    }
}
