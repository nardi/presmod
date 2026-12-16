//! Contains `load_project` and `load_projects`, which read the settings, the file list and
//! the cache of a project, and `resolve_override_file`, which maps a file from standard input to a path in
//! the project.
//!
//! The commands and the loading of revisions both use these functions, so they are not in
//! `commands.rs`.

use std::path::{Path, PathBuf};

use xxhash_rust::xxh3::Xxh3;

use crate::cache::Cache;
use crate::command_error::CommandError;
use crate::language::Language;
use crate::layout::{ProjectFile, relative_project_path, walk_project_files};
use crate::project::{DiskReader, Project};
use crate::settings::{Settings, find_project_languages, load_language_settings, load_settings};

/// The options that control how `load_project` reads a project.
pub struct LoadOptions<'o> {
    /// The current directory, which is the start for the search for `pyproject.toml` and
    /// the base for relative paths.
    pub current_directory: &'o Path,
    /// Whether the command uses the cache, which `--no-cache` turns off.
    pub uses_cache: bool,
    /// The path from `--stdin-filename` and the content from standard input.
    pub override_file: Option<(&'o Path, String)>,
}

/// A loaded project with its cache.
pub struct LoadedProject {
    /// The project.
    pub project: Project,
    /// The cache.
    pub cache: Cache,
    /// The path and the content for the file from standard input, with the path relative
    /// to the project root.
    pub override_file: Option<(String, String)>,
    /// The hash of the project files and the settings, which is an input for each
    /// rendered poster. It is `None` when a file comes from standard input, because such
    /// content is not cached.
    pub input_hash: Option<u64>,
    /// The source files in the project, as the walk found them.
    pub files: Vec<ProjectFile>,
}

/// Returns a hash of the file paths, sizes and modification times and the settings.
///
/// A change to any file changes the hash, so that each rendered poster is created again.
/// A file change that keeps the size and the modification time does not change it.
pub(crate) fn hash_project_files(files: &[ProjectFile], settings_fingerprint: u64) -> u64 {
    let mut hasher = Xxh3::new();
    hasher.update(&settings_fingerprint.to_le_bytes());
    for file in files {
        hasher.update(file.path.as_bytes());
        hasher.update(&[0]);
        hasher.update(&file.size.to_le_bytes());
        hasher.update(&file.modified.to_le_bytes());
    }
    hasher.digest()
}

/// Returns the file from standard input with its path relative to the project root.
///
/// `override_file` contains the path from `--stdin-filename`, relative to
/// `current_directory`, and the content.
pub(crate) fn resolve_override_file(
    project_root: &Path,
    current_directory: &Path,
    override_file: Option<(&Path, String)>,
) -> Result<Option<(String, String)>, CommandError> {
    let Some((path, text)) = override_file else {
        return Ok(None);
    };
    let relative =
        relative_project_path(project_root, &current_directory.join(path)).ok_or_else(|| {
            CommandError::OutsideProject {
                path: path.to_path_buf(),
            }
        })?;
    Ok(Some((relative, text)))
}

/// Finds the project from the current directory upward and loads its index.
pub fn load_project(options: LoadOptions<'_>) -> Result<LoadedProject, CommandError> {
    let settings = load_settings(options.current_directory)?;
    let cache_directory = settings.cache_dir.clone();
    load_language_project(settings, cache_directory, options)
}

/// Finds the project from the current directory upward and loads one index for each
/// language that the project root sets, in the order of `Language::ALL`.
///
/// With `requested`, the result contains only that language, as `find_project_languages`
/// describes. The projects share the project root, and their file lists differ because
/// each language has its own source file extension. When the result has more than one
/// project, each project has its cache in the subdirectory of the cache directory that
/// is named after its language. A shared cache would lose the entries of the other
/// languages each time that a command saves it.
pub fn load_projects(
    options: LoadOptions<'_>,
    requested: Option<Language>,
) -> Result<Vec<LoadedProject>, CommandError> {
    let (project_root, languages) = find_project_languages(options.current_directory, requested)?;
    let multiple_languages = languages.len() > 1;
    languages
        .into_iter()
        .map(|language| {
            let settings = load_language_settings(project_root.clone(), language)?;
            let cache_directory = if multiple_languages {
                settings.cache_dir.join(language.identifier())
            } else {
                settings.cache_dir.clone()
            };
            let language_options = LoadOptions {
                current_directory: options.current_directory,
                uses_cache: options.uses_cache,
                override_file: options
                    .override_file
                    .as_ref()
                    .map(|(path, text)| (*path, text.clone())),
            };
            load_language_project(settings, cache_directory, language_options)
        })
        .collect()
}

/// Loads the index for the project with `settings`, with the cache in `cache_directory`.
fn load_language_project(
    settings: Settings,
    cache_directory: PathBuf,
    options: LoadOptions<'_>,
) -> Result<LoadedProject, CommandError> {
    let project_root = settings.project_root.clone();
    let override_file = resolve_override_file(
        &project_root,
        options.current_directory,
        options.override_file,
    )?;
    let mut cache = if options.uses_cache {
        Cache::open(&cache_directory)
    } else {
        Cache::disabled()
    };
    let files = walk_project_files(&project_root, settings.language);
    let input_hash = override_file
        .is_none()
        .then(|| hash_project_files(&files, settings.fingerprint));
    let mut reader = DiskReader {
        project_root: &project_root,
        override_file: override_file.clone(),
    };
    let project = Project::load(settings, files.clone(), &mut reader, &mut cache)?;
    Ok(LoadedProject {
        project,
        cache,
        override_file,
        input_hash,
        files,
    })
}

#[cfg(test)]
mod tests {
    //! Shows how the project loading hashes the project files and loads a project.
    use super::{
        LoadOptions, LoadedProject, hash_project_files, load_project, load_projects,
        resolve_override_file,
    };
    use crate::command_error::CommandError;
    use crate::language::Language;
    use crate::layout::ProjectFile;
    use crate::project_testing::{DEMO_FILES, write_project_directory};
    use std::path::Path;

    /// The hash from `hash_project_files` changes when a path, size, modified time or setting changes.
    #[test]
    fn the_project_hash_covers_paths_sizes_times_and_settings() {
        let file = ProjectFile {
            path: "a.py".to_owned(),
            size: 1,
            modified: 2,
        };
        let hash = hash_project_files(std::slice::from_ref(&file), 0);
        let changed_files = [
            ProjectFile {
                path: "b.py".to_owned(),
                ..file.clone()
            },
            ProjectFile {
                size: 3,
                ..file.clone()
            },
            ProjectFile {
                modified: 3,
                ..file.clone()
            },
        ];
        for changed in changed_files {
            assert_ne!(hash_project_files(&[changed], 0), hash);
        }
        assert_ne!(hash_project_files(&[file], 1), hash);
    }

    /// A `LoadedProject` contains the files and the module index of a directory, and a hash for the cache.
    #[test]
    fn a_loaded_project_contains_the_files_and_the_input_hash() {
        let directory = write_project_directory(DEMO_FILES);
        let options = LoadOptions {
            current_directory: directory.path(),
            uses_cache: false,
            override_file: None,
        };
        let loaded: LoadedProject = load_project(options).unwrap();
        let mut paths: Vec<&str> = loaded.files.iter().map(|file| file.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                "src/demo/__init__.py",
                "src/demo/parse.py",
                "src/demo/tokens.py",
                "tests/test_tokens.py",
            ]
        );
        assert!(loaded.project.index.find_module("demo.tokens").is_some());
        assert_eq!(loaded.override_file, None);
        assert!(loaded.input_hash.is_some());
    }

    /// `load_projects` loads one project for each language with a settings table, or only the requested language.
    #[test]
    fn load_projects_loads_each_language_of_the_project_root() {
        let directory = write_project_directory(&[
            ("pyproject.toml", "[tool.presmod]\n"),
            ("Cargo.toml", "[package.metadata.presmod]\n"),
            ("src/demo/__init__.py", "\"\"\"Demo.\"\"\"\n"),
            ("src/lib.rs", "//! Demo.\n"),
        ]);
        let load = |requested| {
            let options = LoadOptions {
                current_directory: directory.path(),
                uses_cache: true,
                override_file: Some((Path::new("src/lib.rs"), "//! Changed.\n".to_owned())),
            };
            load_projects(options, requested).unwrap()
        };
        let loaded = load(None);
        let languages: Vec<Language> = loaded
            .iter()
            .map(|loaded| loaded.project.settings.language)
            .collect();
        assert_eq!(languages, [Language::Python, Language::Rust]);
        let paths: Vec<Vec<&str>> = loaded
            .iter()
            .map(|loaded| loaded.files.iter().map(|file| file.path.as_str()).collect())
            .collect();
        assert_eq!(paths, [["src/demo/__init__.py"], ["src/lib.rs"]]);
        assert!(loaded.iter().all(|loaded| loaded.input_hash.is_none()));
        let only_rust = load(Some(Language::Rust));
        assert_eq!(only_rust.len(), 1);
        assert_eq!(only_rust[0].project.settings.language, Language::Rust);
    }

    /// A file from standard input replaces the file on disk and removes the input hash.
    #[test]
    fn an_override_file_replaces_the_file_and_removes_the_input_hash() {
        let directory = write_project_directory(DEMO_FILES);
        let text = "\"\"\"Changed.\"\"\"\n".to_owned();
        let options = LoadOptions {
            current_directory: directory.path(),
            uses_cache: false,
            override_file: Some((Path::new("src/demo/tokens.py"), text.clone())),
        };
        let loaded = load_project(options).unwrap();
        assert_eq!(
            loaded.override_file,
            Some(("src/demo/tokens.py".to_owned(), text))
        );
        assert_eq!(loaded.input_hash, None);
        let module = loaded.project.index.find_module("demo.tokens").unwrap();
        assert_eq!(
            loaded
                .project
                .index
                .module(module)
                .summary
                .docstring_summary
                .as_deref(),
            Some("Changed.")
        );
    }

    /// A path from `--stdin-filename` becomes a path relative to the project root, and a path outside the project is an error.
    #[test]
    fn an_override_path_is_relative_to_the_project_root() {
        let directory = write_project_directory(DEMO_FILES);
        let project_root = directory.path();
        let current_directory = project_root.join("src");
        let resolved = resolve_override_file(
            project_root,
            &current_directory,
            Some((Path::new("demo/tokens.py"), "text".to_owned())),
        )
        .unwrap();
        assert_eq!(
            resolved,
            Some(("src/demo/tokens.py".to_owned(), "text".to_owned()))
        );
        assert_eq!(
            resolve_override_file(project_root, &current_directory, None).unwrap(),
            None
        );
        let error = resolve_override_file(
            project_root,
            project_root,
            Some((Path::new("../outside.py"), String::new())),
        )
        .unwrap_err();
        assert!(
            matches!(error, CommandError::OutsideProject { .. }),
            "{error}"
        );
    }
}
