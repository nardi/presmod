//! Runs the `presmod` binary on the projects in `tests/fixtures` and in the `examples`
//! directory of the repository, and compares the output with the files in
//! `tests/snapshots`.
//!
//! Each test copies its fixture to a temporary directory, so that the cache files and the
//! changed files do not appear in the repository. Set `PRESMOD_UPDATE_SNAPSHOTS=1` to
//! write the current output to the snapshot files in place of the comparison.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use tempfile::TempDir;

/// The modules in the fixture with the mirrored layout.
const MIRRORED_MODULES: [&str; 7] = [
    "calc",
    "calc._tokens",
    "calc.parse",
    "calc.evaluate",
    "calc.registry",
    "calc.units",
    "calc.units._length",
];

/// The modules in the fixture with the sibling layout.
const SIBLING_MODULES: [&str; 10] = [
    "shapes",
    "shapes._shared",
    "shapes.circle",
    "shapes.cycle_a",
    "shapes.cycle_b",
    "shapes.dynamic",
    "shapes.lonely",
    "shapes.noall",
    "shapes.shared",
    "shapes.undocumented",
];

/// Returns the path of a directory in the crate.
fn find_crate_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// Copies a directory tree and sets the modification time of each file to the same instant.
///
/// The copy order depends on the file system. With equal times, a coverage report in a
/// fixture is never older than the source files.
fn copy_directory(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target_path = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_directory(&entry.path(), &target_path);
        } else {
            fs::copy(entry.path(), &target_path).unwrap();
            fs::File::options()
                .write(true)
                .open(&target_path)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
                .unwrap();
        }
    }
}

/// Copies a fixture project to a new temporary directory.
fn copy_fixture(name: &str) -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    copy_directory(
        &find_crate_path(&format!("tests/fixtures/{name}")),
        directory.path(),
    );
    directory
}

/// Copies the example project for `language` in the `examples` directory of the repository
/// to a new temporary directory.
fn copy_example(language: &str) -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    copy_directory(
        &find_crate_path(&format!("../../examples/{language}")),
        directory.path(),
    );
    directory
}

/// Creates the command for the `presmod` binary in `directory`.
fn create_command(directory: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_presmod"));
    command.args(arguments).current_dir(directory);
    command
}

/// Runs `presmod` in `directory` and returns its output.
fn run_presmod(directory: &Path, arguments: &[&str]) -> Output {
    create_command(directory, arguments).output().unwrap()
}

/// Runs `presmod` in `directory` with `input` on standard input and returns its output.
fn run_presmod_with_input(directory: &Path, arguments: &[&str], input: &str) -> Output {
    let mut child = create_command(directory, arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// Returns standard output as a string.
fn read_stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// Returns standard error as a string.
fn read_stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Compares `actual` with a snapshot file, or writes the snapshot file when
/// `PRESMOD_UPDATE_SNAPSHOTS` is set.
fn assert_snapshot(name: &str, actual: &str) {
    let path = find_crate_path(&format!("tests/snapshots/{name}"));
    if std::env::var_os("PRESMOD_UPDATE_SNAPSHOTS").is_some() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("Cannot read `{name}`: {error}."));
    // A checkout on Windows can contain line ends with a carriage return.
    assert_eq!(
        actual,
        expected.replace("\r\n", "\n"),
        "The output differs from `{name}`."
    );
}

#[test]
fn mirrored_posters_match_the_snapshots() {
    let directory = copy_fixture("mirrored");
    for module in MIRRORED_MODULES {
        let output = run_presmod(directory.path(), &["--no-cache", "show", "--print", module]);
        assert!(output.status.success(), "{}", read_stderr(&output));
        assert_snapshot(&format!("mirrored/{module}.md"), &read_stdout(&output));
    }
    let output = run_presmod(
        directory.path(),
        &["show", "--print", "--format", "html", "calc._tokens"],
    );
    assert_snapshot("mirrored/calc._tokens.html", &read_stdout(&output));
}

#[test]
fn sibling_posters_match_the_snapshots() {
    let directory = copy_fixture("sibling");
    for module in SIBLING_MODULES {
        let output = run_presmod(directory.path(), &["--no-cache", "show", "--print", module]);
        assert!(output.status.success(), "{}", read_stderr(&output));
        assert_snapshot(&format!("sibling/{module}.md"), &read_stdout(&output));
    }
}

#[test]
fn rust_posters_and_violations_match_the_snapshots() {
    let directory = copy_fixture("rust");
    for module in ["shapes", "shapes.geometry"] {
        let output = run_presmod(directory.path(), &["--no-cache", "show", "--print", module]);
        assert!(output.status.success(), "{}", read_stderr(&output));
        assert_snapshot(&format!("rust/{module}.md"), &read_stdout(&output));
    }
    let output = run_presmod(directory.path(), &["-q", "--no-cache", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert_snapshot("rust/check.txt", &read_stdout(&output));
    let output = run_presmod(
        directory.path(),
        &["-q", "--no-cache", "check", "--coverage", "coverage.json"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_snapshot("rust/check-coverage.txt", &read_stdout(&output));
}

#[test]
fn cython_posters_and_violations_match_the_snapshots() {
    let directory = copy_fixture("cython");
    for module in ["cydemo._clock", "cydemo._native", "cydemo.sloppy"] {
        let output = run_presmod(directory.path(), &["--no-cache", "show", "--print", module]);
        assert!(output.status.success(), "{}", read_stderr(&output));
        assert_snapshot(&format!("cython/{module}.md"), &read_stdout(&output));
    }
    let output = run_presmod(directory.path(), &["-q", "--no-cache", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert_snapshot("cython/check.txt", &read_stdout(&output));
    // A `.pxd` path on the command line checks the logical module, and a non-source path
    // is reported with a warning that names the package.
    let output = run_presmod(
        directory.path(),
        &["--no-cache", "check", "src/cydemo/_native.pxd"],
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(
        read_stderr(&output).contains("Checked 1 file"),
        "{}",
        read_stderr(&output)
    );
    let output = run_presmod(directory.path(), &["--no-cache", "check", "pyproject.toml"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        read_stderr(&output).contains(
            "warning: `pyproject.toml` matches no checked file of the selected package `cydemo`."
        ),
        "{}",
        read_stderr(&output)
    );
}

/// Copies the Python fixture `rules` and the Rust fixture `rust` into one directory, and
/// adds a `presmod` table to `pyproject.toml` if `python_table` is true.
fn copy_mixed_fixture(python_table: bool) -> TempDir {
    let directory = copy_fixture("rules");
    copy_directory(&find_crate_path("tests/fixtures/rust"), directory.path());
    if python_table {
        let mut project_file = fs::OpenOptions::new()
            .append(true)
            .open(directory.path().join("pyproject.toml"))
            .unwrap();
        writeln!(project_file, "\n[tool.presmod]").unwrap();
    }
    directory
}

/// Returns the text of a snapshot file.
fn read_snapshot(name: &str) -> String {
    fs::read_to_string(find_crate_path(&format!("tests/snapshots/{name}"))).unwrap()
}

#[test]
fn check_lints_each_language_with_a_settings_table() {
    let python_lines = read_snapshot("rules/check.txt");
    let rust_lines = read_snapshot("rust/check.txt");
    let directory = copy_mixed_fixture(true);
    let output = run_presmod(directory.path(), &["--no-cache", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(read_stdout(&output), format!("{python_lines}{rust_lines}"));
    let summary = read_stderr(&output);
    assert!(summary.contains("Checked 11 files in"), "{summary}");
    assert!(
        summary.contains("Found 5 errors and 9 warnings."),
        "{summary}"
    );
    let output = run_presmod(
        directory.path(),
        &["-q", "--no-cache", "check", "--output-format", "json"],
    );
    let violations: serde_json::Value = serde_json::from_str(&read_stdout(&output)).unwrap();
    let line_count = python_lines.lines().count() + rust_lines.lines().count();
    assert_eq!(violations.as_array().unwrap().len(), line_count);
    assert_eq!(violations[0]["path"], "src/shop/catalog.py");
    assert_eq!(violations[line_count - 1]["path"], "src/sloppy.rs");
}

#[test]
fn check_without_a_python_table_lints_only_rust() {
    let directory = copy_mixed_fixture(false);
    let output = run_presmod(directory.path(), &["-q", "--no-cache", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(read_stdout(&output), read_snapshot("rust/check.txt"));
}

#[test]
fn the_language_option_selects_one_language() {
    let directory = copy_mixed_fixture(true);
    for (language, snapshot) in [("python", "rules/check.txt"), ("rust", "rust/check.txt")] {
        let output = run_presmod(
            directory.path(),
            &["-q", "--no-cache", "check", "--language", language],
        );
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(read_stdout(&output), read_snapshot(snapshot));
    }
    let output = run_presmod(directory.path(), &["check", "--language", "c"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).contains("[possible values: python, rust, cpp]"));
}

#[test]
fn the_language_option_reads_a_project_file_without_a_table() {
    let directory = copy_mixed_fixture(false);
    let output = run_presmod(
        directory.path(),
        &["-q", "--no-cache", "check", "--language", "python"],
    );
    assert_eq!(read_stdout(&output), read_snapshot("rules/check.txt"));
    fs::remove_file(directory.path().join("Cargo.toml")).unwrap();
    let output = run_presmod(directory.path(), &["check", "--language", "rust"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).contains("No `Cargo.toml` is in"));
}

/// Creates a Rust project whose `src/lib.rs` declares the tests in `src/tests.rs`.
fn create_external_tests_project() -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    let source = "//! Contains `double`, which doubles a number.\n\n/// Returns `number` times two.\npub fn double(number: u32) -> u32 {\n    number * 2\n}\n\n#[cfg(test)]\nmod tests;\n";
    let tests = "use crate::double;\n\n/// Doubles a small number.\n#[test]\nfn small_number() {\n    assert_eq!(double(2), 4);\n}\n";
    fs::create_dir(directory.path().join("src")).unwrap();
    for (path, text) in [
        ("Cargo.toml", "[package]\nname = \"demo\"\n"),
        ("src/lib.rs", source),
        ("src/tests.rs", tests),
    ] {
        fs::write(directory.path().join(path), text).unwrap();
    }
    directory
}

/// `#[cfg(test)] mod tests;` violates only `PMT002`, with and without a cached summary.
#[test]
fn check_reports_an_external_tests_module_once() {
    let directory = create_external_tests_project();
    for _ in 0..2 {
        let output = run_presmod(directory.path(), &["check"]);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            read_stdout(&output),
            "src/lib.rs:8: error[PMT002] The `tests` module is not an inline `#[cfg(test)] mod tests` at the end of the file.\n"
        );
    }
}

/// `check` skips an external test file with a warning, `show` returns an error for it, and
/// `diff` compares its declaring module.
#[test]
fn commands_do_not_read_an_external_test_file_as_a_module() {
    let directory = create_external_tests_project();
    let root = directory.path();
    for arguments in [
        &["check", "src/tests.rs"][..],
        &["check", "--stdin-filename", "src/tests.rs"],
    ] {
        let output = run_presmod_with_input(root, arguments, "fn helper() {}\n");
        assert!(output.status.success());
        assert_eq!(read_stdout(&output), "");
        let status = read_stderr(&output);
        assert!(
            status
                .contains("Skipped `src/tests.rs`, because it contains the tests of `src/lib.rs`."),
            "{status}"
        );
        // The path has only the warning that names the reason.
        assert!(!status.contains("matches no checked file"), "{status}");
    }
    let output = run_presmod(root, &["show", "--print", "src/tests.rs"]);
    assert_eq!(output.status.code(), Some(2));
    let error = read_stderr(&output);
    assert!(
        error.contains("The file `src/tests.rs` contains the tests of `src/lib.rs`"),
        "{error}"
    );

    run_git(root, &["init", "--quiet"]);
    run_git(root, &["add", "."]);
    run_git(
        root,
        &["commit", "--quiet", "--message", "chore: Add the crate"],
    );
    let source = fs::read_to_string(root.join("src/lib.rs")).unwrap();
    let inline = source.replace("mod tests;", "mod tests {\n    //! Doubles numbers.\n\n    use crate::double;\n\n    /// Doubles a small number.\n    #[test]\n    fn small_number() {\n        assert_eq!(double(2), 4);\n    }\n}");
    fs::write(root.join("src/lib.rs"), inline).unwrap();
    fs::remove_file(root.join("src/tests.rs")).unwrap();
    let output = run_presmod(root, &["diff", "--print"]);
    assert!(output.status.success(), "{}", read_stderr(&output));
    let changes = read_stdout(&output);
    assert!(changes.contains("# `demo`"), "{changes}");
    assert!(!changes.contains("demo::tests"), "{changes}");
}

#[test]
fn check_paths_and_the_exit_status_apply_to_each_language() {
    let directory = copy_mixed_fixture(true);
    let output = run_presmod(directory.path(), &["-q", "--no-cache", "check", "src/shop"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(read_stdout(&output), read_snapshot("rules/check.txt"));
    let output = run_presmod(
        directory.path(),
        &["-q", "--no-cache", "check", "src/shop/catalog.py"],
    );
    assert_eq!(output.status.code(), Some(0));
    let output = run_presmod(
        directory.path(),
        &["-q", "--no-cache", "check", "src/sloppy.rs"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(read_stdout(&output), read_snapshot("rust/check.txt"));
}

#[test]
fn coverage_reports_for_each_language_are_merged() {
    let directory = copy_mixed_fixture(true);
    let output = run_presmod(
        directory.path(),
        &[
            "-q",
            "--no-cache",
            "check",
            "--coverage",
            "coverage.json",
            "--coverage",
            "coverage.json",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        read_stdout(&output),
        format!(
            "{}{}",
            read_snapshot("rules/check.txt"),
            read_snapshot("rust/check-coverage.txt")
        )
    );
}

#[test]
fn each_language_has_its_own_cache_directory() {
    let directory = copy_mixed_fixture(true);
    let first = run_presmod(directory.path(), &["-q", "check"]);
    let second = run_presmod(directory.path(), &["-q", "check"]);
    assert_eq!(read_stdout(&first), read_stdout(&second));
    for language in ["python", "rust"] {
        let version = directory.path().join(".presmod_cache").join(language);
        assert!(version.is_dir(), "{}", version.display());
    }
    let single = copy_fixture("rust");
    run_presmod(single.path(), &["-q", "check"]);
    assert!(!single.path().join(".presmod_cache/rust").exists());
}

/// Creates a workspace with the library crates `first` and `second`, and with `tables` at
/// the end of the root `Cargo.toml` file.
fn create_workspace(tables: &str) -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    let manifest = format!("[workspace]\nmembers = [\"crates/*\"]\n{tables}");
    fs::write(directory.path().join("Cargo.toml"), manifest).unwrap();
    for name in ["first", "second"] {
        let sources = directory.path().join("crates").join(name).join("src");
        fs::create_dir_all(&sources).unwrap();
        fs::write(
            sources.parent().unwrap().join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\n"),
        )
        .unwrap();
        fs::write(
            sources.join("lib.rs"),
            format!("//! Contains the {name} crate.\n\n/// Has no test.\npub fn untested() {{}}\n"),
        )
        .unwrap();
    }
    directory
}

/// Returns the paths of the violations from `check` with `arguments`, without duplicates.
fn list_violation_paths(directory: &Path, arguments: &[&str], input: &str) -> Vec<String> {
    let arguments = [&["-q", "check", "--output-format", "json"], arguments].concat();
    let output = run_presmod_with_input(directory, &arguments, input);
    let violations: serde_json::Value = serde_json::from_str(&read_stdout(&output)).unwrap();
    let mut paths: Vec<String> = violations
        .as_array()
        .unwrap()
        .iter()
        .map(|violation| violation["path"].as_str().unwrap().to_owned())
        .collect();
    paths.dedup();
    paths
}

#[test]
fn check_in_a_workspace_root_checks_each_member() {
    let directory = create_workspace("");
    let [first, second] = ["crates/first/src/lib.rs", "crates/second/src/lib.rs"];
    // The second run reads the cache from the first run.
    for _ in 0..2 {
        assert_eq!(
            list_violation_paths(directory.path(), &[], ""),
            [first, second]
        );
        assert_eq!(
            list_violation_paths(directory.path(), &["crates/second"], ""),
            [second]
        );
    }
    let input = "//! Contains the second crate.\n\npub fn changed() {}\n";
    let from_editor = ["--stdin-filename", second];
    assert_eq!(
        list_violation_paths(directory.path(), &from_editor, input),
        [second]
    );
    let output = run_presmod(directory.path(), &["check"]);
    assert_eq!(output.status.code(), Some(1));
    let summary = read_stderr(&output);
    assert!(summary.contains("Checked 2 files in"), "{summary}");
    let member = directory.path().join("crates/second");
    assert_eq!(list_violation_paths(&member, &[], ""), ["src/lib.rs"]);
}

#[test]
fn members_inherit_the_workspace_settings() {
    let directory = create_workspace(
        "[workspace.metadata.presmod.lint.rules]\nPMC001 = \"off\"\nPMT001 = \"off\"\n",
    );
    let run = |current_directory: &Path| run_presmod(current_directory, &["-q", "check"]);
    let member = directory.path().join("crates/first");
    assert_eq!(read_stdout(&run(directory.path())), "");
    assert_eq!(read_stdout(&run(&member)), "");
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname = \"first\"\n[package.metadata.presmod.lint.rules]\nPMT001 = \"warning\"\n",
    )
    .unwrap();
    assert_eq!(
        read_stdout(&run(directory.path())),
        "crates/first/src/lib.rs:1: warning[PMT001] The module has no `tests` module.\n"
    );
    assert_eq!(
        read_stdout(&run(&member)),
        "src/lib.rs:1: warning[PMT001] The module has no `tests` module.\n"
    );
}

#[test]
fn the_package_setting_selects_one_workspace_crate() {
    let directory = create_workspace("[workspace.metadata.presmod]\npackage = \"first\"\n");
    assert_eq!(
        list_violation_paths(directory.path(), &[], ""),
        ["crates/first/src/lib.rs"]
    );
    let output = run_presmod(directory.path(), &["check", "crates/second"]);
    assert_eq!(output.status.code(), Some(0));
    let status = read_stderr(&output);
    assert!(status.contains("warning: "), "{status}");
    assert!(status.contains("selected package `first`"), "{status}");
}

#[test]
fn a_coverage_report_applies_to_each_member() {
    let directory = create_workspace("");
    let files: Vec<serde_json::Value> = ["first", "second"]
        .iter()
        .map(|name| {
            let path = directory.path().join(format!("crates/{name}/src/lib.rs"));
            serde_json::json!({
                "filename": path.canonicalize().unwrap(),
                "segments": [[4, 1, 0, true, true, false], [4, 22, 0, false, false, false]],
            })
        })
        .collect();
    let report = serde_json::json!({
        "type": "llvm.coverage.json.export",
        "version": "2.0.1",
        "data": [{"files": files, "functions": []}],
    });
    fs::write(directory.path().join("coverage.json"), report.to_string()).unwrap();
    let output = run_presmod(
        directory.path(),
        &["-q", "check", "--coverage", "coverage.json"],
    );
    let violations = read_stdout(&output);
    for name in ["first", "second"] {
        let start = format!("crates/{name}/src/lib.rs:4: warning[PMC002]");
        assert!(violations.contains(&start), "{violations}");
    }
}

#[test]
fn a_command_for_one_project_selects_a_member() {
    let directory = create_workspace("");
    for target in ["second", "crates/second/src/lib.rs"] {
        let output = run_presmod(directory.path(), &["show", "--print", target]);
        let poster = read_stdout(&output);
        assert!(poster.contains("Contains the second crate."), "{poster}");
    }
    let output = run_presmod(directory.path(), &["show", "--print"]);
    assert_eq!(output.status.code(), Some(2));
    let message = read_stderr(&output);
    assert!(message.contains("`second` in `crates/second`"), "{message}");
}

#[test]
fn errors_for_a_rust_project_name_the_rust_settings() {
    let directory = create_workspace("");
    let manifest = directory.path().join("crates/second/Cargo.toml");
    fs::write(&manifest, "[package\n").unwrap();
    let output = run_presmod(directory.path(), &["check"]);
    assert_eq!(output.status.code(), Some(2));
    let message = read_stderr(&output);
    assert!(
        message.contains("In the workspace member `crates/second`: "),
        "{message}"
    );
    fs::remove_dir_all(directory.path().join("crates")).unwrap();
    let output = run_presmod(directory.path(), &["check"]);
    assert_eq!(output.status.code(), Some(2));
    let message = read_stderr(&output);
    assert!(
        message.contains("[workspace.metadata.presmod]"),
        "{message}"
    );
    assert!(!message.contains("[tool.presmod]"), "{message}");
}

#[test]
fn a_command_for_one_language_rejects_two_settings_tables() {
    let directory = copy_mixed_fixture(true);
    let output = run_presmod(directory.path(), &["show", "--print", "shop"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        read_stderr(&output).contains("Only `presmod check` reads more than one language."),
        "{}",
        read_stderr(&output)
    );
}

#[test]
fn check_reports_the_summary_docstring_order_and_import_rules() {
    let directory = copy_fixture("rules");
    let output = run_presmod(directory.path(), &["-q", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert_snapshot("rules/check.txt", &read_stdout(&output));
}

#[test]
fn check_reports_the_rule_violations() {
    let directory = copy_fixture("mirrored");
    let output = run_presmod(directory.path(), &["check"]);
    assert_eq!(output.status.code(), Some(0));
    assert_snapshot("mirrored/check.txt", &read_stdout(&output));
    assert!(read_stderr(&output).contains("Checked 12 files in "));
    let directory = copy_fixture("sibling");
    let output = run_presmod(
        directory.path(),
        &["-q", "check", "--coverage", "coverage.json"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_snapshot("sibling/check.txt", &read_stdout(&output));
    assert_eq!(read_stderr(&output), "");
    let output = run_presmod(
        directory.path(),
        &[
            "check",
            "--output-format",
            "json",
            "--coverage",
            "coverage.json",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_snapshot("sibling/check.json", &read_stdout(&output));
}

#[test]
fn check_limits_the_output_to_the_given_paths() {
    let directory = copy_fixture("sibling");
    let output = run_presmod(
        directory.path(),
        &["--no-cache", "check", "src/shapes/test_circle.py"],
    );
    assert_eq!(output.status.code(), Some(1));
    let text = read_stdout(&output);
    assert!(
        text.lines()
            .all(|line| line.starts_with("src/shapes/test_circle.py:")),
        "{text}"
    );
    assert!(text.contains("PMT005"), "{text}");
}

#[test]
fn the_cache_returns_the_same_poster_until_a_file_changes() {
    let directory = copy_fixture("mirrored");
    let first = read_stdout(&run_presmod(
        directory.path(),
        &["show", "--print", "calc.parse"],
    ));
    assert!(directory.path().join(".presmod_cache").is_dir());
    let second = read_stdout(&run_presmod(
        directory.path(),
        &["show", "--print", "calc.parse"],
    ));
    assert_eq!(first, second);
    let path = directory.path().join("src/calc/parse.py");
    let source = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        source.replace("Builds a syntax tree", "Creates a syntax tree"),
    )
    .unwrap();
    let third = read_stdout(&run_presmod(
        directory.path(),
        &["show", "--print", "calc.parse"],
    ));
    assert!(third.contains("Creates a syntax tree"), "{third}");
}

#[test]
fn standard_input_replaces_the_file_content() {
    let directory = copy_fixture("mirrored");
    let output = run_presmod_with_input(
        directory.path(),
        &[
            "show",
            "--print",
            "--stdin-filename",
            "src/calc/units/_length.py",
        ],
        "\"\"\"Changed in the editor.\"\"\"\n\n__all__ = []\n",
    );
    assert!(read_stdout(&output).contains("Changed in the editor."));
    let output = run_presmod_with_input(
        directory.path(),
        &["check", "--stdin-filename", "src/calc/units/_length.py"],
        "__all__ = []\n",
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(read_stdout(&output).contains("PMD001"));
    let output = run_presmod_with_input(
        directory.path(),
        &["check", "--stdin-filename", "../elsewhere.py"],
        "",
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).contains("is not in the project."));
}

#[test]
fn explain_writes_the_rule_texts() {
    let directory = copy_fixture("mirrored");
    let output = run_presmod(directory.path(), &["explain", "pmd004"]);
    assert_snapshot("explain-PMD004.md", &read_stdout(&output));
    let output = run_presmod(directory.path(), &["explain"]);
    assert_snapshot("explain.md", &read_stdout(&output));
    let output = run_presmod(directory.path(), &["explain", "PM999"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).contains("`PM999` is not a rule code."));
}

#[test]
fn help_and_version_go_to_standard_output() {
    let directory = tempfile::tempdir().unwrap();
    let output = run_presmod(directory.path(), &["--help"]);
    assert_snapshot("help.txt", &read_stdout(&output));
    let output = run_presmod(directory.path(), &["check", "-h"]);
    assert_snapshot("help-check.txt", &read_stdout(&output));
    let output = run_presmod(directory.path(), &["-h", "--agent"]);
    assert_snapshot("help-agent.md", &read_stdout(&output));
    let output = run_presmod(directory.path(), &["-V"]);
    assert_eq!(
        read_stdout(&output),
        format!("presmod {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn errors_have_exit_status_2() {
    let directory = tempfile::tempdir().unwrap();
    let output = run_presmod(directory.path(), &["show", "--print"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).starts_with("error: "));
    let output = run_presmod(directory.path(), &["--unknown"]);
    assert_eq!(output.status.code(), Some(2));
    let output = run_presmod(directory.path(), &["calc", "check"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).contains("A TARGET cannot come before a subcommand."));
    let fixture = copy_fixture("sibling");
    let output = run_presmod(
        fixture.path(),
        &["show", "--print", "src/shapes/test_ghost.py"],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).contains("has no source module, so it has no poster."));
    let output = run_presmod(fixture.path(), &["check", "--coverage", "missing.json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(read_stderr(&output).contains("Cannot read the coverage report `missing.json`"));
}

#[test]
fn aliases_are_added_and_removed() {
    let directory = tempfile::tempdir().unwrap();
    // An alias needs an installed `presmod` on the `PATH`, so the test installs a copy.
    let binary = Path::new(env!("CARGO_BIN_EXE_presmod"));
    fs::copy(binary, directory.path().join(binary.file_name().unwrap())).unwrap();
    let mut command = create_command(directory.path(), &["--add-alias", "pmtest"]);
    let output = command.env("PATH", directory.path()).output().unwrap();
    assert!(output.status.success(), "{}", read_stderr(&output));
    assert!(read_stderr(&output).contains("the alias `pmtest`"));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    let mut command = create_command(directory.path(), &["--remove-alias", "pmtest"]);
    let output = command.env("PATH", directory.path()).output().unwrap();
    assert!(output.status.success(), "{}", read_stderr(&output));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

/// Sends a GET request and returns the status line and the start of the response.
fn send_request(port: u16, path: &str) -> (String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let status_line = response.lines().next().unwrap_or_default().to_owned();
    (status_line, response)
}

/// Stops the server with an interrupt, as Ctrl+C does, and returns its exit status.
#[cfg(unix)]
fn stop_server(child: &mut Child) -> Option<i32> {
    Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    child.wait().unwrap().code()
}

/// Stops the server. Windows has no interrupt signal for another process, so the test
/// ends the process.
#[cfg(windows)]
fn stop_server(child: &mut Child) -> Option<i32> {
    child.kill().unwrap();
    child.wait().unwrap();
    Some(0)
}

#[test]
fn the_server_shows_posters_and_reports_changes() {
    let directory = copy_fixture("mirrored");
    let mut child = create_command(
        directory.path(),
        &[
            "--no-cache",
            "show",
            "--serve",
            "--no-browser",
            "calc._tokens",
        ],
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut url = String::new();
    stdout.read_line(&mut url).unwrap();
    let address = url.trim().strip_prefix("http://127.0.0.1:").unwrap();
    let (port, module) = address.split_once('/').unwrap();
    let port: u16 = port.parse().unwrap();
    assert_eq!(module, "calc._tokens");

    let (status_line, response) = send_request(port, "/calc._tokens");
    assert!(status_line.ends_with("200 OK"), "{status_line}");
    assert!(response.contains("<nav class=\"navigation\""), "{response}");
    let (status_line, _) = send_request(port, "/calc.missing");
    assert!(status_line.ends_with("404 Not Found"), "{status_line}");

    let mut events = TcpStream::connect(("127.0.0.1", port)).unwrap();
    events
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(events, "GET /events HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut events = BufReader::new(events);
    let mut line = String::new();
    while line != "\r\n" {
        line.clear();
        events.read_line(&mut line).unwrap();
    }
    // The watcher can start after the first event stream, so the test changes the file
    // until an event arrives.
    let path = directory.path().join("src/calc/parse.py");
    let source = fs::read_to_string(&path).unwrap();
    let writer = std::thread::spawn(move || {
        for attempt in 0..20 {
            fs::write(&path, format!("{source}\n# Change {attempt}.\n")).unwrap();
            std::thread::sleep(Duration::from_millis(250));
        }
    });
    loop {
        line.clear();
        events.read_line(&mut line).unwrap();
        if line.trim() == "data: change" {
            break;
        }
    }
    writer.join().unwrap();
    assert_eq!(stop_server(&mut child), Some(0));
}

/// Runs `git` in `directory` and panics if it fails.
fn run_git(directory: &Path, arguments: &[&str]) {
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
        // Git for Windows converts line ends by default. A converted patch target would
        // differ from the committed file in every line.
        .args(["-c", "core.autocrlf=false"])
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", read_stderr(&output));
}

/// Creates a repository with the project in `tests/fixtures/<fixture>/old` in a commit,
/// and the project in `tests/fixtures/<fixture>/new` in the working tree with all
/// changes staged.
fn create_fixture_repository(fixture: &str) -> TempDir {
    let directory = copy_fixture(&format!("{fixture}/old"));
    run_git(directory.path(), &["init", "-q", "-b", "main"]);
    run_git(directory.path(), &["add", "-A"]);
    run_git(
        directory.path(),
        &["commit", "-q", "-m", "Add the old project"],
    );
    for name in ["pyproject.toml", "src", "tests"] {
        let path = directory.path().join(name);
        if path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        } else if path.exists() {
            fs::remove_file(path).unwrap();
        }
    }
    copy_directory(
        &find_crate_path(&format!("tests/fixtures/{fixture}/new")),
        directory.path(),
    );
    run_git(directory.path(), &["add", "-A"]);
    directory
}

/// Creates the repository for `create_fixture_repository` with the `diff` fixture.
fn create_diff_repository() -> TempDir {
    create_fixture_repository("diff")
}

#[test]
fn diff_prints_the_poster_changes() {
    let directory = create_diff_repository();
    let output = run_presmod(directory.path(), &["diff"]);
    assert_eq!(output.status.code(), Some(0), "{}", read_stderr(&output));
    let working_tree = read_stdout(&output);
    assert_snapshot("diff/working-tree.md", &working_tree);
    let output = run_presmod(directory.path(), &["diff", "--context", "all"]);
    assert_snapshot("diff/working-tree-whole.md", &read_stdout(&output));
    // The same changes in a commit range differ only in the title.
    run_git(
        directory.path(),
        &["commit", "-q", "-m", "Change the project"],
    );
    let output = run_presmod(directory.path(), &["diff", "HEAD~1..HEAD"]);
    let expected = working_tree.replace("since `HEAD`", "for `HEAD~1..HEAD`");
    assert_eq!(read_stdout(&output), expected);
    let output = run_presmod(directory.path(), &["diff", "HEAD..HEAD"]);
    let expected = "Poster changes for `HEAD..HEAD`.\n\nNo poster changed.\n";
    assert_eq!(read_stdout(&output), expected);
}

#[test]
fn diff_writes_the_poster_changes_as_json() {
    let directory = create_diff_repository();
    let output = run_presmod(directory.path(), &["diff", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "{}", read_stderr(&output));
    let mut json: serde_json::Value = serde_json::from_str(&read_stdout(&output)).unwrap();
    assert_eq!(json["new"], serde_json::Value::Null);
    // The commit ID depends on the time of the commit.
    assert!(json["old"].is_string());
    json["old"] = serde_json::json!("OLD");
    assert_snapshot("diff/working-tree.json", &format!("{json:#}\n"));
    run_git(
        directory.path(),
        &["commit", "-q", "-m", "Change the project"],
    );
    let output = run_presmod(
        directory.path(),
        &["diff", "--format", "json", "HEAD~1..HEAD"],
    );
    let json: serde_json::Value = serde_json::from_str(&read_stdout(&output)).unwrap();
    assert!(json["new"].is_string());
}

#[test]
fn diff_sets_the_exit_status_for_check_and_exit_code() {
    let directory = create_diff_repository();
    let status = |arguments: &[&str]| run_presmod(directory.path(), arguments).status.code();
    // The added module has no test file, which is a rule violation with the severity
    // error.
    assert_eq!(status(&["diff", "--check"]), Some(1));
    assert_eq!(
        status(&["diff", "--check", "--", "src/demo/tokens.py"]),
        Some(0)
    );
    assert_eq!(
        status(&["diff", "--exit-code", "--", "src/demo/added.py"]),
        Some(1)
    );
    assert_eq!(
        status(&["diff", "--exit-code", "--", "src/demo/moved.py"]),
        Some(1)
    );
    assert_eq!(
        status(&["diff", "--exit-code", "--", "src/demo/tokens.py"]),
        Some(1)
    );
    // A change to the code alone is no poster change.
    let paths = ["src/demo/sub/second.py"];
    assert_eq!(
        status(&[&["diff", "--exit-code", "--"][..], &paths].concat()),
        Some(0)
    );
    assert_eq!(status(&["diff", "--exit-code", "HEAD..HEAD"]), Some(0));
}

#[test]
fn diff_colors_the_line_diffs_and_the_headings() {
    let directory = create_diff_repository();
    let output = run_presmod(
        directory.path(),
        &["--color", "always", "diff", "--", "src/demo/tokens.py"],
    );
    let markdown = read_stdout(&output);
    assert!(markdown.contains("\x1b[1m# `tokens`"), "{markdown}");
    assert!(markdown.contains("\x1b[32m> +"), "{markdown}");
    assert!(markdown.contains("\x1b[31m> -"), "{markdown}");
    assert!(
        markdown.contains("\x1b[32m<ins>of text</ins>"),
        "{markdown}"
    );
    assert!(markdown.contains("\x1b[31m~~The limit.~~"), "{markdown}");
}

#[test]
fn diff_relates_the_demonstrations_that_execute_an_inserted_line() {
    let directory = create_diff_repository();
    // Line 6 of the new `tokens.py` contains `__all__`, which is at the module level.
    let report = r#"{
        "meta": {"version": "7.18.0"},
        "files": {
            "src/demo/tokens.py": {
                "executed_lines": [6],
                "missing_lines": [],
                "excluded_lines": [],
                "contexts": {"6": ["tests/test_tokens.py::test_last|run"]}
            }
        }
    }"#;
    fs::write(directory.path().join("coverage.json"), report).unwrap();
    let arguments = [
        "diff",
        "--format",
        "json",
        "--coverage",
        "coverage.json",
        "--",
        "src/demo/tokens.py",
    ];
    let output = read_stdout(&run_presmod(directory.path(), &arguments));
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    let module_level = serde_json::json!({
        "deleted_lines": 2,
        "demonstrations": [{"number": "1.1", "state": "changed"}],
        "inserted_lines": 5,
        "location": null,
    });
    let code = json["modules"][0]["code"].as_array().unwrap();
    assert!(code.contains(&module_level), "{output}");
}

#[test]
fn diff_limits_the_output_to_the_given_paths() {
    let directory = create_diff_repository();
    let output = run_presmod(directory.path(), &["diff", "--", "tests/test_parse.py"]);
    let markdown = read_stdout(&output);
    assert!(markdown.contains("\n# `parse`\n"), "{markdown}");
    assert!(!markdown.contains("\n# `tokens`\n"), "{markdown}");
    let output = run_presmod(directory.path(), &["diff", "--", "src/demo/removed.py"]);
    let markdown = read_stdout(&output);
    let start = "Poster changes since `HEAD`.\n\n# `removed`\n\n`demo.removed`\\\n\
                 `src/demo/removed.py`\n\nThe module was removed.\n";
    assert!(markdown.starts_with(start), "{markdown}");
}

/// Creates a repository with the example project for `language` in a commit, and the
/// change in `examples/<language>-separator.patch` in the working tree.
fn create_example_repository(language: &str) -> TempDir {
    let directory = copy_example(language);
    run_git(directory.path(), &["init", "-q", "-b", "main"]);
    run_git(directory.path(), &["add", "-A"]);
    run_git(directory.path(), &["commit", "-q", "-m", "Add the example"]);
    let patch = find_crate_path(&format!("../../examples/{language}-separator.patch"));
    run_git(directory.path(), &["apply", patch.to_str().unwrap()]);
    directory
}

/// The example projects give the output in the README. The README copies the output from
/// these snapshots.
#[test]
fn example_projects_match_the_snapshots() {
    let examples = [
        ("python", "src/demo/tokens.py", "demo.tokens"),
        ("rust", "src/tokens.rs", "demo::tokens"),
    ];
    for (language, source_file, module_path) in examples {
        let directory = copy_example(language);
        let output = run_presmod(directory.path(), &["--no-cache", "-q", "check"]);
        assert_eq!(output.status.code(), Some(0), "{}", read_stderr(&output));
        assert_snapshot(
            &format!("examples/{language}/check.txt"),
            &read_stdout(&output),
        );
        let arguments = ["--no-cache", "check", "--output-format", "json", "--quiet"];
        let output = run_presmod(directory.path(), &arguments);
        assert_snapshot(
            &format!("examples/{language}/check.json"),
            &read_stdout(&output),
        );
        let output = run_presmod(
            directory.path(),
            &["--no-cache", "show", "--print", module_path],
        );
        assert!(output.status.success(), "{}", read_stderr(&output));
        assert_snapshot(
            &format!("examples/{language}/demo.tokens.md"),
            &read_stdout(&output),
        );
        let directory = create_example_repository(language);
        let output = run_presmod(directory.path(), &["diff", "--print", "--", source_file]);
        assert_eq!(output.status.code(), Some(0), "{}", read_stderr(&output));
        assert_snapshot(
            &format!("examples/{language}/diff.md"),
            &read_stdout(&output),
        );
    }
}

/// Returns the text without the anchors that the README adds in front of the rule codes,
/// such as `<a id="pmd001"></a>`, so that the rule links can refer to the rule table.
fn remove_rule_anchors(text: &str) -> String {
    let mut result = text.to_owned();
    for section in ['d', 'i', 't', 'c', 's'] {
        for number in 1..=99 {
            result = result.replace(&format!("<a id=\"pm{section}{number:03}\"></a>"), "");
        }
    }
    result
}

/// The README contains the example source files, the example patches, the example output
/// in the snapshots and the rule table, so that a change to one of them fails until the
/// README is updated.
#[test]
fn readme_contains_the_examples_and_the_rule_table() {
    let readme = remove_rule_anchors(&fs::read_to_string(find_crate_path("README.md")).unwrap());
    let mut included_paths = vec![
        "../../examples/python-separator.patch".to_owned(),
        "../../examples/rust-separator.patch".to_owned(),
        "../../examples/python/src/demo/tokens.py".to_owned(),
        "../../examples/python/src/demo/test_tokens.py".to_owned(),
        "../../examples/rust/src/tokens.rs".to_owned(),
        "tests/snapshots/explain.md".to_owned(),
        "tests/snapshots/examples/python/check.json".to_owned(),
    ];
    // The README shows the JSON output for Python only, because its fields are the same
    // in each language.
    for language in ["python", "rust"] {
        for name in ["check.txt", "demo.tokens.md", "diff.md"] {
            included_paths.push(format!("tests/snapshots/examples/{language}/{name}"));
        }
    }
    for path in included_paths {
        let text = fs::read_to_string(find_crate_path(&path)).unwrap();
        assert!(
            readme.contains(text.trim_end()),
            "The README does not contain `{path}`."
        );
    }
}

#[test]
fn diff_marks_the_changes_on_the_poster() {
    let directory = create_example_repository("python");
    let output = run_presmod(directory.path(), &["diff", "--context", "all"]);
    assert_eq!(output.status.code(), Some(0), "{}", read_stderr(&output));
    assert_snapshot("diff/separator.md", &read_stdout(&output));
}

#[test]
fn diff_writes_the_diff_pages_as_html() {
    let directory = create_diff_repository();
    let read_fragment = |path: Option<&str>| {
        let mut arguments = vec!["diff", "--format", "html", "--context", "1"];
        arguments.extend(path.map(|path| ["--", path]).into_iter().flatten());
        let output = run_presmod(directory.path(), &arguments);
        assert_eq!(output.status.code(), Some(0), "{}", read_stderr(&output));
        read_stdout(&output)
    };
    let all_pages = read_fragment(None);
    assert!(
        all_pages.starts_with("<article class=\"poster diff\">"),
        "{all_pages}"
    );
    assert!(all_pages.contains("The module was removed."), "{all_pages}");
    assert!(all_pages.contains("<p class=\"folded\">"), "{all_pages}");
    // A path that selects more than one module returns the pages for the modules below it
    // whose poster changed. The modules in `sub` have only code changes.
    let package = read_fragment(Some("src/demo/sub"));
    assert_eq!(package, "<p>No poster changed.</p>\n");
    let tokens = read_fragment(Some("src/demo/tokens.py"));
    assert!(
        tokens.starts_with("<article class=\"poster diff\">"),
        "{tokens}"
    );
    assert!(tokens.contains("<pre class=\"code diff\">"), "{tokens}");
    assert!(
        tokens.contains("<div class=\"diff-block inserted\">"),
        "{tokens}"
    );
    let removed = read_fragment(Some("src/demo/removed.py"));
    assert!(
        removed.contains("<p>The module was removed.</p>"),
        "{removed}"
    );
    assert!(!removed.contains("diff-block"), "{removed}");
    let added = read_fragment(Some("src/demo/added.py"));
    assert!(added.contains("<p>The module was added.</p>"), "{added}");
    assert!(!added.contains("diff-block"), "{added}");
}

/// Starts `presmod diff` in server mode and returns the process, and the port and the
/// path from the URL that it prints.
fn start_diff_server(directory: &Path, arguments: &[&str]) -> (Child, u16, String) {
    let mut all_arguments = vec!["diff", "--no-browser"];
    all_arguments.extend_from_slice(arguments);
    let mut child = create_command(directory, &all_arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut url = String::new();
    stdout.read_line(&mut url).unwrap();
    let address = url.trim().strip_prefix("http://127.0.0.1:").unwrap();
    let (port, path) = address.split_once('/').unwrap();
    (child, port.parse().unwrap(), format!("/{path}"))
}

#[test]
fn the_server_shows_the_diff_pages() {
    let directory = create_diff_repository();
    // The modules in a removed package appear in the nearest package that remains.
    fs::remove_dir_all(directory.path().join("src/demo/sub")).unwrap();
    let (mut child, port, path) = start_diff_server(directory.path(), &["--serve"]);
    assert_eq!(path, "/");
    let (status_line, package) = send_request(port, "/");
    assert!(status_line.ends_with("200 OK"), "{status_line}");
    assert!(
        package.contains("<title>demo · presmod</title>"),
        "{package}"
    );
    assert!(
        package.contains("<article class=\"poster diff\">"),
        "{package}"
    );
    assert!(package.contains("<li class=\"removed\">"), "{package}");
    assert!(package.contains("title=\"Added\">A</span>"), "{package}");
    let removed_first = "<li class=\"removed\"><a href=\"/demo.sub.first\"><del>first</del>";
    assert!(package.contains(removed_first), "{package}");
    let (_, tokens) = send_request(port, "/demo.tokens?theme=dark");
    assert!(
        tokens.contains("<title>tokens · presmod</title>"),
        "{tokens}"
    );
    assert!(
        tokens.contains("class=\"current poster-changed\" aria-current=\"page\" title="),
        "{tokens}"
    );
    let (_, removed) = send_request(port, "/demo.removed");
    assert!(
        removed.contains("<title>removed · presmod</title>"),
        "{removed}"
    );
    assert!(removed.contains("aria-current=\"page\"><del>"), "{removed}");
    let (status_line, _) = send_request(port, "/demo.missing");
    assert!(status_line.ends_with("404 Not Found"), "{status_line}");
    assert_eq!(stop_server(&mut child), Some(0));

    // A range that ends in a commit has no watcher. A port selects server mode.
    run_git(
        directory.path(),
        &["commit", "-q", "-m", "Change the project"],
    );
    let free_port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let port_argument = free_port.to_string();
    let arguments = ["--port", &port_argument, "HEAD~1..HEAD"];
    let (mut child, port, _) = start_diff_server(directory.path(), &arguments);
    assert_eq!(port, free_port);
    let (_, package) = send_request(port, "/");
    assert!(package.contains("<code>HEAD~1..HEAD</code>"), "{package}");
    assert_eq!(stop_server(&mut child), Some(0));

    // A path that selects one module opens the page for that module.
    let arguments = ["HEAD~1..HEAD", "--", "src/demo/removed.py"];
    let (mut child, _, path) = start_diff_server(directory.path(), &arguments);
    assert_eq!(path, "/demo.removed");
    assert_eq!(stop_server(&mut child), Some(0));
}
