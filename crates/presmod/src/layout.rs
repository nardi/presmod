//! Contains `ProjectLayout`, which lists the source modules and test files in a project,
//! and `find_test_file`, `find_source_module` and `resolve_target`, which map source
//! modules, test files and command line targets to each other.
//!
//! The layout depends only on file paths, so this module reads no file content. It walks
//! the project directory once and skips the files that git ignores and the hidden files.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::settings::Settings;

/// The name of the directory that contains the package in a `src` layout.
const SOURCE_DIRECTORY: &str = "src";

/// A Python file in the project, with the metadata that the cache compares.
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
}

/// The test file for a source module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestFileLookup {
    /// The test file exists, with its index in `ProjectLayout::test_files`.
    Found(usize),
    /// No test file exists. The path is the path where the layout expects it.
    Missing { expected_path: String },
}

/// The source modules and test files in a project.
#[derive(Debug)]
pub struct ProjectLayout {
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
    /// The command line target is not a module path or a file in the package.
    TargetNotFound { target: String },
    /// The command line target is a test file that has no source module.
    OrphanTestFile { path: String },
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
            Self::TargetNotFound { target } => write!(
                formatter,
                "`{target}` is not a module path, a source module, a test file or a package directory."
            ),
            Self::OrphanTestFile { path } => {
                write!(
                    formatter,
                    "The test file `{path}` has no source module, so it has no poster."
                )
            }
        }
    }
}

/// Returns the test file name for a source module file name.
///
/// The name is `test_` followed by the module name without leading underscores. For a
/// name with two leading and two trailing underscores, such as `__init__.py`, the
/// trailing underscores are removed as well.
pub fn create_test_file_name(file_name: &str) -> String {
    let stem = file_name.strip_suffix(".py").unwrap_or(file_name);
    let name = match stem
        .strip_prefix("__")
        .and_then(|rest| rest.strip_suffix("__"))
    {
        Some(inner) if !inner.is_empty() => inner,
        _ => stem.trim_start_matches('_'),
    };
    format!("test_{name}.py")
}

/// Returns whether a file name is a pytest test file name.
fn is_test_file_name(file_name: &str) -> bool {
    file_name.starts_with("test_") && file_name.ends_with(".py")
}

/// Returns the directory and the file name in a relative path.
fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(position) => (&path[..position], &path[position + 1..]),
        None => ("", path),
    }
}

/// Returns `path` relative to `directory`, if the path is in the directory.
fn strip_directory<'a>(path: &'a str, directory: &str) -> Option<&'a str> {
    if directory.is_empty() {
        return Some(path);
    }
    path.strip_prefix(directory)?.strip_prefix('/')
}

/// Joins a directory and a relative path with `/`.
fn join_path(directory: &str, path: &str) -> String {
    match (directory.is_empty(), path.is_empty()) {
        (true, _) => path.to_owned(),
        (_, true) => directory.to_owned(),
        _ => format!("{directory}/{path}"),
    }
}

/// Converts a relative path into a string with `/` as the separator.
fn path_to_string(path: &Path) -> String {
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    parts.join("/")
}

/// Returns the Python files in the project, sorted by path.
///
/// The walk skips hidden files and directories and the files that a `.gitignore` file
/// ignores, also outside a git repository.
pub fn walk_project_files(project_root: &Path) -> Vec<ProjectFile> {
    let walker = ignore::WalkBuilder::new(project_root)
        .require_git(false)
        .sort_by_file_path(Ord::cmp)
        .build();
    let mut files = Vec::new();
    for entry in walker.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "py") {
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

/// Returns the normalized project name, as a package name.
fn normalize_package_name(name: &str) -> String {
    name.replace(['-', '.'], "_").to_lowercase()
}

/// Returns the directory of the top-level package, relative to the project root.
fn find_package_root(
    settings: &Settings,
    files: &[ProjectFile],
) -> Result<(String, String), LayoutError> {
    let has_file = |path: &str| {
        files
            .binary_search_by(|file| file.path.as_str().cmp(path))
            .is_ok()
    };
    let find_directory = |package: &str| {
        let with_source = format!("{SOURCE_DIRECTORY}/{package}");
        if has_file(&format!("{with_source}/__init__.py")) {
            Some(with_source)
        } else if has_file(&format!("{package}/__init__.py")) {
            Some(package.to_owned())
        } else {
            None
        }
    };
    if let Some(package) = &settings.package {
        return find_directory(package)
            .map(|directory| (package.clone(), directory))
            .ok_or_else(|| LayoutError::ConfiguredPackageNotFound {
                package: package.clone(),
            });
    }
    if let Some(name) = &settings.project_name {
        let package = normalize_package_name(name);
        if let Some(directory) = find_directory(&package) {
            return Ok((package, directory));
        }
    }
    // Without a match for the project name, a single package in `src`, or else in the
    // project root, is the top-level package.
    for parent in [SOURCE_DIRECTORY, ""] {
        let mut packages = files.iter().filter_map(|file| {
            let relative = strip_directory(&file.path, parent)?;
            let (directory, name) = split_path(relative);
            (name == "__init__.py" && !directory.is_empty() && !directory.contains('/'))
                .then_some(directory)
        });
        if let (Some(package), None) = (packages.next(), packages.next()) {
            return Ok((package.to_owned(), join_path(parent, package)));
        }
    }
    Err(LayoutError::PackageNotFound)
}

impl ProjectLayout {
    /// Finds the package, the source modules and the test files in the project files.
    pub fn discover(
        settings: &Settings,
        files: Vec<ProjectFile>,
    ) -> Result<ProjectLayout, LayoutError> {
        let (package, package_root) = find_package_root(settings, &files)?;
        let package_directories: Vec<&str> = files
            .iter()
            .filter_map(|file| {
                let relative = strip_directory(&file.path, &package_root)?;
                let (directory, name) = split_path(relative);
                (name == "__init__.py").then_some(directory)
            })
            .collect();
        let mut source_modules = Vec::new();
        let mut sibling_tests = Vec::new();
        let mut other_tests = Vec::new();
        for file in &files {
            let Some(relative) = strip_directory(&file.path, &package_root) else {
                if is_test_file_name(split_path(&file.path).1) {
                    other_tests.push(file.clone());
                }
                continue;
            };
            let (directory, name) = split_path(relative);
            // A directory without `__init__.py` is not a package, so its files are not modules.
            if package_directories.binary_search(&directory).is_err() {
                continue;
            }
            if is_test_file_name(name) {
                sibling_tests.push(file.clone());
            } else if name != "conftest.py" {
                source_modules.push(create_source_module(
                    &package,
                    directory,
                    name,
                    file.clone(),
                ));
            }
        }
        let mut modules_by_test_name: HashMap<(String, String), Vec<usize>> = HashMap::new();
        let mut module_indexes = HashMap::new();
        for (index, module) in source_modules.iter().enumerate() {
            module_indexes.insert(module.module_path.clone(), index);
            modules_by_test_name
                .entry((
                    module.package_directory.clone(),
                    module.test_file_name.clone(),
                ))
                .or_default()
                .push(index);
        }
        let test_root = match &settings.test_root {
            Some(root) => Some(root.clone()),
            None => detect_test_root(&other_tests, &modules_by_test_name),
        };
        let mut test_files = sibling_tests;
        let test_layout = match test_root {
            Some(test_root) => {
                test_files.extend(
                    other_tests
                        .into_iter()
                        .filter(|file| strip_directory(&file.path, &test_root).is_some()),
                );
                TestLayout::Mirrored { test_root }
            }
            None => TestLayout::Sibling,
        };
        test_files.sort_by(|first, second| first.path.cmp(&second.path));
        Ok(ProjectLayout {
            package,
            package_root,
            test_layout,
            source_modules,
            test_files,
            module_indexes,
            modules_by_test_name,
        })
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
        let source = &self.source_modules[module];
        let sibling = join_path(
            &join_path(&self.package_root, &source.package_directory),
            &source.test_file_name,
        );
        if let Some(index) = self.find_test_file_path(&sibling) {
            return TestFileLookup::Found(index);
        }
        match &self.test_layout {
            TestLayout::Sibling => TestFileLookup::Missing {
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
        let test_root = match &self.test_layout {
            TestLayout::Mirrored { test_root } => test_root,
            TestLayout::Sibling => &self.package_root,
        };
        let relative = strip_directory(path, &self.package_root)
            .or_else(|| strip_directory(path, test_root))
            .expect("Each test file is in the package root or in the test root.");
        let (directory, name) = split_path(relative);
        self.modules_by_test_name
            .get(&(directory.to_owned(), name.to_owned()))
            .map_or(&[], Vec::as_slice)
    }

    /// Returns the other source modules that map to the same test file name as `module`.
    pub fn find_modules_with_test_name(&self, module: usize) -> &[usize] {
        let source = &self.source_modules[module];
        &self.modules_by_test_name[&(
            source.package_directory.clone(),
            source.test_file_name.clone(),
        )]
    }

    /// Returns the source module for a command line target.
    ///
    /// The target is a dotted module path, a path to a source module or test file, or a
    /// path to a package directory. A path is relative to `current_directory`. Without a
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
        if let Some(index) = self.find_module(target) {
            return Ok(index);
        }
        let relative = relative_project_path(project_root, &current_directory.join(target))
            .ok_or_else(not_found)?;
        let init_path = join_path(&relative, "__init__.py");
        if let Some(index) = self
            .find_module_file(&relative)
            .or_else(|| self.find_module_file(&init_path))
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
fn canonicalize_existing_part(path: &Path) -> PathBuf {
    let normalized = normalize_path(path);
    let canonical = normalized.ancestors().find_map(|ancestor| {
        let canonical_ancestor = ancestor.canonicalize().ok()?;
        Some(canonical_ancestor.join(normalized.strip_prefix(ancestor).ok()?))
    });
    canonical.unwrap_or(normalized)
}

/// Resolves the `..` components in a path without file system access.
fn normalize_path(path: &Path) -> PathBuf {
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

/// Creates the record for a source module from its location in the package.
fn create_source_module(
    package: &str,
    directory: &str,
    name: &str,
    file: ProjectFile,
) -> SourceModuleFile {
    let stem = name.strip_suffix(".py").unwrap_or(name);
    let mut module_path = package.to_owned();
    for part in directory.split('/').filter(|part| !part.is_empty()) {
        module_path.push('.');
        module_path.push_str(part);
    }
    let is_package = stem == "__init__";
    if !is_package {
        module_path.push('.');
        module_path.push_str(stem);
    }
    SourceModuleFile {
        file,
        module_path,
        package_directory: directory.to_owned(),
        test_file_name: create_test_file_name(name),
        is_package,
    }
}

/// Returns the test root for which the most test files map to a source module.
///
/// The candidates are the directories that contain the test files outside the package.
/// For equal counts, the shorter path wins. The result is `None` when no test file maps
/// to a source module.
fn detect_test_root(
    test_files: &[ProjectFile],
    modules_by_test_name: &HashMap<(String, String), Vec<usize>>,
) -> Option<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for file in test_files {
        let (directory, name) = split_path(&file.path);
        // Each ancestor directory is a candidate. The part below it must mirror the package.
        let mut candidate = directory;
        loop {
            let below = strip_directory(directory, candidate).unwrap_or_default();
            let key = (below.to_owned(), name.to_owned());
            let count = counts.entry(candidate).or_default();
            if modules_by_test_name.contains_key(&key) {
                *count += 1;
            }
            if candidate.is_empty() {
                break;
            }
            candidate = split_path(candidate).0;
        }
    }
    let mut best: Option<(&str, usize)> = None;
    for (candidate, count) in counts {
        let better = match best {
            None => count > 0,
            Some((best_candidate, best_count)) => {
                count > best_count
                    || (count == best_count && candidate.len() < best_candidate.len())
            }
        };
        if better {
            best = Some((candidate, count));
        }
    }
    best.map(|(candidate, _)| candidate.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::parse_settings;

    fn files(paths: &[&str]) -> Vec<ProjectFile> {
        let mut files: Vec<ProjectFile> = paths
            .iter()
            .map(|path| ProjectFile {
                path: (*path).to_owned(),
                size: 0,
                modified: 0,
            })
            .collect();
        files.sort_by(|first, second| first.path.cmp(&second.path));
        files
    }

    fn layout(pyproject: &str, paths: &[&str]) -> Result<ProjectLayout, LayoutError> {
        let settings = parse_settings(PathBuf::from("/project"), pyproject).unwrap();
        ProjectLayout::discover(&settings, files(paths))
    }

    #[test]
    fn test_file_names_drop_leading_underscores() {
        assert_eq!(create_test_file_name("tokens.py"), "test_tokens.py");
        assert_eq!(create_test_file_name("_tokens.py"), "test_tokens.py");
        assert_eq!(create_test_file_name("__init__.py"), "test_init.py");
        assert_eq!(create_test_file_name("__main__.py"), "test_main.py");
        assert_eq!(create_test_file_name("____.py"), "test_.py");
    }

    #[test]
    fn the_mirrored_layout_maps_each_test_file() {
        let layout = layout(
            "[project]\nname = \"demo-project\"\n",
            &[
                "src/demo/__init__.py",
                "src/demo/tokens.py",
                "src/demo/syntax/__init__.py",
                "src/demo/syntax/_parse.py",
                "src/demo/data/script.py",
                "src/demo/conftest.py",
                "tests/conftest.py",
                "tests/unit/test_tokens.py",
                "tests/unit/test_init.py",
                "tests/unit/syntax/test_parse.py",
                "tests/unit/syntax/test_missing.py",
                "tests/integration/test_end_to_end.py",
            ],
        )
        .unwrap();
        assert_eq!(layout.package_root, "src/demo");
        assert_eq!(
            layout.test_layout,
            TestLayout::Mirrored {
                test_root: "tests/unit".to_owned()
            }
        );
        let paths: Vec<&str> = layout
            .source_modules
            .iter()
            .map(|module| module.module_path.as_str())
            .collect();
        assert_eq!(
            paths,
            ["demo", "demo.syntax", "demo.syntax._parse", "demo.tokens"]
        );
        assert_eq!(layout.test_files.len(), 4);
        let parse = layout.find_module("demo.syntax._parse").unwrap();
        let test_file = layout
            .find_test_file_path("tests/unit/syntax/test_parse.py")
            .unwrap();
        assert_eq!(
            layout.find_test_file(parse),
            TestFileLookup::Found(test_file)
        );
        assert_eq!(layout.find_source_module(test_file), [parse]);
        let missing = layout
            .find_test_file_path("tests/unit/syntax/test_missing.py")
            .unwrap();
        assert!(layout.find_source_module(missing).is_empty());
        let syntax = layout.find_module("demo.syntax").unwrap();
        assert_eq!(
            layout.find_test_file(syntax),
            TestFileLookup::Missing {
                expected_path: "tests/unit/syntax/test_init.py".to_owned()
            }
        );
    }

    #[test]
    fn the_sibling_layout_needs_no_test_root() {
        let layout = layout(
            "[project]\nname = \"Demo\"\n",
            &[
                "demo/__init__.py",
                "demo/_tokens.py",
                "demo/tokens.py",
                "demo/test_tokens.py",
                "demo/test_other.py",
                "tests/test_unrelated.py",
            ],
        )
        .unwrap();
        assert_eq!(layout.package, "demo");
        assert_eq!(layout.test_layout, TestLayout::Sibling);
        let tokens = layout.find_module("demo.tokens").unwrap();
        assert_eq!(layout.find_modules_with_test_name(tokens).len(), 2);
        let test_file = layout.find_test_file_path("demo/test_tokens.py").unwrap();
        assert_eq!(
            layout.find_test_file(tokens),
            TestFileLookup::Found(test_file)
        );
        assert_eq!(layout.find_source_module(test_file).len(), 2);
        let init = layout.find_module("demo").unwrap();
        assert_eq!(
            layout.find_test_file(init),
            TestFileLookup::Missing {
                expected_path: "demo/test_init.py".to_owned()
            }
        );
        assert_eq!(layout.test_files.len(), 2);
    }

    #[test]
    fn a_single_package_is_found_without_a_name() {
        let layout = layout("", &["src/only/__init__.py", "src/only/a.py"]).unwrap();
        assert_eq!(layout.package, "only");
        let layout = super::tests::layout("", &["only/__init__.py", "other/__init__.py"]);
        assert_eq!(layout.unwrap_err(), LayoutError::PackageNotFound);
        let layout = super::tests::layout("", &["root/__init__.py"]).unwrap();
        assert_eq!(layout.package_root, "root");
    }

    #[test]
    fn a_configured_package_must_exist() {
        let error =
            layout("[tool.presmod]\npackage = \"x\"\n", &["src/y/__init__.py"]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "The package `x` has no `__init__.py` file in `src/x` or `x`."
        );
        assert!(
            LayoutError::PackageNotFound
                .to_string()
                .starts_with("No package was found.")
        );
    }

    #[test]
    fn a_configured_test_root_replaces_the_detection() {
        let layout = layout(
            "[tool.presmod]\npackage = \"demo\"\ntest-root = \"checks\"\n",
            &[
                "demo/__init__.py",
                "demo/a.py",
                "checks/test_a.py",
                "tests/test_a.py",
            ],
        )
        .unwrap();
        assert_eq!(layout.test_files.len(), 1);
        assert_eq!(layout.test_files[0].path, "checks/test_a.py");
    }

    #[test]
    fn the_shorter_test_root_wins_a_tie() {
        let layout = layout(
            "[tool.presmod]\npackage = \"demo\"\n",
            &[
                "demo/__init__.py",
                "demo/a.py",
                "tests/test_a.py",
                "tests/x/test_a.py",
            ],
        )
        .unwrap();
        assert_eq!(
            layout.test_layout,
            TestLayout::Mirrored {
                test_root: "tests".to_owned()
            }
        );
        let layout = super::tests::layout(
            "[tool.presmod]\npackage = \"demo\"\n",
            &["demo/__init__.py", "demo/a.py", "test_a.py"],
        )
        .unwrap();
        assert_eq!(
            layout.test_layout,
            TestLayout::Mirrored {
                test_root: String::new()
            }
        );
    }

    #[test]
    fn targets_resolve_to_modules() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for path in [
            "src/demo/__init__.py",
            "src/demo/a.py",
            "src/demo/test_a.py",
            "src/demo/test_orphan.py",
            "src/demo/sub/__init__.py",
        ] {
            let full = root.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, "").unwrap();
        }
        // A directory with a Python file name is not a module.
        std::fs::create_dir(root.join("src/demo/folder.py")).unwrap();
        std::fs::write(root.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        let settings = crate::settings::load_settings(root).unwrap();
        let layout = ProjectLayout::discover(&settings, walk_project_files(root)).unwrap();
        assert!(layout.find_module("demo.folder").is_none());
        let name = |index: usize| layout.source_modules[index].module_path.clone();
        assert_eq!(
            name(layout.resolve_target(None, root, root).unwrap()),
            "demo"
        );
        assert_eq!(
            name(layout.resolve_target(Some("demo.a"), root, root).unwrap()),
            "demo.a"
        );
        let source = root.join("src/demo");
        assert_eq!(
            name(layout.resolve_target(Some("a.py"), root, &source).unwrap()),
            "demo.a"
        );
        assert_eq!(
            name(
                layout
                    .resolve_target(Some("test_a.py"), root, &source)
                    .unwrap()
            ),
            "demo.a"
        );
        assert_eq!(
            name(layout.resolve_target(Some("sub"), root, &source).unwrap()),
            "demo.sub"
        );
        assert_eq!(
            name(
                layout
                    .resolve_target(Some("./sub/../a.py"), root, &source)
                    .unwrap()
            ),
            "demo.a"
        );
        let error = layout
            .resolve_target(Some("missing.py"), root, root)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "`missing.py` is not a module path, a source module, a test file or a package directory."
        );
        let error = layout
            .resolve_target(Some("test_orphan.py"), root, &source)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "The test file `src/demo/test_orphan.py` has no source module, so it has no poster."
        );
        assert!(
            layout
                .resolve_target(Some("/elsewhere"), root, root)
                .is_err()
        );
        assert_eq!(
            relative_project_path(Path::new("/a/b"), Path::new("/a/b/./c/../d")).as_deref(),
            Some("d")
        );
        let deleted_file = root.join("src/demo/deleted.py");
        assert_eq!(
            relative_project_path(root, &deleted_file).as_deref(),
            Some("src/demo/deleted.py")
        );
    }
}
