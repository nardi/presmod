//! Contains `discover_typescript_layout`, which finds the modules and the test files of a
//! JavaScript/TypeScript project from the paths of its files.
//!
//! Each source file is a module, and each directory is a package. The `index` file of a
//! directory is its package module. A directory without an `index` file gets a virtual
//! module so that every module has a parent. The layout depends only on the file paths.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::language::{Language, normalize_script_name, strip_script_extension};
use crate::layout::{
    LayoutError, ProjectFile, ProjectLayout, SourceModuleFile, TestLayout, join_path, split_path,
    strip_directory,
};
use crate::settings::Settings;

/// The directory names that can contain mirrored tests, in the order in which the layout
/// tries them.
const TEST_ROOT_NAMES: [&str; 2] = ["test", "tests"];

/// The directory that contains tests next to the modules.
pub const TEST_DIRECTORY_NAME: &str = "__tests__";

/// The suffixes of a file stem that mark a test file.
const TEST_SUFFIXES: [&str; 2] = [".test", ".spec"];

/// Returns the package name for a project name, without the npm scope.
pub fn normalize_package_name(name: &str) -> String {
    let unscoped = name.rsplit('/').next().unwrap_or(name);
    normalize_script_name(unscoped)
}

/// Returns the matcher for the files that are never modules, such as build output.
fn create_exclude_matcher() -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for pattern in Language::TypeScript.default_lint_excludes() {
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .expect("The default patterns are valid.");
        builder.add(glob);
    }
    builder.build().expect("The default patterns are valid.")
}

/// Returns the stem of a file name and whether the stem has a test suffix, which the
/// returned stem does not contain.
fn read_stem(name: &str) -> (&str, bool) {
    let stem = strip_script_extension(name).unwrap_or(name);
    TEST_SUFFIXES
        .iter()
        .find_map(|suffix| stem.strip_suffix(suffix))
        .map_or((stem, false), |target| (target, true))
}

/// Returns the position of the extension of `path` in the list of source extensions,
/// which is the order in which the files with the same stem take the module path.
fn read_extension_priority(path: &str) -> usize {
    Language::TypeScript
        .source_extensions()
        .iter()
        .position(|extension| path.rsplit('.').next() == Some(extension))
        .unwrap_or(usize::MAX)
}

/// Returns the module path for a directory and a stem below the package.
fn create_module_path(package: &str, directory: &str, stem: Option<&str>) -> String {
    let mut module_path = package.to_owned();
    let components = directory.split('/').filter(|part| !part.is_empty());
    for component in components.chain(stem) {
        module_path.push('.');
        module_path.push_str(&normalize_script_name(component));
    }
    module_path
}

/// Selects the test root: the setting, or the first conventional directory that contains
/// a file.
fn select_test_root(settings: &Settings, files: &[&ProjectFile]) -> Option<String> {
    if let Some(test_root) = &settings.test_root {
        return Some(test_root.trim_matches('/').to_owned()).filter(|root| !root.is_empty());
    }
    TEST_ROOT_NAMES
        .iter()
        .find(|name| {
            files
                .iter()
                .any(|file| strip_directory(&file.path, name).is_some())
        })
        .map(|name| (*name).to_owned())
}

/// Returns the name of the test file of a module, relative to the directory of the module
/// in the source or test tree.
///
/// The function tries the test file next to the module, then the directory `__tests__`,
/// then the test root. Without a test file, the result is the expected name.
fn find_test_name(
    paths: &HashSet<&str>,
    package_root: &str,
    test_root: Option<&str>,
    directory: &str,
    stem: &str,
    extension: &str,
) -> String {
    let source_directory = join_path(package_root, directory);
    let extensions =
        std::iter::once(extension).chain(Language::TypeScript.source_extensions().iter().copied());
    let names: Vec<String> = extensions
        .flat_map(|extension| {
            TEST_SUFFIXES
                .iter()
                .map(move |suffix| format!("{stem}{suffix}.{extension}"))
        })
        .collect();
    let nested = names
        .iter()
        .map(|name| join_path(TEST_DIRECTORY_NAME, name))
        .chain(std::iter::once(join_path(
            TEST_DIRECTORY_NAME,
            &format!("{stem}.{extension}"),
        )));
    let mirrored_directory = test_root.map(|root| join_path(root, directory));
    let found = names
        .iter()
        .cloned()
        .chain(nested)
        .find(|name| paths.contains(join_path(&source_directory, name).as_str()))
        .or_else(|| {
            let mirrored = mirrored_directory?;
            names
                .iter()
                .find(|name| paths.contains(join_path(&mirrored, name).as_str()))
                .cloned()
        });
    found.unwrap_or_else(|| format!("{stem}.test.{extension}"))
}

/// Finds the modules and the test files in the JavaScript/TypeScript files of a project.
///
/// The package name is the `package` setting or the project name. The source files are in
/// `src` if it contains a source file, and in the project root otherwise. A test file has
/// the suffix `.test` or `.spec`, or is in a `__tests__` directory. The files that
/// `Language::default_lint_excludes` lists are not part of the layout.
pub fn discover_typescript_layout(
    settings: &Settings,
    files: Vec<ProjectFile>,
) -> Result<ProjectLayout, LayoutError> {
    let package = normalize_package_name(
        settings
            .package
            .as_deref()
            .or(settings.project_name.as_deref())
            .unwrap_or("project"),
    );
    let excluded = create_exclude_matcher();
    let files: Vec<&ProjectFile> = files
        .iter()
        .filter(|file| !excluded.is_match(&file.path))
        .collect();
    let test_root = select_test_root(settings, &files);
    let is_test = |path: &str| {
        let (directory, name) = split_path(path);
        read_stem(name).1
            || directory.split('/').any(|part| part == TEST_DIRECTORY_NAME)
            || test_root
                .as_deref()
                .is_some_and(|root| strip_directory(path, root).is_some())
    };
    let package_root = if files
        .iter()
        .any(|file| strip_directory(&file.path, "src").is_some() && !is_test(&file.path))
    {
        "src"
    } else {
        ""
    };
    // The files with the same directory and stem, in the order of their priority.
    let mut groups: BTreeMap<(&str, &str), Vec<&ProjectFile>> = BTreeMap::new();
    for file in &files {
        if is_test(&file.path) {
            continue;
        }
        let Some(relative) = strip_directory(&file.path, package_root) else {
            continue;
        };
        let (directory, name) = split_path(relative);
        groups
            .entry((directory, read_stem(name).0))
            .or_default()
            .push(file);
    }
    if groups.is_empty() {
        return Err(LayoutError::NoSourceFiles {
            language: Language::TypeScript,
        });
    }
    let mut directories = BTreeSet::from([""]);
    for (directory, _) in groups.keys() {
        let mut directory = *directory;
        while !directory.is_empty() {
            directories.insert(directory);
            directory = split_path(directory).0;
        }
    }
    let paths: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let mut module_paths = HashSet::new();
    let mut source_modules = Vec::new();
    // An `index` file comes after the other files, so a file such as `parser.ts` keeps the
    // module path when `parser/index.ts` exists.
    let mut ordered: Vec<_> = groups.into_iter().collect();
    ordered.sort_by_key(|((_, stem), _)| *stem == "index");
    for ((directory, stem), mut group) in ordered {
        group.sort_by_key(|file| read_extension_priority(&file.path));
        for file in group {
            let extension = file.path.rsplit('.').next().unwrap_or_default();
            let is_index = stem == "index";
            let mut module_path =
                create_module_path(&package, directory, (!is_index).then_some(stem));
            if module_paths.contains(&module_path) {
                let suffixed = if is_index {
                    format!("index_{extension}")
                } else {
                    format!("{stem}_{extension}")
                };
                module_path = create_module_path(&package, directory, Some(&suffixed));
            }
            module_paths.insert(module_path.clone());
            let child = join_path(directory, stem);
            source_modules.push(SourceModuleFile {
                file: (*file).clone(),
                companions: Vec::new(),
                module_path,
                package_directory: directory.to_owned(),
                test_file_name: find_test_name(
                    &paths,
                    package_root,
                    test_root.as_deref(),
                    directory,
                    stem,
                    extension,
                ),
                is_package: is_index || directories.contains(child.as_str()),
            });
        }
    }
    for directory in &directories {
        let module_path = create_module_path(&package, directory, None);
        if module_paths.insert(module_path.clone()) {
            source_modules.push(SourceModuleFile {
                file: ProjectFile {
                    path: format!("{}/", module_path.replace('.', "/")),
                    size: 0,
                    modified: 0,
                },
                companions: Vec::new(),
                module_path,
                package_directory: (*directory).to_owned(),
                test_file_name: String::new(),
                is_package: true,
            });
        }
    }
    source_modules.sort_by(|first, second| first.file.path.cmp(&second.file.path));
    let stems: BTreeSet<&str> = source_modules
        .iter()
        .filter(|module| !module.file.path.ends_with('/'))
        .map(|module| read_stem(split_path(&module.file.path).1).0)
        .collect();
    // A helper file among the tests is not a test file.
    let mut test_files: Vec<ProjectFile> = files
        .iter()
        .filter(|file| {
            let (stem, has_suffix) = read_stem(split_path(&file.path).1);
            is_test(&file.path)
                && (has_suffix || stems.contains(stem))
                && (strip_directory(&file.path, package_root).is_some()
                    || test_root
                        .as_deref()
                        .is_some_and(|root| strip_directory(&file.path, root).is_some()))
        })
        .map(|file| (*file).clone())
        .collect();
    test_files.sort_by(|first, second| first.path.cmp(&second.path));
    let test_layout = match test_root {
        Some(test_root) => TestLayout::Mirrored { test_root },
        None => TestLayout::Sibling,
    };
    Ok(ProjectLayout::new(
        Language::TypeScript,
        package,
        package_root.to_owned(),
        test_layout,
        source_modules,
        test_files,
    ))
}

#[cfg(test)]
mod tests {
    //! Tests for the module tree that `discover_typescript_layout` finds.

    use super::{TEST_DIRECTORY_NAME, discover_typescript_layout, normalize_package_name};
    use crate::language::Language;
    use crate::layout::{LayoutError, ProjectFile, ProjectLayout, TestLayout};
    use crate::settings::{Settings, parse_language_settings};
    use std::path::PathBuf;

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
        parse_language_settings(Language::TypeScript, PathBuf::from("."), text).unwrap()
    }

    /// Returns the layout of the project with the paths `paths` and the package `demo`.
    fn discover(paths: &[&str]) -> ProjectLayout {
        discover_typescript_layout(
            &create_settings("[typescript]\npackage = \"demo\"\n"),
            create_files(paths),
        )
        .unwrap()
    }

    /// Returns the module paths in the layout, sorted.
    fn list_module_paths(layout: &ProjectLayout) -> Vec<&str> {
        let mut paths: Vec<&str> = layout
            .source_modules
            .iter()
            .map(|module| module.module_path.as_str())
            .collect();
        paths.sort_unstable();
        paths
    }

    /// The `__tests__` directory name is the directory for tests next to the modules.
    #[test]
    fn the_dunder_tests_directory_name_is_tests() {
        assert_eq!(TEST_DIRECTORY_NAME, "__tests__");
    }

    /// A package name drops the npm scope and replaces `.` with `_`, as `normalize_package_name` does.
    #[test]
    fn package_names_drop_the_scope_and_the_dots() {
        assert_eq!(normalize_package_name("@acme/tool.core"), "tool_core");
        assert_eq!(normalize_package_name("web-ui"), "web-ui");
    }

    /// The package setting names the package, and the project is `project` without a name.
    #[test]
    fn the_package_setting_names_the_package() {
        let layout = discover_typescript_layout(
            &create_settings("[typescript]\npackage = \"@acme/tool.core\"\n"),
            create_files(&["src/a.ts"]),
        )
        .unwrap();
        assert_eq!(layout.package, "tool_core");
        let layout = discover_typescript_layout(
            &create_settings("[typescript]\n"),
            create_files(&["src/a.ts"]),
        )
        .unwrap();
        assert_eq!(layout.package, "project");
    }

    /// The source files are in `src` when the directory has a source file, and in the root otherwise.
    #[test]
    fn the_source_directory_is_src_when_it_has_a_source_file() {
        let layout = discover(&["src/a.ts", "b.ts"]);
        assert_eq!(layout.package_root, "src");
        assert_eq!(list_module_paths(&layout), ["demo", "demo.a"]);
        let layout = discover(&["lib/a.ts"]);
        assert_eq!(layout.package_root, "");
        assert_eq!(
            list_module_paths(&layout),
            ["demo", "demo.lib", "demo.lib.a"]
        );
    }

    /// Build output, declaration files and configuration files are not modules.
    #[test]
    fn excluded_files_are_not_modules() {
        let layout = discover(&[
            "dist/a.js",
            "node_modules/x/index.js",
            "types.d.ts",
            "vite.config.ts",
            "a.ts",
        ]);
        assert_eq!(list_module_paths(&layout), ["demo", "demo.a"]);
    }

    /// An `index` file is the package module of its directory, and the root `index` is the package.
    #[test]
    fn an_index_file_is_the_package_module() {
        let layout = discover(&["src/index.ts", "src/util/index.js", "src/util/helper.ts"]);
        let is_package = |path: &str| {
            layout
                .source_modules
                .iter()
                .find(|module| module.module_path == path)
                .unwrap()
                .is_package
        };
        assert!(is_package("demo"));
        assert!(is_package("demo.util"));
        assert!(!is_package("demo.util.helper"));
    }

    /// A file keeps its module path when an `index` file of the same name is in a directory.
    #[test]
    fn a_file_keeps_its_path_before_an_index_of_the_same_name() {
        let layout = discover(&["src/parser.ts", "src/parser/index.ts"]);
        let file_of = |path: &str| {
            layout
                .source_modules
                .iter()
                .find(|module| module.module_path == path)
                .map(|module| module.file.path.clone())
        };
        assert_eq!(file_of("demo.parser").as_deref(), Some("src/parser.ts"));
        assert_eq!(
            file_of("demo.parser.index_ts").as_deref(),
            Some("src/parser/index.ts")
        );
    }

    /// Files with the same stem take the module path in the order of their extensions.
    #[test]
    fn files_with_the_same_stem_take_the_extension_order() {
        let layout = discover(&["src/a.js", "src/a.ts"]);
        assert_eq!(list_module_paths(&layout), ["demo", "demo.a", "demo.a_js"]);
        let module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.a")
            .unwrap();
        assert_eq!(module.file.path, "src/a.ts");
    }

    /// A dot in a file name becomes an underscore in the module path.
    #[test]
    fn a_dotted_file_name_becomes_an_underscored_module_name() {
        let layout = discover(&["src/a.utils.ts"]);
        assert_eq!(list_module_paths(&layout), ["demo", "demo.a_utils"]);
    }

    /// A directory without an `index` file is a virtual module with a trailing `/` in its path.
    #[test]
    fn a_directory_without_an_index_is_a_virtual_module() {
        let layout = discover(&["src/util/helper.ts"]);
        let util = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.util")
            .unwrap();
        assert_eq!(util.file.path, "demo/util/");
        assert!(util.is_package);
        assert!(util.test_file_name.is_empty());
        assert_eq!(util.package_directory, "util");
        assert!(
            layout
                .source_modules
                .iter()
                .any(|module| module.module_path == "demo" && module.file.path == "demo/")
        );
    }

    /// A `.test` file next to its module is the test file of the module.
    #[test]
    fn a_test_file_next_to_a_module_is_its_sibling_test() {
        let layout = discover(&["src/a.ts", "src/a.test.ts"]);
        assert!(matches!(layout.test_layout, TestLayout::Sibling));
        let paths: Vec<&str> = layout
            .test_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(paths, ["src/a.test.ts"]);
        let module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.a")
            .unwrap();
        assert_eq!(module.test_file_name, "a.test.ts");
    }

    /// A `.spec` file is a test file, and it names the test file of its module.
    #[test]
    fn a_spec_file_is_a_test_file() {
        let layout = discover(&["src/a.ts", "src/a.spec.ts"]);
        assert_eq!(layout.test_files.len(), 1);
        let module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.a")
            .unwrap();
        assert_eq!(module.test_file_name, "a.spec.ts");
    }

    /// A test file in a `__tests__` directory has its path relative to the module directory.
    #[test]
    fn a_test_in_a_dunder_tests_directory_is_named_relative_to_its_module() {
        let layout = discover(&[
            "src/a.ts",
            "src/__tests__/a.ts",
            "src/__tests__/b.test.ts",
            "src/b.ts",
        ]);
        let file_names: Vec<&str> = layout
            .test_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            file_names,
            ["src/__tests__/a.ts", "src/__tests__/b.test.ts"]
        );
        let name_of = |path: &str| {
            layout
                .source_modules
                .iter()
                .find(|module| module.module_path == path)
                .unwrap()
                .test_file_name
                .clone()
        };
        assert_eq!(name_of("demo.a"), "__tests__/a.ts");
        assert_eq!(name_of("demo.b"), "__tests__/b.test.ts");
    }

    /// A file in a `__tests__` directory without a module of the same name is not a test file.
    #[test]
    fn a_helper_in_a_dunder_tests_directory_is_not_a_test_file() {
        let layout = discover(&["src/a.ts", "src/__tests__/helper.ts"]);
        assert!(layout.test_files.is_empty());
    }

    /// A test file that has a `.test` suffix is a test file without a module of the same name.
    #[test]
    fn a_test_file_without_a_module_is_still_a_test_file() {
        let layout = discover(&["src/a.ts", "src/orphan.test.ts"]);
        let paths: Vec<&str> = layout
            .test_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(paths, ["src/orphan.test.ts"]);
    }

    /// A `test` directory mirrors the source tree, and a test file has its name relative to the mirror.
    #[test]
    fn a_test_root_mirrors_the_source_tree() {
        let layout = discover(&["lib/a.ts", "tests/lib/a.test.ts"]);
        assert!(matches!(
            &layout.test_layout,
            TestLayout::Mirrored { test_root } if test_root == "tests"
        ));
        let module = layout
            .source_modules
            .iter()
            .find(|module| module.module_path == "demo.lib.a")
            .unwrap();
        assert_eq!(module.test_file_name, "a.test.ts");
    }

    /// The test root setting replaces the conventional test root directories.
    #[test]
    fn the_test_root_setting_selects_the_test_root() {
        let layout = discover_typescript_layout(
            &create_settings("[typescript]\npackage = \"demo\"\ntest-root = \"/spec/\"\n"),
            create_files(&["lib/a.ts", "spec/a.test.ts"]),
        )
        .unwrap();
        assert!(matches!(
            &layout.test_layout,
            TestLayout::Mirrored { test_root } if test_root == "spec"
        ));
        assert_eq!(layout.test_files.len(), 1);
    }

    /// A test file outside the package root is a test file when it is in the test root.
    #[test]
    fn a_test_file_outside_the_package_root_is_in_the_test_root() {
        let layout = discover(&["src/a.ts", "tests/a.ts"]);
        let paths: Vec<&str> = layout
            .test_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(layout.package_root, "src");
        assert_eq!(paths, ["tests/a.ts"]);
    }

    /// A file in the test root with the name of a module is a test file without a suffix.
    #[test]
    fn a_file_in_the_test_root_with_a_module_name_is_a_test_file() {
        let layout = discover(&["lib/a.ts", "test/a.ts"]);
        let paths: Vec<&str> = layout
            .test_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(paths, ["test/a.ts"]);
    }

    /// A project without a source file in the language is an error.
    #[test]
    fn a_project_without_a_source_file_is_an_error() {
        let settings = create_settings("[typescript]\npackage = \"demo\"\n");
        assert!(matches!(
            discover_typescript_layout(&settings, Vec::new()),
            Err(LayoutError::NoSourceFiles {
                language: Language::TypeScript
            })
        ));
        assert!(matches!(
            discover_typescript_layout(&settings, create_files(&["src/a.test.ts"])),
            Err(LayoutError::NoSourceFiles { .. })
        ));
    }
}
