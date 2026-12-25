//! Contains `MemberPatterns`, the `members` and `exclude` lists in the `[workspace]` table
//! of a `Cargo.toml` file, and `find_enclosing_workspace`, which finds the workspace of a
//! crate.
//!
//! The settings and the project loading both need the members. This module has the rules of
//! Cargo for them, so neither has to know the format of the `[workspace]` table.

use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

/// The place of a workspace member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberLocation {
    /// The directory that contains the `Cargo.toml` file of the workspace.
    pub workspace_root: PathBuf,
    /// The directory of the member, relative to the workspace root, with `/` as the
    /// separator.
    pub directory: String,
}

/// The members that a `[workspace]` table lists.
///
/// A path dependency in the workspace is a member for Cargo without an entry in
/// `members`. The patterns do not contain such a member.
pub struct MemberPatterns {
    /// The directories that `members` lists without a glob pattern.
    pub directories: Vec<String>,
    /// The compiled glob patterns in `members`.
    globs: GlobSet,
    /// The directories in `exclude`.
    excluded: Vec<String>,
}

/// Returns a path from `Cargo.toml` without `.` and empty components and with each `..`
/// component resolved, or `None` for a path outside the directory of the file.
pub(crate) fn normalize_manifest_path(path: &str) -> Option<String> {
    if path.starts_with('/') {
        return None;
    }
    let mut components = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            _ => components.push(component),
        }
    }
    Some(components.join("/"))
}

/// Returns the crate name for a package name from `Cargo.toml`.
pub fn normalize_crate_name(name: &str) -> String {
    name.replace('-', "_")
}

/// Returns whether `directory` is `parent` or is in it.
pub(crate) fn is_in_directory(directory: &str, parent: &str) -> bool {
    parent.is_empty()
        || directory
            .strip_prefix(parent)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Returns the strings in the list `key` in the `[workspace]` table.
fn read_path_list(workspace: &toml::Value, key: &str) -> Result<Vec<String>, String> {
    match workspace.get(key) {
        None => Ok(Vec::new()),
        Some(value) => value
            .clone()
            .try_into()
            .map_err(|_| format!("`{key}` in `[workspace]` is not a list of strings.")),
    }
}

impl MemberPatterns {
    /// Reads the patterns from a parsed `Cargo.toml` file. The result is `None` for a file
    /// without a `[workspace]` table or with a `[package]` table, and the error is the
    /// message for a wrong value.
    ///
    /// A path outside the workspace root is left out, because the paths in the output are
    /// relative to the workspace root.
    pub fn read(manifest: &toml::Table) -> Result<Option<MemberPatterns>, String> {
        let Some(workspace) = manifest
            .get("workspace")
            .filter(|_| !manifest.contains_key("package"))
        else {
            return Ok(None);
        };
        let mut directories = Vec::new();
        let mut globs = GlobSetBuilder::new();
        for path in read_path_list(workspace, "members")? {
            let Some(normalized) = normalize_manifest_path(&path) else {
                continue;
            };
            if normalized.contains(['*', '?', '[']) {
                let glob = GlobBuilder::new(&normalized)
                    .literal_separator(true)
                    .build()
                    .map_err(|error| {
                        format!(
                            "The pattern `{path}` in `members` is not valid: {}.",
                            error.kind()
                        )
                    })?;
                globs.add(glob);
            } else {
                directories.push(normalized);
            }
        }
        let excluded = read_path_list(workspace, "exclude")?
            .iter()
            .filter_map(|path| normalize_manifest_path(path))
            .collect();
        Ok(Some(MemberPatterns {
            directories,
            globs: globs.build().expect("Valid patterns compile into a set."),
            excluded,
        }))
    }

    /// Returns whether the crate in `directory`, relative to the workspace root, is a member.
    ///
    /// As in Cargo, `exclude` removes the directories below its paths from the matches of
    /// the glob patterns, but not a directory that `members` lists without a pattern.
    pub fn contains(&self, directory: &str) -> bool {
        if self.directories.iter().any(|listed| listed == directory) {
            return true;
        }
        let is_excluded = self
            .excluded
            .iter()
            .any(|excluded| is_in_directory(directory, excluded));
        self.globs.is_match(directory) && !is_excluded
    }
}

/// Returns the place of the crate in `crate_root` in its workspace.
///
/// The workspace is in the nearest parent directory whose `Cargo.toml` file has a
/// `[workspace]` table. The result is `None` when that file also has a `[package]` table
/// or does not list the crate as a member, and when the crate has its own `[workspace]`
/// table.
pub fn find_enclosing_workspace(crate_root: &Path) -> Option<MemberLocation> {
    let (workspace_root, manifest) = crate_root.ancestors().find_map(|directory| {
        let text = std::fs::read_to_string(directory.join("Cargo.toml")).ok()?;
        let manifest: toml::Table = text.parse().ok()?;
        manifest
            .contains_key("workspace")
            .then_some((directory, manifest))
    })?;
    if workspace_root == crate_root {
        return None;
    }
    let patterns = MemberPatterns::read(&manifest).ok()??;
    let components: Vec<_> = crate_root
        .strip_prefix(workspace_root)
        .ok()?
        .iter()
        .map(|component| component.to_string_lossy())
        .collect();
    let directory = components.join("/");
    patterns.contains(&directory).then(|| MemberLocation {
        workspace_root: workspace_root.to_path_buf(),
        directory,
    })
}

#[cfg(test)]
mod tests {
    //! Shows which directories are members of a workspace, and how a crate finds its
    //! workspace.
    use super::{
        MemberLocation, MemberPatterns, find_enclosing_workspace, is_in_directory,
        normalize_crate_name, normalize_manifest_path,
    };
    use crate::project_testing::write_project_directory;

    /// Reads the patterns from the text of a `Cargo.toml` file.
    fn read_patterns(text: &str) -> Result<Option<MemberPatterns>, String> {
        MemberPatterns::read(&text.parse().unwrap())
    }

    /// A member is a listed directory or the match of a glob pattern, in which `*` does not
    /// match a separator.
    #[test]
    fn members_are_directories_and_pattern_matches() {
        let patterns = read_patterns(
            "[workspace]\nmembers = [\"./tool/\", \"crates/*\", \"../other\", \"/abs\"]\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(patterns.directories, ["tool"]);
        assert!(patterns.contains("tool"));
        assert!(patterns.contains("crates/first"));
        assert!(!patterns.contains("crates/first/nested"));
        assert!(!patterns.contains("other"));
    }

    /// An excluded path removes the matches of the patterns below it, but not a listed
    /// directory.
    #[test]
    fn exclude_applies_to_the_patterns_only() {
        let patterns = read_patterns(
            "[workspace]\nmembers = [\"crates/**\", \"old/kept\"]\nexclude = [\"crates/a\", \"old\"]\n",
        )
        .unwrap()
        .unwrap();
        assert!(!patterns.contains("crates/a"));
        assert!(!patterns.contains("crates/a/nested"));
        assert!(patterns.contains("crates/ab"));
        assert!(patterns.contains("old/kept"));
    }

    /// A file with a `[package]` table or without a `[workspace]` table has no patterns.
    #[test]
    fn only_a_workspace_without_a_package_has_patterns() {
        assert!(read_patterns("[package]\n[workspace]\n").unwrap().is_none());
        assert!(read_patterns("[package]\n").unwrap().is_none());
        assert!(
            !read_patterns("[workspace]\n")
                .unwrap()
                .unwrap()
                .contains("a")
        );
    }

    /// A wrong value in the `[workspace]` table is an error that names the key.
    #[test]
    fn wrong_values_are_errors() {
        let message = |text: &str| read_patterns(text).err().unwrap();
        assert_eq!(
            message("[workspace]\nmembers = 1\n"),
            "`members` in `[workspace]` is not a list of strings."
        );
        assert_eq!(
            message("[workspace]\nexclude = [1]\n"),
            "`exclude` in `[workspace]` is not a list of strings."
        );
        assert!(
            message("[workspace]\nmembers = [\"a[\"]\n")
                .starts_with("The pattern `a[` in `members` is not valid:")
        );
    }

    /// A normalized path has no `.` and `..` components.
    #[test]
    fn paths_in_the_manifest_are_normalized() {
        assert_eq!(normalize_manifest_path("./a//b/../c/").unwrap(), "a/c");
        assert_eq!(normalize_manifest_path("."), Some(String::new()));
        assert_eq!(normalize_manifest_path("a/../.."), None);
        assert_eq!(normalize_manifest_path("/a"), None);
    }

    /// A crate name has underscores in place of the hyphens in the package name.
    #[test]
    fn crate_names_have_underscores() {
        assert_eq!(normalize_crate_name("demo-app"), "demo_app");
    }

    /// A directory contains itself and its subdirectories, but not a directory whose name
    /// only starts with the same text.
    #[test]
    fn a_directory_contains_its_subdirectories() {
        assert!(is_in_directory("crates/a", "crates/a"));
        assert!(is_in_directory("crates/a/src", "crates/a"));
        assert!(is_in_directory("crates", ""));
        assert!(!is_in_directory("crates/ab", "crates/a"));
    }

    /// A crate belongs to the nearest workspace above it, if the workspace lists it.
    #[test]
    fn a_crate_finds_its_workspace() {
        let directory = write_project_directory(&[
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            ("crates/first/Cargo.toml", "[package]\nname = \"first\"\n"),
            ("other/Cargo.toml", "[package]\nname = \"other\"\n"),
            (
                "whole/Cargo.toml",
                "[package]\nname = \"whole\"\n[workspace]\n",
            ),
            ("whole/part/Cargo.toml", "[package]\nname = \"part\"\n"),
        ]);
        let root = directory.path();
        assert_eq!(
            find_enclosing_workspace(&root.join("crates/first")),
            Some(MemberLocation {
                workspace_root: root.to_path_buf(),
                directory: "crates/first".to_owned(),
            })
        );
        assert_eq!(find_enclosing_workspace(&root.join("other")), None);
        assert_eq!(find_enclosing_workspace(&root.join("whole/part")), None);
        assert_eq!(find_enclosing_workspace(root), None);
    }
}
