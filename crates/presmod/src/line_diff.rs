//! Contains `create_line_diff`, which compares two texts line by line.

use similar::{Algorithm, DiffTag};

/// A line in a line diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLine<'t> {
    /// A line in both texts.
    Equal(&'t str),
    /// A line only in the old text.
    Deleted(&'t str),
    /// A line only in the new text.
    Inserted(&'t str),
}

/// Returns the line diff for two texts, with each line without its line break.
///
/// The comparison ignores the line breaks, so a line that ends in `\r\n` equals the
/// same line that ends in `\n`. A git checkout on Windows can have `\r\n` in the
/// working tree and `\n` in the commits.
pub fn create_line_diff<'t>(old: &'t str, new: &'t str) -> Vec<DiffLine<'t>> {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let mut lines = Vec::new();
    for operation in similar::capture_diff_slices(Algorithm::Myers, &old_lines, &new_lines) {
        let (tag, old_range, new_range) = operation.as_tag_tuple();
        let old_part = &old_lines[old_range];
        let new_part = &new_lines[new_range];
        if tag == DiffTag::Equal {
            lines.extend(old_part.iter().map(|line| DiffLine::Equal(line)));
        } else {
            lines.extend(old_part.iter().map(|line| DiffLine::Deleted(line)));
            lines.extend(new_part.iter().map(|line| DiffLine::Inserted(line)));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    //! Shows how two texts are compared line by line.
    use super::{DiffLine, create_line_diff};

    /// Line diffs treat a CRLF line break and an LF line break as equal.
    #[test]
    fn line_diffs_ignore_the_line_breaks() {
        let lines = create_line_diff("a\r\nb\r\n", "a\nc\n");
        let expected = vec![
            DiffLine::Equal("a"),
            DiffLine::Deleted("b"),
            DiffLine::Inserted("c"),
        ];
        assert_eq!(lines, expected);
    }
}
