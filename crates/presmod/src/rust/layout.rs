//! Contains `discover_rust_layout`, which finds the crate, its modules and its test
//! files from the paths of the Rust files.
//!
//! The module tree comes from the file names, as the `mod` declarations do for a crate
//! without `#[path]` attributes. This keeps the layout independent of the file content,
//! so the cache can decide from the file metadata alone whether to read a file. A file
//! that no `mod` declaration reaches is still a module, and the rules for modules
//! apply to it.

use std::collections::BTreeSet;

use crate::language::Language;
use crate::layout::{
    LayoutError, ProjectFile, ProjectLayout, SourceModuleFile, join_path, split_path,
    strip_directory,
};
use crate::settings::Settings;

/// A crate that has a `src/lib.rs` file.
struct CrateCandidate {
    /// The crate name, with underscores in place of hyphens.
    name: String,
    /// The directory of the source files, relative to the project root.
    source_directory: String,
}

/// Returns the crate name for a package name from `Cargo.toml`.
fn normalize_crate_name(name: &str) -> String {
    name.replace('-', "_")
}

/// Returns the crates in the project, which are the directories that contain
/// `src/lib.rs`.
fn find_crate_candidates(settings: &Settings, files: &[ProjectFile]) -> Vec<CrateCandidate> {
    files
        .iter()
        .filter_map(|file| {
            let source_directory = file
                .path
                .strip_suffix("/lib.rs")
                .or_else(|| (file.path == "lib.rs").then_some(""))?;
            let crate_directory = if source_directory == "src" {
                ""
            } else {
                source_directory.strip_suffix("/src")?
            };
            let name = match crate_directory.rsplit('/').next() {
                Some(name) if !name.is_empty() => normalize_crate_name(name),
                _ => normalize_crate_name(settings.project_name.as_deref().unwrap_or("crate")),
            };
            Some(CrateCandidate {
                name,
                source_directory: source_directory.to_owned(),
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
            .ok_or_else(|| LayoutError::ConfiguredPackageNotFound {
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
        _ => Err(LayoutError::PackageNotFound),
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
    let package_root = selected.source_directory;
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

/// Creates the record for the module in one file.
///
/// The files `lib.rs` and `mod.rs` and a file `name.rs` next to a directory `name` are
/// packages, which correspond to an `__init__.py` file.
fn create_rust_module(
    package: &str,
    directories: &BTreeSet<&str>,
    directory: &str,
    name: &str,
    file: &ProjectFile,
) -> SourceModuleFile {
    let stem = name.strip_suffix(".rs").unwrap_or(name);
    let mut module_path = package.to_owned();
    for part in directory.split('/').filter(|part| !part.is_empty()) {
        module_path.push('.');
        module_path.push_str(part);
    }
    let is_root = directory.is_empty() && stem == "lib";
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
    //! Tests for the module tree that `discover_rust_layout` finds.

    use super::discover_rust_layout;
    use crate::layout::LayoutError;
    use crate::layout::ProjectFile;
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
        assert_eq!(result.err(), Some(LayoutError::PackageNotFound));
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
            Some(LayoutError::ConfiguredPackageNotFound {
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
}
