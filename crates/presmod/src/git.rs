//! Contains `RevisionRange`, the revision argument of `presmod diff`, and the functions
//! that read the files of a commit with the `git` command.
//!
//! `presmod` runs the `git` command instead of a git library, so that it reads each
//! repository in the same way as the git version that the user has. Each command runs
//! in the project root, so the paths in the output are relative to the project root.
//! The working tree is read from the file system, as for `presmod show`.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::language::Language;
use crate::layout::ProjectFile;
use crate::project::{FileReader, SummaryKey};

/// The two revisions that a `presmod diff` command compares, as the user typed them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevisionRange {
    /// `presmod diff`: `HEAD` and the working tree.
    HeadToWorkingTree,
    /// `presmod diff REV`: `REV` and the working tree.
    CommitToWorkingTree { old: String },
    /// `presmod diff A..B`.
    Commits { old: String, new: String },
    /// `presmod diff A...B`, where the old revision is the merge base.
    MergeBase { base: String, head: String },
}

impl RevisionRange {
    /// Returns the range for the revision argument.
    ///
    /// As in `git diff`, an empty side of `..` or `...` is `HEAD`.
    pub fn parse(argument: Option<&str>) -> RevisionRange {
        let side = |text: &str| {
            if text.is_empty() {
                "HEAD".to_owned()
            } else {
                text.to_owned()
            }
        };
        match argument {
            None => RevisionRange::HeadToWorkingTree,
            Some(argument) => {
                if let Some((base, head)) = argument.split_once("...") {
                    RevisionRange::MergeBase {
                        base: side(base),
                        head: side(head),
                    }
                } else if let Some((old, new)) = argument.split_once("..") {
                    RevisionRange::Commits {
                        old: side(old),
                        new: side(new),
                    }
                } else {
                    RevisionRange::CommitToWorkingTree {
                        old: argument.to_owned(),
                    }
                }
            }
        }
    }

    /// Returns whether the new revision is the working tree.
    pub fn ends_in_working_tree(&self) -> bool {
        matches!(
            self,
            RevisionRange::HeadToWorkingTree | RevisionRange::CommitToWorkingTree { .. }
        )
    }
}

impl fmt::Display for RevisionRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RevisionRange::HeadToWorkingTree => formatter.write_str("HEAD"),
            RevisionRange::CommitToWorkingTree { old } => formatter.write_str(old),
            RevisionRange::Commits { old, new } => write!(formatter, "{old}..{new}"),
            RevisionRange::MergeBase { base, head } => write!(formatter, "{base}...{head}"),
        }
    }
}

/// A revision with a resolved commit ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Revision {
    /// A commit, with its full object ID.
    Commit { id: String },
    /// The files on disk, including the untracked files that git does not ignore.
    WorkingTree,
}

/// An error from a `git` command.
#[derive(Debug)]
pub enum GitError {
    /// The `git` command cannot start, for example because it is not installed.
    NotStarted(io::Error),
    /// A `git` command ended with an error.
    Failed { command: String, message: String },
    /// The output of a `git` command cannot be read.
    InvalidOutput { command: String },
}

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::NotStarted(error) => write!(formatter, "Cannot run `git`: {error}."),
            GitError::Failed { command, message } => {
                write!(formatter, "`git {command}` failed: {message}")
            }
            GitError::InvalidOutput { command } => {
                write!(formatter, "Cannot read the output of `git {command}`.")
            }
        }
    }
}

/// Returns the error for the output of a `git` command that cannot be read.
pub(crate) fn create_output_error(command: &str) -> GitError {
    GitError::InvalidOutput {
        command: command.to_owned(),
    }
}

/// A file in a commit, with its path relative to the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitFile {
    /// The path relative to the project root.
    pub path: String,
    /// The blob ID.
    pub blob: String,
}

/// The git repository that contains a project, with the project root as the directory
/// for each command.
pub struct GitRepository {
    /// The project root.
    pub directory: PathBuf,
}

impl GitRepository {
    /// Creates the command for `git` with the arguments, in the project root.
    fn create_command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new("git");
        command.arg("-C").arg(&self.directory).args(arguments);
        command
    }

    /// Runs `git` with the arguments and returns its standard output.
    fn run(&self, arguments: &[&str]) -> Result<Vec<u8>, GitError> {
        let output = self
            .create_command(arguments)
            .stdin(Stdio::null())
            .output()
            .map_err(GitError::NotStarted)?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            // The first line of a git error message contains the cause.
            let message = message.lines().next().unwrap_or("").trim();
            return Err(GitError::Failed {
                command: arguments.join(" "),
                message: message
                    .strip_prefix("fatal: ")
                    .unwrap_or(message)
                    .to_owned(),
            });
        }
        Ok(output.stdout)
    }

    /// Returns the full object ID for the commit that `revision` names.
    pub fn resolve_commit(&self, revision: &str) -> Result<String, GitError> {
        let argument = format!("{revision}^{{commit}}");
        let arguments = ["rev-parse", "--verify", "--end-of-options", &argument];
        let output = self.run(&arguments)?;
        Ok(String::from_utf8_lossy(&output).trim().to_owned())
    }

    /// Returns the old and the new revision for a range.
    pub fn resolve_range(&self, range: &RevisionRange) -> Result<(String, Revision), GitError> {
        match range {
            RevisionRange::HeadToWorkingTree => {
                Ok((self.resolve_commit("HEAD")?, Revision::WorkingTree))
            }
            RevisionRange::CommitToWorkingTree { old } => {
                Ok((self.resolve_commit(old)?, Revision::WorkingTree))
            }
            RevisionRange::Commits { old, new } => {
                let old = self.resolve_commit(old)?;
                let id = self.resolve_commit(new)?;
                Ok((old, Revision::Commit { id }))
            }
            RevisionRange::MergeBase { base, head } => {
                let base = self.resolve_commit(base)?;
                let head = self.resolve_commit(head)?;
                let output = self.run(&["merge-base", &base, &head])?;
                let merge_base = String::from_utf8_lossy(&output).trim().to_owned();
                Ok((merge_base, Revision::Commit { id: head }))
            }
        }
    }

    /// Returns the files below the project root in a commit, sorted by path.
    pub fn list_files(&self, commit: &str) -> Result<Vec<CommitFile>, GitError> {
        let arguments = [
            "ls-tree",
            "-r",
            "-z",
            "--format=%(objecttype) %(objectname) %(path)",
            commit,
            "--",
            ".",
        ];
        let output = self.run(&arguments)?;
        let mut files = Vec::new();
        for record in output
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
        {
            let invalid = || create_output_error("ls-tree");
            let record = std::str::from_utf8(record).map_err(|_| invalid())?;
            let (kind, rest) = record.split_once(' ').ok_or_else(invalid)?;
            let (blob, path) = rest.split_once(' ').ok_or_else(invalid)?;
            // A submodule is a commit in the tree, and it has no content in this repository.
            if kind == "blob" {
                files.push(CommitFile {
                    path: path.to_owned(),
                    blob: blob.to_owned(),
                });
            }
        }
        files.sort_by(|first, second| first.path.cmp(&second.path));
        Ok(files)
    }

    /// Returns the renamed files between a commit and a revision, as pairs of the old
    /// and the new path, relative to the project root.
    ///
    /// For the working tree, git compares only the tracked files, so a rename to an
    /// untracked file is not found.
    pub fn find_renames(
        &self,
        old: &str,
        new: &Revision,
    ) -> Result<Vec<(String, String)>, GitError> {
        let mut arguments = vec![
            "diff",
            "--name-status",
            "-z",
            "--find-renames",
            "--relative",
            "--no-ext-diff",
            old,
        ];
        if let Revision::Commit { id } = new {
            arguments.push(id);
        }
        arguments.extend(["--", "."]);
        let output = self.run(&arguments)?;
        let text = String::from_utf8(output).map_err(|_| create_output_error("diff"))?;
        let mut fields = text.split('\0').filter(|field| !field.is_empty());
        let mut renames = Vec::new();
        while let Some(status) = fields.next() {
            // A rename has two paths, and the other statuses have one. Copies are not
            // detected, so the status `C` does not occur.
            let first_path = fields.next().ok_or_else(|| create_output_error("diff"))?;
            if status.starts_with('R') {
                let second_path = fields.next().ok_or_else(|| create_output_error("diff"))?;
                renames.push((first_path.to_owned(), second_path.to_owned()));
            }
        }
        Ok(renames)
    }

    /// Returns a reader for the content of the blobs in this repository.
    pub fn open_blob_reader(&self) -> BlobReader {
        BlobReader {
            command: self.create_command(&["cat-file", "--batch"]),
            process: None,
        }
    }
}

/// The running `git cat-file --batch` process with its streams.
struct BatchProcess {
    /// The process.
    child: Child,
    /// The standard input of the process, which receives the blob IDs.
    input: ChildStdin,
    /// The standard output of the process, which contains the content.
    output: BufReader<ChildStdout>,
}

/// Reads blobs with one `git cat-file --batch` process, which starts at the first read.
pub struct BlobReader {
    /// The command that starts the process.
    command: Command,
    /// The process, after the first read.
    process: Option<BatchProcess>,
}

impl BlobReader {
    /// Returns the content of a blob.
    pub fn read_blob(&mut self, blob: &str) -> io::Result<Vec<u8>> {
        if self.process.is_none() {
            let mut child = self
                .command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            // Both streams are piped, so the child has them.
            let input = child.stdin.take().expect("The input is piped.");
            let output = BufReader::new(child.stdout.take().expect("The output is piped."));
            self.process = Some(BatchProcess {
                child,
                input,
                output,
            });
        }
        let process = self.process.as_mut().expect("The process is started.");
        writeln!(process.input, "{blob}")?;
        process.input.flush()?;
        let mut header = String::new();
        process.output.read_line(&mut header)?;
        // The header is `<id> <type> <size>`, or `<id> missing` for an unknown ID.
        let size: usize = header
            .trim_end()
            .rsplit(' ')
            .next()
            .and_then(|size| size.parse().ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("git has no object `{blob}`"),
                )
            })?;
        let mut content = vec![0; size + 1];
        process.output.read_exact(&mut content)?;
        // The content ends with a line break that is not part of the blob.
        content.pop();
        Ok(content)
    }
}

impl Drop for BlobReader {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.take() {
            // The process ends when its standard input closes.
            drop(process.input);
            let _ = process.child.wait();
        }
    }
}

/// Reads the files of a commit, with the blob ID as the cache key for each file.
pub struct CommitReader {
    /// The blob ID for each path relative to the project root.
    blobs: HashMap<String, String>,
    /// The reader for the content.
    reader: BlobReader,
}

impl CommitReader {
    /// Creates a reader for the files in `files`.
    pub fn new(files: &[CommitFile], reader: BlobReader) -> CommitReader {
        CommitReader {
            blobs: files
                .iter()
                .map(|file| (file.path.clone(), file.blob.clone()))
                .collect(),
            reader,
        }
    }
}

impl FileReader for CommitReader {
    fn read_file(&mut self, path: &str) -> io::Result<String> {
        let blob = self.blobs.get(path).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "the file is not in the commit")
        })?;
        String::from_utf8(self.reader.read_blob(blob)?)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the file is not UTF-8"))
    }

    fn summary_key(&self, file: &ProjectFile) -> SummaryKey<'_> {
        match self.blobs.get(&file.path) {
            Some(blob) => SummaryKey::Blob(blob),
            None => SummaryKey::Uncached,
        }
    }
}

/// Returns the source files in `language` in a commit as project files.
///
/// A file in a commit has no size or modification time that the cache uses, so both are 0.
pub fn select_source_files(language: Language, files: &[CommitFile]) -> Vec<ProjectFile> {
    files
        .iter()
        .filter(|file| {
            Path::new(&file.path).extension().is_some_and(|extension| {
                language
                    .source_extensions()
                    .contains(&extension.to_str().unwrap_or_default())
            })
        })
        .map(|file| ProjectFile {
            path: file.path.clone(),
            size: 0,
            modified: 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! Shows how the revisions and the changed files are read from git.
    use super::{
        BlobReader, CommitFile, CommitReader, GitError, GitRepository, Revision, RevisionRange,
        create_output_error, select_source_files,
    };
    use crate::cache::Cache;
    use crate::git_testing::{commit_all, create_repository, run_git, write_files};
    use crate::index::ModuleId;
    use crate::language::Language;
    use crate::layout::ProjectFile;
    use crate::project::FileReader;
    use crate::project::Project;
    use crate::project::SummaryKey;
    use crate::settings::parse_settings;
    use std::io;
    use std::process::Command;

    const FILES: &[(&str, &str)] = &[
        ("pyproject.toml", "[project]\nname = \"demo\"\n"),
        ("src/demo/__init__.py", "\"\"\"Demo.\"\"\"\n"),
        (
            "src/demo/tokens.py",
            "\"\"\"Tokens.\"\"\"\n\nA = 1\nB = 2\nC = 3\n",
        ),
    ];

    /// The revision range arguments have the same meaning as the arguments of `git diff`.
    #[test]
    fn revision_arguments_follow_git_diff() {
        let cases = [
            (None, RevisionRange::HeadToWorkingTree, "HEAD"),
            (
                Some("main"),
                RevisionRange::CommitToWorkingTree {
                    old: "main".to_owned(),
                },
                "main",
            ),
            (
                Some("a..b"),
                RevisionRange::Commits {
                    old: "a".to_owned(),
                    new: "b".to_owned(),
                },
                "a..b",
            ),
            (
                Some("main..."),
                RevisionRange::MergeBase {
                    base: "main".to_owned(),
                    head: "HEAD".to_owned(),
                },
                "main...HEAD",
            ),
            (
                Some("..b"),
                RevisionRange::Commits {
                    old: "HEAD".to_owned(),
                    new: "b".to_owned(),
                },
                "HEAD..b",
            ),
        ];
        for (argument, range, label) in cases {
            let parsed = RevisionRange::parse(argument);
            assert_eq!(parsed, range);
            assert_eq!(parsed.to_string(), label);
            assert_eq!(
                parsed.ends_in_working_tree(),
                argument.is_none_or(|argument| !argument.contains(".."))
            );
        }
    }

    /// The changed files list a rename, an edit and an untracked file.
    #[test]
    fn a_rename_an_edit_and_an_untracked_file_are_read() {
        let directory = create_repository(FILES);
        let root = directory.path();
        run_git(root, &["checkout", "-q", "-b", "feature"]);
        run_git(root, &["mv", "src/demo/tokens.py", "src/demo/lexer.py"]);
        write_files(
            root,
            &[(
                "src/demo/lexer.py",
                "\"\"\"Tokens.\"\"\"\n\nA = 1\nB = 2\nC = 4\n",
            )],
        );
        commit_all(root, "Move the tokens");
        write_files(
            root,
            &[
                ("src/demo/new.py", "\"\"\"New.\"\"\"\n"),
                ("src/demo/__init__.py", "\"\"\"Changed.\"\"\"\n"),
            ],
        );
        let repository = GitRepository {
            directory: root.join("src"),
        };
        let range = RevisionRange::parse(Some("main...feature"));
        let (old, new) = repository.resolve_range(&range).unwrap();
        assert_eq!(old, repository.resolve_commit("main").unwrap());
        let id = repository.resolve_commit("feature").unwrap();
        assert_eq!(new, Revision::Commit { id: id.clone() });
        let commits = RevisionRange::parse(Some("main..feature"));
        assert_eq!(
            repository.resolve_range(&commits).unwrap(),
            (old.clone(), new.clone())
        );
        let working_tree = RevisionRange::parse(Some("main"));
        assert_eq!(
            repository.resolve_range(&working_tree).unwrap(),
            (old.clone(), Revision::WorkingTree)
        );
        let renames = repository.find_renames(&old, &new).unwrap();
        assert_eq!(
            renames,
            [("demo/tokens.py".to_owned(), "demo/lexer.py".to_owned())]
        );
        // The edit is not a rename, and the untracked file is not part of the diff.
        let renames = repository
            .find_renames(&id, &Revision::WorkingTree)
            .unwrap();
        assert!(renames.is_empty());
        let files = repository.list_files(&id).unwrap();
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["demo/__init__.py", "demo/lexer.py"]);
        let mut reader = CommitReader::new(&files, repository.open_blob_reader());
        let text = reader.read_file("demo/lexer.py").unwrap();
        assert!(text.ends_with("C = 4\n"), "{text}");
        assert_eq!(
            reader.read_file("demo/new.py").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let python_files = select_source_files(Language::Python, &files);
        assert_eq!(
            reader.summary_key(&python_files[0]),
            SummaryKey::Blob(&files[0].blob)
        );
        let unknown = ProjectFile {
            path: "other.py".to_owned(),
            size: 0,
            modified: 0,
        };
        assert_eq!(reader.summary_key(&unknown), SummaryKey::Uncached);
        let error = reader.reader.read_blob("0000").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    /// The commit summaries come from the cache when the cache has them.
    #[test]
    fn commit_summaries_come_from_the_cache() {
        let directory = create_repository(FILES);
        let root = directory.path();
        let repository = GitRepository {
            directory: root.to_path_buf(),
        };
        let files = repository.list_files("HEAD").unwrap();
        let cache_directory = root.join(".presmod_cache");
        let load = || {
            let mut cache = Cache::open(&cache_directory);
            let settings = parse_settings(root.to_path_buf(), FILES[0].1).unwrap();
            let mut reader = CommitReader::new(&files, repository.open_blob_reader());
            let python_files = select_source_files(Language::Python, &files);
            let project = Project::load(settings, python_files, &mut reader, &mut cache).unwrap();
            cache.save().unwrap();
            // A module has a parsed source only if its summary was not in the cache.
            project.module_source(ModuleId(1)).is_some()
        };
        assert!(load());
        let version_directory = cache_directory.join(env!("CARGO_PKG_VERSION"));
        assert!(version_directory.join("blobs.json").is_file());
        assert!(!load());
    }

    /// An invalid revision or a directory that is not a repository is an error.
    #[test]
    fn invalid_revisions_and_directories_are_errors() {
        let directory = create_repository(FILES);
        let repository = GitRepository {
            directory: directory.path().to_path_buf(),
        };
        let error = repository.resolve_commit("missing").unwrap_err();
        assert!(matches!(error, GitError::Failed { .. }), "{error}");
        assert!(error.to_string().starts_with("`git rev-parse"), "{error}");
        let outside = tempfile::tempdir().unwrap();
        let repository = GitRepository {
            directory: outside.path().to_path_buf(),
        };
        let error = repository
            .resolve_range(&RevisionRange::HeadToWorkingTree)
            .unwrap_err();
        assert!(
            error.to_string().contains("not a git repository"),
            "{error}"
        );
        let missing = GitRepository {
            directory: outside.path().join("missing"),
        };
        assert!(missing.list_files("HEAD").is_err());
        let error = GitError::NotStarted(io::Error::other("no git"));
        assert_eq!(error.to_string(), "Cannot run `git`: no git.");
        let error = create_output_error("diff");
        assert_eq!(error.to_string(), "Cannot read the output of `git diff`.");
    }

    /// A file that is not valid UTF-8 is an error.
    #[test]
    fn non_utf8_files_are_errors() {
        let directory = create_repository(FILES);
        std::fs::write(directory.path().join("src/demo/binary.py"), [0xff, 0xfe]).unwrap();
        commit_all(directory.path(), "Add a binary file");
        let repository = GitRepository {
            directory: directory.path().to_path_buf(),
        };
        let files = repository.list_files("HEAD").unwrap();
        let mut reader = CommitReader::new(&files, repository.open_blob_reader());
        let error = reader.read_file("src/demo/binary.py").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    /// A `CommitFile` has the path and the blob ID of a file in the commit.
    #[test]
    fn a_commit_file_has_a_path_and_a_blob_id() {
        let directory = create_repository(FILES);
        let repository = GitRepository {
            directory: directory.path().to_path_buf(),
        };
        let files: Vec<CommitFile> = repository.list_files("HEAD").unwrap();
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "pyproject.toml",
                "src/demo/__init__.py",
                "src/demo/tokens.py"
            ]
        );
        let output = Command::new("git")
            .arg("-C")
            .arg(directory.path())
            .args(["rev-parse", "HEAD:src/demo/tokens.py"])
            .output()
            .unwrap();
        let expected = CommitFile {
            path: "src/demo/tokens.py".to_owned(),
            blob: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        };
        assert_eq!(files[2], expected);
    }

    /// A `BlobReader` returns the content of each blob that it reads, and a not found error for an unknown blob ID.
    #[test]
    fn a_blob_reader_returns_the_content_of_blobs() {
        let directory = create_repository(FILES);
        let repository = GitRepository {
            directory: directory.path().to_path_buf(),
        };
        let files = repository.list_files("HEAD").unwrap();
        let mut blob_reader: BlobReader = repository.open_blob_reader();
        for (file, (_, text)) in files.iter().zip(FILES) {
            let content = blob_reader.read_blob(&file.blob).unwrap();
            assert_eq!(String::from_utf8(content).unwrap(), *text);
        }
        let error = blob_reader.read_blob("0000").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        let content = blob_reader.read_blob(&files[0].blob).unwrap();
        assert_eq!(content, FILES[0].1.as_bytes());
    }
}
