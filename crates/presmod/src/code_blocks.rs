//! Contains `read_code_block` and `find_comment_start`, which cut the code blocks of a
//! test file out of its source text.
//!
//! The Python and Rust frontends read a test file in the same way. Both split it into
//! code blocks and test items, and a test item owns the comment lines directly above it.
//! Only the comment marker differs, so this module is independent of the language.

use ruff_text_size::TextSize;

use crate::poster_model::IndentedCode;
use crate::sources::SourceFile;

/// Returns the number of whitespace characters at the start of a line.
fn measure_line_indentation(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Returns the code between two offsets, without the blank lines at the start and the
/// whitespace at the end, or `None` if it contains only whitespace.
pub fn read_code_block(
    source: &SourceFile,
    start: TextSize,
    end: TextSize,
) -> Option<IndentedCode<'_>> {
    if start >= end {
        return None;
    }
    let text = &source.text[start.to_usize()..end.to_usize()];
    let content = text.trim();
    if content.is_empty() {
        return None;
    }
    // The code starts at the start of its first line that is not blank.
    let leading = &text[..text.len() - text.trim_start().len()];
    let first_line_start = leading.rfind('\n').map_or(0, |index| index + 1);
    let text = text[first_line_start..].trim_end();
    let indentation = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(measure_line_indentation)
        .min()
        .unwrap_or(0);
    Some(IndentedCode {
        text,
        indentation: u16::try_from(indentation).unwrap_or(u16::MAX),
    })
}

/// Returns the start of the first line of a test item: the line of `item_start`, or the
/// first line of the comment lines directly above it, which start with `marker`. The
/// result is not before `limit`.
pub fn find_comment_start(
    source: &SourceFile,
    item_start: TextSize,
    limit: TextSize,
    marker: char,
) -> TextSize {
    let mut start = source.line_start(item_start);
    while start > limit {
        // A comment line starts after the end of the previous item, so the loop does not
        // move before `limit`.
        let previous_start = source.line_start(start - TextSize::new(1));
        let previous_line = &source.text[previous_start.to_usize()..start.to_usize()];
        if !previous_line.trim_start().starts_with(marker) {
            break;
        }
        start = previous_start;
    }
    start
}

#[cfg(test)]
mod tests {
    //! Shows how code blocks and comment lines are found in the source text.
    use ruff_text_size::TextSize;

    use super::{find_comment_start, read_code_block};
    use crate::language::Language;
    use crate::sources::SourceFile;

    /// `find_comment_start` starts at the first comment line above an item, and not before `limit`.
    #[test]
    fn find_comment_start_moves_over_the_comment_lines_above() {
        let source = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "x = 1\n# First.\n# Second.\ndef f(): pass\n".to_owned(),
        );
        let item_start = TextSize::new(24);
        assert_eq!(
            find_comment_start(&source, item_start, TextSize::new(0), '#'),
            TextSize::new(6)
        );
        assert_eq!(
            find_comment_start(&source, item_start, TextSize::new(15), '#'),
            TextSize::new(15)
        );
    }

    /// `read_code_block` removes the blank lines around the code and the shared indentation.
    #[test]
    fn code_blocks_drop_blank_lines_and_report_the_indentation() {
        let source = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "\n    a = 1\n      b = 2\n\n".to_owned(),
        );
        let end = TextSize::new(u32::try_from(source.text.len()).unwrap());
        let code = read_code_block(&source, TextSize::new(0), end).unwrap();
        assert_eq!(code.text, "    a = 1\n      b = 2");
        assert_eq!(code.indentation, 4);
        assert!(read_code_block(&source, TextSize::new(0), TextSize::new(1)).is_none());
        assert!(read_code_block(&source, end, TextSize::new(0)).is_none());
    }
}
