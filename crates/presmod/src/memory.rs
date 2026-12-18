//! Contains `MemoryReader` and `load_memory_project`, which load a project from file
//! contents in memory instead of from disk, as the web viewer does for a repository that
//! it fetched.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

use crate::cache::Cache;
use crate::command_error::CommandError;
use crate::language::Language;
use crate::layout::ProjectFile;
use crate::project::{FileReader, Project, SummaryKey};
use crate::settings::parse_language_settings;

/// Reads files from a map of contents, for a project that is not on disk.
pub struct MemoryReader {
    /// The content of each file, by its path relative to the project root.
    pub files: HashMap<String, String>,
}

impl MemoryReader {
    /// Returns a reader for the files, keyed by their path relative to the project root.
    pub fn new(files: HashMap<String, String>) -> MemoryReader {
        MemoryReader { files }
    }
}

impl FileReader for MemoryReader {
    fn read_file(&mut self, path: &str) -> io::Result<String> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("No file `{path}`")))
    }

    fn summary_key(&self, _file: &ProjectFile) -> SummaryKey<'_> {
        SummaryKey::Uncached
    }
}

/// Loads a project from file contents, with every module parsed, so that each poster can
/// be rendered without reading more files.
///
/// The project is a Rust project if `files` contains a `Cargo.toml` file and no
/// `pyproject.toml` file, and a Python project otherwise. The paths are relative to the
/// project root, and `files` must contain the project file, such as `pyproject.toml`.
pub fn load_memory_project(files: &[(String, String)]) -> Result<Project, CommandError> {
    let has_python_file = files.iter().any(|(path, _)| path == "pyproject.toml");
    let language = if !has_python_file && files.iter().any(|(path, _)| path == "Cargo.toml") {
        Language::Rust
    } else {
        Language::Python
    };
    let project_file = files
        .iter()
        .find(|(path, _)| *path == language.project_file_name())
        .map_or("", |(_, text)| text.as_str());
    let settings = parse_language_settings(language, PathBuf::from("/project"), project_file)?;
    let extensions: Vec<String> = language
        .source_extensions()
        .iter()
        .map(|extension| format!(".{extension}"))
        .collect();
    let mut project_files: Vec<ProjectFile> = files
        .iter()
        .filter(|(path, _)| extensions.iter().any(|extension| path.ends_with(extension)))
        .map(|(path, text)| ProjectFile {
            path: path.clone(),
            size: text.len() as u64,
            modified: 0,
        })
        .collect();
    project_files.sort_by(|first, second| first.path.cmp(&second.path));
    let mut reader = MemoryReader::new(
        files
            .iter()
            .map(|(path, text)| (path.clone(), text.clone()))
            .collect(),
    );
    let mut project = Project::load(settings, project_files, &mut reader, &mut Cache::disabled())?;
    for module in project.index.module_ids() {
        project.parse_module(module, &mut reader)?;
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    //! Shows how a project loads from file contents in memory.
    use super::{MemoryReader, load_memory_project};
    use crate::layout::ProjectFile;
    use crate::project::{FileReader, SummaryKey};
    use std::collections::HashMap;
    use std::io;

    /// A `MemoryReader` returns the text of a file in its map and a not found error for
    /// another path.
    #[test]
    fn a_memory_reader_returns_the_files_in_its_map() {
        let mut reader = MemoryReader::new(HashMap::from([("a.py".to_owned(), "text".to_owned())]));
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

    /// `load_memory_project` loads a Python project and a Rust project from the same
    /// kind of list.
    #[test]
    fn load_memory_project_loads_projects_of_both_languages() {
        let python = load_memory_project(&[
            (
                "pyproject.toml".to_owned(),
                "[project]\nname = \"demo\"\n".to_owned(),
            ),
            (
                "src/demo/__init__.py".to_owned(),
                "\"\"\"Demo.\"\"\"\n__all__ = []\n".to_owned(),
            ),
        ])
        .unwrap();
        assert!(python.index.find_module("demo").is_some());
        let rust = load_memory_project(&[
            (
                "Cargo.toml".to_owned(),
                "[package]\nname = \"demo\"\n".to_owned(),
            ),
            ("src/lib.rs".to_owned(), "//! Demo.\n".to_owned()),
        ])
        .unwrap();
        assert!(rust.index.find_module("demo").is_some());
    }
}
