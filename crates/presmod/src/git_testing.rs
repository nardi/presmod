//! Contains `create_repository`, which creates a git repository for the tests.

use std::path::Path;
use std::process::Command;

/// Runs `git` in `directory` and panics if it fails.
pub fn run_git(directory: &Path, arguments: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(arguments)
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{message}");
}

/// Writes the files into `directory`, overwriting existing files.
pub fn write_files(directory: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = directory.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// Creates a git repository on the branch `main` with one commit of `files`.
pub fn create_repository(files: &[(&str, &str)]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    run_git(directory.path(), &["init", "-q", "-b", "main"]);
    write_files(directory.path(), files);
    commit_all(directory.path(), "Add the files");
    directory
}

/// Commits all changes in the working tree.
pub fn commit_all(directory: &Path, message: &str) {
    run_git(directory, &["add", "-A"]);
    run_git(directory, &["commit", "-q", "-m", message]);
}

#[cfg(test)]
mod tests {
    //! Shows how the helpers create a git repository with committed files.

    use super::{commit_all, create_repository, run_git, write_files};
    use std::process::Command;

    /// A repository has the written files in one commit, and a later commit adds a file.
    #[test]
    fn a_repository_contains_the_committed_files() {
        let directory = create_repository(&[("a.txt", "one")]);
        write_files(directory.path(), &[("b.txt", "two")]);
        commit_all(directory.path(), "Add a file");
        let output = Command::new("git")
            .arg("-C")
            .arg(directory.path())
            .args(["ls-files"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "a.txt\nb.txt\n");
    }

    /// `run_git` runs `git` with the identity `Test` and without signing, so a commit succeeds without a user configuration.
    #[test]
    fn run_git_commits_with_a_fixed_identity() {
        let directory = tempfile::tempdir().unwrap();
        run_git(directory.path(), &["init", "-q"]);
        write_files(directory.path(), &[("a.txt", "one")]);
        run_git(directory.path(), &["add", "a.txt"]);
        run_git(directory.path(), &["commit", "-q", "-m", "Add a file"]);
        let output = Command::new("git")
            .arg("-C")
            .arg(directory.path())
            .args(["log", "-1", "--format=%an <%ae>"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "Test <test@example.com>\n"
        );
    }

    /// `run_git` panics with the error message of `git` when the command fails.
    #[test]
    #[should_panic(expected = "not a git repository")]
    fn run_git_panics_when_git_fails() {
        let directory = tempfile::tempdir().unwrap();
        run_git(directory.path(), &["status"]);
    }
}
