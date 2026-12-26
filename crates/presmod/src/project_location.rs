//! Contains `LocatedProject`, the settings and the file list of a project that is not yet
//! loaded, and `locate_projects`, which returns one for each member of a Cargo workspace.
//!
//! The loading of a project on disk and the loading of a commit both start from a
//! `LocatedProject`. This module selects the members, so both use the same ones.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::command_error::CommandError;
use crate::language::Language;
use crate::layout::{
    LayoutError, ProjectFile, join_path, relative_project_path, split_path, walk_matching_files,
    walk_project_files,
};
use crate::settings::{Settings, SettingsError, SettingsSource};
use crate::workspaces::{MemberLocation, MemberPatterns, is_in_directory, normalize_crate_name};

/// A project with its settings and its files.
pub struct LocatedProject {
    /// The settings.
    pub settings: Settings,
    /// The texts that contain the settings.
    pub source: SettingsSource,
    /// The source files on disk, sorted by path.
    pub files: Vec<ProjectFile>,
    /// The directories of the workspace members that are in the directory of this member.
    nested_members: Vec<String>,
}

impl LocatedProject {
    /// Returns whether a file belongs to the project. A file in a workspace member does not
    /// belong to another member whose directory contains it.
    pub fn contains_file(&self, path: &str) -> bool {
        is_in_directory(path, &self.settings.crate_directory)
            && !self
                .nested_members
                .iter()
                .any(|directory| is_in_directory(path, directory))
    }

    /// Returns `error` with the directory of the workspace member, or unchanged for a
    /// project that is not loaded as a member of a workspace.
    pub fn describe_error(&self, error: CommandError) -> CommandError {
        create_member_error(&self.settings.crate_directory, error)
    }

    /// Returns the name of the crate, or an empty text without a name.
    fn crate_name(&self) -> String {
        let name = self.settings.package.as_deref();
        normalize_crate_name(
            name.or(self.settings.project_name.as_deref())
                .unwrap_or_default(),
        )
    }
}

/// Returns `error` with the directory of the workspace member. An empty directory returns
/// the error unchanged.
fn create_member_error(directory: &str, error: CommandError) -> CommandError {
    if directory.is_empty() {
        return error;
    }
    CommandError::Member {
        directory: directory.to_owned(),
        error: Box::new(error),
    }
}

/// Returns the directories of the workspace members, sorted by path.
///
/// `files` contains the `Cargo.toml` files that the walk found, so a glob pattern does not
/// match a hidden or ignored directory. A listed directory without a `Cargo.toml` file is
/// an error.
fn list_member_directories(
    workspace_root: &Path,
    patterns: &MemberPatterns,
    files: &[ProjectFile],
) -> Result<BTreeSet<String>, CommandError> {
    let mut directories: BTreeSet<String> = files
        .iter()
        .map(|file| split_path(&file.path))
        .filter(|(directory, name)| *name == "Cargo.toml" && patterns.contains(directory))
        .map(|(directory, _)| directory.to_owned())
        .collect();
    for directory in &patterns.directories {
        let path = workspace_root.join(directory).join("Cargo.toml");
        if !path.is_file() {
            let error = SettingsError::Unreadable {
                path,
                message: "`members` in `[workspace]` lists the directory, but the file does \
                          not exist"
                    .to_owned(),
            };
            return Err(create_member_error(directory, error.into()));
        }
        directories.insert(directory.clone());
    }
    // The workspace root has no package, so it is not a member.
    directories.remove("");
    Ok(directories)
}

/// Reads the settings of the workspace member in `location`.
fn load_member_settings(
    location: MemberLocation,
) -> Result<(SettingsSource, Settings), SettingsError> {
    let workspace_root = location.workspace_root.clone();
    let manifest_path = workspace_root.join(&location.directory).join("Cargo.toml");
    let source =
        SettingsSource::read_from_disk(Language::Rust, workspace_root.clone(), Some(location))?;
    let settings = source.load()?;
    let missing_part = if settings.project_name.is_none() {
        Some("The file has no `[package]` table with a `name`.".to_owned())
    } else {
        settings
            .library_path
            .as_ref()
            .filter(|path| !workspace_root.join(path).is_file())
            .map(|path| format!("The library file `{path}` from the `[lib]` table does not exist."))
    };
    match missing_part {
        Some(message) => Err(SettingsError::Invalid {
            path: manifest_path,
            message,
        }),
        None => Ok((source, settings)),
    }
}

/// Returns the members of a workspace that have a library, sorted by directory.
fn locate_members(
    workspace_root: &Path,
    patterns: &MemberPatterns,
    files: &[ProjectFile],
) -> Result<Vec<LocatedProject>, CommandError> {
    let directories = list_member_directories(workspace_root, patterns, files)?;
    let mut members = Vec::new();
    for directory in &directories {
        let location = MemberLocation {
            workspace_root: workspace_root.to_path_buf(),
            directory: directory.clone(),
        };
        let (source, settings) = load_member_settings(location)
            .map_err(|error| create_member_error(directory, error.into()))?;
        let nested_members = directories
            .iter()
            .filter(|other| *other != directory && is_in_directory(other, directory))
            .cloned()
            .collect();
        let library_path = settings
            .library_path
            .clone()
            .unwrap_or_else(|| join_path(directory, "src/lib.rs"));
        let mut member = LocatedProject {
            settings,
            source,
            files: Vec::new(),
            nested_members,
        };
        member.files = files
            .iter()
            .filter(|file| file.path.ends_with(".rs") && member.contains_file(&file.path))
            .cloned()
            .collect();
        if member.files.iter().any(|file| file.path == library_path) {
            members.push(member);
        }
    }
    Ok(members)
}

/// Returns the projects of `language` in `project_root`.
///
/// The result has one project, except for a Cargo workspace whose `Cargo.toml` file has no
/// `[package]` table and no `package` setting. For such a workspace, the result has one
/// project for each member with a library. When no member has a library, the result has
/// one project for the whole workspace.
pub fn locate_projects(
    project_root: PathBuf,
    language: Language,
) -> Result<Vec<LocatedProject>, CommandError> {
    let source = SettingsSource::find(language, project_root.clone())?;
    let settings = source.load()?;
    if language == Language::Rust && settings.package.is_none() {
        let manifest = source.text.parse().unwrap_or_default();
        let patterns =
            MemberPatterns::read(&manifest).map_err(|message| SettingsError::Invalid {
                path: project_root.join("Cargo.toml"),
                message,
            })?;
        if let Some(patterns) = patterns {
            let files = walk_matching_files(&project_root, |path| {
                path.extension().is_some_and(|extension| extension == "rs")
                    || path.file_name().is_some_and(|name| name == "Cargo.toml")
            });
            let members = locate_members(&project_root, &patterns, &files)?;
            if !members.is_empty() {
                return Ok(members);
            }
        }
    }
    let files = walk_project_files(&project_root, language);
    Ok(vec![LocatedProject {
        settings,
        source,
        files,
        nested_members: Vec::new(),
    }])
}

/// Returns the position of the only project that contains all `paths`, which are relative
/// to the project root.
///
/// A path in no project selects the projects in the directories below it. The result is
/// `None` when the paths select no project or more than one, and for an empty list.
pub fn find_project_by_paths(projects: &[LocatedProject], paths: &[String]) -> Option<usize> {
    let mut selected = BTreeSet::new();
    for path in paths {
        let position = projects
            .iter()
            .position(|project| project.contains_file(path));
        match position {
            Some(position) => {
                selected.insert(position);
            }
            None => selected.extend(projects.iter().enumerate().filter_map(
                |(position, project)| {
                    is_in_directory(&project.settings.crate_directory, path).then_some(position)
                },
            )),
        }
    }
    selected.pop_first().filter(|_| selected.is_empty())
}

/// Selects the project for a command that needs one project.
///
/// The only project is always the result. For several members of a workspace, the result
/// is the member whose crate name is the first name in the module path `target`. When there
/// is no such member, `paths` selects the member as `find_project_by_paths` describes.
pub fn select_project(
    mut projects: Vec<LocatedProject>,
    target: Option<&str>,
    paths: &[String],
) -> Result<LocatedProject, LayoutError> {
    if projects.len() == 1 {
        return Ok(projects.remove(0));
    }
    let crate_name = target.and_then(|target| target.split(['.', ':']).next());
    let position = projects
        .iter()
        .position(|project| Some(project.crate_name().as_str()) == crate_name)
        .or_else(|| find_project_by_paths(&projects, paths));
    match position {
        Some(position) => Ok(projects.swap_remove(position)),
        None => Err(LayoutError::MemberNotSelected {
            members: projects
                .iter()
                .map(|project| {
                    let directory = project.settings.crate_directory.clone();
                    (project.crate_name(), directory)
                })
                .collect(),
        }),
    }
}

/// Returns each path relative to `project_root`, for paths relative to `directory`. A path
/// outside the project root is left out.
pub fn list_project_paths<'p>(
    project_root: &Path,
    directory: &Path,
    paths: impl IntoIterator<Item = &'p Path>,
) -> Vec<String> {
    paths
        .into_iter()
        .filter_map(|path| relative_project_path(project_root, &directory.join(path)))
        .collect()
}

#[cfg(test)]
mod tests {
    //! Shows which projects a directory contains, and how a target or a path selects one.
    use super::{
        LocatedProject, find_project_by_paths, list_project_paths, locate_projects, select_project,
    };
    use crate::language::Language;
    use crate::layout::LayoutError;
    use crate::project_testing::{DEMO_FILES, WORKSPACE_FILES, write_project_directory};
    use std::path::Path;

    /// The manifest of a workspace whose members are the directories in `crates`.
    const MANIFEST: (&str, &str) = ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");

    /// Returns the Rust projects in `directory`.
    fn locate(directory: &Path) -> Vec<LocatedProject> {
        locate_projects(directory.to_path_buf(), Language::Rust).unwrap()
    }

    /// Returns the directories of the projects for `files`.
    fn list_directories(files: &[(&str, &str)]) -> Vec<String> {
        locate(write_project_directory(files).path())
            .into_iter()
            .map(|project| project.settings.crate_directory)
            .collect()
    }

    /// Returns the message of the error for `files`.
    fn locate_error(files: &[(&str, &str)]) -> String {
        let directory = write_project_directory(files);
        locate_projects(directory.path().to_path_buf(), Language::Rust)
            .err()
            .unwrap()
            .to_string()
    }

    /// A workspace has one project for each member with a library, sorted by directory.
    ///
    /// A member without a library and a directory without a `Cargo.toml` file are skipped.
    #[test]
    fn a_workspace_has_a_project_for_each_library() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let projects = locate(directory.path());
        let files: Vec<Vec<&str>> = projects
            .iter()
            .map(|project| {
                project
                    .files
                    .iter()
                    .map(|file| file.path.as_str())
                    .collect()
            })
            .collect();
        assert_eq!(
            files,
            [
                vec!["crates/first/src/lib.rs", "crates/first/src/tokens.rs"],
                vec!["crates/second/src/lib.rs"],
            ]
        );
    }

    /// The members are the listed directories and the matches of the patterns without the
    /// excluded directories, and a file belongs to the innermost member.
    #[test]
    fn nested_and_excluded_members_are_separate() {
        let directory = write_project_directory(&[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\".\", \"./outer/\", \"outer/inner\", \"crates/*\"]\nexclude = [\"crates/old\"]\n",
            ),
            ("outer/Cargo.toml", "[package]\nname = \"outer\"\n"),
            ("outer/src/lib.rs", ""),
            ("outer/inner/Cargo.toml", "[package]\nname = \"inner\"\n"),
            ("outer/inner/src/lib.rs", ""),
            ("crates/old/Cargo.toml", "[package]\nname = \"old\"\n"),
            ("crates/old/src/lib.rs", ""),
            (
                "crates/other/Cargo.toml",
                "[package]\nname = \"other\"\n[lib]\npath = \"other.rs\"\n",
            ),
            ("crates/other/other.rs", ""),
        ]);
        let projects = locate(directory.path());
        let directories: Vec<&str> = projects
            .iter()
            .map(|project| project.settings.crate_directory.as_str())
            .collect();
        assert_eq!(directories, ["crates/other", "outer", "outer/inner"]);
        assert!(projects[1].contains_file("outer/src/lib.rs"));
        assert!(!projects[1].contains_file("outer/inner/src/lib.rs"));
        assert!(projects[2].contains_file("outer/inner/src/lib.rs"));
    }

    /// The result is one project for another language, for a root with a `[package]` table,
    /// for a `package` setting and for a workspace without a library in its members.
    #[test]
    fn other_roots_have_one_project() {
        let python = write_project_directory(DEMO_FILES);
        let projects = locate_projects(python.path().to_path_buf(), Language::Python).unwrap();
        assert_eq!(projects.len(), 1);
        let member = [
            ("crates/a/Cargo.toml", "[package]\nname = \"a\"\n"),
            ("crates/a/src/lib.rs", ""),
        ];
        for manifest in [
            "[package]\nname = \"root\"\n[workspace]\nmembers = [\"crates/*\"]\n",
            "[workspace]\nmembers = [\"crates/*\"]\n[workspace.metadata.presmod]\npackage = \"a\"\n",
            "[workspace]\n",
        ] {
            let files = [("Cargo.toml", manifest), member[0], member[1]];
            assert_eq!(list_directories(&files), [""], "{manifest}");
        }
        assert_eq!(list_directories(&[MANIFEST, member[0]]), [""]);
        assert_eq!(
            list_directories(&[MANIFEST, member[0], member[1]]),
            ["crates/a"]
        );
    }

    /// A member that is not valid is an error that names its directory.
    #[test]
    fn an_invalid_member_is_an_error_with_its_directory() {
        for (manifest, expected) in [
            ("[package\n", "is not valid"),
            ("[dependencies]\n", "no `[package]` table"),
            (
                "[package]\nname = \"a\"\n[lib]\npath = \"src/a.rs\"\n",
                "`crates/a/src/a.rs`",
            ),
            (
                "[package]\nname = \"a\"\n[package.metadata.presmod.lint.rules]\nXX = \"off\"\n",
                "XX",
            ),
        ] {
            let message = locate_error(&[MANIFEST, ("crates/a/Cargo.toml", manifest)]);
            assert!(
                message.starts_with("In the workspace member `crates/a`: "),
                "{message}"
            );
            assert!(message.contains(expected), "{message}");
        }
        let message = locate_error(&[("Cargo.toml", "[workspace]\nmembers = [\"a\"]\n")]);
        assert!(
            message.starts_with("In the workspace member `a`: "),
            "{message}"
        );
        let message = locate_error(&[("Cargo.toml", "[workspace]\nmembers = 1\n")]);
        assert!(message.contains("`members` in `[workspace]`"), "{message}");
    }

    /// Paths select the project that contains them, or the only project below them.
    #[test]
    fn paths_select_one_project() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let projects = locate(directory.path());
        let find = |paths: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();
            find_project_by_paths(&projects, &paths)
        };
        assert_eq!(find(&["crates/second/src/lib.rs"]), Some(1));
        assert_eq!(find(&["crates/first", "crates/first/src"]), Some(0));
        assert_eq!(find(&["crates/first", "crates/second"]), None);
        assert_eq!(find(&["crates"]), None);
        assert_eq!(find(&["crates/tool"]), None);
        assert_eq!(find(&[]), None);
    }

    /// A module path selects the project with the crate name, and another target selects by
    /// path.
    ///
    /// Without a selection, the error lists the members.
    #[test]
    fn a_target_selects_one_project() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let select = |target: Option<&str>, paths: &[String]| {
            select_project(locate(directory.path()), target, paths)
                .map(|project| project.settings.crate_directory)
        };
        assert_eq!(select(Some("first::tokens"), &[]).unwrap(), "crates/first");
        assert_eq!(select(Some("second_crate"), &[]).unwrap(), "crates/second");
        let path = "crates/second/src/lib.rs".to_owned();
        assert_eq!(select(None, &[path]).unwrap(), "crates/second");
        assert_eq!(
            select(Some("missing"), &[]),
            Err(LayoutError::MemberNotSelected {
                members: vec![
                    ("first".to_owned(), "crates/first".to_owned()),
                    ("second_crate".to_owned(), "crates/second".to_owned()),
                ]
            })
        );
    }

    /// The paths become relative to the project root, without the paths outside it.
    #[test]
    fn paths_become_relative_to_the_project_root() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let root = directory.path();
        let paths = [Path::new("first/src"), Path::new("../../other")];
        assert_eq!(
            list_project_paths(root, &root.join("crates"), paths),
            ["crates/first/src"]
        );
    }
}
