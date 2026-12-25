//! Builds a problem report archive for `presmod report`.
//!
//! The archive is a zip file with the message of the user, the source files that are
//! relevant to the reported problem, the project configuration, the rule violations of
//! those files, and the attachments of the user. With anonymization, the identifiers,
//! literals and comments of the source files are replaced, and the mapping stays only
//! in memory: the archive never contains the data to undo it.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anstream::{AutoStream, ColorChoice};
use serde::Serialize;
use xxhash_rust::xxh3::Xxh3;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::anonymize::Anonymizer;
use crate::command_error::CommandError;
use crate::commands::{CheckOptions, ViolationFormat, check_loaded_projects};
use crate::language::Language;
use crate::layout::relative_project_path;
use crate::project_loading::{LoadOptions, LoadedProject, load_projects};
use crate::settings::{presmod_settings_path, read_project_file};
use crate::terminal::{Spinner, StatusWriter};
use crate::workspaces::find_enclosing_workspace;

/// A file that the user attaches to the report, such as a screenshot.
pub struct ReportAttachment {
    /// The file name in the archive.
    pub name: String,
    /// The content of the file.
    pub bytes: Vec<u8>,
}

/// The options for `presmod report`.
pub struct ReportOptions<'o> {
    /// The current directory, which is the start for the search for the project.
    pub current_directory: &'o Path,
    /// The files and directories to include, relative to the current directory. An empty
    /// list includes the whole project.
    pub paths: &'o [PathBuf],
    /// The message of the user, stored as `README.md` in the archive.
    pub message: &'o str,
    /// The files to attach, such as screenshots. They are copied as they are.
    pub attachments: &'o [ReportAttachment],
    /// Whether to anonymize the source files. The anonymization is always on in the
    /// browser and editor interfaces; the command line turns it off with
    /// `--no-anonymize`.
    pub anonymize: bool,
    /// The path of the archive to write, or `None` for a dry run that writes nothing.
    pub output: Option<&'o Path>,
}

/// The summary of a built report, printed after `presmod report` so that the user can
/// check what the archive contains.
pub struct ReportSummary {
    /// The path of the written archive, or `None` for a dry run.
    pub archive_path: Option<PathBuf>,
    /// The paths in the archive.
    pub included: Vec<String>,
    /// The files that were left out, with the reason.
    pub excluded: Vec<String>,
    /// The attachments in the archive.
    pub attachments: Vec<String>,
}

/// One file in the manifest of the archive.
#[derive(Serialize)]
struct ManifestFile {
    path: String,
    bytes: u64,
    xxh3: String,
}

/// The `manifest.json` of the archive.
#[derive(Serialize)]
struct Manifest {
    presmod_version: &'static str,
    os: &'static str,
    arch: &'static str,
    anonymized: bool,
    command: String,
    included: Vec<ManifestFile>,
    excluded: Vec<String>,
    attachments: Vec<String>,
}

/// The assembled contents of a report archive, before it is zipped.
pub struct AssembledReport {
    /// The files of the archive, with their archive-relative paths.
    pub files: Vec<(String, Vec<u8>)>,
    /// The files that were left out, with the reason.
    pub excluded: Vec<String>,
    /// The attachments in the archive.
    pub attachments: Vec<String>,
}

/// Assembles the files of the report archive without writing it.
pub fn assemble_report(options: &ReportOptions) -> Result<AssembledReport, CommandError> {
    let mut loaded_projects = load_projects(
        LoadOptions {
            current_directory: options.current_directory,
            uses_cache: false,
            override_file: None,
        },
        None,
    )?;
    let project_root = loaded_projects
        .first()
        .map(|loaded| loaded.project.settings.project_root.clone())
        .unwrap_or_else(|| options.current_directory.to_path_buf());

    let selected = select_relative_paths(&project_root, options.current_directory, options.paths)?;

    let mut anonymizer = Anonymizer::new();
    let mut included: Vec<(String, Vec<u8>)> = Vec::new();
    let mut excluded: Vec<String> = Vec::new();
    for loaded in &loaded_projects {
        let language = loaded.project.settings.language;
        for file in &loaded.files {
            if !selected.is_empty() && !selected.iter().any(|path| file.path.starts_with(path)) {
                continue;
            }
            let full_path = project_root.join(&file.path);
            // The archive path is registered before the file is read, so that the
            // excluded files and the captured output do not contain the real path.
            let display_path = if options.anonymize {
                anonymizer.archive_path(&file.path)
            } else {
                file.path.clone()
            };
            let Some(bytes) = read_included_file(&full_path, &display_path, &mut excluded) else {
                continue;
            };
            let content = if options.anonymize {
                // The bytes are valid UTF-8, because `read_included_file` checks them.
                let text = String::from_utf8_lossy(&bytes);
                match anonymizer.source(language, &file.path, &text) {
                    Some(anonymized) => anonymized.into_bytes(),
                    None => {
                        excluded.push(format!("{display_path} (cannot be anonymized)"));
                        continue;
                    }
                }
            } else {
                bytes
            };
            included.push((format!("input/{display_path}"), content));
        }
    }

    let mut configs: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, directory, language) in list_config_files(
        &project_root,
        &loaded_projects,
        options.anonymize,
        &mut anonymizer,
    ) {
        if !directory.join(language.project_file_name()).is_file() {
            continue;
        }
        let text = read_project_file(&directory, language)?;
        // Only the presmod settings are relevant to a problem report. The rest of the
        // project file can contain private data, such as package names or dependencies.
        let Some(settings) = presmod_settings_table(language, &text) else {
            continue;
        };
        let text = settings.replace(
            options.current_directory.to_str().unwrap_or_default(),
            "<project>",
        );
        let text = if options.anonymize {
            anonymize_config_comments(&text, &mut anonymizer)
        } else {
            text
        };
        configs.push((format!("config/{name}"), text.into_bytes()));
    }

    let command = reproduce_command(options.paths, options.anonymize);
    let mut violations = capture_violations(options, &mut loaded_projects);
    if options.anonymize {
        for (_, bytes) in &mut violations {
            let text = String::from_utf8_lossy(bytes).into_owned();
            *bytes = anonymizer.scrub_text(&text).into_bytes();
        }
    }

    let mut attachments: Vec<(String, Vec<u8>)> = Vec::new();
    let mut attachment_names: Vec<String> = Vec::new();
    for attachment in options.attachments {
        let name = unique_attachment_name(&attachment.name, &attachment_names);
        attachments.push((format!("attachments/{name}"), attachment.bytes.clone()));
        attachment_names.push(name);
    }

    let readme = format!(
        "# Problem report\n\n{}\n\n## Reproduce\n\n```\n{command}\n```\n",
        options.message.trim(),
    );
    let manifest = Manifest {
        presmod_version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        anonymized: options.anonymize,
        command: command.clone(),
        included: included
            .iter()
            .chain(&configs)
            .map(|(path, bytes)| ManifestFile {
                path: path.clone(),
                bytes: bytes.len() as u64,
                xxh3: {
                    let mut hasher = Xxh3::new();
                    hasher.update(bytes);
                    format!("{:016x}", hasher.digest())
                },
            })
            .collect(),
        excluded: excluded.clone(),
        attachments: attachment_names.clone(),
    };

    let mut all_files: Vec<(String, Vec<u8>)> = Vec::new();
    all_files.push(("README.md".to_owned(), readme.into_bytes()));
    all_files.push((
        "command.txt".to_owned(),
        format!("{command}\n").into_bytes(),
    ));
    all_files.push((
        "manifest.json".to_owned(),
        serde_json::to_string_pretty(&manifest)
            .map_err(|error| CommandError::Output(error.into()))?
            .into_bytes(),
    ));
    all_files.extend(configs);
    all_files.extend(included);
    all_files.extend(violations);
    all_files.extend(attachments);

    Ok(AssembledReport {
        files: all_files,
        excluded,
        attachments: attachment_names,
    })
}

/// Builds the report archive, or only summarizes it when `options.output` is `None`.
pub fn build_report(options: &ReportOptions) -> Result<ReportSummary, CommandError> {
    let assembled = assemble_report(options)?;
    let included: Vec<String> = assembled
        .files
        .iter()
        .map(|(path, _)| path.clone())
        .collect();
    let archive_path = match options.output {
        Some(output) => {
            write_archive(output, &assembled.files)?;
            Some(output.to_path_buf())
        }
        None => None,
    };
    Ok(ReportSummary {
        archive_path,
        included,
        excluded: assembled.excluded,
        attachments: assembled.attachments,
    })
}

/// Writes the archive into `writer`.
pub fn write_archive_to<W: Write + std::io::Seek>(
    writer: W,
    files: &[(String, Vec<u8>)],
) -> Result<(), CommandError> {
    let mut archive = ZipWriter::new(writer);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in files {
        archive
            .start_file(name, options)
            .map_err(|error| CommandError::Output(error.into()))?;
        archive.write_all(bytes).map_err(CommandError::Output)?;
    }
    archive
        .finish()
        .map_err(|error| CommandError::Output(error.into()))?;
    Ok(())
}

/// Returns the project files whose settings apply to the loaded projects, as the name in the
/// archive, the directory and the language. They are the project files in the project root
/// and in the workspace members, and the `Cargo.toml` file of the workspace when the project
/// root is a member.
fn list_config_files(
    project_root: &Path,
    loaded_projects: &[LoadedProject],
    anonymize: bool,
    anonymizer: &mut Anonymizer,
) -> Vec<(String, PathBuf, Language)> {
    let mut files: Vec<(String, PathBuf, Language)> = Language::ALL
        .into_iter()
        .map(|language| {
            let name = language.project_file_name().to_owned();
            (name, project_root.to_path_buf(), language)
        })
        .collect();
    for loaded in loaded_projects {
        let settings = &loaded.project.settings;
        if settings.crate_directory.is_empty() {
            continue;
        }
        let path = format!("{}/Cargo.toml", settings.crate_directory);
        let name = if anonymize {
            anonymizer.archive_path(&path)
        } else {
            path
        };
        let directory = project_root.join(&settings.crate_directory);
        files.push((name, directory, Language::Rust));
    }
    if let Some(location) = find_enclosing_workspace(project_root) {
        files.push((
            "workspace/Cargo.toml".to_owned(),
            location.workspace_root,
            Language::Rust,
        ));
    }
    files
}

/// Returns the content of a file for the report, or records the exclusion reason and
/// returns `None`.
pub(crate) fn read_included_file(
    full_path: &Path,
    path: &str,
    excluded: &mut Vec<String>,
) -> Option<Vec<u8>> {
    let bytes = match read_report_file(full_path) {
        Some(bytes) => bytes,
        None => {
            excluded.push(format!("{path} (unreadable)"));
            return None;
        }
    };
    if let Some(reason) = exclusion_reason(&bytes) {
        excluded.push(format!("{path} ({reason})"));
        return None;
    }
    Some(bytes)
}

/// Returns the content of a file for the report, or `None` when it cannot be read.
pub(crate) fn read_report_file(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}

/// Returns why a file is excluded from the report, or `None` when it is included.
pub(crate) fn exclusion_reason(bytes: &[u8]) -> Option<&'static str> {
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        Some("binary")
    } else if std::str::from_utf8(bytes).is_err() {
        Some("not UTF-8")
    } else {
        None
    }
}

/// Returns the paths relative to the project root, or an empty list for the whole
/// project.
fn select_relative_paths(
    project_root: &Path,
    current_directory: &Path,
    paths: &[PathBuf],
) -> Result<Vec<String>, CommandError> {
    let mut selected = Vec::new();
    for path in paths {
        let relative = relative_project_path(project_root, &current_directory.join(path))
            .ok_or_else(|| CommandError::OutsideProject { path: path.clone() })?;
        selected.push(relative);
    }
    Ok(selected)
}

/// Returns a file name for an attachment that is safe in a zip entry name and different
/// from the names in `taken`. Only the last segment of `name` is kept, so that the name
/// cannot leave the `attachments/` directory.
fn unique_attachment_name(name: &str, taken: &[String]) -> String {
    let last_segment = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let base = match last_segment {
        "" | "." | ".." => "attachment",
        segment => segment,
    };
    let mut candidate = base.to_owned();
    let mut number = 1;
    while taken.contains(&candidate) {
        number += 1;
        candidate = format!("{number}-{base}");
    }
    candidate
}

/// Returns the command that reproduces the report. An anonymized report does not list the
/// paths, because they are the original paths. The archive contains only the selected
/// files, so the command without paths checks the same files.
pub(crate) fn reproduce_command(paths: &[PathBuf], anonymize: bool) -> String {
    let mut command = "presmod check".to_owned();
    for path in paths.iter().filter(|_| !anonymize) {
        command.push(' ');
        command.push_str(&path.to_string_lossy());
    }
    command
}

/// Returns a project file that contains only the presmod settings of `text`, or `None`
/// when the file has no presmod settings.
fn presmod_settings_table(language: Language, text: &str) -> Option<String> {
    let document: toml::Table = text.parse().ok()?;
    let path = presmod_settings_path(language, &document)?;
    let mut value = path
        .iter()
        .try_fold(&toml::Value::Table(document.clone()), |value, key| {
            value.get(*key)
        })?
        .clone();
    for key in path.iter().rev() {
        let mut table = toml::map::Map::new();
        table.insert((*key).to_owned(), value);
        value = toml::Value::Table(table);
    }
    toml::to_string(&value).ok()
}

/// Runs `presmod check` on the selected paths of the loaded projects and returns the
/// violations as text and JSON, to store in the `output/` directory of the archive.
fn capture_violations(
    options: &ReportOptions,
    loaded_projects: &mut [LoadedProject],
) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    for format in [ViolationFormat::Text, ViolationFormat::Json] {
        let mut output: AutoStream<Vec<u8>> = AutoStream::new(Vec::new(), ColorChoice::Never);
        let mut status = StatusWriter {
            stream: AutoStream::new(Vec::new(), ColorChoice::Never),
            is_quiet: true,
        };
        let check_options = CheckOptions {
            paths: options.paths,
            format,
            coverage_paths: &[],
            language: None,
        };
        check_loaded_projects(
            &mut output,
            &mut status,
            loaded_projects,
            &check_options,
            options.current_directory,
            Instant::now(),
            Spinner::start("Checking the project", false),
        )
        // The project loaded and the paths were selected above, so the check cannot fail.
        .expect("the project loaded above");
        let name = match format {
            ViolationFormat::Text => "output/violations.txt",
            ViolationFormat::Json => "output/violations.json",
        };
        files.push((name.to_owned(), output.into_inner()));
    }
    files
}

/// Replaces the full-line `#` comments of a configuration file with random letters.
pub(crate) fn anonymize_config_comments(text: &str, anonymizer: &mut Anonymizer) -> String {
    text.lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                let indent = &line[..line.len() - trimmed.len()];
                format!(
                    "{indent}{}",
                    anonymizer_comment_scramble(trimmed, anonymizer)
                )
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn anonymizer_comment_scramble(comment: &str, anonymizer: &mut Anonymizer) -> String {
    comment
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                anonymizer.random_letter()
            } else {
                c
            }
        })
        .collect()
}

/// Writes the archive with one file for each entry.
fn write_archive(path: &Path, files: &[(String, Vec<u8>)]) -> Result<(), CommandError> {
    let file = fs::File::create(path).map_err(CommandError::Output)?;
    write_archive_to(file, files)
}

#[cfg(test)]
mod tests {
    //! Shows how the report archive is assembled.
    use super::{
        AssembledReport, ReportAttachment, ReportOptions, ReportSummary, anonymize_config_comments,
        assemble_report, build_report, exclusion_reason, read_included_file, read_report_file,
        reproduce_command, write_archive_to,
    };
    use crate::anonymize::Anonymizer;
    use crate::command_error::CommandError;
    use crate::commands::{CheckOptions, ViolationFormat, run_check};
    use crate::language::Language;
    use crate::project_loading::LoadOptions;
    use crate::project_testing::{WORKSPACE_FILES, write_project_directory};
    use crate::terminal::StatusWriter;
    use anstream::{AutoStream, ColorChoice};
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;
    use tempfile::TempDir;

    /// The reproduce command lists the paths, except in an anonymized report.
    #[test]
    fn the_reproduce_command_lists_paths_unless_anonymized() {
        let paths = [PathBuf::from("src"), PathBuf::from("lib")];
        assert_eq!(reproduce_command(&paths, false), "presmod check src lib");
        assert_eq!(reproduce_command(&paths, true), "presmod check");
    }

    const DEMO: &[(&str, &str)] = &[
        (
            "pyproject.toml",
            "[project]\nname = \"demo-secret-name\"\n\n[tool.presmod]\ntest-root = \"tests\"\n",
        ),
        (
            "src/demo/__init__.py",
            "\"\"\"Demo package.\"\"\"\n\nfrom .tokens import tokenize\n\n__all__ = [\"tokenize\"]\n",
        ),
        (
            "src/demo/tokens.py",
            "\"\"\"Splits text into tokens.\"\"\"\n\n__all__ = [\"tokenize\"]\n\n\ndef tokenize(text):\n    \"\"\"Tokenizes.\"\"\"\n    return text.split()  # secret comment\n",
        ),
    ];

    fn write_project(root: &Path) {
        for (path, content) in DEMO {
            let full = root.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, content).unwrap();
        }
        fs::write(root.join("logo.png"), [0u8, 159, 146, 150, 0, 0]).unwrap();
    }

    /// The report for a workspace contains the settings of the workspace and of each member,
    /// and an anonymized report does not contain the directory of a member.
    #[test]
    fn a_workspace_report_contains_the_settings_of_the_members() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let list_configs = |current_directory: &Path, anonymize: bool| -> Vec<String> {
            let summary = build_report(&ReportOptions {
                current_directory,
                paths: &[],
                message: "",
                attachments: &[],
                anonymize,
                output: None,
            })
            .unwrap();
            summary
                .included
                .into_iter()
                .filter(|path| path.starts_with("config/"))
                .collect()
        };
        let root = directory.path();
        assert_eq!(
            list_configs(root, false),
            ["config/Cargo.toml", "config/crates/first/Cargo.toml"]
        );
        let anonymized = list_configs(root, true);
        assert_eq!(anonymized.len(), 2);
        assert!(
            anonymized.iter().all(|path| !path.contains("first")),
            "{anonymized:?}"
        );
        assert_eq!(
            list_configs(&root.join("crates/first"), false),
            ["config/Cargo.toml", "config/workspace/Cargo.toml"]
        );
    }

    /// Report archive contains only relevant files.
    #[test]
    fn report_archive_contains_only_relevant_files() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write_project(root);
        let output = root.join("report.zip");
        let summary = build_report(&ReportOptions {
            current_directory: root,
            paths: &[],
            message: "The poster is wrong.",
            attachments: &[],
            anonymize: true,
            output: Some(&output),
        })
        .unwrap();
        assert_eq!(summary.archive_path.as_deref(), Some(output.as_path()));
        assert!(
            summary
                .included
                .iter()
                .any(|path| path.starts_with("input/"))
        );
        assert!(summary.included.contains(&"README.md".to_owned()));
        assert!(summary.included.contains(&"manifest.json".to_owned()));
        assert!(
            summary
                .included
                .contains(&"output/violations.json".to_owned())
        );
        assert!(!summary.included.iter().any(|path| path.contains("logo")));
        let archive = zip::ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        let mut names: Vec<String> = archive.file_names().map(str::to_owned).collect();
        names.sort();
        let mut archive = archive;
        let read = |archive: &mut zip::ZipArchive<_>, name: &str| {
            let mut file = archive.by_name(name).unwrap();
            let mut text = String::new();
            std::io::Read::read_to_string(&mut file, &mut text).unwrap();
            text
        };
        let config = read(&mut archive, "config/pyproject.toml");
        assert!(config.contains("[tool.presmod]"), "{config}");
        assert!(!config.contains("[project]"), "{config}");
        assert!(!config.contains("demo-secret-name"), "{config}");
        let violations = read(&mut archive, "output/violations.json");
        assert!(!violations.contains("tokenize"), "{violations}");
        assert!(!violations.contains("src/demo/tokens.py"), "{violations}");
        let input_name = names
            .iter()
            .find(|name| name.starts_with("input/"))
            .unwrap()
            .clone();
        let input = read(&mut archive, &input_name);
        assert!(!input.contains("tokenize"), "{input}");
        assert!(names.iter().any(|name| name == "README.md"));
        assert!(names.iter().any(|name| name == "manifest.json"));
    }

    /// Returns the text of the entry `name` in an assembled report.
    fn entry_text(report: &AssembledReport, name: &str) -> String {
        let (_, bytes) = report
            .files
            .iter()
            .find(|(path, _)| path == name)
            .unwrap_or_else(|| panic!("no entry {name} in {:?}", report.excluded));
        String::from_utf8(bytes.clone()).unwrap()
    }

    /// An anonymized report contains no part of the real paths, in file names, in the
    /// command, in the manifest, in the exclusion reasons and in the captured output.
    #[test]
    fn an_anonymized_report_hides_the_real_paths() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write_project(root);
        fs::create_dir_all(root.join("src/acme_billing")).unwrap();
        fs::write(
            root.join("src/acme_billing/secret_ledger.py"),
            "def secret_ledger():\n    pass\n",
        )
        .unwrap();
        fs::write(root.join("src/acme_billing/secret_blob.py"), [0u8, 1, 2]).unwrap();
        let report = assemble_report(&ReportOptions {
            current_directory: root,
            paths: &[PathBuf::from("src/acme_billing")],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        })
        .unwrap();
        for (name, bytes) in &report.files {
            let text = String::from_utf8_lossy(bytes);
            for secret in ["acme_billing", "secret_ledger", "secret_blob"] {
                assert!(!name.contains(secret), "{name}");
                assert!(!text.contains(secret), "{name}: {text}");
            }
        }
        assert_eq!(entry_text(&report, "command.txt"), "presmod check\n");
        assert_eq!(report.excluded.len(), 1, "{:?}", report.excluded);
        assert!(report.excluded[0].ends_with("(binary)"));
    }

    /// An attachment name keeps only its last path segment, and equal names get a prefix.
    #[test]
    fn attachment_names_stay_in_the_attachments_directory() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write_project(root);
        let names = ["../../escape.txt", "a\\b\\escape.txt", "..", "escape.txt"];
        let attachments: Vec<ReportAttachment> = names
            .iter()
            .map(|name| ReportAttachment {
                name: (*name).to_owned(),
                bytes: b"x".to_vec(),
            })
            .collect();
        let report = assemble_report(&ReportOptions {
            current_directory: root,
            paths: &[],
            message: "",
            attachments: &attachments,
            anonymize: false,
            output: None,
        })
        .unwrap();
        assert_eq!(
            report.attachments,
            ["escape.txt", "2-escape.txt", "attachment", "3-escape.txt"]
        );
        let mut seen = std::collections::HashSet::new();
        for (name, _) in &report.files {
            assert!(seen.insert(name.clone()), "duplicate entry {name}");
        }
    }

    /// The settings of a Rust project are in the report, and a Rust file that does not
    /// parse is left out of an anonymized report.
    #[test]
    fn rust_settings_are_reported_and_invalid_rust_is_excluded() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"secret-crate\"\nversion = \"0.1.0\"\n\n[package.metadata.presmod]\ntest-root = \"tests\"\n",
        )
        .unwrap();
        fs::write(root.join("src/lib.rs"), "//! Library.\n").unwrap();
        fs::write(root.join("src/broken.rs"), "fn secret( {\n").unwrap();
        let report = assemble_report(&ReportOptions {
            current_directory: root,
            paths: &[],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        })
        .unwrap();
        let config = entry_text(&report, "config/Cargo.toml");
        assert!(config.contains("test-root"), "{config}");
        assert!(!config.contains("secret-crate"), "{config}");
        assert!(
            report
                .excluded
                .iter()
                .any(|entry| entry.ends_with("(cannot be anonymized)")),
            "{:?}",
            report.excluded
        );
        assert!(
            report
                .files
                .iter()
                .all(|(_, bytes)| !String::from_utf8_lossy(bytes).contains("secret")),
        );
    }

    /// The settings of a C/C++ project are in the report with the other languages, and the
    /// source files are anonymized.
    #[test]
    fn cpp_settings_are_reported_and_cpp_files_are_anonymized() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("CMakeLists.txt"), "project(secret_demo)\n").unwrap();
        fs::write(
            root.join("presmod.toml"),
            "[cpp]\n# Secret note.\ntest-root = \"tests\"\n",
        )
        .unwrap();
        fs::write(
            root.join("src/secret_parser.h"),
            "// Secret parser.\nint secret_parse(const char* secret_text);\n",
        )
        .unwrap();
        let report = assemble_report(&ReportOptions {
            current_directory: root,
            paths: &[],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        })
        .unwrap();
        let config = entry_text(&report, "config/presmod.toml");
        assert!(config.contains("test-root"), "{config}");
        assert!(!config.contains("Secret"), "{config}");
        assert!(report.excluded.is_empty(), "{:?}", report.excluded);
        assert!(report.files.iter().any(|(name, _)| name.ends_with(".h")));
        for (name, bytes) in &report.files {
            let text = String::from_utf8_lossy(bytes).to_lowercase();
            assert!(!name.contains("secret"), "{name}");
            assert!(!text.contains("secret"), "{name}: {text}");
        }
    }

    /// A dry run writes nothing and returns a `ReportSummary` without an archive path.
    #[test]
    fn dry_run_writes_nothing() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write_project(root);
        let summary: ReportSummary = build_report(&ReportOptions {
            current_directory: root,
            paths: &[],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        })
        .unwrap();
        assert!(summary.archive_path.is_none());
        assert!(!summary.included.is_empty());
        assert!(!root.join("report.zip").exists());
    }

    /// A binary or non-UTF-8 source file is excluded, an attachment is copied as it is,
    /// and without anonymization the archive keeps the original paths.
    #[test]
    fn a_report_excludes_binary_files_and_keeps_attachments_without_anonymization() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write_project(root);
        fs::write(root.join("src/demo/blob.py"), [0u8, 1, 2, 3]).unwrap();
        let attachment = ReportAttachment {
            name: "note.txt".to_owned(),
            bytes: b"hello".to_vec(),
        };
        let summary = build_report(&ReportOptions {
            current_directory: root,
            paths: &[],
            message: "A message",
            attachments: &[attachment],
            anonymize: false,
            output: None,
        })
        .unwrap();
        assert!(
            summary
                .excluded
                .iter()
                .any(|entry| entry.contains("(binary)")),
            "{:?}",
            summary.excluded
        );
        assert!(
            summary
                .included
                .contains(&"input/src/demo/tokens.py".to_owned()),
            "{:?}",
            summary.included
        );
        assert!(
            summary
                .included
                .iter()
                .any(|path| path.contains("README.md"))
        );
        assert!(summary.attachments.contains(&"note.txt".to_owned()));
    }

    /// Selected paths limit the source files in the report to those below the paths.
    #[test]
    fn selected_paths_limit_the_report_files() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write_project(root);
        let summary = build_report(&ReportOptions {
            current_directory: root,
            paths: &[PathBuf::from("src/demo/tokens.py")],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        })
        .unwrap();
        let inputs: Vec<&String> = summary
            .included
            .iter()
            .filter(|path| path.starts_with("input/"))
            .collect();
        assert_eq!(inputs.len(), 1, "{:?}", summary.included);
    }

    /// An unreadable or binary file is excluded with its reason.
    #[test]
    fn an_excluded_file_records_its_reason() {
        let mut excluded = Vec::new();
        let missing = read_included_file(Path::new("/nonexistent/f.py"), "f.py", &mut excluded);
        assert_eq!(missing, None);
        assert_eq!(excluded, ["f.py (unreadable)"]);
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("blob.py");
        fs::write(&path, [0u8, 1]).unwrap();
        assert_eq!(read_included_file(&path, "blob.py", &mut excluded), None);
        assert_eq!(excluded[1], "blob.py (binary)");
        let ok = directory.path().join("ok.py");
        fs::write(&ok, "text").unwrap();
        assert_eq!(
            read_included_file(&ok, "ok.py", &mut excluded).unwrap(),
            b"text"
        );
        assert_eq!(excluded.len(), 2);
    }

    /// A file that cannot be read is not in the report.
    #[test]
    fn an_unreadable_file_has_no_content() {
        assert_eq!(read_report_file(Path::new("/nonexistent/file.py")), None);
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("a.txt");
        fs::write(&path, "text").unwrap();
        assert_eq!(read_report_file(&path).unwrap(), b"text");
    }

    /// Binary and non-UTF-8 content is excluded, text content is included.
    #[test]
    fn exclusion_reason_classifies_the_content() {
        assert_eq!(exclusion_reason(b"plain text"), None);
        assert_eq!(exclusion_reason(&[0u8, 1, 2]), Some("binary"));
        assert_eq!(exclusion_reason(&[0xff, 0xfe]), Some("not UTF-8"));
    }

    /// A report outside a project fails, and a config comment is anonymized.
    #[test]
    fn a_report_without_a_project_fails_and_config_comments_are_scrambled() {
        let directory = TempDir::new().unwrap();
        let result = build_report(&ReportOptions {
            current_directory: directory.path(),
            paths: &[],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        });
        assert!(result.is_err());
        let root = directory.path().join("withproject");
        fs::create_dir_all(root.join("src/demo")).unwrap();
        fs::write(
            root.join("pyproject.toml"),
            "# secret package name\n[project]\nname = \"demo\"\n\n[tool.presmod]\n# a secret setting\n",
        )
        .unwrap();
        fs::write(
            root.join("src/demo/__init__.py"),
            "\"\"\"Demo.\"\"\"\n__all__ = []\n",
        )
        .unwrap();
        let summary = build_report(&ReportOptions {
            current_directory: &root,
            paths: &[],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        })
        .unwrap();
        let config = summary
            .included
            .iter()
            .find(|path| path.contains("config/"))
            .cloned();
        assert!(config.is_some(), "{:?}", summary.included);
    }

    /// Writing the archive reports write errors.
    #[test]
    fn a_write_error_in_the_archive_is_an_error() {
        use std::io::{Seek, SeekFrom, Write};
        struct FailingSeekWriter;
        impl Write for FailingSeekWriter {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::Other.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl Seek for FailingSeekWriter {
            fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
                Ok(0)
            }
        }
        let files = [("README.md".to_owned(), b"hi".to_vec())];
        let mut writer = FailingSeekWriter;
        let result = write_archive_to(&mut writer, &files);
        assert!(matches!(result, Err(CommandError::Output(_))), "{result:?}");
        writer.seek(SeekFrom::Start(0)).unwrap();
        writer.flush().unwrap();
    }

    /// A check that fails, for example because of an invalid rule pattern, is an error.
    #[test]
    fn a_report_with_an_invalid_rule_pattern_fails() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        fs::write(
            root.join("pyproject.toml"),
            "[project]\nname = \"demo\"\n\n[tool.presmod.lint.per-path-rules]\n\"[\" = { PMD001 = \"error\" }\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("src/demo")).unwrap();
        fs::write(
            root.join("src/demo/__init__.py"),
            "\"\"\"Demo.\"\"\"\n__all__ = []\n",
        )
        .unwrap();
        let result = build_report(&ReportOptions {
            current_directory: root,
            paths: &[],
            message: "",
            attachments: &[],
            anonymize: true,
            output: None,
        });
        assert!(result.is_err());
    }

    /// Full-line comments in a config file become random letters, other lines stay.
    #[test]
    fn config_comments_are_scrambled() {
        let mut anonymizer = Anonymizer::new();
        let text = "# secret note\n[tool.presmod]\n  # another secret\n";
        let result = anonymize_config_comments(text, &mut anonymizer);
        assert!(!result.contains("secret"), "{result}");
        assert!(result.contains("[tool.presmod]"), "{result}");
        assert!(result.contains('#'), "{result}");
    }

    fn check_json(root: &Path) -> String {
        let mut output: AutoStream<Vec<u8>> = AutoStream::new(Vec::new(), ColorChoice::Never);
        let mut status = StatusWriter {
            stream: AutoStream::new(Vec::new(), ColorChoice::Never),
            is_quiet: true,
        };
        run_check(
            &mut output,
            &mut status,
            LoadOptions {
                current_directory: root,
                uses_cache: false,
                override_file: None,
            },
            CheckOptions {
                paths: &[],
                format: ViolationFormat::Json,
                coverage_paths: &[],
                language: None,
            },
            false,
        )
        .unwrap();
        String::from_utf8(output.into_inner()).unwrap()
    }

    /// Anonymized report keeps the violation outcome.
    #[test]
    fn anonymized_report_keeps_the_violation_outcome() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write_project(root);
        let before = check_json(root);
        let mut anonymizer = Anonymizer::new();
        for path in ["src/demo/tokens.py", "src/demo/__init__.py"] {
            let source = fs::read_to_string(root.join(path)).unwrap();
            let anonymized = anonymizer.source(Language::Python, path, &source).unwrap();
            assert!(!anonymized.contains("tokenize"), "{path}: {anonymized}");
            fs::write(root.join(path), &anonymized).unwrap();
        }
        let after = check_json(root);
        let codes = |text: &str| {
            let mut codes: Vec<String> = serde_json::from_str::<serde_json::Value>(text)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|violation| {
                    format!(
                        "{}:{}",
                        violation["code"].as_str().unwrap(),
                        violation["severity"].as_str().unwrap()
                    )
                })
                .collect();
            codes.sort();
            codes
        };
        assert_eq!(
            codes(&before),
            codes(&after),
            "before: {before}\nafter: {after}"
        );
    }
}
