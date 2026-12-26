//! Contains `load_memory_project`, which loads a project from file contents in memory.

use crate::memory::load_memory_project as load_project_from_memory;
use crate::project::Project;
use crate::rules::Rule;
use crate::violations::ViolationSink;

pub use crate::memory::MemoryReader;

/// A small project in the mirrored layout, which several test modules use.
pub const DEMO_FILES: &[(&str, &str)] = &[
    ("pyproject.toml", "[project]\nname = \"demo\"\n"),
    (
        "src/demo/__init__.py",
        "\"\"\"Turns text into a syntax tree.\"\"\"\n\nfrom .parse import parse\nfrom .tokens import tokenize\n\n__all__ = [\"tokenize\", \"parse\"]\n",
    ),
    (
        "src/demo/tokens.py",
        "\"\"\"Splits text into tokens.\"\"\"\n\nimport re\n\n__all__ = [\"tokenize\"]\n\n\ndef tokenize(text: str) -> list[str]:\n    \"\"\"Split `text` at whitespace.\"\"\"\n    return re.split(r\"\\s+\", text)\n",
    ),
    (
        "src/demo/parse.py",
        "\"\"\"Parses tokens.\"\"\"\n\nimport re\n\nfrom .tokens import tokenize\n\n__all__ = [\"parse\"]\n\n\ndef parse(text: str) -> list[str]:\n    \"\"\"Parse the tokens from `tokenize`.\"\"\"\n    return _helper(tokenize(text))\n\n\ndef _helper(tokens):\n    return tokens\n",
    ),
    (
        "tests/test_tokens.py",
        "\"\"\"Demonstrations for `tokenize`.\"\"\"\n\nimport pytest\n\nfrom demo.tokens import tokenize\n\n\ndef test_words():\n    \"\"\"Words become tokens.\"\"\"\n    assert tokenize(\"a b\") == [\"a\", \"b\"]\n",
    ),
];

/// A Cargo workspace with the library crates `first` and `second-crate` and the binary
/// crate `tool`, which several test modules use.
///
/// The workspace turns the rule `PMC001` off, and the crate `first` sets its level to
/// warning.
pub const WORKSPACE_FILES: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.metadata.presmod.lint.rules]\nPMC001 = \"off\"\n",
    ),
    (
        "crates/first/Cargo.toml",
        "[package]\nname = \"first\"\n\n[package.metadata.presmod.lint.rules]\nPMC001 = \"warning\"\n",
    ),
    (
        "crates/first/src/lib.rs",
        "//! Contains the first crate.\n\npub mod tokens;\n",
    ),
    (
        "crates/first/src/tokens.rs",
        "//! Splits text.\n\n/// Splits text.\npub fn split() {}\n",
    ),
    (
        "crates/second/Cargo.toml",
        "[package]\nname = \"second-crate\"\n",
    ),
    (
        "crates/second/src/lib.rs",
        "//! Contains the second crate.\n\n/// Joins text.\npub fn join() {}\n",
    ),
    ("crates/tool/Cargo.toml", "[package]\nname = \"tool\"\n"),
    ("crates/tool/src/main.rs", "fn main() {}\n"),
    ("crates/notes/README.md", "No crate.\n"),
];

/// Writes file contents into a new temporary directory, which is removed when the
/// returned value is dropped.
pub fn write_project_directory(files: &[(&str, &str)]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = directory.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    directory
}

/// Returns the markdown poster and the rule violations for the module `module_path`
/// in a project with the file contents `files`, with the rule levels from its
/// `pyproject.toml`.
///
/// The function also checks that the markdown writer returns each write error.
pub fn render_markdown_poster(
    files: &[(&str, &str)],
    module_path: &str,
) -> (String, Vec<(Rule, Option<String>)>) {
    use crate::markdown::write_poster_markdown;
    use crate::posters::{PosterInputs, create_poster};
    use crate::testing::assert_write_errors_are_returned;
    let project = load_memory_project(files);
    let module = project.index.find_module(module_path).unwrap();
    let test_source = project
        .index
        .test_file(module)
        .and_then(|test_file| project.test_source(test_file));
    let inputs = PosterInputs {
        index: &project.index,
        project_root: &project.settings.project_root,
        module,
        source: project.module_source(module).unwrap(),
        test_source,
        coverage: None,
    };
    let lint = &project.settings.lint;
    let module_levels = lint.levels_for(project.index.module_file(module)).unwrap();
    let test_levels = match project.index.test_file(module) {
        Some(test_file) => lint
            .levels_for(&project.index.layout.test_files[test_file].path)
            .unwrap(),
        None => module_levels,
    };
    let mut sink = ViolationSink::new(module_levels, test_levels);
    let poster = create_poster(&inputs, &mut sink);
    let mut markdown = String::new();
    write_poster_markdown(&mut markdown, &project.index, &poster, &mut sink).unwrap();
    let violations = sink
        .violations
        .iter()
        .map(|violation| {
            (
                violation.rule,
                violation.subject.as_deref().map(str::to_owned),
            )
        })
        .collect();
    assert_write_errors_are_returned(|output| {
        write_poster_markdown(output, &project.index, &poster, &mut sink)
    });
    (markdown, violations)
}

/// Loads a project from file contents, with all files parsed.
pub fn load_memory_project(files: &[(&str, &str)]) -> Project {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
        .collect();
    load_project_from_memory(&files).unwrap()
}

#[cfg(test)]
mod tests {
    //! Shows how the helpers load a project from file contents in memory and render a poster.

    use super::{
        DEMO_FILES, MemoryReader, WORKSPACE_FILES, load_memory_project, render_markdown_poster,
        write_project_directory,
    };
    use crate::layout::ProjectFile;
    use crate::project::FileReader;
    use crate::project::SummaryKey;
    use crate::rules::Rule;
    use std::collections::HashMap;
    use std::io;

    /// The helper loads a Python project and a Rust project from the same kind of list.
    #[test]
    fn the_helper_loads_projects_of_both_languages() {
        let python = load_memory_project(DEMO_FILES);
        assert!(python.index.find_module("demo.tokens").is_some());
        let rust = load_memory_project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", "//! Demo.\n"),
        ]);
        assert!(rust.index.find_module("demo").is_some());
    }

    /// The helper writes the files into a directory that exists until the value is dropped.
    #[test]
    fn the_helper_writes_a_project_directory() {
        let directory = write_project_directory(&[("a/b.txt", "text")]);
        assert_eq!(
            std::fs::read_to_string(directory.path().join("a/b.txt")).unwrap(),
            "text"
        );
        let workspace = write_project_directory(WORKSPACE_FILES);
        assert!(workspace.path().join("crates/first/src/lib.rs").is_file());
    }

    /// A `MemoryReader` returns the text of a file in its map and a not found error for another path.
    #[test]
    fn a_memory_reader_returns_the_files_in_its_map() {
        let mut reader = MemoryReader {
            files: HashMap::from([("a.py".to_owned(), "text".to_owned())]),
        };
        assert_eq!(reader.read_file("a.py").unwrap(), "text");
        assert_eq!(
            reader.read_file("b.py").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let file = ProjectFile {
            path: "a.py".to_owned(),
            size: 4,
            modified: 0,
        };
        assert_eq!(reader.summary_key(&file), SummaryKey::Uncached);
    }

    /// `render_markdown_poster` returns the markdown of a poster and the rule violations in the project.
    #[test]
    fn a_rendered_poster_has_markdown_and_violations() {
        let (markdown, violations) = render_markdown_poster(DEMO_FILES, "demo.tokens");
        assert!(markdown.starts_with("# `tokens`"), "{markdown}");
        assert!(markdown.contains("Splits text into tokens."), "{markdown}");
        assert!(violations.is_empty(), "{violations:?}");
        let files_without_all = [
            DEMO_FILES[0],
            ("src/demo/__init__.py", "\"\"\"Demo.\"\"\"\n"),
        ];
        let (_, violations) = render_markdown_poster(&files_without_all, "demo");
        assert_eq!(violations, [(Rule::MissingAll, None)]);
    }
}
