//! Contains `load_project`, `load_target_project` and `load_projects`, which read the settings, the file list and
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
use crate::layout::{ProjectFile, relative_project_path};
use crate::project::{DiskReader, Project};
use crate::project_location::{
    LocatedProject, find_project_by_paths, list_project_paths, locate_projects, select_project,
};
use crate::settings::{find_project, find_project_languages};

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

/// The directory that a path in a command line target or in a URL is relative to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetBase {
    /// The current directory.
    CurrentDirectory,
    /// The project root.
    ProjectRoot,
}

/// Finds the project from the current directory upward and loads its index.
///
/// In the root of a workspace with several members, the file from standard input selects
/// the member. Without such a file, the result is an error that lists the members.
pub fn load_project(options: LoadOptions<'_>) -> Result<LoadedProject, CommandError> {
    load_target_project(options, None, TargetBase::CurrentDirectory)
}

/// Finds the project from the current directory upward and loads its index, or the index of
/// the workspace member that contains `target`.
///
/// `target` is a module path or a path relative to `target_base`. Without a target, the
/// function selects the member as `load_project` does.
pub fn load_target_project(
    options: LoadOptions<'_>,
    target: Option<&str>,
    target_base: TargetBase,
) -> Result<LoadedProject, CommandError> {
    let (project_root, language) = find_project(options.current_directory)?;
    let projects = locate_projects(project_root.clone(), language)?;
    let override_path = options.override_file.as_ref().map(|(path, _)| *path);
    let paths = match (target, target_base) {
        (Some(target), TargetBase::ProjectRoot) => {
            list_project_paths(&project_root, &project_root, [Path::new(target)])
        }
        (target, _) => list_project_paths(
            &project_root,
            options.current_directory,
            target.map(Path::new).or(override_path),
        ),
    };
    let located = select_project(projects, target, &paths)?;
    let cache_directory = located.settings.cache_dir.clone();
    load_located_project(located, cache_directory, options)
}

/// Finds the project from the current directory upward and loads one index for each
/// language that the project root sets, in the order of `Language::ALL`. For the root of a
/// Cargo workspace, the result has one index for each member, as `locate_projects`
/// describes.
///
/// With `requested`, the result contains only that language, as `find_project_languages`
/// describes. The projects share the project root, and their file lists differ because
/// each language has its own source file extension. When the project root sets more than one
/// language, each project has its cache in the subdirectory of the cache directory that
/// is named after its language. A shared cache would lose the entries of the other
/// languages each time that a command saves it.
///
/// A file from standard input selects the workspace member that contains it. When no member
/// contains it, the result has all members.
pub fn load_projects(
    options: LoadOptions<'_>,
    requested: Option<Language>,
) -> Result<Vec<LoadedProject>, CommandError> {
    let (project_root, languages) = find_project_languages(options.current_directory, requested)?;
    let multiple_languages = languages.len() > 1;
    let override_path = options.override_file.as_ref().map(|(path, _)| *path);
    let paths = list_project_paths(&project_root, options.current_directory, override_path);
    let mut loaded_projects = Vec::new();
    for language in languages {
        let mut projects = locate_projects(project_root.clone(), language)?;
        if let Some(position) = find_project_by_paths(&projects, &paths) {
            projects = vec![projects.swap_remove(position)];
        }
        for located in projects {
            let mut cache_directory = located.settings.cache_dir.clone();
            if multiple_languages {
                cache_directory.push(language.identifier());
            }
            let project_options = LoadOptions {
                current_directory: options.current_directory,
                uses_cache: options.uses_cache,
                override_file: options.override_file.clone(),
            };
            loaded_projects.push(load_located_project(
                located,
                cache_directory,
                project_options,
            )?);
        }
    }
    Ok(loaded_projects)
}

/// Loads the index for a located project, with the cache in `cache_directory`.
fn load_located_project(
    located: LocatedProject,
    cache_directory: PathBuf,
    options: LoadOptions<'_>,
) -> Result<LoadedProject, CommandError> {
    let project_root = located.settings.project_root.clone();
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
    let files = located.files.clone();
    let input_hash = override_file
        .is_none()
        .then(|| hash_project_files(&files, located.settings.fingerprint));
    let mut reader = DiskReader {
        project_root: &project_root,
        override_file: override_file.clone(),
    };
    let project = Project::load(
        located.settings.clone(),
        files.clone(),
        &mut reader,
        &mut cache,
    )
    .map_err(|error| located.describe_error(error.into()))?;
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
        LoadOptions, LoadedProject, TargetBase, hash_project_files, load_project, load_projects,
        load_target_project, resolve_override_file,
    };
    use crate::command_error::CommandError;
    use crate::language::Language;
    use crate::layout::ProjectFile;
    use crate::project_testing::{DEMO_FILES, WORKSPACE_FILES, write_project_directory};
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

    /// Returns the crate names in a workspace, loaded with the cache and with the file from
    /// standard input at `override_path`.
    fn load_workspace_crates(directory: &Path, override_path: Option<&str>) -> Vec<String> {
        let options = LoadOptions {
            current_directory: directory,
            uses_cache: true,
            override_file: override_path.map(|path| (Path::new(path), String::new())),
        };
        let mut loaded_projects = load_projects(options, None).unwrap();
        loaded_projects
            .iter_mut()
            .map(|loaded| {
                loaded.cache.save().unwrap();
                loaded.project.index.layout.package.clone()
            })
            .collect()
    }

    /// The root of a workspace loads each member with a separate cache.
    ///
    /// A file from standard input selects its member, and a file in no member loads all
    /// members.
    #[test]
    fn a_workspace_loads_each_member() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let root = directory.path();
        assert_eq!(load_workspace_crates(root, None), ["first", "second_crate"]);
        for member in ["first", "second"] {
            let path = root.join(".presmod_cache/members/crates").join(member);
            assert!(path.is_dir(), "{}", path.display());
        }
        assert_eq!(
            load_workspace_crates(root, Some("crates/second/src/lib.rs")),
            ["second_crate"]
        );
        assert_eq!(
            load_workspace_crates(root, Some("crates/tool/src/main.rs")),
            ["first", "second_crate"]
        );
    }

    /// A change in one member is visible after a load of the workspace and a load in the
    /// directory of the member, with the cache.
    #[test]
    fn the_caches_of_a_workspace_have_no_outdated_entries() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let member = directory.path().join("crates/second");
        let read_docs = || {
            [directory.path(), member.as_path()].map(|current_directory| {
                let options = LoadOptions {
                    current_directory,
                    uses_cache: true,
                    override_file: None,
                };
                let target = Some("second_crate");
                let mut loaded =
                    load_target_project(options, target, TargetBase::CurrentDirectory).unwrap();
                loaded.cache.save().unwrap();
                let module = loaded.project.index.find_module("second_crate").unwrap();
                let summary = &loaded.project.index.module(module).summary;
                summary.docstring_summary.clone().unwrap()
            })
        };
        assert_eq!(read_docs(), ["Contains the second crate."; 2]);
        std::fs::write(member.join("src/lib.rs"), "//! Changed docs.\n").unwrap();
        assert_eq!(read_docs(), ["Changed docs."; 2]);
    }

    /// A target selects the member of a workspace.
    ///
    /// Its path is relative to the current directory or to the project root, and `load_project`
    /// without a target is an error.
    #[test]
    fn a_target_loads_its_member() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let current_directory = directory.path().join("crates");
        let options = || LoadOptions {
            current_directory: &current_directory,
            uses_cache: false,
            override_file: None,
        };
        for (target, base) in [
            ("first::tokens", TargetBase::CurrentDirectory),
            ("first/src/lib.rs", TargetBase::CurrentDirectory),
            ("crates/first/src/lib.rs", TargetBase::ProjectRoot),
        ] {
            let loaded = load_target_project(options(), Some(target), base).unwrap();
            assert_eq!(loaded.project.index.layout.package, "first");
        }
        let error = load_project(options()).err().unwrap().to_string();
        assert!(error.contains("`first` in `crates/first`"), "{error}");
        let with_file = LoadOptions {
            override_file: Some((Path::new("second/src/lib.rs"), String::new())),
            ..options()
        };
        let loaded = load_project(with_file).unwrap();
        assert_eq!(loaded.project.index.layout.package, "second_crate");
    }

    /// An error in the layout of a member names the member.
    #[test]
    fn a_layout_error_names_the_member() {
        let mut files = WORKSPACE_FILES.to_vec();
        files[4].1 =
            "[package]\nname = \"second\"\n[package.metadata.presmod]\npackage = \"other\"\n";
        let directory = write_project_directory(&files);
        let options = LoadOptions {
            current_directory: directory.path(),
            uses_cache: false,
            override_file: None,
        };
        let error = load_projects(options, None).err().unwrap().to_string();
        assert!(
            error.starts_with("In the workspace member `crates/second`: No library crate"),
            "{error}"
        );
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
