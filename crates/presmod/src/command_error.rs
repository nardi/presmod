//! Contains `CommandError`, the error that stops a command, with the conversions from the
//! errors of the settings, the project and the layout.
//!
//! The error is in its own module, because the loading of revisions and the commands
//! both return it, and neither can import the other.

use std::fmt;
use std::io;
use std::path::PathBuf;

#[cfg(feature = "native")]
use crate::aliases::AliasError;
use crate::coverage::CoverageError;
#[cfg(feature = "native")]
use crate::git::GitError;
use crate::layout::LayoutError;
use crate::project::ProjectError;
use crate::settings::SettingsError;

/// An error that stops a command.
#[derive(Debug)]
pub enum CommandError {
    /// The settings cannot be read.
    Settings(SettingsError),
    /// The project cannot be loaded.
    Project(ProjectError),
    /// The settings or the layout of a workspace member are not valid.
    Member {
        /// The directory of the member, relative to the workspace root.
        directory: String,
        /// The error for the member.
        error: Box<CommandError>,
    },
    /// The coverage report cannot be read.
    UnreadableCoverage { path: PathBuf, message: String },
    /// The coverage report is not a coverage.py or `cargo llvm-cov` JSON report.
    InvalidCoverage { path: PathBuf, error: CoverageError },
    /// The current directory cannot be read.
    UnreadableCurrentDirectory(io::Error),
    /// Standard input cannot be read.
    UnreadableInput(io::Error),
    /// The path for `--stdin-filename` is not in the project.
    OutsideProject { path: PathBuf },
    /// The code for `presmod explain` is not a rule code.
    UnknownRule { code: String },
    /// An alias cannot be added or removed.
    #[cfg(feature = "native")]
    Alias(AliasError),
    /// The server cannot start.
    #[cfg(feature = "native")]
    Server(io::Error),
    /// The output cannot be written.
    Output(io::Error),
    /// A `git` command for `presmod diff` failed.
    #[cfg(feature = "native")]
    Git(GitError),
    /// `--stdin-filename` is given for a range whose new revision is a commit.
    StdinWithoutWorkingTree,
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Settings(error) => error.fmt(formatter),
            CommandError::Project(error) => error.fmt(formatter),
            CommandError::Member { directory, error } => {
                write!(formatter, "In the workspace member `{directory}`: {error}")
            }
            CommandError::UnreadableCoverage { path, message } => {
                write!(
                    formatter,
                    "Cannot read the coverage report `{}`: {message}.",
                    path.display()
                )
            }
            CommandError::InvalidCoverage { path, error } => {
                write!(formatter, "In `{}`: {error}", path.display())
            }
            CommandError::UnreadableCurrentDirectory(error) => {
                write!(formatter, "Cannot read the current directory: {error}.")
            }
            CommandError::UnreadableInput(error) => {
                write!(formatter, "Cannot read standard input: {error}.")
            }
            CommandError::OutsideProject { path } => {
                write!(
                    formatter,
                    "The file `{}` is not in the project.",
                    path.display()
                )
            }
            CommandError::UnknownRule { code } => {
                write!(
                    formatter,
                    "`{code}` is not a rule code. Run `presmod explain` for a list of all rules."
                )
            }
            #[cfg(feature = "native")]
            CommandError::Alias(error) => error.fmt(formatter),
            #[cfg(feature = "native")]
            CommandError::Server(error) => write!(formatter, "Cannot start the server: {error}."),
            CommandError::Output(error) => write!(formatter, "Cannot write the output: {error}."),
            #[cfg(feature = "native")]
            CommandError::Git(error) => error.fmt(formatter),
            CommandError::StdinWithoutWorkingTree => formatter.write_str(
                "`--stdin-filename` needs the working tree as the new revision, so the range cannot end in a commit.",
            ),
        }
    }
}

impl From<SettingsError> for CommandError {
    fn from(error: SettingsError) -> CommandError {
        CommandError::Settings(error)
    }
}

impl From<ProjectError> for CommandError {
    fn from(error: ProjectError) -> CommandError {
        CommandError::Project(error)
    }
}

impl From<LayoutError> for CommandError {
    fn from(error: LayoutError) -> CommandError {
        CommandError::Project(ProjectError::Layout(error))
    }
}

#[cfg(test)]
mod tests {
    //! Shows the messages of the command errors and their conversions.
    use super::CommandError;
    use crate::layout::LayoutError;
    use crate::project::ProjectError;
    use std::io;
    use std::path::PathBuf;

    /// Each error has a message that ends in a full stop or names the cause.
    #[test]
    fn errors_have_messages() {
        let outside = CommandError::OutsideProject {
            path: PathBuf::from("a.py"),
        };
        assert_eq!(
            outside.to_string(),
            "The file `a.py` is not in the project."
        );
        let unknown = CommandError::UnknownRule {
            code: "PM999".to_owned(),
        };
        assert!(
            unknown
                .to_string()
                .starts_with("`PM999` is not a rule code.")
        );
        assert!(
            CommandError::StdinWithoutWorkingTree
                .to_string()
                .contains("--stdin-filename")
        );
        let output = CommandError::Output(io::Error::other("closed"));
        assert_eq!(output.to_string(), "Cannot write the output: closed.");
        let member = CommandError::Member {
            directory: "crates/first".to_owned(),
            error: Box::new(outside),
        };
        assert_eq!(
            member.to_string(),
            "In the workspace member `crates/first`: The file `a.py` is not in the project."
        );
    }

    /// A layout error converts into a project error.
    #[test]
    fn a_layout_error_becomes_a_project_error() {
        let error = CommandError::from(LayoutError::PackageNotFound);
        assert!(matches!(
            error,
            CommandError::Project(ProjectError::Layout(LayoutError::PackageNotFound))
        ));
    }
}
