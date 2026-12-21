//! Contains `MemoryReader` and `load_memory_project`, which load a project from file
//! contents in memory instead of from disk, as the web viewer does for a repository that
//! it fetched.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::cache::Cache;
use crate::command_error::CommandError;
use crate::language::{CPP_BUILD_FILES, Language, SETTINGS_FILE_NAME, choose_languages};
use crate::layout::ProjectFile;
use crate::project::{FileReader, Project, SummaryKey};
use crate::settings::{find_project_call_name, merge_settings_file, parse_language_settings};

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

/// Returns the text of the file at `path` in `files`, or `None` if there is no such file.
fn find_file_text<'a>(files: &'a [(String, String)], path: &str) -> Option<&'a str> {
    files
        .iter()
        .find(|(candidate, _)| candidate == path)
        .map(|(_, text)| text.as_str())
}

/// Returns the language of the project that has the files `files`, with the paths
/// relative to the project root. The rule is the one of the command line, as
/// `choose_languages` describes. A project that has more than one language, or project
/// files without settings, is a Python project, because the viewer loads one language.
pub fn detect_memory_language(files: &[(String, String)]) -> Language {
    let project_files: Vec<(Language, &str)> = Language::ALL
        .into_iter()
        .filter(|language| language.has_project_file())
        .filter_map(|language| {
            files
                .iter()
                .find(|(path, _)| *path == language.project_file_name())
                .map(|(_, text)| (language, text.as_str()))
        })
        .collect();
    let presmod_file = find_file_text(files, SETTINGS_FILE_NAME);
    let has_build_file = files
        .iter()
        .any(|(path, _)| CPP_BUILD_FILES.contains(&path.as_str()));
    match choose_languages(&project_files, presmod_file, has_build_file).as_deref() {
        Ok([first, ..]) => *first,
        _ => Language::Python,
    }
}

/// Loads a project from file contents, with every module parsed, so that each poster can
/// be rendered without reading more files.
///
/// The language is the one that `detect_memory_language` returns. The paths are relative
/// to the project root, and `files` must contain the project file, such as
/// `pyproject.toml`.
pub fn load_memory_project(files: &[(String, String)]) -> Result<Project, CommandError> {
    let language = detect_memory_language(files);
    let project_file = find_file_text(files, language.project_file_name()).unwrap_or("");
    let project_text = merge_settings_file(
        language,
        Path::new("/project"),
        project_file,
        find_file_text(files, SETTINGS_FILE_NAME),
    )?;
    let mut settings = parse_language_settings(language, PathBuf::from("/project"), &project_text)?;
    if language == Language::Cpp && settings.project_name.is_none() {
        settings.project_name = ["CMakeLists.txt", "meson.build"]
            .into_iter()
            .filter_map(|name| find_file_text(files, name))
            .find_map(find_project_call_name);
    }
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
    use super::{MemoryReader, detect_memory_language, load_memory_project};
    use crate::language::Language;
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

    /// The language follows the settings table, as for the command line, so that a Rust
    /// project with a `pyproject.toml` that has no settings is a Rust project.
    #[test]
    fn the_language_follows_the_settings_table() {
        let files = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
                .collect()
        };
        let maturin = files(&[
            (
                "pyproject.toml",
                "[build-system]\nrequires = [\"maturin\"]\n",
            ),
            ("Cargo.toml", "[workspace.metadata.presmod]\n"),
        ]);
        assert_eq!(detect_memory_language(&maturin), Language::Rust);
        let python = files(&[
            ("pyproject.toml", "[tool.presmod]\n"),
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
        ]);
        assert_eq!(detect_memory_language(&python), Language::Python);
        let ambiguous = files(&[("pyproject.toml", ""), ("Cargo.toml", "")]);
        assert_eq!(detect_memory_language(&ambiguous), Language::Python);
        let only_rust = files(&[("Cargo.toml", "[package]\nname = \"demo\"\n")]);
        assert_eq!(detect_memory_language(&only_rust), Language::Rust);
    }

    /// A `presmod.toml` file selects its language and supplies the settings of the project.
    #[test]
    fn the_settings_file_selects_the_language_and_supplies_the_settings() {
        let files = vec![
            (
                "pyproject.toml".to_owned(),
                "[project]\nname = \"demo\"\n".to_owned(),
            ),
            (
                "Cargo.toml".to_owned(),
                "[package]\nname = \"demo\"\n".to_owned(),
            ),
            ("presmod.toml".to_owned(), "[rust]\n".to_owned()),
            ("src/lib.rs".to_owned(), "//! Demo.\n".to_owned()),
        ];
        assert_eq!(detect_memory_language(&files), Language::Rust);
        let project = load_memory_project(&files).unwrap();
        assert!(project.index.find_module("demo").is_some());
        let mut repeated = files;
        repeated[1].1 = "[package.metadata.presmod]\n".to_owned();
        assert!(load_memory_project(&repeated).is_err());
    }

    /// A C/C++ project has no project file, and its name is in the build file.
    #[test]
    fn a_cpp_project_takes_its_name_from_the_build_file() {
        let header = "/// Contains `parse`.\nint parse(int x);\n".to_owned();
        let named = vec![
            ("CMakeLists.txt".to_owned(), "project(demo)\n".to_owned()),
            ("src/parser.h".to_owned(), header.clone()),
        ];
        assert_eq!(detect_memory_language(&named), Language::Cpp);
        let project = load_memory_project(&named).unwrap();
        assert!(project.index.find_module("demo.parser").is_some());
        let unnamed = vec![
            ("Makefile".to_owned(), String::new()),
            ("src/parser.h".to_owned(), header),
        ];
        let project = load_memory_project(&unnamed).unwrap();
        assert!(project.index.find_module("project.parser").is_some());
    }
}
