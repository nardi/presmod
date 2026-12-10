//! Contains `SourceStore`, which contains the source text and the syntax tree for each
//! parsed file, and `SourceFile`, the entry for one file.
//!
//! The poster types borrow string slices from the files in the store, so the store is
//! created before the posters and is not changed while they exist.

use ruff_python_ast::{ModModule, PySourceType, Stmt};
use ruff_python_parser::{Parsed, parse_unchecked_source};
use ruff_text_size::{Ranged, TextRange, TextSize};

/// The source text and the syntax tree for one Python file.
pub struct SourceFile {
    /// The path relative to the project root, with `/` as the separator.
    pub path: String,
    /// The source text.
    pub text: String,
    /// The syntax tree and the tokens.
    pub parsed: Parsed<ModModule>,
    /// The byte offset at which each line starts.
    line_starts: Vec<u32>,
}

impl SourceFile {
    /// Parses `text` as the content of the file at `path`.
    ///
    /// The parser recovers from syntax errors, so a file with an error still has a
    /// syntax tree for the statements that it can parse.
    pub fn parse(path: String, text: String) -> SourceFile {
        let parsed = parse_unchecked_source(&text, PySourceType::Python);
        let line_starts = std::iter::once(0)
            .chain(
                text.match_indices('\n')
                    .map(|(position, _)| u32::try_from(position + 1).unwrap_or(u32::MAX)),
            )
            .collect();
        SourceFile {
            path,
            text,
            parsed,
            line_starts,
        }
    }

    /// Returns the module-level statements.
    pub fn statements(&self) -> &[Stmt] {
        &self.parsed.syntax().body
    }

    /// Returns the line number, counted from 1, that contains the byte at `offset`.
    pub fn line_number(&self, offset: TextSize) -> u32 {
        let offset = offset.to_u32();
        let index = self.line_starts.partition_point(|start| *start <= offset);
        u32::try_from(index).unwrap_or(u32::MAX)
    }

    /// Returns the byte offset at which the line that contains `offset` starts.
    pub fn line_start(&self, offset: TextSize) -> TextSize {
        let line = self.line_number(offset) as usize;
        TextSize::new(self.line_starts[line - 1])
    }

    /// Returns the byte offset after the end of the line that contains `offset`, including
    /// the line break.
    pub fn line_end(&self, offset: TextSize) -> TextSize {
        let line = self.line_number(offset) as usize;
        self.line_starts
            .get(line)
            .map_or_else(|| self.text.text_len(), |start| TextSize::new(*start))
    }

    /// Returns the source text in `range`.
    pub fn slice(&self, range: TextRange) -> &str {
        &self.text[range]
    }

    /// Returns the source text of a syntax node.
    pub fn node_text<T: Ranged>(&self, node: &T) -> &str {
        &self.text[node.range()]
    }
}

/// An index into the files in a `SourceStore`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileId(pub u32);

/// The parsed files for one command.
#[derive(Default)]
pub struct SourceStore {
    /// The files in the order in which they were added.
    files: Vec<SourceFile>,
}

impl SourceStore {
    /// Parses a file and adds it to the store.
    pub fn add(&mut self, path: String, text: String) -> FileId {
        self.files.push(SourceFile::parse(path, text));
        FileId(u32::try_from(self.files.len() - 1).unwrap_or(u32::MAX))
    }

    /// Returns the file with the ID `file`.
    pub fn get(&self, file: FileId) -> &SourceFile {
        &self.files[file.0 as usize]
    }

    /// Returns the file at `path`, relative to the project root, if the store contains it.
    pub fn find(&self, path: &str) -> Option<FileId> {
        self.files
            .iter()
            .position(|file| file.path == path)
            .map(|index| FileId(u32::try_from(index).unwrap_or(u32::MAX)))
    }
}

/// Returns the length of a string as a `TextSize`.
trait TextLength {
    /// Returns the length in bytes.
    fn text_len(&self) -> TextSize;
}

impl TextLength for String {
    fn text_len(&self) -> TextSize {
        TextSize::new(u32::try_from(self.len()).unwrap_or(u32::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_counted_from_one() {
        let file = SourceFile::parse("a.py".to_owned(), "x = 1\ny = 2\n".to_owned());
        assert_eq!(file.statements().len(), 2);
        assert_eq!(file.line_number(TextSize::new(0)), 1);
        assert_eq!(file.line_number(TextSize::new(6)), 2);
        assert_eq!(file.line_start(TextSize::new(8)), TextSize::new(6));
        assert_eq!(file.line_end(TextSize::new(1)), TextSize::new(6));
        assert_eq!(file.line_end(TextSize::new(7)), TextSize::new(12));
        assert_eq!(file.node_text(&file.statements()[1]), "y = 2");
        assert_eq!(
            file.slice(TextRange::new(TextSize::new(0), TextSize::new(1))),
            "x"
        );
    }

    #[test]
    fn the_last_line_ends_at_the_end_of_the_text() {
        let file = SourceFile::parse("a.py".to_owned(), "x = 1".to_owned());
        assert_eq!(file.line_end(TextSize::new(2)), TextSize::new(5));
    }

    #[test]
    fn the_store_finds_files_by_path() {
        let mut store = SourceStore::default();
        let first = store.add("a.py".to_owned(), "def f(:\n".to_owned());
        let second = store.add("b.py".to_owned(), "x = 1\n".to_owned());
        assert_eq!(store.find("b.py"), Some(second));
        assert_eq!(store.find("c.py"), None);
        assert!(store.get(first).parsed.has_syntax_errors());
    }
}
