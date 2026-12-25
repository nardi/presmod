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
