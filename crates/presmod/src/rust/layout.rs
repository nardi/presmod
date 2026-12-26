//! Contains `discover_rust_layout`, which finds the crate, its modules and its test
//! files from the paths of the Rust files, and `find_external_test_files`, which finds
//! the files that are not modules because they contain the tests of another file.
//!
//! The module tree comes from the file names, as the `mod` declarations do for a crate
//! without `#[path]` attributes. This keeps the layout independent of the file content,
//! so the cache can decide from the file metadata alone whether to read a file. A file
//! that no `mod` declaration reaches is still a module, and the rules for modules
//! apply to it. The only declaration that changes the layout is `#[cfg(test)] mod tests;`,
//! which the summaries contain.

use std::collections::BTreeSet;
use std::path::Path;

use crate::language::Language;
use crate::layout::{
    ExternalTestFile, LayoutError, ProjectFile, ProjectLayout, SourceModuleFile, join_path,
    normalize_path, path_to_string, split_path, strip_directory,
};
use crate::settings::Settings;
use crate::summaries::{FileSummary, TestModule};
use crate::workspaces::normalize_crate_name;

/// The name of the library file of a crate without a `path` in its `[lib]` table.
const DEFAULT_LIBRARY_PATH: &str = "src/lib.rs";

/// A crate that has a library file.
struct CrateCandidate {
    /// The crate name, with underscores in place of hyphens.
    name: String,
    /// The library file, relative to the project root.
    library_path: String,
}

/// Returns the crates in the project, which are the crate with the file in the
/// `library_path` setting and the directories that contain `src/lib.rs`.
fn find_crate_candidates(settings: &Settings, files: &[ProjectFile]) -> Vec<CrateCandidate> {
    let crate_directory = settings.crate_directory.as_str();
    let default_path = join_path(crate_directory, DEFAULT_LIBRARY_PATH);
    let project_library = settings.library_path.as_ref().unwrap_or(&default_path);
    files
        .iter()
        .filter_map(|file| {
            let name = if file.path == *project_library {
                settings.project_name.as_deref().unwrap_or("crate")
            } else if file.path == default_path {
                // The `[lib]` table selects another file for the library.
                return None;
            } else {
                let directory = file.path.strip_suffix(DEFAULT_LIBRARY_PATH)?;
                split_path(directory.strip_suffix('/')?).1
            };
            Some(CrateCandidate {
                name: normalize_crate_name(name),
                library_path: file.path.clone(),
            })
        })
        .collect()
}

/// Selects the crate for the project.
fn select_crate(
    settings: &Settings,
    mut candidates: Vec<CrateCandidate>,
) -> Result<CrateCandidate, LayoutError> {
    if let Some(package) = &settings.package {
        let name = normalize_crate_name(package);
        return candidates
            .into_iter()
            .find(|candidate| candidate.name == name)
            .ok_or_else(|| LayoutError::ConfiguredCrateNotFound {
                package: package.clone(),
            });
    }
    if let Some(project_name) = &settings.project_name {
        let name = normalize_crate_name(project_name);
        if let Some(position) = candidates
            .iter()
            .position(|candidate| candidate.name == name)
        {
            return Ok(candidates.swap_remove(position));
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        _ => Err(LayoutError::CrateNotFound),
    }
}

/// Finds the crate and its modules in the Rust files of a project.
///
/// The files `main.rs`, `build.rs` and the files in `bin` are not modules of the library
/// crate. Each module is also its own test file, because the tests are in a module of
/// the same file.
pub fn discover_rust_layout(
    settings: &Settings,
    files: Vec<ProjectFile>,
) -> Result<ProjectLayout, LayoutError> {
    let selected = select_crate(settings, find_crate_candidates(settings, &files))?;
    let library_path = selected.library_path;
    let package_root = split_path(&library_path).0.to_owned();
    // The build script is next to the library when the library is not in `src`.
    let build_script = join_path(&settings.crate_directory, "build.rs");
    let package = selected.name;
    // The files below a directory make the file with the same name a package.
    let directories: BTreeSet<&str> = files
        .iter()
        .filter_map(|file| strip_directory(&file.path, &package_root))
        .map(|relative| split_path(relative).0)
        .collect();
    let mut source_modules = Vec::new();
    for file in &files {
        let Some(relative) = strip_directory(&file.path, &package_root) else {
            continue;
        };
        let (directory, name) = split_path(relative);
        let is_binary = (directory.is_empty() && name == "main.rs")
            || file.path == build_script
            || directory == "bin"
            || directory.starts_with("bin/");
        if is_binary {
            continue;
        }
        source_modules.push(create_rust_module(
            &package,
            &directories,
            directory,
            name,
            file,
            file.path == library_path,
        ));
    }
    source_modules.sort_by(|first, second| first.file.path.cmp(&second.file.path));
    // A file whose parent module does not exist is not part of the crate.
    let module_paths: BTreeSet<String> = source_modules
        .iter()
        .map(|module| module.module_path.clone())
        .collect();
    source_modules.retain(|module| {
        module
            .module_path
            .rsplit_once('.')
            .is_none_or(|(parent, _)| module_paths.contains(parent))
    });
    Ok(ProjectLayout::from_inline_modules(
        Language::Rust,
        package,
        package_root,
        source_modules,
    ))
}

/// Returns the dotted path of the module that `declaring_module` declares with
/// `#[cfg(test)] mod tests;`, or `None` if the file is not a source module.
///
/// A `path` from a `#[path]` attribute is relative to the directory of the declaring file.
fn find_declared_test_module<'l>(
    layout: &'l ProjectLayout,
    declaring_module: &SourceModuleFile,
    path: Option<&str>,
) -> Option<&'l str> {
    let position = match path {
        None => layout.find_module(&format!("{}.tests", declaring_module.module_path)),
        Some(path) => {
            let directory = split_path(&declaring_module.file.path).0;
            let file_path = normalize_path(&Path::new(directory).join(path));
            layout.find_module_file(&path_to_string(&file_path))
        }
    }?;
    Some(&layout.source_modules[position].module_path)
}

/// Returns the files that contain an external `tests` module or a module below it, with
/// `summaries` as the summaries of the source modules in `layout`.
///
/// A `#[path]` attribute can also name the declaring file or the file of a parent module.
/// Such a file stays a source module, so the crate root is never in the result.
pub fn find_external_test_files(
    layout: &ProjectLayout,
    summaries: &[FileSummary],
) -> Vec<ExternalTestFile> {
    let is_in_module = |module_path: &str, parent: &str| {
        module_path
            .strip_prefix(parent)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    let mut external_test_files: Vec<ExternalTestFile> = Vec::new();
    for (module, summary) in layout.source_modules.iter().zip(summaries) {
        let TestModule::External { path } = &summary.test_module else {
            continue;
        };
        let test_module = find_declared_test_module(layout, module, path.as_deref())
            .filter(|test_module| !is_in_module(&module.module_path, test_module));
        external_test_files.extend(
            layout
                .source_modules
                .iter()
                .filter(|candidate| {
                    test_module.is_some_and(|parent| is_in_module(&candidate.module_path, parent))
                })
                .map(|candidate| ExternalTestFile {
                    path: candidate.file.path.clone(),
                    module_path: candidate.module_path.clone(),
                    declaring_file: module.file.path.clone(),
                }),
        );
    }
    external_test_files
}

/// Creates the record for the module in one file.
///
/// The library file, a file `mod.rs` and a file `name.rs` next to a directory `name` are
/// packages, which correspond to an `__init__.py` file.
fn create_rust_module(
    package: &str,
    directories: &BTreeSet<&str>,
    directory: &str,
    name: &str,
    file: &ProjectFile,
    is_root: bool,
) -> SourceModuleFile {
    let stem = name.strip_suffix(".rs").unwrap_or(name);
    let mut module_path = package.to_owned();
    for part in directory.split('/').filter(|part| !part.is_empty()) {
        module_path.push('.');
        module_path.push_str(part);
    }
    let has_directory = directories.contains(join_path(directory, stem).as_str());
    let is_package = is_root || stem == "mod" || has_directory;
    if !is_root && stem != "mod" {
        module_path.push('.');
        module_path.push_str(stem);
    }
    SourceModuleFile {
        file: file.clone(),
        companions: Vec::new(),
        module_path,
        package_directory: directory.to_owned(),
        test_file_name: name.to_owned(),
        is_package,
    }
}

#[cfg(test)]
mod tests {
    //! Tests for the module tree that `discover_rust_layout` finds, and for the test files
    //! that `find_external_test_files` finds.

    use super::{discover_rust_layout, find_external_test_files};
    use crate::layout::LayoutError;
    use crate::layout::ProjectFile;
    use crate::settings::Settings;
    use crate::summaries::{AllItems, CInterface, FileSummary, TestModule};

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

    /// A `path` in the `[lib]` table selects the library file, and the modules are in its
    /// directory.
    ///
    /// The file `src/lib.rs` is then not a library, and `build.rs` is not a module.
    #[test]
    fn the_library_path_selects_the_crate() {
        let settings = crate::settings::parse_language_settings(
            crate::language::Language::Rust,
            std::path::PathBuf::from("."),
            "[package]\nname = \"demo\"\n[lib]\npath = \"./core.rs\"\n",
        )
        .unwrap();
        let files = create_files(&["build.rs", "core.rs", "parse.rs", "src/lib.rs"]);
        let layout = discover_rust_layout(&settings, files).unwrap();
        let modules: Vec<&str> = layout
            .source_modules
            .iter()
            .map(|module| module.module_path.as_str())
            .collect();
        assert_eq!(modules, ["demo", "demo.parse"]);
        assert_eq!(layout.package_root, "");
        assert_eq!(
            discover_rust_layout(&settings, create_files(&["src/lib.rs"])).err(),
            Some(LayoutError::CrateNotFound)
        );
    }

    /// Returns the settings for a project with the name `demo`.
    fn create_settings() -> Settings {
        crate::settings::parse_language_settings(
            crate::language::Language::Rust,
            std::path::PathBuf::from("."),
            "[package]\nname = \"demo-app\"\n",
        )
        .unwrap()
    }

    /// Returns the settings for a project whose `package` setting names `package`.
    fn create_settings_with_package(package: &str) -> Settings {
        crate::settings::parse_language_settings(
            crate::language::Language::Rust,
            std::path::PathBuf::from("."),
            &format!(
                "[package]\nname = \"demo-app\"\n\n[package.metadata.presmod]\npackage = \"{package}\"\n"
            ),
        )
        .unwrap()
    }

    /// Returns the module paths and the package flags in the layout.
    fn list_modules(paths: &[&str]) -> Vec<(String, bool)> {
        let layout = discover_rust_layout(&create_settings(), create_files(paths)).unwrap();
        layout
            .source_modules
            .iter()
            .map(|module| (module.module_path.clone(), module.is_package))
            .collect()
    }

    /// The module tree follows the file names.
    #[test]
    fn modules_follow_the_file_names() {
        let modules = list_modules(&[
            "src/lib.rs",
            "src/main.rs",
            "src/parse.rs",
            "src/parse/tokens.rs",
            "src/syntax/mod.rs",
            "src/syntax/tree.rs",
            "src/bin/tool.rs",
            "src/orphan/inner.rs",
        ]);
        let expected = [
            ("demo_app", true),
            ("demo_app.parse", true),
            ("demo_app.parse.tokens", false),
            ("demo_app.syntax", true),
            ("demo_app.syntax.tree", false),
        ];
        assert_eq!(
            modules,
            expected.map(|(path, flag)| (path.to_owned(), flag))
        );
    }

    /// A crate in a subdirectory takes its name from the directory.
    #[test]
    fn a_workspace_crate_is_found_by_its_library_file() {
        let layout = discover_rust_layout(
            &create_settings(),
            create_files(&["crates/core/src/lib.rs", "crates/core/src/a.rs"]),
        )
        .unwrap();
        assert_eq!(layout.package, "core");
        assert_eq!(layout.package_root, "crates/core/src");
        assert_eq!(layout.test_files.len(), 2);
    }

    /// Two crates without a matching name are ambiguous.
    #[test]
    fn several_crates_are_ambiguous() {
        let result = discover_rust_layout(
            &create_settings(),
            create_files(&["a/src/lib.rs", "b/src/lib.rs"]),
        );
        assert_eq!(result.err(), Some(LayoutError::CrateNotFound));
    }

    /// The `package` setting selects its crate and rejects a crate that does not exist.
    #[test]
    fn the_configured_package_selects_its_crate() {
        let files = create_files(&["a/src/lib.rs", "b/src/lib.rs"]);
        let layout =
            discover_rust_layout(&create_settings_with_package("b"), files.clone()).unwrap();
        assert_eq!(layout.package, "b");
        let result = discover_rust_layout(&create_settings_with_package("c"), files);
        assert_eq!(
            result.err(),
            Some(LayoutError::ConfiguredCrateNotFound {
                package: "c".to_owned()
            })
        );
    }

    /// The project name selects its crate when several crates exist.
    #[test]
    fn the_project_name_selects_among_several_crates() {
        let layout = discover_rust_layout(
            &create_settings(),
            create_files(&["src/lib.rs", "crates/core/src/lib.rs"]),
        )
        .unwrap();
        assert_eq!(layout.package, "demo_app");
        assert_eq!(layout.package_root, "src");
    }

    /// A project without a name takes its only crate.
    #[test]
    fn a_project_without_a_name_takes_its_only_crate() {
        let settings = crate::settings::parse_language_settings(
            crate::language::Language::Rust,
            std::path::PathBuf::from("."),
            "[workspace]\n",
        )
        .unwrap();
        let layout = discover_rust_layout(&settings, create_files(&["src/lib.rs"])).unwrap();
        assert_eq!(layout.source_modules.len(), 1);
    }

    /// A Rust file outside the package directory is not a module of the crate.
    #[test]
    fn a_file_outside_the_package_is_ignored() {
        let layout = discover_rust_layout(
            &create_settings(),
            create_files(&["src/lib.rs", "docs/outside.rs"]),
        )
        .unwrap();
        assert_eq!(layout.source_modules.len(), 1);
    }

    /// The summary of a module, which declares an external `tests` module or no `tests` module.
    fn create_summary(test_module: TestModule) -> FileSummary {
        FileSummary {
            docstring_summary: None,
            all_items: AllItems::Undeclared,
            definitions: Vec::new(),
            imports: Vec::new(),
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module,
        }
    }

    /// Returns the external test files among `paths`, each with its declaring file. Each
    /// declaration is a file with its `#[path]` attribute.
    fn find_test_files(
        paths: &[&str],
        declarations: &[(&str, Option<&str>)],
    ) -> Vec<(String, String)> {
        let layout = discover_rust_layout(&create_settings(), create_files(paths)).unwrap();
        let summaries: Vec<FileSummary> = layout
            .source_modules
            .iter()
            .map(|module| {
                let declaration = declarations
                    .iter()
                    .find(|(declaring_file, _)| *declaring_file == module.file.path);
                create_summary(declaration.map_or(TestModule::Absent, |(_, path)| {
                    TestModule::External {
                        path: path.map(str::to_owned),
                    }
                }))
            })
            .collect();
        find_external_test_files(&layout, &summaries)
            .into_iter()
            .map(|file| (file.path, file.declaring_file))
            .collect()
    }

    /// The file of a `mod tests;` declaration is `tests.rs` or `tests/mod.rs` in the module
    /// directory, and the modules below it are also test files.
    #[test]
    fn an_external_test_module_is_in_the_module_directory() {
        let paths = [
            "src/lib.rs",
            "src/tests.rs",
            "src/tests/helpers.rs",
            "src/tests_of_time.rs",
            "src/words.rs",
            "src/words/tests/mod.rs",
            "src/shapes/mod.rs",
            "src/shapes/tests.rs",
        ];
        let find = |declaring_file| find_test_files(&paths, &[(declaring_file, None)]);
        let expected =
            |path: &str, declaring_file: &str| (path.to_owned(), declaring_file.to_owned());
        assert_eq!(
            find("src/lib.rs"),
            [
                expected("src/tests.rs", "src/lib.rs"),
                expected("src/tests/helpers.rs", "src/lib.rs"),
            ]
        );
        assert_eq!(
            find("src/words.rs"),
            [expected("src/words/tests/mod.rs", "src/words.rs")]
        );
        assert_eq!(
            find("src/shapes/mod.rs"),
            [expected("src/shapes/tests.rs", "src/shapes/mod.rs")]
        );
        // The file of this declaration does not exist.
        assert_eq!(find("src/tests_of_time.rs"), []);
        assert_eq!(find_test_files(&paths, &[]), []);
    }

    /// A `#[path]` attribute is relative to the directory of the declaring file, and it cannot
    /// turn the declaring file or a parent module into a test file.
    #[test]
    fn a_path_attribute_selects_the_test_file() {
        let paths = [
            "src/lib.rs",
            "src/words.rs",
            "src/words/count.rs",
            "src/words_tests.rs",
        ];
        let find = |declaring_file, path| {
            let test_files = find_test_files(&paths, &[(declaring_file, Some(path))]);
            test_files
                .into_iter()
                .map(|(test_file, _)| test_file)
                .collect::<Vec<String>>()
        };
        assert_eq!(
            find("src/words.rs", "words_tests.rs"),
            ["src/words_tests.rs"]
        );
        assert_eq!(
            find("src/words/count.rs", "../words_tests.rs"),
            ["src/words_tests.rs"]
        );
        assert_eq!(find("src/words.rs", "../tests/words.rs"), [""; 0]);
        assert_eq!(find("src/words.rs", "words.rs"), [""; 0]);
        assert_eq!(find("src/words.rs", "lib.rs"), [""; 0]);
    }
}
