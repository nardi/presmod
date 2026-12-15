//! Contains `discover_python_layout`, which finds the top-level package, its modules and
//! its test files from the paths of the Python files.
//!
//! A package is a directory with an `__init__.py` file, so the layout depends only on file
//! paths. This keeps the layout independent of the file content, so the cache can decide
//! from the file metadata alone whether to read a file.

use std::collections::{BTreeMap, HashSet};

use crate::language::Language;
use crate::layout::{
    LayoutError, ProjectFile, ProjectLayout, SourceModuleFile, TestLayout, join_path, split_path,
    strip_directory,
};
use crate::settings::Settings;

/// The name of the directory that contains the package in a `src` layout.
const SOURCE_DIRECTORY: &str = "src";

/// The extensions of the module files, which are the source modules of a package.
const MODULE_EXTENSIONS: [&str; 2] = ["py", "pyx"];

/// The extensions of the companion files, which declare or stub the module with the same
/// name: `.pxd` declaration files and `.pyi` stub files.
const COMPANION_EXTENSIONS: [&str; 2] = ["pxd", "pyi"];

/// Returns the stem of a Python source file name, or `None` for a name without a source
/// extension.
fn source_stem(file_name: &str) -> Option<&str> {
    MODULE_EXTENSIONS
        .iter()
        .chain(COMPANION_EXTENSIONS.iter())
        .find_map(|extension| file_name.strip_suffix(&format!(".{extension}")))
}

/// Returns whether a file name is the file of a source module, a `.py` or `.pyx` file.
fn is_module_file_name(file_name: &str) -> bool {
    MODULE_EXTENSIONS
        .iter()
        .any(|extension| file_name.ends_with(&format!(".{extension}")))
}

/// Returns whether a file name is a package marker: an `__init__.py`, `__init__.pyx` or
/// `__init__.pxd` file. An `__init__.pyi` stub is not a package marker.
fn is_package_marker(file_name: &str) -> bool {
    source_stem(file_name) == Some("__init__")
        && !file_name.ends_with(".pyi")
        && (is_module_file_name(file_name) || file_name.ends_with(".pxd"))
}

/// Returns the test file name for a source module file name.
///
/// The name is `test_` followed by the module name without leading underscores. A `.pyx`
/// module has the same test file as the `.py` module with the same name. For a name with
/// two leading and two trailing underscores, such as `__init__.py`, the trailing
/// underscores are removed as well.
pub fn create_test_file_name(file_name: &str) -> String {
    let stem = source_stem(file_name).unwrap_or(file_name);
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
    let has_package_marker = |directory: &str| {
        has_file(&format!("{directory}/__init__.py"))
            || has_file(&format!("{directory}/__init__.pxd"))
    };
    let find_directory = |package: &str| {
        let with_source = format!("{SOURCE_DIRECTORY}/{package}");
        if has_package_marker(&with_source) {
            Some(with_source)
        } else if has_package_marker(package) {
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
            (is_package_marker(name) && !directory.is_empty() && !directory.contains('/'))
                .then_some(directory)
        });
        if let (Some(package), None) = (packages.next(), packages.next()) {
            return Ok((package.to_owned(), join_path(parent, package)));
        }
    }
    Err(LayoutError::PackageNotFound)
}

/// Finds the package, the source modules and the test files in the Python files.
pub fn discover_python_layout(
    settings: &Settings,
    files: Vec<ProjectFile>,
) -> Result<ProjectLayout, LayoutError> {
    let (package, package_root) = find_package_root(settings, &files)?;
    let package_directories: Vec<&str> = files
        .iter()
        .filter_map(|file| {
            let relative = strip_directory(&file.path, &package_root)?;
            let (directory, name) = split_path(relative);
            is_package_marker(name).then_some(directory)
        })
        .collect();
    let mut sibling_tests = Vec::new();
    let mut other_tests = Vec::new();
    // The files of each module, keyed by its directory and stem. The first module file
    // becomes the file of the source module, and the other files with the same stem,
    // such as a `.pxd` or `.pyi` companion, are attached to it.
    let mut module_files: BTreeMap<(String, String), Vec<&ProjectFile>> = BTreeMap::new();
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
        } else if name != "conftest.py"
            && let Some(stem) = source_stem(name)
        {
            module_files
                .entry((directory.to_owned(), stem.to_owned()))
                .or_default()
                .push(file);
        }
    }
    let mut source_modules = Vec::new();
    for ((directory, _stem), group) in module_files {
        // A `.py` file is the module file when both a `.py` and a `.pyx` file exist.
        let primary_index = group
            .iter()
            .position(|file| split_path(&file.path).1.ends_with(".py"))
            .or_else(|| {
                group
                    .iter()
                    .position(|file| split_path(&file.path).1.ends_with(".pyx"))
            })
            .unwrap_or(0);
        let primary = group[primary_index];
        let companions: Vec<ProjectFile> = group
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != primary_index)
            .map(|(_, file)| (*file).clone())
            .collect();
        source_modules.push(create_source_module(
            &package,
            &directory,
            split_path(&primary.path).1,
            (*primary).clone(),
            companions,
        ));
    }
    source_modules.sort_by(|first, second| first.file.path.cmp(&second.file.path));
    let test_names: HashSet<(String, String)> = source_modules
        .iter()
        .map(|module| {
            (
                module.package_directory.clone(),
                module.test_file_name.clone(),
            )
        })
        .collect();
    let test_root = match &settings.test_root {
        Some(root) => Some(root.clone()),
        None => detect_test_root(&other_tests, &test_names),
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
    Ok(ProjectLayout::new(
        Language::Python,
        package,
        package_root,
        test_layout,
        source_modules,
        test_files,
    ))
}

/// Creates the record for a source module from its location in the package, with the
/// `.pxd` and `.pyi` companions of the module.
fn create_source_module(
    package: &str,
    directory: &str,
    name: &str,
    file: ProjectFile,
    companions: Vec<ProjectFile>,
) -> SourceModuleFile {
    let stem = source_stem(name).unwrap_or(name);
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
        companions,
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
    test_names: &HashSet<(String, String)>,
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
            if test_names.contains(&key) {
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
    //! Shows how the package, the test layout, and the modules are found in project files.
    use super::{create_test_file_name, discover_python_layout};
    use std::path::PathBuf;

    use crate::language::Language;
    use crate::layout::{
        LayoutError, ProjectFile, ProjectLayout, TestFileLookup, TestLayout, walk_project_files,
    };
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
        discover_python_layout(&settings, files(paths))
    }

    /// `create_test_file_name` drops the leading underscores of a module file name.
    #[test]
    fn test_file_names_drop_leading_underscores() {
        assert_eq!(create_test_file_name("tokens.py"), "test_tokens.py");
        assert_eq!(create_test_file_name("_tokens.py"), "test_tokens.py");
        assert_eq!(create_test_file_name("__init__.py"), "test_init.py");
        assert_eq!(create_test_file_name("__main__.py"), "test_main.py");
        assert_eq!(create_test_file_name("____.py"), "test_.py");
    }

    /// The mirrored layout finds the test file for each source module under the test root.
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

    /// A `.pyx` file is a source module with a `.py` test file, and `.pxd` and `.pyi`
    /// files are companions of the module with the same name.
    #[test]
    fn cython_files_form_one_logical_module() {
        let layout = layout(
            "[project]\nname = \"cydemo\"\n",
            &[
                "src/cydemo/__init__.py",
                "src/cydemo/__init__.pxd",
                "src/cydemo/_native.pyx",
                "src/cydemo/_native.pxd",
                "src/cydemo/_native.pyi",
                "src/cydemo/tokens.py",
                "tests/test_native.py",
                "tests/test_tokens.py",
            ],
        )
        .unwrap();
        let paths: Vec<&str> = layout
            .source_modules
            .iter()
            .map(|module| module.module_path.as_str())
            .collect();
        assert_eq!(paths, ["cydemo", "cydemo._native", "cydemo.tokens"]);
        let native = layout.find_module("cydemo._native").unwrap();
        let module = &layout.source_modules[native];
        assert_eq!(module.file.path, "src/cydemo/_native.pyx");
        let companions: Vec<&str> = module
            .companions
            .iter()
            .map(|companion| companion.path.as_str())
            .collect();
        assert_eq!(
            companions,
            ["src/cydemo/_native.pxd", "src/cydemo/_native.pyi"]
        );
        assert_eq!(module.test_file_name, "test_native.py");
        let test_file = layout.find_test_file_path("tests/test_native.py").unwrap();
        assert_eq!(
            layout.find_test_file(native),
            TestFileLookup::Found(test_file)
        );
        assert_eq!(layout.find_source_module(test_file), [native]);
        // The `__init__.pxd` file is a companion of the package, not a module of its own.
        let package = layout.find_module("cydemo").unwrap();
        assert_eq!(
            layout.source_modules[package].companions[0].path,
            "src/cydemo/__init__.pxd"
        );
    }

    /// A package with only an `__init__.pxd` file is found as well.
    #[test]
    fn a_pxd_init_file_marks_a_package() {
        let layout = layout(
            "[tool.presmod]\npackage = \"cydemo\"\n",
            &["src/cydemo/__init__.pxd", "src/cydemo/_native.pyx"],
        )
        .unwrap();
        assert_eq!(layout.package_root, "src/cydemo");
        let native = layout.find_module("cydemo._native").unwrap();
        assert_eq!(
            layout.source_modules[native].file.path,
            "src/cydemo/_native.pyx"
        );
    }

    /// The sibling layout finds test files next to the source modules and needs no test root.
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

    /// Without a configured name, a single package is found, and two packages cause `PackageNotFound`.
    #[test]
    fn a_single_package_is_found_without_a_name() {
        let layout = layout("", &["src/only/__init__.py", "src/only/a.py"]).unwrap();
        assert_eq!(layout.package, "only");
        let layout = super::tests::layout("", &["only/__init__.py", "other/__init__.py"]);
        assert_eq!(layout.unwrap_err(), LayoutError::PackageNotFound);
        let layout = super::tests::layout("", &["root/__init__.py"]).unwrap();
        assert_eq!(layout.package_root, "root");
    }

    /// A configured package without an `__init__.py` file is an error.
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

    /// A configured test root replaces the detected test root.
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

    /// When two test roots match equally well, the shorter test root is used.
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

    /// Targets resolve to modules from module paths and file paths, and invalid targets are errors.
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
        let layout =
            discover_python_layout(&settings, walk_project_files(root, Language::Python)).unwrap();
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
    }
}
