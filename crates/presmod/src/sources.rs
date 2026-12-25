//! Contains `SourceStore`, which contains the source text and the syntax tree for each
//! parsed file, and `SourceFile`, the entry for one file in Python, Rust,
//! C/C++ or JavaScript/TypeScript.
//!
//! The poster types borrow string slices from the files in the store, so the store is
//! created before the posters and is not changed while they exist.

use ruff_python_ast::{ModModule, PySourceType, Stmt};
use ruff_python_parser::{Parsed, parse_unchecked_source};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::cpp_syntax::{CppFile, scan_cpp};
use crate::cython::{CythonFile, is_cython_path, scan_cython};
use crate::js_syntax::{JsFile, parse_js};
use crate::language::Language;
use crate::rust_syntax::{RustSyntax, parse_rust_file};

/// The syntax tree for one file, which depends on the language of the file.
pub enum SyntaxTree {
    /// The syntax tree and the tokens for a Python file.
    Python(Parsed<ModModule>),
    /// The syntax tree and the documentation for a Rust file.
    Rust(RustSyntax),
    /// The declarations, includes and documentation comments of a C/C++ file.
    Cpp(CppFile),
    /// The declarations, exports, imports, tests and documentation comments of a
    /// JavaScript/TypeScript file.
    TypeScript(JsFile),
}

/// The source text and the syntax tree for one file in the language of a project.
pub struct SourceFile {
    /// The path relative to the project root, with `/` as the separator.
    pub path: String,
    /// The source text.
    pub text: String,
    /// The syntax tree.
    pub syntax: SyntaxTree,
    /// The Cython declarations of a `.pyx` or `.pxd` file, or `None` for another file.
    pub cython: Option<CythonFile>,
    /// The byte offset at which each line starts.
    line_starts: Vec<u32>,
}

impl SourceFile {
    /// Parses `text` as the content of the file at `path`, with the parser for `language`.
    ///
    /// The Python parser recovers from syntax errors, so a Python file with an error
    /// still has a syntax tree for the statements that it can parse. A `.pyi` stub file
    /// is parsed in stub mode, and a `.pyx` or `.pxd` Cython file is parsed in Python
    /// mode with the Cython declarations scanned separately. The Rust parser does not
    /// recover, so a Rust file with an error has an empty syntax tree. An error in the
    /// body of a Rust function outside test code is not found, because `parse_rust_file`
    /// removes these bodies. The C/C++ scanner reads the declarations without
    /// preprocessing, as `scan_cpp` describes. The JavaScript/TypeScript parser recovers
    /// from some syntax errors, as `parse_js` describes.
    pub fn parse(language: Language, path: String, text: String) -> SourceFile {
        let line_starts = std::iter::once(0)
            .chain(
                text.match_indices('\n')
                    .map(|(position, _)| u32::try_from(position + 1).unwrap_or(u32::MAX)),
            )
            .collect();
        let syntax = match language {
            Language::Python => {
                let source_type = match std::path::Path::new(&path)
                    .extension()
                    .and_then(|extension| extension.to_str())
                {
                    Some("pyi") => PySourceType::Stub,
                    _ => PySourceType::Python,
                };
                SyntaxTree::Python(parse_unchecked_source(&text, source_type))
            }
            Language::Rust => SyntaxTree::Rust(parse_rust_file(&text)),
            Language::Cpp => SyntaxTree::Cpp(scan_cpp(&text)),
            Language::TypeScript => SyntaxTree::TypeScript(parse_js(&path, &text)),
        };
        let cython =
            (language == Language::Python && is_cython_path(&path)).then(|| scan_cython(&text));
        SourceFile {
            path,
            text,
            syntax,
            cython,
            line_starts,
        }
    }

    /// Returns the language of the file.
    pub fn language(&self) -> Language {
        match self.syntax {
            SyntaxTree::Python(_) => Language::Python,
            SyntaxTree::Rust(_) => Language::Rust,
            SyntaxTree::Cpp(_) => Language::Cpp,
            SyntaxTree::TypeScript(_) => Language::TypeScript,
        }
    }

    /// Returns whether the parser reported a syntax error.
    pub fn has_syntax_errors(&self) -> bool {
        match &self.syntax {
            SyntaxTree::Python(parsed) => parsed.has_syntax_errors(),
            SyntaxTree::Rust(syntax) => syntax.has_errors,
            SyntaxTree::Cpp(file) => file.has_errors,
            SyntaxTree::TypeScript(file) => file.has_errors,
        }
    }

    /// Returns the module-level statements, which are empty for a file that is not a Python
    /// file.
    pub fn statements(&self) -> &[Stmt] {
        match &self.syntax {
            SyntaxTree::Python(parsed) => &parsed.syntax().body,
            SyntaxTree::Rust(_) | SyntaxTree::Cpp(_) | SyntaxTree::TypeScript(_) => &[],
        }
    }

    /// Returns the syntax tree of a Rust file, or `None` for another file.
    pub fn rust(&self) -> Option<&RustSyntax> {
        match &self.syntax {
            SyntaxTree::Rust(syntax) => Some(syntax),
            SyntaxTree::Python(_) | SyntaxTree::Cpp(_) | SyntaxTree::TypeScript(_) => None,
        }
    }

    /// Returns the scanned declarations of a C/C++ file, or `None` for another file.
    pub fn cpp(&self) -> Option<&CppFile> {
        match &self.syntax {
            SyntaxTree::Cpp(file) => Some(file),
            SyntaxTree::Python(_) | SyntaxTree::Rust(_) | SyntaxTree::TypeScript(_) => None,
        }
    }

    /// Returns the facts from the syntax tree of a JavaScript/TypeScript file, or `None`
    /// for another file.
    pub fn typescript(&self) -> Option<&JsFile> {
        match &self.syntax {
            SyntaxTree::TypeScript(file) => Some(file),
            SyntaxTree::Python(_) | SyntaxTree::Rust(_) | SyntaxTree::Cpp(_) => None,
        }
    }

    /// Returns whether `offset` is inside a Cython `cdef extern` statement or block.
    pub fn is_in_cython_extern(&self, offset: TextSize) -> bool {
        let position = offset.to_u32();
        self.cython.as_ref().is_some_and(|cython| {
            cython
                .extern_ranges
                .iter()
                .any(|&(start, end)| position >= start && position <= end)
        })
    }

    /// Returns whether `offset` is inside a top-level Cython `ctypedef`, `cdef` or
    /// `cpdef` declaration other than `cdef class`.
    pub fn is_in_cython_declaration(&self, offset: TextSize) -> bool {
        let position = offset.to_u32();
        self.cython.as_ref().is_some_and(|cython| {
            cython
                .declaration_ranges
                .iter()
                .any(|&(start, end)| position >= start && position <= end)
        })
    }

    /// Returns the byte offset of a position that `proc_macro2` reports.
    ///
    /// The line is counted from 1. The column counts characters from 0.
    pub fn offset_at(&self, line: usize, column: usize) -> TextSize {
        offset_in_lines(&self.text, &self.line_starts, line, column)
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

/// Returns the byte offset of the character at `column` in `line`, clamped to the line.
pub fn offset_in_lines(text: &str, line_starts: &[u32], line: usize, column: usize) -> TextSize {
    let Some(start) = line_starts.get(line.saturating_sub(1)).copied() else {
        return TextSize::new(u32::try_from(text.len()).unwrap_or(u32::MAX));
    };
    let rest = &text[start as usize..];
    let line_text = rest.split('\n').next().unwrap_or_default();
    let offset = line_text
        .char_indices()
        .nth(column)
        .map_or(line_text.len(), |(position, _)| position);
    TextSize::new(start + u32::try_from(offset).unwrap_or(0))
}

/// An index into the files in a `SourceStore`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileId(pub u32);

/// The parsed files for one command, which are all in the language of the project.
pub struct SourceStore {
    /// The language of the files.
    language: Language,
    /// The files in the order in which they were added.
    files: Vec<SourceFile>,
}

impl SourceStore {
    /// Creates an empty store for files in `language`.
    pub fn new(language: Language) -> SourceStore {
        SourceStore {
            language,
            files: Vec::new(),
        }
    }

    /// Parses a file and adds it to the store.
    pub fn add(&mut self, path: String, text: String) -> FileId {
        self.files
            .push(SourceFile::parse(self.language, path, text));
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
    //! Shows how source files count lines and how the source store finds files.
    use super::{FileId, SourceFile, SourceStore, SyntaxTree, offset_in_lines};
    use crate::language::Language;
    use ruff_text_size::TextRange;
    use ruff_text_size::TextSize;

    /// Line numbers start at one, and the line helpers return the start and end offsets of a line.
    #[test]
    fn lines_are_counted_from_one() {
        let file = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "x = 1\ny = 2\n".to_owned(),
        );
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

    /// The `SyntaxTree` of a file depends on the extension of its path.
    #[test]
    fn the_syntax_tree_depends_on_the_file_extension() {
        let python = SourceFile::parse(Language::Python, "a.py".to_owned(), "x = 1\n".to_owned());
        assert!(matches!(python.syntax, SyntaxTree::Python(_)));
        assert!(python.rust().is_none());
        let rust = SourceFile::parse(Language::Rust, "a.rs".to_owned(), "fn f() {}\n".to_owned());
        assert!(matches!(rust.syntax, SyntaxTree::Rust(_)));
        assert!(rust.rust().is_some());
    }

    /// A `.pyi` file is parsed in stub mode, and a `.pyx` or `.pxd` file gets the Cython
    /// declarations in addition to the recovered Python syntax tree.
    #[test]
    fn cython_and_stub_files_have_their_own_parse() {
        let stub = SourceFile::parse(
            Language::Python,
            "a.pyi".to_owned(),
            "def run(x: int) -> int: ...\n".to_owned(),
        );
        assert!(stub.cython.is_none());
        assert_eq!(stub.statements().len(), 1);
        let pyx = SourceFile::parse(
            Language::Python,
            "a.pyx".to_owned(),
            "cimport os\ncpdef int run(int x):\n    \"\"\"Runs.\"\"\"\n    return x\n".to_owned(),
        );
        let cython = pyx.cython.as_ref().unwrap();
        assert_eq!(cython.imports.len(), 1);
        assert_eq!(cython.definitions.len(), 1);
        assert_eq!(cython.definitions[0].name, "run");
        assert_eq!(cython.definitions[0].docstring.as_deref(), Some("Runs."));
        let pxd_text = "cdef extern from \"clock.h\":\n    double read_clock()\ncdef class Native:\n    pass\ncdef enum:\n    RATE = 1\n";
        let pxd = SourceFile::parse(Language::Python, "a.pxd".to_owned(), pxd_text.to_owned());
        assert!(pxd.cython.is_some());
        assert!(pxd.is_in_cython_extern(TextSize::new(32)));
        assert!(!pxd.is_in_cython_extern(TextSize::new(60)));
        assert!(pxd.is_in_cython_declaration(TextSize::new(pxd_text.find("RATE").unwrap() as u32)));
        assert!(
            !pxd.is_in_cython_declaration(TextSize::new(pxd_text.find("Native").unwrap() as u32))
        );
        let plain = SourceFile::parse(Language::Python, "a.py".to_owned(), "x = 1\n".to_owned());
        assert!(plain.cython.is_none());
        assert!(!plain.is_in_cython_extern(TextSize::new(0)));
        assert!(!plain.is_in_cython_declaration(TextSize::new(0)));
    }

    /// The last line ends at the end of the text when the text has no final newline.
    #[test]
    fn the_last_line_ends_at_the_end_of_the_text() {
        let file = SourceFile::parse(Language::Python, "a.py".to_owned(), "x = 1".to_owned());
        assert_eq!(file.line_end(TextSize::new(2)), TextSize::new(5));
    }

    /// A Rust file reports its syntax errors and has no module-level statements.
    #[test]
    fn rust_files_have_no_statements() {
        let broken = SourceFile::parse(Language::Rust, "a.rs".to_owned(), "fn f( {\n".to_owned());
        assert!(broken.has_syntax_errors());
        assert!(broken.statements().is_empty());
        let valid = SourceFile::parse(Language::Rust, "b.rs".to_owned(), "fn f() {}\n".to_owned());
        assert!(!valid.has_syntax_errors());
    }

    /// A C/C++ file reports its syntax errors and has no module-level statements.
    #[test]
    fn cpp_files_have_no_statements() {
        let broken = SourceFile::parse(Language::Cpp, "a.cc".to_owned(), "}\n".to_owned());
        assert_eq!(broken.language(), Language::Cpp);
        assert!(broken.has_syntax_errors());
        assert!(broken.statements().is_empty());
        let valid = SourceFile::parse(Language::Cpp, "b.cc".to_owned(), "void f() {}\n".to_owned());
        assert!(!valid.has_syntax_errors());
    }

    /// An offset in a line past the end of the text is the length of the text.
    #[test]
    fn a_line_past_the_end_is_the_end_of_the_text() {
        let text = "x = 1\ny = 2\n";
        let line_starts = [0, 6];
        assert_eq!(offset_in_lines(text, &line_starts, 9, 0), TextSize::new(12));
    }

    /// The source store finds a file by its path and reports files with syntax errors.
    #[test]
    fn the_store_finds_files_by_path() {
        let mut store = SourceStore::new(Language::Python);
        let first = store.add("a.py".to_owned(), "def f(:\n".to_owned());
        let second = store.add("b.py".to_owned(), "x = 1\n".to_owned());
        assert_eq!(store.find("b.py"), Some(second));
        // A `FileId` is the position of the file in the store, counted from 0.
        assert_eq!(first, FileId(0));
        assert_eq!(second, FileId(1));
        assert_eq!(store.find("c.py"), None);
        assert!(store.get(first).has_syntax_errors());
    }

    /// A TypeScript file reports its syntax errors and has no module-level statements.
    #[test]
    fn typescript_files_have_no_statements() {
        let broken = SourceFile::parse(
            Language::TypeScript,
            "a.ts".to_owned(),
            "const = ;\n".to_owned(),
        );
        assert_eq!(broken.language(), Language::TypeScript);
        assert!(broken.has_syntax_errors());
        assert!(broken.statements().is_empty());
    }
}
