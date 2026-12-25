//! Contains `ProjectLayout`, which lists the source modules and test files in a project,
//! and `find_test_file`, `find_source_module` and `resolve_target`, which map source
//! modules, test files and command line targets to each other.
//!
//! This module reads no file content. The layout depends only on file paths, except for
//! `external_test_files`, which `Project::load` sets from the file summaries. It walks
//! the project directory once and skips the files that git ignores and the hidden files.

use std::collections::HashMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::language::Language;

/// A source file in the project, with the metadata that the cache compares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    /// The path relative to the project root, with `/` as the separator.
    pub path: String,
    /// The file size in bytes.
    pub size: u64,
    /// The modification time in nanoseconds since the Unix epoch.
    pub modified: u128,
}

/// A source module, as the layout finds it from its path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceModuleFile {
    /// The file.
    pub file: ProjectFile,
    /// The declaration and stub companions of the module, such as the `.pxd` and `.pyi`
    /// files with the same name as the module file, sorted by path. Empty for a Rust
    /// module and for a Python module without companions.
    pub companions: Vec<ProjectFile>,
    /// The dotted module path, such as `demo.syntax._tokens`.
    pub module_path: String,
    /// The directory relative to the top-level package, such as `syntax`, or an empty string.
    pub package_directory: String,
    /// The test file name for the module, such as `test_tokens.py`.
    pub test_file_name: String,
    /// Whether the file is an `__init__.py` file.
    pub is_package: bool,
}

/// The place of the test files in a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestLayout {
    /// The test files are next to the source modules.
    Sibling,
    /// The test files are below a test root, relative to the project root.
    Mirrored { test_root: String },
    /// The tests are in a module inside each source file, so each source file is also its
    /// own test file. This is the layout of Rust projects.
    Inline,
}

/// The test file for a source module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestFileLookup {
    /// The test file exists, with its index in `ProjectLayout::test_files`.
    Found(usize),
    /// No test file exists. The path is the path where the layout expects it.
    Missing { expected_path: String },
}

/// A file that contains the `tests` module of a Rust module in another file, or a module
/// below that `tests` module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalTestFile {
    /// The path relative to the project root.
    pub path: String,
    /// The dotted module path that the file has as a source module, such as `demo.tests`.
    pub module_path: String,
    /// The path of the file that declares the `tests` module.
    pub declaring_file: String,
}

/// The source modules and test files in a project.
#[derive(Debug)]
pub struct ProjectLayout {
    /// The language of the project.
    pub language: Language,
    /// The name of the top-level package.
    pub package: String,
    /// The directory of the top-level package, relative to the project root.
    pub package_root: String,
    /// The place of the test files.
    pub test_layout: TestLayout,
    /// The source modules, sorted by path.
    pub source_modules: Vec<SourceModuleFile>,
    /// The test files, sorted by path.
    pub test_files: Vec<ProjectFile>,
    /// The files that are not source modules, because a Rust module declares them with
    /// `#[cfg(test)] mod tests;`.
    pub external_test_files: Vec<ExternalTestFile>,
    /// The index of the source module for each dotted module path.
    module_indexes: HashMap<String, usize>,
    /// The source modules for each package directory and test file name.
    modules_by_test_name: HashMap<(String, String), Vec<usize>>,
}

/// An error that stops the command because the layout cannot be found.
#[derive(Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// No top-level package was found.
    PackageNotFound,
    /// The package in the `package` setting has no `__init__.py` file.
    ConfiguredPackageNotFound { package: String },
    /// A Rust project has no library crate, or more than one and no `package` setting.
    CrateNotFound,
    /// No library crate has the name in the `package` setting of a Rust project.
    ConfiguredCrateNotFound { package: String },
    /// The command line target is not a module path or a file in the package.
    TargetNotFound { target: String },
    /// The command needs one crate, and the target or the paths do not select one member
    /// of the workspace. `members` contains the name and the directory of each member.
    MemberNotSelected { members: Vec<(String, String)> },
    /// The command line target is a test file that has no source module.
    OrphanTestFile { path: String },
    /// The project has no source file in the language of the project.
    NoSourceFiles,
    /// The command line target is a file with the `tests` module of another file.
    ExternalTestFile {
        path: String,
        declaring_file: String,
    },
}

impl fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PackageNotFound => formatter.write_str(
                "No package was found. Set `package` in `[tool.presmod]` to the name of the \
                 top-level package.",
            ),
            Self::ConfiguredPackageNotFound { package } => write!(
                formatter,
                "The package `{package}` has no `__init__.py` file in `src/{package}` or `{package}`."
            ),
            Self::CrateNotFound => formatter.write_str(
                "The project does not have exactly one library crate. A library crate has a \
                 `src/lib.rs` file, or the file in `path` in its `[lib]` table. To select one of \
                 several crates, set `package` in `[package.metadata.presmod]` or \
                 `[workspace.metadata.presmod]` to the name of the crate.",
            ),
            Self::ConfiguredCrateNotFound { package } => write!(
                formatter,
                "No library crate has the name `{package}`, which is the value of `package` in \
                 `[package.metadata.presmod]` or `[workspace.metadata.presmod]`. The name is the \
                 name of the directory that contains `src/lib.rs`, or the package name for the \
                 crate in the project root."
            ),
            Self::TargetNotFound { target } => write!(
                formatter,
                "`{target}` is not a module path, a source module, a test file or a package directory."
            ),
            Self::NoSourceFiles => {
                formatter.write_str("The project has no C/C++ source files outside the test root.")
            }
            Self::MemberNotSelected { members } => {
                let crates: Vec<String> = members
                    .iter()
                    .map(|(name, directory)| format!("`{name}` in `{directory}`"))
                    .collect();
                write!(
                    formatter,
                    "The command needs one crate of the workspace. Give a module path, a file or \
                     a directory in one of the crates, or run the command in the directory of a \
                     crate. The crates are {}.",
                    crates.join(", ")
                )
            }
            Self::OrphanTestFile { path } => {
                write!(
                    formatter,
                    "The test file `{path}` has no source module, so it has no poster."
                )
            }
            Self::ExternalTestFile {
                path,
                declaring_file,
            } => write!(
                formatter,
                "The file `{path}` contains the tests of `{declaring_file}`, so it has no poster."
            ),
        }
    }
}

/// Returns the directory and the file name in a relative path.
pub(crate) fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(position) => (&path[..position], &path[position + 1..]),
        None => ("", path),
    }
}

/// Returns `path` relative to `directory`, if the path is in the directory.
pub(crate) fn strip_directory<'a>(path: &'a str, directory: &str) -> Option<&'a str> {
    if directory.is_empty() {
        return Some(path);
    }
    path.strip_prefix(directory)?.strip_prefix('/')
}

/// Joins a directory and a relative path with `/`.
pub(crate) fn join_path(directory: &str, path: &str) -> String {
    match (directory.is_empty(), path.is_empty()) {
        (true, _) => path.to_owned(),
        (_, true) => directory.to_owned(),
        _ => format!("{directory}/{path}"),
    }
}

/// Converts a relative path into a string with `/` as the separator.
pub(crate) fn path_to_string(path: &Path) -> String {
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    parts.join("/")
}

/// Returns the source files of `language` in the project, sorted by path.
///
/// The walk skips hidden files and directories and the files that a gitignore file
/// ignores, also outside a git repository.
pub fn walk_project_files(project_root: &Path, language: Language) -> Vec<ProjectFile> {
    walk_matching_files(project_root, |path| {
        path.extension().is_some_and(|extension| {
            language
                .source_extensions()
                .contains(&extension.to_str().unwrap_or_default())
        })
    })
}

/// Returns the files in the project whose path passes `is_selected`, with the same order
/// and the same skipped files as `walk_project_files`.
pub(crate) fn walk_matching_files(
    project_root: &Path,
    is_selected: impl Fn(&Path) -> bool,
) -> Vec<ProjectFile> {
    let walker = ignore::WalkBuilder::new(project_root)
        .require_git(false)
        .sort_by_file_path(Ord::cmp)
        .build();
    let mut files = Vec::new();
    for entry in walker.flatten() {
        let path = entry.path();
        if !is_selected(path) {
            continue;
        }
        let Some(metadata) = entry.metadata().ok().filter(std::fs::Metadata::is_file) else {
            continue;
        };
        let relative = path.strip_prefix(project_root).unwrap_or(path);
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        files.push(ProjectFile {
            path: path_to_string(relative),
            size: metadata.len(),
            modified,
        });
    }
    files.sort_by(|first, second| first.path.cmp(&second.path));
    files
}

impl ProjectLayout {
    /// Creates a layout from source modules that are sorted by path.
    ///
    /// The lookup of the test files follows `test_layout`. For the inline layout, the key
    /// of a module is the path of its file. Otherwise, the key is the package directory
    /// and the test file name.
    pub fn new(
        language: Language,
        package: String,
        package_root: String,
        test_layout: TestLayout,
        source_modules: Vec<SourceModuleFile>,
        test_files: Vec<ProjectFile>,
    ) -> ProjectLayout {
        let mut modules_by_test_name: HashMap<(String, String), Vec<usize>> = HashMap::new();
        let mut module_indexes = HashMap::new();
        for (index, module) in source_modules.iter().enumerate() {
            module_indexes.insert(module.module_path.clone(), index);
            let key = if test_layout == TestLayout::Inline {
                (module.file.path.clone(), String::new())
            } else {
                (
                    module.package_directory.clone(),
                    module.test_file_name.clone(),
                )
            };
            modules_by_test_name.entry(key).or_default().push(index);
        }
        ProjectLayout {
            language,
            package,
            package_root,
            test_layout,
            source_modules,
            test_files,
            external_test_files: Vec::new(),
            module_indexes,
            modules_by_test_name,
        }
    }

    /// Creates the layout for the inline test layout from source modules that are sorted
    /// by path. The test files are the files of the source modules.
    pub fn from_inline_modules(
        language: Language,
        package: String,
        package_root: String,
        source_modules: Vec<SourceModuleFile>,
    ) -> ProjectLayout {
        let test_files = source_modules
            .iter()
            .map(|module| module.file.clone())
            .collect();
        Self::new(
            language,
            package,
            package_root,
            TestLayout::Inline,
            source_modules,
            test_files,
        )
    }

    /// Returns the index of the source module with the dotted path `module_path`.
    pub fn find_module(&self, module_path: &str) -> Option<usize> {
        self.module_indexes.get(module_path).copied()
    }

    /// Returns the index of the source module at `path`, relative to the project root.
    pub fn find_module_file(&self, path: &str) -> Option<usize> {
        self.source_modules
            .binary_search_by(|module| module.file.path.as_str().cmp(path))
            .ok()
    }

    /// Returns the index of the test file at `path`, relative to the project root.
    pub fn find_test_file_path(&self, path: &str) -> Option<usize> {
        self.test_files
            .binary_search_by(|file| file.path.as_str().cmp(path))
            .ok()
    }

    /// Returns the test file for the source module at `module`.
    ///
    /// The sibling test file takes precedence over the mirrored test file.
    pub fn find_test_file(&self, module: usize) -> TestFileLookup {
        if self.test_layout == TestLayout::Inline {
            return TestFileLookup::Found(module);
        }
        let source = &self.source_modules[module];
        let sibling = join_path(
            &join_path(&self.package_root, &source.package_directory),
            &source.test_file_name,
        );
        if let Some(index) = self.find_test_file_path(&sibling) {
            return TestFileLookup::Found(index);
        }
        match &self.test_layout {
            // The inline layout returns before the sibling path is created.
            TestLayout::Sibling | TestLayout::Inline => TestFileLookup::Missing {
                expected_path: sibling,
            },
            TestLayout::Mirrored { test_root } => {
                let mirrored = join_path(
                    &join_path(test_root, &source.package_directory),
                    &source.test_file_name,
                );
                match self.find_test_file_path(&mirrored) {
                    Some(index) => TestFileLookup::Found(index),
                    None => TestFileLookup::Missing {
                        expected_path: mirrored,
                    },
                }
            }
        }
    }

    /// Returns the source modules that the test file at index `test_file` maps to.
    ///
    /// The result is empty for a test file without a source module, and it has two or
    /// more modules when several source modules map to the same test file name.
    pub fn find_source_module(&self, test_file: usize) -> &[usize] {
        let path = &self.test_files[test_file].path;
        if self.test_layout == TestLayout::Inline {
            return self
                .modules_by_test_name
                .get(&(path.clone(), String::new()))
                .map_or(&[], Vec::as_slice);
        }
        let test_root = match &self.test_layout {
            TestLayout::Mirrored { test_root } => test_root,
            TestLayout::Sibling | TestLayout::Inline => &self.package_root,
        };
        // An empty package root contains every path, so the test root must come first.
        let relative = if self.package_root.is_empty() {
            strip_directory(path, test_root)
        } else {
            strip_directory(path, &self.package_root).or_else(|| strip_directory(path, test_root))
        }
        .expect("Each test file is in the package root or in the test root.");
        let (directory, name) = split_path(relative);
        self.modules_by_test_name
            .get(&(directory.to_owned(), name.to_owned()))
            .map_or(&[], Vec::as_slice)
    }

    /// Returns the other source modules that map to the same test file name as `module`.
    pub fn find_modules_with_test_name(&self, module: usize) -> &[usize] {
        let source = &self.source_modules[module];
        if self.test_layout == TestLayout::Inline {
            return &self.modules_by_test_name[&(source.file.path.clone(), String::new())];
        }
        &self.modules_by_test_name[&(
            source.package_directory.clone(),
            source.test_file_name.clone(),
        )]
    }

    /// Returns the source module for a command line target.
    ///
    /// The target is a module path in the syntax of the language, a path to a source
    /// module or test file, or a path to a package directory. A path is relative to `current_directory`. Without a
    /// target, the result is the top-level package.
    pub fn resolve_target(
        &self,
        target: Option<&str>,
        project_root: &Path,
        current_directory: &Path,
    ) -> Result<usize, LayoutError> {
        let not_found = || LayoutError::TargetNotFound {
            target: target.unwrap_or_default().to_owned(),
        };
        let Some(target) = target else {
            return self.find_module(&self.package).ok_or_else(not_found);
        };
        let module_path = self.language.parse_module_path(target, &self.package, None);
        if let Some(index) = module_path.as_ref().and_then(|path| self.find_module(path)) {
            return Ok(index);
        }
        let relative = relative_project_path(project_root, &current_directory.join(target));
        let external_test_file = self.external_test_files.iter().find(|file| {
            Some(file.module_path.as_str()) == module_path.as_deref()
                || Some(&file.path) == relative.as_ref()
        });
        if let Some(file) = external_test_file {
            return Err(LayoutError::ExternalTestFile {
                path: file.path.clone(),
                declaring_file: file.declaring_file.clone(),
            });
        }
        let relative = relative.ok_or_else(not_found)?;
        let init_path = join_path(&relative, "__init__.py");
        let init_pxd_path = join_path(&relative, "__init__.pxd");
        if let Some(index) = self
            .find_module_file(&relative)
            .or_else(|| self.find_module_file(&init_path))
            .or_else(|| self.find_module_file(&init_pxd_path))
        {
            return Ok(index);
        }
        let test_file = self.find_test_file_path(&relative).ok_or_else(not_found)?;
        self.find_source_module(test_file)
            .first()
            .copied()
            .ok_or(LayoutError::OrphanTestFile { path: relative })
    }
}

/// Returns `path` relative to `project_root`, with `/` as the separator.
///
/// The function compares the canonical paths. A path that does not exist, such as a
/// deleted file, is compared through the canonical path of its nearest existing ancestor.
pub fn relative_project_path(project_root: &Path, path: &Path) -> Option<String> {
    let canonical_root = canonicalize_existing_part(project_root);
    let canonical_path = canonicalize_existing_part(path);
    let relative = canonical_path.strip_prefix(&canonical_root).ok()?;
    Some(path_to_string(relative))
}

/// Returns the lexically normalized `path` with its nearest existing ancestor replaced by
/// the canonical path of that ancestor.
///
/// On Windows, a canonical path has the `\\?\` prefix, so a path that is only normalized
/// does not start with a canonical project root.
pub(crate) fn canonicalize_existing_part(path: &Path) -> PathBuf {
    let normalized = normalize_path(path);
    let canonical = normalized.ancestors().find_map(|ancestor| {
        let canonical_ancestor = ancestor.canonicalize().ok()?;
        Some(canonical_ancestor.join(normalized.strip_prefix(ancestor).ok()?))
    });
    canonical.unwrap_or(normalized)
}

/// Resolves the `..` components in a path without file system access.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            normalized.pop();
        } else {
            normalized.push(component);
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    //! Shows how paths are split and joined, and how the inline layout maps modules.
    use super::{
        ExternalTestFile, LayoutError, ProjectFile, ProjectLayout, SourceModuleFile,
        TestFileLookup, TestLayout, canonicalize_existing_part, join_path, normalize_path,
        path_to_string, relative_project_path, split_path, strip_directory, walk_matching_files,
        walk_project_files,
    };
    use crate::language::Language;
    use crate::project_testing::write_project_directory;
    use std::path::Path;

    /// The path helpers handle the empty directory and the absence of a separator.
    #[test]
    fn paths_are_split_stripped_and_joined() {
        assert_eq!(split_path("a/b/c.rs"), ("a/b", "c.rs"));
        assert_eq!(split_path("c.rs"), ("", "c.rs"));
        assert_eq!(strip_directory("a/b.rs", "a"), Some("b.rs"));
        assert_eq!(strip_directory("a/b.rs", ""), Some("a/b.rs"));
        assert_eq!(strip_directory("ab/c.rs", "a"), None);
        assert_eq!(join_path("", "b"), "b");
        assert_eq!(join_path("a", ""), "a");
        assert_eq!(join_path("a", "b"), "a/b");
    }

    /// Each source module of the inline layout is the test file of itself.
    #[test]
    fn inline_modules_are_their_own_test_files() {
        let file = ProjectFile {
            path: "src/lib.rs".to_owned(),
            size: 0,
            modified: 0,
        };
        let layout = ProjectLayout::from_inline_modules(
            Language::Rust,
            "demo".to_owned(),
            "src".to_owned(),
            vec![SourceModuleFile {
                file,
                companions: Vec::new(),
                module_path: "demo".to_owned(),
                package_directory: String::new(),
                test_file_name: String::new(),
                is_package: true,
            }],
        );
        assert_eq!(layout.language, Language::Rust);
        assert_eq!(layout.find_test_file(0), TestFileLookup::Found(0));
        assert_eq!(layout.find_source_module(0), &[0]);
        assert_eq!(layout.find_modules_with_test_name(0), &[0]);
    }

    /// A relative path ignores `.` and `..` parts and works for a deleted file.
    #[test]
    fn relative_paths_ignore_dots_and_deleted_files() {
        assert_eq!(
            relative_project_path(Path::new("/a/b"), Path::new("/a/b/./c/../d")).as_deref(),
            Some("d")
        );
        let directory = tempfile::tempdir().unwrap();
        let deleted_file = directory.path().join("src/demo/deleted.py");
        assert_eq!(
            relative_project_path(directory.path(), &deleted_file).as_deref(),
            Some("src/demo/deleted.py")
        );
    }

    /// A canonical path resolves a symbolic link in an existing ancestor and keeps a deleted tail.
    #[test]
    fn canonical_paths_resolve_existing_ancestors() {
        let directory = tempfile::tempdir().unwrap();
        let canonical_directory = directory.path().canonicalize().unwrap();
        assert_eq!(
            canonicalize_existing_part(&directory.path().join("a/../b/deleted.py")),
            canonical_directory.join("b/deleted.py")
        );
    }

    /// Creates a project file with the given path and no content.
    fn create_project_file(path: &str) -> ProjectFile {
        ProjectFile {
            path: path.to_owned(),
            size: 0,
            modified: 0,
        }
    }

    /// Creates a layout with the module `demo.tokens` and the given test layout and test files.
    fn create_layout(test_layout: TestLayout, test_files: &[&str]) -> ProjectLayout {
        let module = SourceModuleFile {
            file: create_project_file("src/demo/tokens.py"),
            companions: Vec::new(),
            module_path: "demo.tokens".to_owned(),
            package_directory: String::new(),
            test_file_name: "test_tokens.py".to_owned(),
            is_package: false,
        };
        ProjectLayout::new(
            Language::Python,
            "demo".to_owned(),
            "src/demo".to_owned(),
            test_layout,
            vec![module],
            test_files
                .iter()
                .map(|path| create_project_file(path))
                .collect(),
        )
    }

    /// A `TestLayout` sets the path where the layout expects the test file of a module.
    #[test]
    fn test_layouts_set_the_expected_test_file_paths() {
        let sibling = create_layout(TestLayout::Sibling, &[]);
        assert_eq!(sibling.language, Language::Python);
        assert_eq!(
            sibling.find_test_file(0),
            TestFileLookup::Missing {
                expected_path: "src/demo/test_tokens.py".to_owned()
            }
        );
        let mirrored_layout = TestLayout::Mirrored {
            test_root: "tests".to_owned(),
        };
        let mirrored = create_layout(mirrored_layout.clone(), &[]);
        assert_eq!(
            mirrored.find_test_file(0),
            TestFileLookup::Missing {
                expected_path: "tests/test_tokens.py".to_owned()
            }
        );
        let with_test_file = create_layout(mirrored_layout, &["tests/test_tokens.py"]);
        assert_eq!(with_test_file.find_test_file(0), TestFileLookup::Found(0));
        assert_eq!(with_test_file.find_source_module(0), &[0]);
    }

    /// The selection sees the path of each file, so it can select files by their names.
    #[test]
    fn files_are_selected_by_their_path() {
        let directory = write_project_directory(&[("Cargo.toml", ""), ("src/lib.rs", "")]);
        let files = walk_matching_files(directory.path(), |path| {
            path.file_name().is_some_and(|name| name == "Cargo.toml")
        });
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["Cargo.toml"]);
    }

    /// A `LayoutError` has a message that names the missing package, target or source module.
    #[test]
    fn layout_errors_have_messages_with_the_names() {
        assert!(
            LayoutError::PackageNotFound
                .to_string()
                .starts_with("No package was found.")
        );
        let message = LayoutError::CrateNotFound.to_string();
        assert!(message.contains("`src/lib.rs`"), "{message}");
        assert!(
            message.contains("`[package.metadata.presmod]`"),
            "{message}"
        );
        assert!(
            message.contains("`[workspace.metadata.presmod]`"),
            "{message}"
        );
        let message = LayoutError::ConfiguredCrateNotFound {
            package: "demo".to_owned(),
        }
        .to_string();
        assert!(message.contains("`demo`"), "{message}");
        assert!(
            message.contains("`[package.metadata.presmod]`"),
            "{message}"
        );
        let members = LayoutError::MemberNotSelected {
            members: vec![
                ("first".to_owned(), "crates/first".to_owned()),
                ("second".to_owned(), "crates/second".to_owned()),
            ],
        };
        assert!(
            members.to_string().ends_with(
                "The crates are `first` in `crates/first`, `second` in `crates/second`."
            )
        );
        let configured = LayoutError::ConfiguredPackageNotFound {
            package: "demo".to_owned(),
        };
        assert_eq!(
            configured.to_string(),
            "The package `demo` has no `__init__.py` file in `src/demo` or `demo`."
        );
        let orphan = LayoutError::OrphanTestFile {
            path: "tests/test_orphan.py".to_owned(),
        };
        assert_eq!(
            orphan.to_string(),
            "The test file `tests/test_orphan.py` has no source module, so it has no poster."
        );
        assert_eq!(
            LayoutError::NoSourceFiles.to_string(),
            "The project has no C/C++ source files outside the test root."
        );
    }

    /// A target without a module returns a `LayoutError`, which names the target or the orphan test file.
    #[test]
    fn unknown_targets_and_orphan_test_files_are_layout_errors() {
        let layout = create_layout(
            TestLayout::Mirrored {
                test_root: "tests".to_owned(),
            },
            &["tests/test_orphan.py", "tests/test_tokens.py"],
        );
        let directory = tempfile::tempdir().unwrap();
        let resolve =
            |target: &str| layout.resolve_target(Some(target), directory.path(), directory.path());
        assert_eq!(resolve("demo.tokens"), Ok(0));
        assert_eq!(resolve("tests/test_tokens.py"), Ok(0));
        assert_eq!(
            resolve("missing"),
            Err(LayoutError::TargetNotFound {
                target: "missing".to_owned()
            })
        );
        assert_eq!(
            resolve("tests/test_orphan.py"),
            Err(LayoutError::OrphanTestFile {
                path: "tests/test_orphan.py".to_owned()
            })
        );
    }

    /// The walk returns the source files of the language sorted by path, and skips hidden and ignored files.
    #[test]
    fn the_walk_skips_hidden_and_ignored_files() {
        let directory = write_project_directory(&[
            (".gitignore", "ignored/\n"),
            ("src/demo/b.py", "b = 2\n"),
            ("src/demo/a.py", "a = 1\n"),
            ("src/demo/sub/c.py", "c = 3\n"),
            ("src/demo/main.rs", "fn main() {}\n"),
            (".hidden/d.py", "d = 4\n"),
            ("ignored/e.py", "e = 5\n"),
        ]);
        let python_files = walk_project_files(directory.path(), Language::Python);
        let paths: Vec<&str> = python_files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            ["src/demo/a.py", "src/demo/b.py", "src/demo/sub/c.py"]
        );
        assert_eq!(python_files[0].size, 6);
        assert!(python_files[0].modified > 0);
        let rust_files = walk_project_files(directory.path(), Language::Rust);
        assert_eq!(rust_files.len(), 1);
        assert_eq!(rust_files[0].path, "src/demo/main.rs");
    }

    /// An external test file is not a target, and the error names the file that declares it.
    #[test]
    fn an_external_test_file_is_not_a_target() {
        let mut layout = ProjectLayout::from_inline_modules(
            Language::Rust,
            "demo".to_owned(),
            "src".to_owned(),
            Vec::new(),
        );
        layout.external_test_files = vec![ExternalTestFile {
            path: "src/tests.rs".to_owned(),
            module_path: "demo.tests".to_owned(),
            declaring_file: "src/lib.rs".to_owned(),
        }];
        let directory = tempfile::tempdir().unwrap();
        for target in ["src/tests.rs", "demo::tests", "crate::tests"] {
            let error = layout
                .resolve_target(Some(target), directory.path(), directory.path())
                .unwrap_err();
            assert_eq!(
                error.to_string(),
                "The file `src/tests.rs` contains the tests of `src/lib.rs`, so it has no poster."
            );
        }
    }

    /// A path in an attribute can contain `..`, and a project path has `/` as the separator.
    #[test]
    fn parent_directories_in_a_path_are_resolved() {
        let path = normalize_path(Path::new("src/words/../words_tests.rs"));
        assert_eq!(path_to_string(&path), "src/words_tests.rs");
    }
}
