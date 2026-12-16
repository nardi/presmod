//! Contains `Title`, `select_title`, which applies the title rules to a docstring, and
//! `write_generated_title`, which writes the title for a test without a usable docstring.
//!
//! A generated title is written from the name when the output needs it, so it is not
//! stored as a string.

use std::fmt;

use crate::docstrings::{Docstring, is_one_sentence};

/// The reason for a generated title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneratedTitleReason {
    /// The test has no docstring.
    MissingDocstring,
    /// The first docstring paragraph is not one sentence.
    NotOneSentence,
}

/// A title for a demonstration or chapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Title<'a> {
    /// The first docstring paragraph, which is one sentence. It is a slice of the source,
    /// so it can contain line breaks and indentation.
    Docstring(&'a str),
    /// A title that the renderer generates from the function or class name.
    Generated { reason: GeneratedTitleReason },
}

/// Returns the title and the description for a test function or test class.
///
/// If the first docstring paragraph is one sentence, it is the title and the other
/// paragraphs are the description. Otherwise the title is generated and the full
/// docstring is the description.
pub fn select_title<'a>(docstring: Option<Docstring<'a>>) -> (Title<'a>, Option<Docstring<'a>>) {
    let Some(docstring) = docstring else {
        return (
            Title::Generated {
                reason: GeneratedTitleReason::MissingDocstring,
            },
            None,
        );
    };
    let (paragraph, rest) = docstring.split_first_paragraph();
    if is_one_sentence(paragraph) {
        (Title::Docstring(paragraph), rest)
    } else {
        (
            Title::Generated {
                reason: GeneratedTitleReason::NotOneSentence,
            },
            Some(docstring),
        )
    }
}

/// The kind of name that a generated title comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleSource {
    /// A test function name, such as `test_empty_input`.
    Function,
    /// A test class name, such as `TestEdgeCases`.
    Class,
}

/// Writes the title that is generated from a test function or test class name.
///
/// For a function, the `test_` prefix is removed and each underscore becomes a space.
/// For a class, the `Test` prefix is removed and a space is inserted before each upper
/// case letter that follows a lower case letter. The first letter is then in upper case
/// and the other letters are in lower case.
pub fn write_generated_title<W: fmt::Write>(
    output: &mut W,
    name: &str,
    source: TitleSource,
) -> fmt::Result {
    let words = match source {
        TitleSource::Function => name
            .strip_prefix("test_")
            .or_else(|| name.strip_prefix("test"))
            .unwrap_or(name),
        TitleSource::Class => name.strip_prefix("Test").unwrap_or(name),
    };
    let words = words.trim_matches('_');
    let mut previous_lower = false;
    let mut first = true;
    for character in words.chars() {
        if character == '_' {
            output.write_char(' ')?;
            previous_lower = false;
            continue;
        }
        if source == TitleSource::Class && character.is_uppercase() && previous_lower {
            output.write_char(' ')?;
        }
        previous_lower = character.is_lowercase();
        if first {
            for upper in character.to_uppercase() {
                output.write_char(upper)?;
            }
            first = false;
        } else {
            for lower in character.to_lowercase() {
                output.write_char(lower)?;
            }
        }
    }
    Ok(())
}

/// Writes a title, without the final full stop of a docstring title.
pub fn write_title<W: fmt::Write>(
    output: &mut W,
    title: Title<'_>,
    name: &str,
    source: TitleSource,
) -> fmt::Result {
    match title {
        Title::Docstring(paragraph) => {
            let paragraph = paragraph.trim();
            let paragraph = paragraph.strip_suffix('.').unwrap_or(paragraph);
            for (index, word) in paragraph.split_whitespace().enumerate() {
                if index > 0 {
                    output.write_char(' ')?;
                }
                output.write_str(word)?;
            }
            Ok(())
        }
        Title::Generated { .. } => write_generated_title(output, name, source),
    }
}

#[cfg(test)]
mod tests {
    //! Shows how poster titles come from docstrings or from names.
    use super::{
        GeneratedTitleReason, Title, TitleSource, select_title, write_generated_title, write_title,
    };
    use crate::docstrings::Docstring;
    use crate::docstrings::StringKind;

    fn docstring(text: &str) -> Docstring<'_> {
        Docstring {
            text,
            indentation: 0,
            line: 1,
            kind: StringKind::Regular,
        }
    }

    fn generated(name: &str, source: TitleSource) -> String {
        let mut output = String::new();
        write_generated_title(&mut output, name, source).unwrap();
        output
    }

    /// A docstring with one sentence in its first paragraph becomes the title.
    #[test]
    fn a_one_sentence_paragraph_is_the_title() {
        let (title, description) =
            select_title(Some(docstring("Words become tokens.\n\nMore text.")));
        assert_eq!(title, Title::Docstring("Words become tokens."));
        assert_eq!(description.unwrap().text, "More text.");
        let mut output = String::new();
        write_title(&mut output, title, "test_x", TitleSource::Function).unwrap();
        assert_eq!(output, "Words become tokens");
        output.clear();
        write_title(
            &mut output,
            Title::Docstring("Does it\n    work?"),
            "x",
            TitleSource::Function,
        )
        .unwrap();
        assert_eq!(output, "Does it work?");
    }

    /// A docstring that is not one sentence, or a missing docstring, gets a generated title.
    #[test]
    fn other_docstrings_get_a_generated_title() {
        let text = "Input with only whitespace, e.g. a blank line, returns an empty list.";
        let (title, description) = select_title(Some(docstring(text)));
        assert_eq!(
            title,
            Title::Generated {
                reason: GeneratedTitleReason::NotOneSentence
            }
        );
        assert_eq!(description.unwrap().text, text);
        let (title, description) = select_title(None);
        assert_eq!(
            title,
            Title::Generated {
                reason: GeneratedTitleReason::MissingDocstring
            }
        );
        assert_eq!(description, None);
        let mut output = String::new();
        write_title(
            &mut output,
            title,
            "test_whitespace_only_input_returns_no_tokens",
            TitleSource::Function,
        )
        .unwrap();
        assert_eq!(output, "Whitespace only input returns no tokens");
    }

    /// A generated title comes from the name of the function or class.
    #[test]
    fn generated_titles_come_from_names() {
        assert_eq!(
            generated("test_KLU_solves", TitleSource::Function),
            "Klu solves"
        );
        assert_eq!(generated("testcase", TitleSource::Function), "Case");
        assert_eq!(generated("TestEdgeCases", TitleSource::Class), "Edge cases");
        assert_eq!(
            generated("TestHTTPServer", TitleSource::Class),
            "Httpserver"
        );
        assert_eq!(
            generated("Test_snake_Case", TitleSource::Class),
            "Snake case"
        );
        assert_eq!(generated("Other", TitleSource::Class), "Other");
    }
}
