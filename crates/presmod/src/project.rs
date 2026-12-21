//! Contains `Project`, which loads the settings, the project index and the parsed files
//! that one command needs, and `FileReader`, the source of the file content.
//!
//! The index needs a summary for every file, but a poster needs the syntax tree only for
//! its source module and its test file. `Project::load` therefore takes the summaries
//! from the cache where it can, and `Project::parse_module` parses the files for a poster
//! when a command needs them.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use crate::cache::Cache;
use crate::frontend::{discover_layout, find_test_module_files, summarize_file};
use crate::index::{ModuleId, ProjectIndex};
use crate::language::Language;
use crate::layout::{LayoutError, ProjectFile};
use crate::settings::Settings;
use crate::sources::{FileId, SourceFile, SourceStore};
use crate::summaries::{FileRole, FileSummary, merge_companion_summary};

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
    /// A source file cannot be read.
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
    /// The parsed companion files for each source module, if they are parsed.
    companion_sources: Vec<Vec<FileId>>,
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
        let mut layout = discover_layout(&settings, files.clone()).map_err(ProjectError::Layout)?;
        let mut sources = SourceStore::new(settings.language, settings.test_attributes.clone());
        let mut module_sources = Vec::with_capacity(layout.source_modules.len());
        let mut companion_sources = Vec::with_capacity(layout.source_modules.len());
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
            let role = match settings.language {
                Language::Python => FileRole::SourceModule { package },
                Language::Rust => FileRole::RustModule {
                    module_path: &module.module_path,
                },
                Language::Cpp => FileRole::CppModule {
                    module_path: &module.module_path,
                },
            };
            let (mut summary, file) =
                summarize_project_file(&module.file, role, None, reader, cache, &mut sources)?;
            // The implementation files of a C/C++ module contribute only their includes.
            let role = match role {
                FileRole::CppModule { module_path } => FileRole::CppCompanion { module_path },
                other => other,
            };
            let mut companions = Vec::with_capacity(module.companions.len());
            for (companion_index, companion) in module.companions.iter().enumerate() {
                let (companion_summary, companion_file) =
                    summarize_project_file(companion, role, None, reader, cache, &mut sources)?;
                merge_companion_summary(
                    &mut summary,
                    &companion.path,
                    companion_index,
                    companion_summary,
                );
                if let Some(companion_file) = companion_file {
                    companions.push(companion_file);
                }
            }
            module_summaries.push(summary);
            module_sources.push(file);
            companion_sources.push(companions);
        }
        let external_test_files = find_test_module_files(&layout, &module_summaries);
        if !external_test_files.is_empty() {
            // The layout is created again without the external test files, because a module
            // is a package only when its directory contains other modules.
            let external_paths: HashSet<&str> = external_test_files
                .iter()
                .map(|file| file.path.as_str())
                .collect();
            let is_module: Vec<bool> = layout
                .source_modules
                .iter()
                .map(|module| !external_paths.contains(module.file.path.as_str()))
                .collect();
            let mut remaining_files = files;
            remaining_files.retain(|file| !external_paths.contains(file.path.as_str()));
            layout = discover_layout(&settings, remaining_files).map_err(ProjectError::Layout)?;
            layout.external_test_files = external_test_files;
            retain_positions(&mut module_summaries, &is_module);
            retain_positions(&mut module_sources, &is_module);
            retain_positions(&mut companion_sources, &is_module);
        }
        let mut test_sources = Vec::with_capacity(layout.test_files.len());
        let mut test_summaries = Vec::with_capacity(layout.test_files.len());
        for (position, test_file) in layout.test_files.iter().enumerate() {
            let (role, parsed) = match settings.language {
                Language::Python => (FileRole::TestFile, None),
                Language::Cpp => (
                    FileRole::CppTests {
                        package: &layout.package,
                    },
                    None,
                ),
                // The tests of a Rust module are in the file of the module, so the file
                // is parsed at most once.
                Language::Rust => (
                    FileRole::RustTests {
                        module_path: &layout.source_modules[position].module_path,
                    },
                    module_sources[position],
                ),
            };
            let (summary, file) =
                summarize_project_file(test_file, role, parsed, reader, cache, &mut sources)?;
            test_summaries.push(summary);
            test_sources.push(file);
        }
        Ok(Project {
            settings,
            index: ProjectIndex::new(layout, module_summaries, test_summaries),
            sources,
            module_sources,
            companion_sources,
            test_sources,
        })
    }

    /// Parses the source module, its companions and the test file for a poster, if they
    /// are not parsed.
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
        let companion_paths: Vec<String> = self.index.layout.source_modules[module.index()]
            .companions
            .iter()
            .map(|companion| companion.path.clone())
            .collect();
        let parsed = &mut self.companion_sources[module.index()];
        while parsed.len() < companion_paths.len() {
            let path = companion_paths[parsed.len()].clone();
            parsed.push(parse_file(path, reader, &mut self.sources)?);
        }
        if let Some(test_file) = self.index.test_file(module)
            && self.test_sources[test_file].is_none()
        {
            let path = self.index.layout.test_files[test_file].path.clone();
            // The tests of a Rust module are in the module file, which is parsed above.
            let file = if path == self.index.module_file(module) {
                self.module_sources[module.index()].expect("The module file is parsed above.")
            } else {
                parse_file(path, reader, &mut self.sources)?
            };
            self.test_sources[test_file] = Some(file);
        }
        Ok(())
    }

    /// Returns the parsed source module, if it is parsed.
    pub fn module_source(&self, module: ModuleId) -> Option<&SourceFile> {
        self.module_sources[module.index()].map(|file| self.sources.get(file))
    }

    /// Returns the parsed companion files of the source module, such as its `.pxd` and
    /// `.pyi` files.
    pub fn companion_sources(&self, module: ModuleId) -> Vec<&SourceFile> {
        self.companion_sources[module.index()]
            .iter()
            .map(|file| self.sources.get(*file))
            .collect()
    }

    /// Returns the parsed test file, if it is parsed.
    pub fn test_source(&self, test_file: usize) -> Option<&SourceFile> {
        self.test_sources[test_file].map(|file| self.sources.get(file))
    }
}

/// Removes the values from `values` whose position in `is_retained` is false.
fn retain_positions<T>(values: &mut Vec<T>, is_retained: &[bool]) {
    let mut flags = is_retained.iter();
    values.retain(|_| flags.next().is_some_and(|flag| *flag));
}

/// Reads and parses one file and adds it to the store.
fn parse_file<R: FileReader>(
    path: String,
    reader: &mut R,
    sources: &mut SourceStore,
) -> Result<FileId, ProjectError> {
    // A path that ends with `/` is a virtual module, which has no file.
    let text = if path.ends_with('/') {
        String::new()
    } else {
        reader
            .read_file(&path)
            .map_err(|error| ProjectError::Unreadable {
                path: path.clone(),
                message: error.to_string(),
            })?
    };
    Ok(sources.add(path, text))
}

/// Returns the summary for one file, from the cache or from the parsed file.
///
/// If the cache has no summary, the file is parsed, unless `parsed` contains the file.
fn summarize_project_file<R: FileReader>(
    file: &ProjectFile,
    role: FileRole<'_>,
    parsed: Option<FileId>,
    reader: &mut R,
    cache: &mut Cache,
    sources: &mut SourceStore,
) -> Result<(FileSummary, Option<FileId>), ProjectError> {
    // The tests module has its own summary, so its cache key differs from the key of the
    // source module in the same file. The summary depends on the additional test
    // attributes, so they are part of the key.
    let cache_file = match role {
        FileRole::RustTests { .. } => ProjectFile {
            path: format!("{}#tests{}", file.path, sources.describe_test_attributes()),
            ..file.clone()
        },
        _ => file.clone(),
    };
    let file_for_cache = &cache_file;
    // The key borrows from the reader, which `parse_file` needs mutably.
    let blob = match reader.summary_key(file) {
        SummaryKey::FileState => Some(None),
        SummaryKey::Blob(blob) => Some(Some(blob.to_owned())),
        SummaryKey::Uncached => None,
    };
    let cached = match &blob {
        Some(None) => cache.find_summary(file_for_cache),
        Some(Some(blob)) => cache.find_blob_summary(&file_for_cache.path, blob),
        None => None,
    };
    if let Some(summary) = cached {
        return Ok((summary, None));
    }
    let id = match parsed {
        Some(id) => id,
        None => parse_file(file.path.clone(), reader, sources)?,
    };
    let summary = summarize_file(sources.get(id), role);
    match &blob {
        Some(None) => cache.store_summary(file_for_cache, &summary),
        Some(Some(blob)) => cache.store_blob_summary(&file_for_cache.path, blob, &summary),
        None => {}
    }
    Ok((summary, Some(id)))
}

#[cfg(test)]
mod tests {
    //! Shows how files are read and how summaries come from the cache.
    use std::path::PathBuf;

    use super::{DiskReader, FileReader, Project, ProjectError, SummaryKey};
    use crate::cache::Cache;
    use crate::index::ModuleId;
    use crate::language::Language;
    use crate::layout::LayoutError;
    use crate::layout::ProjectFile;
    use crate::project_testing::{
        DEMO_FILES, MemoryReader, load_memory_project, write_project_directory,
    };
    use crate::settings::parse_settings;
    use std::fs;
    use std::io;

    /// A `.pyx` module with a `.pxd` companion gets the declarations of the companion in
    /// its summary, and the companion satisfies `PMI001` through its declarations.
    #[test]
    fn a_pxd_companion_merges_into_the_module_summary() {
        let project = load_memory_project(&[
            ("pyproject.toml", "[project]\nname = \"cydemo\"\n"),
            (
                "src/cydemo/__init__.py",
                "\"\"\"Demo.\"\"\"\n__all__ = []\n",
            ),
            (
                "src/cydemo/_native.pyx",
                "cimport os\nfrom cydemo cimport sloppy\ncpdef int run(int x):\n    \"\"\"Runs.\"\"\"\n    return x\n",
            ),
            (
                "src/cydemo/_native.pxd",
                "cpdef int run(int x)\ncdef class Native:\n    pass\n",
            ),
            ("tests/test_native.py", "def test_run():\n    pass\n"),
        ]);
        let module = project.index.find_module("cydemo._native").unwrap();
        let summary = &project.index.module(module).summary;
        let mut names: Vec<&str> = summary
            .all_items
            .items()
            .iter()
            .map(|n| n.name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["Native", "run"]);
        let definition_names: Vec<&str> = summary
            .definitions
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert!(definition_names.contains(&"run"));
        assert!(definition_names.contains(&"Native"));
        let imported: Vec<&str> = summary
            .imports
            .iter()
            .map(|import| match &import.binding {
                crate::imports::ImportBinding::Module { module, .. }
                | crate::imports::ImportBinding::Name { module, .. }
                | crate::imports::ImportBinding::Star { module } => module.as_str(),
            })
            .collect();
        assert!(imported.contains(&"os"));
        assert!(imported.contains(&"cydemo"));
        let companions = project.companion_sources(module);
        assert_eq!(companions.len(), 1);
        assert_eq!(companions[0].path, "src/cydemo/_native.pxd");
    }

    /// A project in memory has all of its files parsed.
    #[test]
    fn a_memory_project_has_all_files_parsed() {
        let project = load_memory_project(DEMO_FILES);
        assert_eq!(project.index.module_count(), 3);
        for module in project.index.module_ids() {
            assert!(project.module_source(module).is_some());
        }
        assert!(project.test_source(0).is_some());
    }

    /// A cached summary prevents the parser from reading the file.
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
            let files = crate::layout::walk_project_files(root, crate::language::Language::Python);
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

    /// A cached companion summary leaves the companion file unparsed, so `parse_module`
    /// reads it when a poster needs it.
    #[test]
    fn a_cached_companion_is_parsed_by_parse_module() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let files = [
            ("pyproject.toml", "[project]\nname = \"cydemo\"\n"),
            (
                "src/cydemo/__init__.py",
                "\"\"\"Demo.\"\"\"\n__all__ = []\n",
            ),
            (
                "src/cydemo/_native.pyx",
                "cpdef int run(int x):\n    \"\"\"Runs.\"\"\"\n    return x\n",
            ),
            ("src/cydemo/_native.pxd", "cpdef int run(int x)\n"),
        ];
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let load = |cache: &mut Cache| {
            let settings = parse_settings(root.to_path_buf(), files[0].1).unwrap();
            let files = crate::layout::walk_project_files(root, crate::language::Language::Python);
            let mut reader = DiskReader {
                project_root: root,
                override_file: None,
            };
            let mut project = Project::load(settings, files, &mut reader, cache).unwrap();
            let module = project.index.find_module("cydemo._native").unwrap();
            project.parse_module(module, &mut reader).unwrap();
            project
        };
        let mut cache = Cache::open(&root.join(".presmod_cache"));
        load(&mut cache);
        cache.save().unwrap();
        let mut cache = Cache::open(&root.join(".presmod_cache"));
        let project = load(&mut cache);
        let module = project.index.find_module("cydemo._native").unwrap();
        let companions = project.companion_sources(module);
        assert_eq!(companions.len(), 1);
        assert_eq!(companions[0].path, "src/cydemo/_native.pxd");
    }

    /// A changed `test-attributes` setting changes the tests of a file that did not change, so
    /// the cached summary of its tests is not reused.
    #[test]
    fn the_test_attributes_are_part_of_the_cache_key() {
        let source = "//! Demo.\n\n#[cfg(test)]\nmod tests {\n    //! Tests.\n\n    /// Adds.\n    #[my_test]\n    fn adds() {}\n}\n";
        let directory = write_project_directory(&[("src/lib.rs", source)]);
        let root = directory.path();
        let mut cache = Cache::open(&root.join(".presmod_cache"));
        for (setting, tests) in [
            ("", &[][..]),
            ("test-attributes = [\"my_test\"]", &["adds"]),
        ] {
            let manifest =
                format!("[package]\nname = \"demo\"\n\n[package.metadata.presmod]\n{setting}\n");
            let settings = crate::settings::parse_language_settings(
                Language::Rust,
                root.to_path_buf(),
                &manifest,
            )
            .unwrap();
            let files = crate::layout::walk_project_files(root, Language::Rust);
            let mut reader = DiskReader {
                project_root: root,
                override_file: None,
            };
            let project = Project::load(settings, files, &mut reader, &mut cache).unwrap();
            assert_eq!(project.index.test_summaries[0].tests, tests);
        }
    }

    /// The tests of a Rust module are in the module file, so a module with cached summaries
    /// parses the file once.
    #[test]
    fn a_rust_module_and_its_tests_share_one_parsed_file() {
        let files = [
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Demo.\n\n/// Adds one.\npub fn add_one(x: u8) -> u8 {\n    x + 1\n}\n\n\
                 #[cfg(test)]\nmod tests {\n    //! Tests.\n    use super::*;\n\n    \
                 /// Adding one increments.\n    #[test]\n    fn adds() {\n        \
                 assert_eq!(add_one(1), 2);\n    }\n}\n",
            ),
        ];
        let directory = crate::project_testing::write_project_directory(&files);
        let root = directory.path();
        let load = |cache: &mut Cache| {
            let settings = crate::settings::parse_language_settings(
                Language::Rust,
                root.to_path_buf(),
                files[0].1,
            )
            .unwrap();
            let project_files = crate::layout::walk_project_files(root, Language::Rust);
            let mut reader = DiskReader {
                project_root: root,
                override_file: None,
            };
            let mut project = Project::load(settings, project_files, &mut reader, cache).unwrap();
            let module = project.index.module_ids().next().unwrap();
            project.parse_module(module, &mut reader).unwrap();
            (project, module)
        };
        let mut cache = Cache::open(&root.join(".presmod_cache"));
        let (project, module) = load(&mut cache);
        assert!(std::ptr::eq(
            project.module_source(module).unwrap(),
            project.test_source(0).unwrap()
        ));
        cache.save().unwrap();
        let mut cache = Cache::open(&root.join(".presmod_cache"));
        let (project, module) = load(&mut cache);
        assert!(std::ptr::eq(
            project.module_source(module).unwrap(),
            project.test_source(0).unwrap()
        ));
    }

    /// An error names the file or the problem in the layout.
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
            "Cannot read `demo/__init__.py`: No file `demo/__init__.py`."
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

    /// A `FileReader` returns the file text and a `SummaryKey` that tells the cache how to store the summary.
    #[test]
    fn a_file_reader_returns_the_text_and_the_summary_key() {
        let directory = write_project_directory(DEMO_FILES);
        let file = ProjectFile {
            path: "src/demo/tokens.py".to_owned(),
            size: 0,
            modified: 0,
        };
        let mut disk_reader = DiskReader {
            project_root: directory.path(),
            override_file: None,
        };
        let text = FileReader::read_file(&mut disk_reader, "src/demo/tokens.py").unwrap();
        assert_eq!(text, DEMO_FILES[2].1);
        assert_eq!(disk_reader.summary_key(&file), SummaryKey::FileState);
        let missing = FileReader::read_file(&mut disk_reader, "src/demo/missing.py");
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
        let override_text = "\"\"\"Changed.\"\"\"\n".to_owned();
        disk_reader.override_file = Some((file.path.clone(), override_text.clone()));
        assert_eq!(
            FileReader::read_file(&mut disk_reader, &file.path).unwrap(),
            override_text
        );
        assert_eq!(disk_reader.summary_key(&file), SummaryKey::Uncached);
        let memory_reader = MemoryReader {
            files: Default::default(),
        };
        assert_eq!(memory_reader.summary_key(&file), SummaryKey::Uncached);
    }

    /// A file that a parent module declares with `#[cfg(test)] mod tests;` is not a source
    /// module, and its parent is a package only if it has other modules.
    #[test]
    fn external_test_files_are_not_source_modules() {
        let words = "//! Counts words.\n\n#[cfg(test)]\nmod tests;\n";
        let project = load_memory_project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", "//! Counts words.\n"),
            (
                "src/plain.rs",
                "//! Has no test configuration.\n\nmod tests;\n",
            ),
            ("src/plain/tests.rs", "//! Is a source module.\n"),
            ("src/words.rs", words),
            ("src/words/tests.rs", "mod helpers;\n"),
            ("src/words/tests/helpers.rs", "fn help() {}\n"),
            ("src/zebras.rs", "//! Counts zebras.\n"),
        ]);
        let index = &project.index;
        let module_paths: Vec<&str> = index
            .module_ids()
            .map(|module| index.module_path(module))
            .collect();
        assert_eq!(
            module_paths,
            [
                "demo",
                "demo.plain",
                "demo.plain.tests",
                "demo.words",
                "demo.zebras",
            ]
        );
        assert!(index.is_package(index.find_module("demo.plain").unwrap()));
        assert!(!index.is_package(index.find_module("demo.words").unwrap()));
        // Each position has the summary and the parsed file of the same module.
        let zebras = index.find_module("demo.zebras").unwrap();
        assert_eq!(
            index.module(zebras).summary.docstring_summary.as_deref(),
            Some("Counts zebras.")
        );
        assert_eq!(project.module_source(zebras).unwrap().path, "src/zebras.rs");
        assert_eq!(
            project
                .test_source(index.test_file(zebras).unwrap())
                .unwrap()
                .path,
            "src/zebras.rs"
        );
        let external_paths: Vec<&str> = index
            .layout
            .external_test_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            external_paths,
            ["src/words/tests.rs", "src/words/tests/helpers.rs"]
        );
    }
}
