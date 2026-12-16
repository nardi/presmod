//! Contains `add_alias` and `remove_alias`, which create and remove a second command name
//! for `presmod`, such as `pm`.
//!
//! An alias is a launcher script in the directory that contains the `presmod` command,
//! not a symbolic link. The launcher calls `presmod` in its own directory, so it still
//! works after an upgrade replaces the binary. When `presmod` is not there anymore, the
//! launcher deletes itself, because a package manager cannot remove a file that it did
//! not install.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The comment that marks a launcher script that `--add-alias` created.
pub(crate) const LAUNCHER_MARKER: &str = "Alias for presmod, created by `presmod --add-alias`.";

/// The file name of the `presmod` command.
#[cfg(not(windows))]
const COMMAND_FILE_NAME: &str = "presmod";

/// The file name of the `presmod` command.
#[cfg(windows)]
const COMMAND_FILE_NAME: &str = "presmod.exe";

/// An error that stops `--add-alias` or `--remove-alias`.
#[derive(Debug)]
pub enum AliasError {
    /// The alias name is not a plain file name.
    InvalidName { name: String },
    /// `presmod` is not on the `PATH`.
    NotInstalled,
    /// Another command with the alias name is on the `PATH`.
    NameTaken { path: PathBuf },
    /// No launcher that `--add-alias` created has this name.
    NotAnAlias { name: String },
    /// The launcher cannot be written or removed.
    Io { path: PathBuf, error: io::Error },
}

impl fmt::Display for AliasError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AliasError::InvalidName { name } => {
                write!(formatter, "The alias name `{name}` is not a valid command name.")
            }
            AliasError::NotInstalled => formatter.write_str(
                "An alias needs an installed `presmod` on the `PATH`, as from `uv tool install presmod`.",
            ),
            AliasError::NameTaken { path } => {
                write!(formatter, "Another command with this name is on the `PATH`: `{}`.", path.display())
            }
            AliasError::NotAnAlias { name } => write!(
                formatter,
                "No alias with the name `{name}` is next to `presmod`. `presmod --remove-alias` removes only an alias that `presmod --add-alias` created."
            ),
            AliasError::Io { path, error } => write!(formatter, "Cannot change `{}`: {error}.", path.display()),
        }
    }
}

/// Returns the file name of the launcher for an alias name.
#[cfg(not(windows))]
fn create_launcher_file_name(name: &str) -> String {
    name.to_owned()
}

/// Returns the file name of the launcher for an alias name.
#[cfg(windows)]
fn create_launcher_file_name(name: &str) -> String {
    format!("{name}.cmd")
}

/// Returns the content of the launcher script.
#[cfg(not(windows))]
fn create_launcher_script(name: &str) -> String {
    format!(
        "#!/bin/sh\n\
         # {LAUNCHER_MARKER}\n\
         target=\"$(dirname \"$0\")/presmod\"\n\
         if [ ! -x \"$target\" ]; then\n    \
         echo \"{name}: presmod is not installed anymore, so this alias removed itself.\" >&2\n    \
         rm -f -- \"$0\"\n    \
         exit 127\n\
         fi\n\
         exec \"$target\" \"$@\"\n"
    )
}

/// Returns the content of the launcher script.
#[cfg(windows)]
fn create_launcher_script(name: &str) -> String {
    format!(
        "@echo off\r\n\
         rem {LAUNCHER_MARKER}\r\n\
         if not exist \"%~dp0presmod.exe\" (\r\n    \
         echo {name}: presmod is not installed anymore, so this alias removed itself. 1>&2\r\n    \
         (goto) 2>nul & del \"%~f0\" & exit /b 127\r\n\
         )\r\n\
         \"%~dp0presmod.exe\" %*\r\n"
    )
}

/// Returns the file names that a command with the name `name` can have.
#[cfg(not(windows))]
fn list_command_file_names(name: &str) -> Vec<String> {
    vec![name.to_owned()]
}

/// Returns the file names that a command with the name `name` can have.
#[cfg(windows)]
fn list_command_file_names(name: &str) -> Vec<String> {
    vec![
        format!("{name}.exe"),
        format!("{name}.cmd"),
        format!("{name}.bat"),
    ]
}

/// Returns a function that creates an `AliasError::Io` for the launcher at `launcher`.
fn create_io_error(launcher: &Path) -> impl Fn(io::Error) -> AliasError + '_ {
    move |error| AliasError::Io {
        path: launcher.to_path_buf(),
        error,
    }
}

/// Returns the first file on the `PATH` with one of the names.
fn find_on_path(path_variable: &OsStr, file_names: &[String]) -> Option<PathBuf> {
    std::env::split_paths(path_variable).find_map(|directory| {
        file_names
            .iter()
            .map(|file_name| directory.join(file_name))
            .find(|candidate| candidate.is_file())
    })
}

/// Returns an error when the alias name is not a plain file name.
fn check_alias_name(name: &str) -> Result<(), AliasError> {
    let is_valid = !name.is_empty()
        && name != "presmod"
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
        && !name.starts_with('.');
    if is_valid {
        Ok(())
    } else {
        Err(AliasError::InvalidName {
            name: name.to_owned(),
        })
    }
}

/// Returns the directory that contains the `presmod` command on the `PATH`.
fn find_command_directory(path_variable: &OsStr) -> Result<PathBuf, AliasError> {
    let command = find_on_path(path_variable, &[COMMAND_FILE_NAME.to_owned()])
        .ok_or(AliasError::NotInstalled)?;
    // A file path from the `PATH` always has a parent directory.
    Ok(command.parent().map(Path::to_path_buf).unwrap_or_default())
}

/// Creates a launcher with the name `name` next to the `presmod` command on the `PATH`,
/// and returns its path.
pub fn add_alias(name: &str, path_variable: &OsStr) -> Result<PathBuf, AliasError> {
    check_alias_name(name)?;
    let directory = find_command_directory(path_variable)?;
    if let Some(path) = find_on_path(path_variable, &list_command_file_names(name)) {
        return Err(AliasError::NameTaken { path });
    }
    let launcher = directory.join(create_launcher_file_name(name));
    write_launcher(&launcher, name)?;
    Ok(launcher)
}

/// Writes the launcher script for `name` to `launcher` and makes it executable.
fn write_launcher(launcher: &Path, name: &str) -> Result<(), AliasError> {
    let io_error = create_io_error(launcher);
    fs::write(launcher, create_launcher_script(name)).map_err(&io_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(launcher, fs::Permissions::from_mode(0o755)).map_err(io_error)?;
    }
    Ok(())
}

/// Removes the launcher with the name `name` next to the `presmod` command on the `PATH`,
/// and returns its path.
///
/// The function removes only a file that contains the marker comment, so that it never
/// removes another command.
pub fn remove_alias(name: &str, path_variable: &OsStr) -> Result<PathBuf, AliasError> {
    check_alias_name(name)?;
    let directory = find_command_directory(path_variable)?;
    let launcher = directory.join(create_launcher_file_name(name));
    let is_launcher =
        fs::read_to_string(&launcher).is_ok_and(|content| content.contains(LAUNCHER_MARKER));
    if !is_launcher {
        return Err(AliasError::NotAnAlias {
            name: name.to_owned(),
        });
    }
    fs::remove_file(&launcher).map_err(create_io_error(&launcher))?;
    Ok(launcher)
}

#[cfg(test)]
mod tests {
    //! Shows how `add_alias` and `remove_alias` create and remove launcher scripts.
    use super::{AliasError, LAUNCHER_MARKER, add_alias, remove_alias};
    use std::ffi::OsString;
    use std::fs;
    use std::io;
    use std::path::PathBuf;

    /// Returns the file name of an executable command on the current platform.
    fn create_command_file_name(name: &str) -> String {
        format!("{name}{}", std::env::consts::EXE_SUFFIX)
    }

    /// Returns the file name of the launcher for an alias on the current platform.
    #[cfg(not(windows))]
    fn create_launcher_file_name(name: &str) -> String {
        name.to_owned()
    }

    /// Returns the file name of the launcher for an alias on the current platform.
    #[cfg(windows)]
    fn create_launcher_file_name(name: &str) -> String {
        format!("{name}.cmd")
    }

    /// Creates a directory with a `presmod` file and returns the directory and its `PATH`.
    fn create_installation() -> (tempfile::TempDir, OsString) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join(create_command_file_name("presmod")),
            "",
        )
        .unwrap();
        let path_variable = std::env::join_paths([directory.path()]).unwrap();
        (directory, path_variable)
    }

    /// The alias is a launcher script next to `presmod`, and removing the alias deletes it.
    #[test]
    fn an_alias_is_a_launcher_next_to_presmod() {
        let (directory, path_variable) = create_installation();
        let launcher = add_alias("pm", &path_variable).unwrap();
        assert_eq!(
            launcher,
            directory.path().join(create_launcher_file_name("pm"))
        );
        let content = fs::read_to_string(&launcher).unwrap();
        assert!(content.contains(LAUNCHER_MARKER));
        assert!(content.contains("pm: presmod is not installed anymore"));
        assert_eq!(remove_alias("pm", &path_variable).unwrap(), launcher);
        assert!(!launcher.exists());
    }

    /// The launcher passes its arguments to `presmod`, and it deletes itself when `presmod` is gone.
    #[cfg(unix)]
    #[test]
    fn the_launcher_runs_presmod_and_removes_itself_without_it() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let (directory, path_variable) = create_installation();
        let command = directory.path().join(create_command_file_name("presmod"));
        fs::write(&command, "#!/bin/sh\necho \"ran with $1\"\n").unwrap();
        fs::set_permissions(&command, fs::Permissions::from_mode(0o755)).unwrap();
        let launcher = add_alias("pm", &path_variable).unwrap();
        let output = Command::new(&launcher).arg("check").output().unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "ran with check\n"
        );
        fs::remove_file(&command).unwrap();
        let output = Command::new(&launcher).output().unwrap();
        assert_eq!(output.status.code(), Some(127));
        assert!(!launcher.exists());
    }

    /// Adding or removing an alias fails with `NotInstalled` when `presmod` is not on the `PATH`.
    #[test]
    fn an_alias_needs_presmod_on_the_path() {
        let directory = tempfile::tempdir().unwrap();
        let path_variable = std::env::join_paths([directory.path()]).unwrap();
        assert!(matches!(
            add_alias("pm", &path_variable),
            Err(AliasError::NotInstalled)
        ));
        assert!(matches!(
            remove_alias("pm", &path_variable),
            Err(AliasError::NotInstalled)
        ));
    }

    /// Adding an alias fails with `NameTaken` when another command with that name is on the `PATH`.
    #[test]
    fn an_alias_does_not_replace_another_command() {
        let (directory, path_variable) = create_installation();
        let other = tempfile::tempdir().unwrap();
        let other_command = other.path().join(create_command_file_name("pm"));
        fs::write(&other_command, "").unwrap();
        let path_variable = std::env::join_paths(
            std::env::split_paths(&path_variable).chain([other.path().to_path_buf()]),
        )
        .unwrap();
        let result = add_alias("pm", &path_variable);
        assert!(
            matches!(&result, Err(AliasError::NameTaken { path }) if *path == other_command),
            "{result:?}"
        );
        drop(directory);
    }

    /// Adding an alias fails with an `Io` error when a directory has the launcher path.
    #[test]
    fn a_launcher_that_cannot_be_written_is_an_error() {
        let (directory, path_variable) = create_installation();
        let launcher = directory.path().join(create_launcher_file_name("pm"));
        fs::create_dir(&launcher).unwrap();
        let result = add_alias("pm", &path_variable);
        assert!(
            matches!(&result, Err(AliasError::Io { path, .. }) if *path == launcher),
            "{result:?}"
        );
    }

    /// Removing an alias fails with `NotAnAlias` and keeps a file that is not a launcher.
    #[test]
    fn only_a_launcher_is_removed() {
        let (directory, path_variable) = create_installation();
        let file = directory.path().join(create_launcher_file_name("pm"));
        fs::write(&file, "another command").unwrap();
        assert!(matches!(
            remove_alias("pm", &path_variable),
            Err(AliasError::NotAnAlias { .. })
        ));
        assert!(file.exists());
    }

    /// Alias names that are empty, `presmod`, or not plain file names fail with `InvalidName`.
    #[test]
    fn alias_names_are_plain_file_names() {
        let (_directory, path_variable) = create_installation();
        for name in ["", "presmod", "../pm", ".pm", "p m"] {
            assert!(matches!(
                add_alias(name, &path_variable),
                Err(AliasError::InvalidName { .. })
            ));
        }
    }

    /// Each `AliasError` variant formats a message that names the affected alias, path or command.
    #[test]
    fn errors_have_messages() {
        let messages = [
            AliasError::InvalidName {
                name: "a b".to_owned(),
            }
            .to_string(),
            AliasError::NotInstalled.to_string(),
            AliasError::NameTaken {
                path: PathBuf::from("/bin/pm"),
            }
            .to_string(),
            AliasError::NotAnAlias {
                name: "pm".to_owned(),
            }
            .to_string(),
            AliasError::Io {
                path: PathBuf::from("/bin/pm"),
                error: io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
            }
            .to_string(),
        ];
        assert_eq!(
            messages[0],
            "The alias name `a b` is not a valid command name."
        );
        assert!(messages[1].contains("uv tool install presmod"));
        assert_eq!(
            messages[2],
            "Another command with this name is on the `PATH`: `/bin/pm`."
        );
        assert!(messages[3].starts_with("No alias with the name `pm`"));
        assert_eq!(messages[4], "Cannot change `/bin/pm`: denied.");
    }
}
