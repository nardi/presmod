//! Contains `Project`, which loads the settings, the project index and the parsed files
//! that one command needs, and `FileReader`, the source of the file content.
//!
//! The index needs a summary for every file, but a poster needs the syntax tree only for
//! its source module and its test file. `Project::load` therefore takes the summaries
//! from the cache where it can, and `Project::parse_module` parses the files for a poster
//! when a command needs them.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use crate::cache::Cache;
use crate::index::{ModuleId, ProjectIndex};
use crate::layout::{LayoutError, ProjectFile};
use crate::python::{discover_python_layout, summarize_python_file};
use crate::settings::Settings;
use crate::sources::{FileId, SourceFile, SourceStore};
use crate::summaries::{FileRole, FileSummary};

/// The source of the file content for a project.
pub trait FileReader {
    /// Returns the content of the file at `path`, relative to the project root.
    fn read_file(&mut self, path: &str) -> io::Result<String>;

    /// Returns the key for the summary of `file` in the cache.
    fn summary_key(&self, file: &ProjectFile) -> SummaryKey<'_>;
}

/// The key for the summary of a file in the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryKey<'k> {
    /// The path, the size and the modification time of the file on disk.
    FileState,
    /// The git blob ID, for a file in a commit. The content of a blob never changes.
    Blob(&'k str),
    /// The content does not come from a file on disk or in a commit, so its summary does
    /// not come from the cache or go into it.
    Uncached,
}

/// Reads the files from the project directory, with an optional override for one file.
pub struct DiskReader<'p> {
    /// The project root.
    pub project_root: &'p Path,
    /// The path and the content for a file whose content comes from standard input.
    pub override_file: Option<(String, String)>,
}

impl FileReader for DiskReader<'_> {
    fn read_file(&mut self, path: &str) -> io::Result<String> {
        if let Some((override_path, text)) = &self.override_file
            && override_path == path
        {
            return Ok(text.clone());
        }
        fs::read_to_string(self.project_root.join(path))
    }

    fn summary_key(&self, file: &ProjectFile) -> SummaryKey<'_> {
        let is_override = self
            .override_file
            .as_ref()
            .is_some_and(|(override_path, _)| *override_path == file.path);
        if is_override {
            SummaryKey::Uncached
        } else {
            SummaryKey::FileState
        }
    }
}

/// An error that stops the loading of a project.
#[derive(Debug)]
pub enum ProjectError {
    /// The package or the target was not found.
    Layout(LayoutError),
    /// A Python file cannot be read.
    Unreadable { path: String, message: String },
}

impl fmt::Display for ProjectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectError::Layout(error) => error.fmt(formatter),
            ProjectError::Unreadable { path, message } => {
                write!(formatter, "Cannot read `{path}`: {message}.")
            }
        }
    }
}

/// The settings, the index and the parsed files for one command.
pub struct Project {
    /// The settings.
    pub settings: Settings,
    /// The project index.
    pub index: ProjectIndex,
    /// The parsed files.
    pub sources: SourceStore,
    /// The parsed file for each source module, if it is parsed.
    module_sources: Vec<Option<FileId>>,
    /// The parsed file for each test file, if it is parsed.
    test_sources: Vec<Option<FileId>>,
}

impl Project {
    /// Loads the index for the project files.
    ///
    /// A summary comes from the cache when the file size and modification time match.
    /// Otherwise the file is parsed, and the parsed file stays in the store.
    pub fn load<R: FileReader>(
        settings: Settings,
        files: Vec<ProjectFile>,
        reader: &mut R,
        cache: &mut Cache,
    ) -> Result<Project, ProjectError> {
        let layout = discover_python_layout(&settings, files).map_err(ProjectError::Layout)?;
        let mut sources = SourceStore::default();
        let mut module_sources = Vec::with_capacity(layout.source_modules.len());
        let mut module_summaries = Vec::with_capacity(layout.source_modules.len());
        for module in &layout.source_modules {
            let package = if module.is_package {
                module.module_path.as_str()
            } else {
                module
                    .module_path
                    .rsplit_once('.')
                    .map_or("", |(package, _)| package)
            };
            let role = FileRole::SourceModule { package };
            let (summary, file) =
                summarize_project_file(&module.file, role, reader, cache, &mut sources)?;
            module_summaries.push(summary);
            module_sources.push(file);
        }
        let mut test_sources = Vec::with_capacity(layout.test_files.len());
        let mut test_summaries = Vec::with_capacity(layout.test_files.len());
        for test_file in &layout.test_files {
            let (summary, file) =
                summarize_project_file(test_file, FileRole::TestFile, reader, cache, &mut sources)?;
            test_summaries.push(summary);
            test_sources.push(file);
        }
        Ok(Project {
            settings,
            index: ProjectIndex::new(layout, module_summaries, test_summaries),
            sources,
            module_sources,
            test_sources,
        })
    }

    /// Parses the source module and the test file for a poster, if they are not parsed.
    pub fn parse_module<R: FileReader>(
        &mut self,
        module: ModuleId,
        reader: &mut R,
    ) -> Result<(), ProjectError> {
        if self.module_sources[module.index()].is_none() {
            let path = self.index.module_file(module).to_owned();
            self.module_sources[module.index()] =
                Some(parse_file(path, reader, &mut self.sources)?);
        }
        if let Some(test_file) = self.index.test_file(module)
            && self.test_sources[test_file].is_none()
        {
            let path = self.index.layout.test_files[test_file].path.clone();
            self.test_sources[test_file] = Some(parse_file(path, reader, &mut self.sources)?);
        }
        Ok(())
    }

    /// Returns the parsed source module, if it is parsed.
    pub fn module_source(&self, module: ModuleId) -> Option<&SourceFile> {
        self.module_sources[module.index()].map(|file| self.sources.get(file))
    }

    /// Returns the parsed test file, if it is parsed.
    pub fn test_source(&self, test_file: usize) -> Option<&SourceFile> {
        self.test_sources[test_file].map(|file| self.sources.get(file))
    }
}

/// Reads and parses one file and adds it to the store.
fn parse_file<R: FileReader>(
    path: String,
    reader: &mut R,
    sources: &mut SourceStore,
) -> Result<FileId, ProjectError> {
    let text = reader
        .read_file(&path)
        .map_err(|error| ProjectError::Unreadable {
            path: path.clone(),
            message: error.to_string(),
        })?;
    Ok(sources.add(path, text))
}

/// Returns the summary for one file, from the cache or from the parsed file.
fn summarize_project_file<R: FileReader>(
    file: &ProjectFile,
    role: FileRole<'_>,
    reader: &mut R,
    cache: &mut Cache,
    sources: &mut SourceStore,
) -> Result<(FileSummary, Option<FileId>), ProjectError> {
    // The key borrows from the reader, which `parse_file` needs mutably.
    let blob = match reader.summary_key(file) {
        SummaryKey::FileState => Some(None),
        SummaryKey::Blob(blob) => Some(Some(blob.to_owned())),
        SummaryKey::Uncached => None,
    };
    let cached = match &blob {
        Some(None) => cache.find_summary(file),
        Some(Some(blob)) => cache.find_blob_summary(&file.path, blob),
        None => None,
    };
    if let Some(summary) = cached {
        return Ok((summary, None));
    }
    let id = parse_file(file.path.clone(), reader, sources)?;
    let summary = summarize_python_file(sources.get(id), role);
    match &blob {
        Some(None) => cache.store_summary(file, &summary),
        Some(Some(blob)) => cache.store_blob_summary(&file.path, blob, &summary),
        None => {}
    }
    Ok((summary, Some(id)))
}

#[cfg(test)]
pub mod testing {
    //! Contains `load_memory_project`, which loads a project from file contents in memory.

    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::*;
    use crate::rules::Rule;
    use crate::settings::parse_settings;
    use crate::violations::ViolationSink;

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

    /// Reads files from a map.
    pub struct MemoryReader {
        /// The file contents by path.
        pub files: HashMap<String, String>,
    }

    impl FileReader for MemoryReader {
        fn read_file(&mut self, path: &str) -> io::Result<String> {
            self.files
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))
        }

        fn summary_key(&self, _file: &ProjectFile) -> SummaryKey<'_> {
            SummaryKey::Uncached
        }
    }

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
        let pyproject = files
            .iter()
            .find(|(path, _)| *path == "pyproject.toml")
            .map_or("", |(_, text)| *text);
        let settings = parse_settings(PathBuf::from("/project"), pyproject).unwrap();
        let mut project_files: Vec<ProjectFile> = files
            .iter()
            .filter(|(path, _)| path.ends_with(".py"))
            .map(|(path, text)| ProjectFile {
                path: (*path).to_owned(),
                size: text.len() as u64,
                modified: 0,
            })
            .collect();
        project_files.sort_by(|first, second| first.path.cmp(&second.path));
        let mut reader = MemoryReader {
            files: files
                .iter()
                .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
                .collect(),
        };
        let mut project =
            Project::load(settings, project_files, &mut reader, &mut Cache::disabled()).unwrap();
        for module in project.index.module_ids() {
            project.parse_module(module, &mut reader).unwrap();
        }
        project
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::testing::*;
    use super::*;
    use crate::settings::parse_settings;

    #[test]
    fn a_memory_project_has_all_files_parsed() {
        let project = load_memory_project(DEMO_FILES);
        assert_eq!(project.index.module_count(), 3);
        for module in project.index.module_ids() {
            assert!(project.module_source(module).is_some());
        }
        assert!(project.test_source(0).is_some());
    }

    #[test]
    fn cached_summaries_skip_the_parser() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for (path, text) in DEMO_FILES {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let load = |cache: &mut Cache, override_file: Option<(String, String)>| {
            let settings = parse_settings(root.to_path_buf(), DEMO_FILES[0].1).unwrap();
            let files = crate::layout::walk_project_files(root);
            let mut reader = DiskReader {
                project_root: root,
                override_file,
            };
            let mut project = Project::load(settings, files, &mut reader, cache).unwrap();
            let parsed_before = project.module_source(ModuleId(1)).is_some();
            project.parse_module(ModuleId(1), &mut reader).unwrap();
            project.parse_module(ModuleId(1), &mut reader).unwrap();
            (project, parsed_before)
        };
        let mut cache = Cache::open(&root.join(".presmod_cache"));
        let (_, parsed_before) = load(&mut cache, None);
        assert!(parsed_before);
        cache.save().unwrap();
        let mut cache = Cache::open(&root.join(".presmod_cache"));
        let (project, parsed_before) = load(&mut cache, None);
        assert!(!parsed_before);
        assert!(project.module_source(ModuleId(1)).is_some());
        let override_file = Some((
            "src/demo/parse.py".to_owned(),
            "\"\"\"Changed.\"\"\"\n".to_owned(),
        ));
        let (project, _) = load(&mut cache, override_file);
        let parse = project.index.find_module("demo.parse").unwrap();
        assert_eq!(
            project
                .index
                .module(parse)
                .summary
                .docstring_summary
                .as_deref(),
            Some("Changed.")
        );
    }

    #[test]
    fn errors_name_the_file_or_the_layout_problem() {
        let settings = parse_settings(PathBuf::from("/project"), "").unwrap();
        let mut reader = MemoryReader {
            files: Default::default(),
        };
        let files = vec![ProjectFile {
            path: "demo/__init__.py".to_owned(),
            size: 0,
            modified: 0,
        }];
        let error = Project::load(settings, files, &mut reader, &mut Cache::disabled())
            .err()
            .unwrap();
        assert_eq!(
            error.to_string(),
            "Cannot read `demo/__init__.py`: not found."
        );
        let settings = parse_settings(PathBuf::from("/project"), "").unwrap();
        let error = Project::load(settings, Vec::new(), &mut reader, &mut Cache::disabled())
            .err()
            .unwrap();
        assert!(matches!(
            error,
            ProjectError::Layout(LayoutError::PackageNotFound)
        ));
        assert!(!error.to_string().is_empty());
    }
}
