//! Contains `discover_cpp_layout`, which finds the modules and the test files of a
//! C/C++ project from the paths of its files.
//!
//! A C/C++ project has no module system, so the layout is a convention. The files with the
//! same directory and the same name, such as `parser.h` and `parser.cc`, are one module.
//! A header is the interface of the module, and the implementation files are its
//! companions. A directory that contains modules is a package, like a Python directory
//! with an `__init__.py` file, and a package without a file of its own gets a virtual
//! module so that every module has a parent. The layout depends only on the file paths,
//! so the cache can decide from the file metadata alone whether to read a file.

use std::collections::{BTreeMap, BTreeSet};

use crate::language::Language;
use crate::layout::{
    LayoutError, ProjectFile, ProjectLayout, SourceModuleFile, TestLayout, join_path, split_path,
    strip_directory,
};
use crate::settings::Settings;

/// The extensions of the header files. A header is the primary file of a module.
pub const HEADER_EXTENSIONS: [&str; 4] = ["h", "hh", "hpp", "hxx"];

/// The directory names that can contain the tests, in the order in which the layout tries
/// them.
const TEST_ROOT_NAMES: [&str; 3] = ["tests", "test", "unittests"];

/// The directory names that contain the sources and the public headers. The layout removes
/// one of them from the start of a directory.
const SOURCE_ROOT_NAMES: [&str; 2] = ["include", "src"];

/// The extension for the expected name of a test file.
const DEFAULT_TEST_EXTENSION: &str = "cc";

/// Returns the stem and the extension of a file name, or the name and an empty extension
/// for a name without a dot.
fn split_extension(file_name: &str) -> (&str, &str) {
    file_name.rsplit_once('.').unwrap_or((file_name, ""))
}

/// Returns whether a file name has the extension of a header.
pub fn is_header_name(file_name: &str) -> bool {
    HEADER_EXTENSIONS.contains(&split_extension(file_name).1)
}

/// Returns the package name for a project name, with `_` in place of `-`, `.` and spaces.
pub fn normalize_cpp_package_name(name: &str) -> String {
    name.replace(['-', '.', ' '], "_")
}

/// Returns the module path component for a directory or file name, with `_` in place of `.`.
fn normalize_component(component: &str) -> String {
    component.replace('.', "_")
}

/// Returns the directory of a module, relative to the top-level package.
///
/// The function removes one leading `include` or `src` directory and then one directory
/// that has the name of the package. The layout `include/name/file.h` and `src/file.cc`
/// therefore gives the same directory to the header and to the implementation file.
pub fn normalize_cpp_directory(directory: &str, package: &str) -> String {
    let mut rest = directory;
    for root in SOURCE_ROOT_NAMES {
        if let Some(stripped) = strip_leading_component(rest, root) {
            rest = stripped;
            break;
        }
    }
    let first = rest.split('/').next().unwrap_or_default();
    if !first.is_empty() && normalize_cpp_package_name(first) == package {
        rest = strip_leading_component(rest, first).unwrap_or(rest);
    }
    rest.to_owned()
}

/// Returns `path` without its first component, if the first component is `component`.
fn strip_leading_component<'a>(path: &'a str, component: &str) -> Option<&'a str> {
    if path == component {
        return Some("");
    }
    path.strip_prefix(component)?.strip_prefix('/')
}

/// Returns the module path for a directory and a stem, below the package.
fn create_module_path(package: &str, directory: &str, stem: Option<&str>) -> String {
    let mut module_path = package.to_owned();
    for component in directory.split('/').filter(|part| !part.is_empty()) {
        module_path.push('.');
        module_path.push_str(&normalize_component(component));
    }
    if let Some(stem) = stem {
        module_path.push('.');
        module_path.push_str(&normalize_component(stem));
    }
    module_path
}

/// Returns the name of the module that a test file name refers to, and whether the name
/// has a test pattern.
///
/// The patterns are `test_name`, `name_test`, `name_tests` and `name.test`.
fn read_test_target(stem: &str) -> (&str, bool) {
    if let Some(target) = stem.strip_prefix("test_").filter(|name| !name.is_empty()) {
        return (target, true);
    }
    for suffix in ["_tests", "_test", ".test"] {
        if let Some(target) = stem.strip_suffix(suffix).filter(|name| !name.is_empty()) {
            return (target, true);
        }
    }
    (stem, false)
}

/// A file in the test root that can be the test file of a module.
struct TestCandidate<'a> {
    /// The file.
    file: &'a ProjectFile,
    /// The directory of the file, relative to the test root.
    directory: &'a str,
    /// The name of the file.
    name: &'a str,
    /// The stem of the module that the file tests.
    target: &'a str,
    /// Whether the name of the file has a test pattern.
    explicit: bool,
}

/// The files of one module: the files with the same directory and the same stem.
struct ModuleGroup<'a> {
    /// The directory of the module, relative to the top-level package.
    directory: String,
    /// The stem of the file names.
    stem: &'a str,
    /// The files, sorted by path.
    files: Vec<&'a ProjectFile>,
}

/// Selects the test root: the setting, or the first conventional directory that contains
/// a file, or `tests`.
fn select_test_root(settings: &Settings, files: &[ProjectFile]) -> String {
    if let Some(test_root) = &settings.test_root {
        return test_root.trim_matches('/').to_owned();
    }
    TEST_ROOT_NAMES
        .iter()
        .find(|name| {
            files
                .iter()
                .any(|file| strip_directory(&file.path, name).is_some())
        })
        .unwrap_or(&TEST_ROOT_NAMES[0])
        .to_string()
}

/// Finds the modules and the test files in the C/C++ files of a project.
///
/// The package name is the `package` setting or the project name. The test root is the
/// `test-root` setting or the first of `tests`, `test` and `unittests` that contains a
/// file. A file in the test root is a test file if its name has a test pattern or if it
/// has the name of a module. The other files in the test root are helpers, which the layout
/// ignores. Implementation files whose tests are in the same directory are not supported,
/// because the layout cannot tell such a test file from a module.
pub fn discover_cpp_layout(
    settings: &Settings,
    files: Vec<ProjectFile>,
) -> Result<ProjectLayout, LayoutError> {
    let package = normalize_cpp_package_name(
        settings
            .package
            .as_deref()
            .or(settings.project_name.as_deref())
            .unwrap_or("project"),
    );
    let test_root = select_test_root(settings, &files);
    let mut groups: BTreeMap<(String, &str), ModuleGroup<'_>> = BTreeMap::new();
    let mut candidates = Vec::new();
    for file in &files {
        let (directory, name) = split_path(&file.path);
        let (stem, _) = split_extension(name);
        if let Some(relative) = strip_directory(&file.path, &test_root)
            && !test_root.is_empty()
        {
            let (test_directory, test_name) = split_path(relative);
            if !is_header_name(test_name) {
                let (target, explicit) = read_test_target(split_extension(test_name).0);
                candidates.push(TestCandidate {
                    file,
                    directory: test_directory,
                    name: test_name,
                    target,
                    explicit,
                });
            }
            continue;
        }
        let normalized = normalize_cpp_directory(directory, &package);
        groups
            .entry((normalized.clone(), stem))
            .or_insert_with(|| ModuleGroup {
                directory: normalized,
                stem,
                files: Vec::new(),
            })
            .files
            .push(file);
    }
    if groups.is_empty() {
        return Err(LayoutError::NoSourceFiles {
            language: settings.language,
        });
    }
    let directories = collect_package_directories(&groups);
    let mut source_modules: Vec<SourceModuleFile> = groups
        .values()
        .map(|group| create_cpp_module(&package, &directories, group, &candidates))
        .collect();
    source_modules.extend(create_virtual_modules(
        &package,
        &directories,
        &source_modules,
    ));
    source_modules.sort_by(|first, second| first.file.path.cmp(&second.file.path));
    let module_stems: BTreeSet<&str> = groups.values().map(|group| group.stem).collect();
    let mut test_files: Vec<ProjectFile> = candidates
        .iter()
        .filter(|candidate| candidate.explicit || module_stems.contains(candidate.target))
        .map(|candidate| candidate.file.clone())
        .collect();
    test_files.sort_by(|first, second| first.path.cmp(&second.path));
    Ok(ProjectLayout::new(
        Language::Cpp,
        package,
        String::new(),
        TestLayout::Mirrored { test_root },
        source_modules,
        test_files,
    ))
}

/// Returns the directories that contain modules, with their ancestors.
fn collect_package_directories(
    groups: &BTreeMap<(String, &str), ModuleGroup<'_>>,
) -> BTreeSet<String> {
    let mut directories = BTreeSet::new();
    for group in groups.values() {
        let mut directory = group.directory.as_str();
        while !directory.is_empty() {
            directories.insert(directory.to_owned());
            directory = split_path(directory).0;
        }
    }
    directories
}

/// Creates the module for the files of one group.
///
/// The primary file is the first header, or the first file if the group has no header. A
/// module is a package if a directory has the same path, like `parser.h` next to a
/// directory `parser`.
fn create_cpp_module(
    package: &str,
    directories: &BTreeSet<String>,
    group: &ModuleGroup<'_>,
    candidates: &[TestCandidate<'_>],
) -> SourceModuleFile {
    let primary = group
        .files
        .iter()
        .find(|file| is_header_name(split_path(&file.path).1))
        .unwrap_or(&group.files[0]);
    let companions = group
        .files
        .iter()
        .filter(|file| file.path != primary.path)
        .map(|file| (*file).clone())
        .collect();
    let is_package = directories.contains(&join_path(&group.directory, group.stem));
    let matching = candidates
        .iter()
        .filter(|candidate| candidate.target == group.stem);
    let found = matching
        .clone()
        .find(|candidate| candidate.directory == group.directory)
        .or_else(|| matching.clone().next());
    let (package_directory, test_file_name) = match found {
        Some(candidate) => (candidate.directory.to_owned(), candidate.name.to_owned()),
        None => (
            group.directory.clone(),
            format!("test_{}.{}", group.stem, expected_extension(&group.files)),
        ),
    };
    SourceModuleFile {
        file: (*primary).clone(),
        companions,
        module_path: create_module_path(package, &group.directory, Some(group.stem)),
        package_directory,
        test_file_name,
        is_package,
    }
}

/// Returns the extension of the first implementation file, or the default extension.
fn expected_extension(files: &[&ProjectFile]) -> &'static str {
    files
        .iter()
        .find_map(|file| {
            let extension = split_extension(&file.path).1;
            ["c", "cc", "cpp", "cxx"]
                .into_iter()
                .find(|candidate| *candidate == extension)
        })
        .unwrap_or(DEFAULT_TEST_EXTENSION)
}

/// Creates a virtual module for the root and for each directory without a module of the
/// same path.
///
/// The path of the file of a virtual module ends with `/`, so it matches no real file. The
/// module has no content, and the test file name is empty, so no test file maps to it.
fn create_virtual_modules(
    package: &str,
    directories: &BTreeSet<String>,
    modules: &[SourceModuleFile],
) -> Vec<SourceModuleFile> {
    let existing: BTreeSet<&str> = modules
        .iter()
        .map(|module| module.module_path.as_str())
        .collect();
    std::iter::once("")
        .chain(directories.iter().map(String::as_str))
        .filter_map(|directory| {
            let module_path = create_module_path(package, directory, None);
            if existing.contains(module_path.as_str()) {
                return None;
            }
            Some(SourceModuleFile {
                file: ProjectFile {
                    path: format!("{}/", module_path.replace('.', "/")),
                    size: 0,
                    modified: 0,
                },
                companions: Vec::new(),
                module_path,
                package_directory: directory.to_owned(),
                test_file_name: String::new(),
                is_package: true,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! Tests for the module tree that `discover_cpp_layout` finds.

    use super::{
        HEADER_EXTENSIONS, discover_cpp_layout, is_header_name, normalize_cpp_directory,
        normalize_cpp_package_name,
    };
    use crate::layout::{LayoutError, ProjectFile, TestLayout};
    use crate::settings::Settings;

    /// Creates the project files for the paths.
    fn create_files(paths: &[&str]) -> Vec<ProjectFile> {
        paths
            .iter()
            .map(|path| ProjectFile {
                path: (*path).to_owned(),
                size: 0,
                modified: 0,
            })
            .collect()
    }

    /// Returns the settings of a project with the settings file text `text`.
    fn create_settings(text: &str) -> Settings {
        crate::settings::parse_language_settings(
            crate::language::Language::Cpp,
            std::path::PathBuf::from("."),
            text,
        )
        .unwrap()
    }

    /// Returns the module paths and the package flags in the layout.
    fn list_modules(paths: &[&str]) -> Vec<(String, bool)> {
        let layout = discover_cpp_layout(
            &create_settings("[cpp]\npackage = \"demo\"\n"),
            create_files(paths),
        )
        .unwrap();
        layout
            .source_modules
            .iter()
            .map(|module| (module.module_path.clone(), module.is_package))
            .collect()
    }

    /// The names of the header extensions are `h`, `hh`, `hpp` and `hxx`.
    #[test]
    fn header_names_have_a_header_extension() {
        assert_eq!(HEADER_EXTENSIONS, ["h", "hh", "hpp", "hxx"]);
        assert!(is_header_name("parser.hpp"));
        assert!(!is_header_name("parser.cc"));
        assert!(!is_header_name("Makefile"));
    }

    /// A package name replaces `-`, `.` and spaces with `_` in `normalize_cpp_package_name`.
    #[test]
    fn package_names_contain_no_separators() {
        assert_eq!(normalize_cpp_package_name("my-lib.v2 x"), "my_lib_v2_x");
    }

    /// The function `normalize_cpp_directory` removes the source root and the package
    /// directory, so that a header and its implementation file get the same directory.
    #[test]
    fn source_roots_and_package_directories_are_removed() {
        assert_eq!(normalize_cpp_directory("include/demo/io", "demo"), "io");
        assert_eq!(normalize_cpp_directory("src", "demo"), "");
        assert_eq!(normalize_cpp_directory("src/io", "demo"), "io");
        assert_eq!(normalize_cpp_directory("demo", "demo"), "");
        assert_eq!(normalize_cpp_directory("other/io", "demo"), "other/io");
        assert_eq!(normalize_cpp_directory("srcs/io", "demo"), "srcs/io");
    }

    /// A header and an implementation file with the same stem are one module.
    #[test]
    fn a_header_and_its_implementation_are_one_module() {
        let layout = discover_cpp_layout(
            &create_settings("[cpp]\npackage = \"demo\"\n"),
            create_files(&["include/demo/parser.h", "src/parser.cc", "src/lexer.cc"]),
        )
        .unwrap();
        let parser = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.parser")
            .unwrap();
        assert_eq!(parser.file.path, "include/demo/parser.h");
        assert_eq!(parser.companions.len(), 1);
        assert_eq!(parser.companions[0].path, "src/parser.cc");
        assert_eq!(parser.test_file_name, "test_parser.cc");
        let lexer = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.lexer")
            .unwrap();
        assert_eq!(lexer.file.path, "src/lexer.cc");
        assert!(lexer.companions.is_empty());
    }

    /// A directory without a module of the same path gets a virtual module, and a
    /// directory next to a module of the same name makes the module a package.
    #[test]
    fn directories_become_packages() {
        let modules = list_modules(&["src/a.h", "src/io/reader.h", "src/net.h", "src/net/tcp.h"]);
        assert_eq!(
            modules,
            vec![
                ("demo".to_owned(), true),
                ("demo.io".to_owned(), true),
                ("demo.a".to_owned(), false),
                ("demo.io.reader".to_owned(), false),
                ("demo.net".to_owned(), true),
                ("demo.net.tcp".to_owned(), false),
            ]
        );
        let layout = discover_cpp_layout(
            &create_settings("[cpp]\npackage = \"demo\"\n"),
            create_files(&["src/io/reader.h"]),
        )
        .unwrap();
        let virtual_module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.io")
            .unwrap();
        assert!(virtual_module.file.path.ends_with('/'));
        assert!(virtual_module.test_file_name.is_empty());
    }

    /// A file name with a dot is one module path component.
    #[test]
    fn dots_in_names_become_underscores() {
        let modules = list_modules(&["src/v1.0/api.v2.h"]);
        assert!(modules.contains(&("demo.v1_0.api_v2".to_owned(), false)));
    }

    /// A file in `tests` is a test file if its name has a test pattern or the name of a module.
    #[test]
    fn test_files_have_a_test_pattern_or_a_module_name() {
        let layout = discover_cpp_layout(
            &create_settings("[cpp]\npackage = \"demo\"\n"),
            create_files(&[
                "src/a.h",
                "src/b.h",
                "src/c.h",
                "src/d.h",
                "src/e.h",
                "tests/test_a.cc",
                "tests/b_test.cc",
                "tests/c_tests.cc",
                "tests/d.test.cc",
                "tests/e.cc",
                "tests/helper.cc",
                "tests/fixtures.h",
                "tests/io/test_a.cc",
            ]),
        )
        .unwrap();
        let paths: Vec<&str> = layout
            .test_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "tests/b_test.cc",
                "tests/c_tests.cc",
                "tests/d.test.cc",
                "tests/e.cc",
                "tests/io/test_a.cc",
                "tests/test_a.cc",
            ]
        );
        assert_eq!(
            layout.test_layout,
            TestLayout::Mirrored {
                test_root: "tests".to_owned()
            }
        );
        let module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.b")
            .unwrap();
        assert_eq!(module.test_file_name, "b_test.cc");
    }

    /// A test file in the directory of the module is preferred to one in another directory.
    #[test]
    fn a_test_file_prefers_the_directory_of_its_module() {
        let layout = discover_cpp_layout(
            &create_settings("[cpp]\npackage = \"demo\"\n"),
            create_files(&["src/io/a.h", "tests/test_a.cc", "tests/io/test_a.cc"]),
        )
        .unwrap();
        let module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.io.a")
            .unwrap();
        assert_eq!(module.package_directory, "io");
    }

    /// The `test-root` setting and the directory names `test` and `unittests` select the
    /// test root, and `tests` is the default.
    #[test]
    fn the_test_root_is_selected_from_the_settings_or_the_directory_names() {
        let test_root = |settings: &str, paths: &[&str]| {
            let layout =
                discover_cpp_layout(&create_settings(settings), create_files(paths)).unwrap();
            layout.test_layout
        };
        let mirrored = |name: &str| TestLayout::Mirrored {
            test_root: name.to_owned(),
        };
        assert_eq!(
            test_root("[cpp]\n", &["src/a.h", "test/test_a.cc"]),
            mirrored("test")
        );
        assert_eq!(
            test_root("[cpp]\n", &["src/a.h", "unittests/test_a.cc"]),
            mirrored("unittests")
        );
        assert_eq!(test_root("[cpp]\n", &["src/a.h"]), mirrored("tests"));
        assert_eq!(
            test_root("[cpp]\ntest-root = \"spec/\"\n", &["src/a.h", "spec/a.cc"]),
            mirrored("spec")
        );
    }

    /// A project without source files outside the test root has no layout.
    #[test]
    fn a_project_without_source_files_is_an_error() {
        let result = discover_cpp_layout(&create_settings("[cpp]\n"), create_files(&[]));
        assert!(matches!(result, Err(LayoutError::NoSourceFiles { .. })));
    }

    /// The package name comes from the project name when the `package` setting is missing,
    /// and is `project` when the project has no name.
    #[test]
    fn the_package_name_has_a_fallback() {
        let mut settings = create_settings("[cpp]\n");
        let layout = discover_cpp_layout(&settings, create_files(&["a.h"])).unwrap();
        assert_eq!(layout.package, "project");
        settings.project_name = Some("my-lib".to_owned());
        let layout = discover_cpp_layout(&settings, create_files(&["a.h"])).unwrap();
        assert_eq!(layout.package, "my_lib");
    }

    /// A module without a header uses the first implementation file, and the expected test
    /// file has the extension of that file.
    #[test]
    fn a_module_without_a_header_uses_an_implementation_file() {
        let layout = discover_cpp_layout(
            &create_settings("[cpp]\npackage = \"demo\"\n"),
            create_files(&["src/b.cpp", "src/b.cxx", "src/main.hpp.in"]),
        )
        .unwrap();
        let module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.b")
            .unwrap();
        assert_eq!(module.file.path, "src/b.cpp");
        assert_eq!(module.test_file_name, "test_b.cpp");
        let other = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.main_hpp")
            .unwrap();
        assert_eq!(other.test_file_name, "test_main.hpp.cc");
    }

    /// A test file in the test root maps to the module with the same stem.
    #[test]
    fn a_test_file_maps_to_its_module() {
        let layout = discover_cpp_layout(
            &create_settings("[cpp]\npackage = \"demo\"\n"),
            create_files(&["src/a.h", "tests/test_a.cc"]),
        )
        .unwrap();
        let modules = layout.find_source_module(0);
        assert_eq!(modules.len(), 1);
        assert_eq!(layout.source_modules[modules[0]].module_path, "demo.a");
    }
}
