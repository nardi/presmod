//! Contains `StatusWriter`, which writes the status lines, the functions that write the
//! rule violations as text or JSON and the markdown for `presmod diff` with colors, and
//! `Spinner`.
//!
//! Status lines go to standard error and results go to standard output. All color goes
//! through `anstream`, which removes the color codes when the stream is not a terminal,
//! when `NO_COLOR` is set or when `--color never` is given.

use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anstream::AutoStream;
use anstream::stream::{AsLockedWrite, RawStream};
use anstyle::{AnsiColor, Style};
use serde::Serialize;

use crate::violations::RuleViolation;

use crate::rules::Severity;

use crate::checks::{find_violation_path, write_violation_message};
use crate::index::ProjectIndex;

/// The style for the verb in a status line.
const STATUS_STYLE: Style = Style::new()
    .bold()
    .fg_color(Some(anstyle::Color::Ansi(AnsiColor::Green)));

/// The style for the word `error`.
const ERROR_STYLE: Style = Style::new()
    .bold()
    .fg_color(Some(anstyle::Color::Ansi(AnsiColor::Red)));

/// The style for the word `warning`.
const WARNING_STYLE: Style = Style::new()
    .bold()
    .fg_color(Some(anstyle::Color::Ansi(AnsiColor::Yellow)));

/// The style for a path and line.
const PATH_STYLE: Style = Style::new().bold();

/// Returns the style for a severity.
fn select_severity_style(severity: Severity) -> Style {
    match severity {
        Severity::Error => ERROR_STYLE,
        Severity::Warning => WARNING_STYLE,
    }
}

/// Writes the status lines, the warnings and the errors of a command to a stream.
pub struct StatusWriter<S: RawStream + AsLockedWrite> {
    /// The stream, which is standard error outside the tests.
    pub stream: AutoStream<S>,
    /// Whether `--quiet` turns off the status lines.
    pub is_quiet: bool,
}

impl<S: RawStream + AsLockedWrite> StatusWriter<S> {
    /// Writes a status line that starts with a verb, such as `Checked 70 modules in 41ms`.
    pub fn write_status(&mut self, verb: &str, message: std::fmt::Arguments<'_>) -> io::Result<()> {
        if self.is_quiet {
            return Ok(());
        }
        writeln!(
            self.stream,
            "{STATUS_STYLE}{verb:>12}{STATUS_STYLE:#} {message}"
        )
    }

    /// Writes a warning. `--quiet` does not turn off warnings.
    pub fn write_warning(&mut self, message: std::fmt::Arguments<'_>) -> io::Result<()> {
        writeln!(
            self.stream,
            "{WARNING_STYLE}warning{WARNING_STYLE:#}: {message}"
        )
    }

    /// Writes an error that stops the command.
    pub fn write_error(&mut self, message: std::fmt::Arguments<'_>) -> io::Result<()> {
        writeln!(self.stream, "{ERROR_STYLE}error{ERROR_STYLE:#}: {message}")
    }

    /// Writes the number of errors and warnings after `presmod check`.
    pub fn write_violation_summary(
        &mut self,
        error_count: usize,
        warning_count: usize,
    ) -> io::Result<()> {
        if self.is_quiet {
            return Ok(());
        }
        if error_count == 0 && warning_count == 0 {
            return writeln!(self.stream, "All checks passed.");
        }
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        writeln!(
            self.stream,
            "Found {error_count} error{} and {warning_count} warning{}.",
            plural(error_count),
            plural(warning_count),
        )
    }
}

/// Writes a duration in milliseconds below one second, and in seconds otherwise.
pub fn format_duration(duration: Duration) -> String {
    let milliseconds = duration.as_millis();
    if milliseconds < 1000 {
        format!("{milliseconds}ms")
    } else {
        format!("{:.2}s", duration.as_secs_f64())
    }
}

/// Converts paths relative to the project root into paths relative to the current
/// directory, for the output.
pub struct PathDisplay {
    /// The path from the current directory to the project root, which is empty when they
    /// are the same directory.
    prefix: PathBuf,
}

impl PathDisplay {
    /// Creates the conversion for a project root and a current directory.
    ///
    /// When the two directories have no common ancestor, as on two Windows drives, the
    /// output contains the absolute path.
    pub fn new(project_root: &Path, current_directory: &Path) -> PathDisplay {
        let root = project_root
            .canonicalize()
            .unwrap_or_else(|_| project_root.to_path_buf());
        let current = current_directory
            .canonicalize()
            .unwrap_or_else(|_| current_directory.to_path_buf());
        let root_components: Vec<Component<'_>> = root.components().collect();
        let current_components: Vec<Component<'_>> = current.components().collect();
        let common = root_components
            .iter()
            .zip(&current_components)
            .take_while(|(first, second)| first == second)
            .count();
        if common == 0 {
            return PathDisplay { prefix: root };
        }
        let mut prefix = PathBuf::new();
        for _ in common..current_components.len() {
            prefix.push("..");
        }
        for component in &root_components[common..] {
            prefix.push(component);
        }
        PathDisplay { prefix }
    }

    /// Returns the output form of a path relative to the project root, with `/` as the
    /// separator for a relative path.
    pub fn display(&self, path: &str) -> String {
        if self.prefix.as_os_str().is_empty() {
            return path.to_owned();
        }
        if self.prefix.is_absolute() {
            return self.prefix.join(path).to_string_lossy().into_owned();
        }
        let mut output = String::new();
        for component in self.prefix.components() {
            output.push_str(&component.as_os_str().to_string_lossy());
            output.push('/');
        }
        output.push_str(path);
        output
    }
}

/// Writes the rule violations as text, one line each, such as
/// `src/demo/tokens.py:12: error[PMI003] message`.
pub fn write_violations_text<S: RawStream + AsLockedWrite>(
    stream: &mut AutoStream<S>,
    index: &ProjectIndex,
    paths: &PathDisplay,
    violations: &[RuleViolation<'_>],
) -> io::Result<()> {
    let mut message = String::new();
    for violation in violations {
        message.clear();
        // Writing into a `String` never returns an error.
        let _ = write_violation_message(&mut message, index, violation);
        let style = select_severity_style(violation.severity);
        writeln!(
            stream,
            "{PATH_STYLE}{}:{}:{PATH_STYLE:#} {style}{}[{}]{style:#} {message}",
            paths.display(find_violation_path(index, violation.file)),
            violation.location.line(),
            violation.severity.name(),
            violation.rule.code(),
        )?;
    }
    Ok(())
}

/// The style for an inserted line in a line diff.
const INSERTED_STYLE: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Green)));

/// The style for a deleted line in a line diff.
const DELETED_STYLE: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Red)));

/// The style for a markdown heading.
const HEADING_STYLE: Style = Style::new().bold();

/// The markup for changed text outside code: the start marker, the end marker and the
/// color.
const CHANGE_MARKUPS: [(&str, &str, Style); 2] = [
    ("~~", "~~", DELETED_STYLE),
    ("<ins>", "</ins>", INSERTED_STYLE),
];

/// Writes a line outside code with `base_style`, with the color of a change on the
/// text in `~~` and in `<ins>`, followed by a line break. The markers stay in the line.
fn write_marked_line<W: Write>(output: &mut W, line: &str, base_style: Style) -> io::Result<()> {
    let mut rest = line;
    loop {
        // The first markup in `rest` with a start and an end marker.
        let next_markup = CHANGE_MARKUPS
            .iter()
            .filter_map(|(start, end, style)| {
                let start_position = rest.find(start)?;
                let end_search = start_position + start.len();
                let end_position = end_search + rest[end_search..].find(end)? + end.len();
                Some((start_position, end_position, style))
            })
            .min_by_key(|(start_position, _, _)| *start_position);
        let Some((start_position, end_position, style)) = next_markup else {
            break;
        };
        let mark_style = base_style.fg_color(style.get_fg_color());
        let (before, marked) = (&rest[..start_position], &rest[start_position..end_position]);
        write!(
            output,
            "{base_style}{before}{base_style:#}{mark_style}{marked}{mark_style:#}"
        )?;
        rest = &rest[end_position..];
    }
    writeln!(output, "{base_style}{rest}{base_style:#}")
}

/// Returns `line` without its blockquote markers, each of which is `>` with an
/// optional space.
fn strip_quote_prefix(line: &str) -> &str {
    let mut content = line;
    while let Some(rest) = content.strip_prefix('>') {
        content = rest.strip_prefix(' ').unwrap_or(rest);
    }
    content
}

/// Writes markdown with colors, followed by a line break.
///
/// In a code block with the language `diff`, a line that starts with `+` is green and a
/// line that starts with `-` is red. Outside code, a heading is bold, text in `~~` is
/// red and text in `<ins>` is green. The blockquote markers do not count for these
/// rules, so a code block in a blockquote has the same colors.
pub fn write_styled_markdown<W: Write>(output: &mut W, markdown: &str) -> io::Result<()> {
    // The fence of the open code block, and whether the block has the language `diff`.
    let mut open_block: Option<(&str, bool)> = None;
    for line in markdown.lines() {
        let content = strip_quote_prefix(line);
        let style = match open_block {
            Some((fence, _)) if content == fence => {
                open_block = None;
                Style::new()
            }
            Some((_, true)) if content.starts_with('+') => INSERTED_STYLE,
            Some((_, true)) if content.starts_with('-') => DELETED_STYLE,
            Some(_) => Style::new(),
            None if content.starts_with("```") => {
                let fence_length = content.len() - content.trim_start_matches('`').len();
                let (fence, language) = content.split_at(fence_length);
                open_block = Some((fence, language == "diff"));
                Style::new()
            }
            None if content.starts_with('#') => {
                write_marked_line(output, line, HEADING_STYLE)?;
                continue;
            }
            None => {
                write_marked_line(output, line, Style::new())?;
                continue;
            }
        };
        writeln!(output, "{style}{line}{style:#}")?;
    }
    Ok(())
}

/// A rule violation in the JSON output.
#[derive(Serialize)]
struct JsonViolation<'v> {
    /// The rule code.
    code: &'v str,
    /// `"error"` or `"warning"`.
    severity: &'v str,
    /// The file path, relative to the current directory.
    path: String,
    /// The line, which is 1 for a rule violation in the whole file.
    line: u32,
    /// The message.
    message: String,
}

/// The rule violations in the files of one project index.
pub struct ViolationGroup<'g, 'v> {
    /// The index that contains the files of the rule violations.
    pub index: &'g ProjectIndex,
    /// The conversion from the paths in `index` to the paths in the output.
    pub paths: &'g PathDisplay,
    /// The rule violations.
    pub violations: &'g [RuleViolation<'v>],
}

/// Writes the rule violations in all `groups` as one JSON list, in the order of the groups.
pub fn write_violations_json<W: Write>(
    output: &mut W,
    groups: &[ViolationGroup<'_, '_>],
) -> io::Result<()> {
    let json_violations: Vec<JsonViolation<'_>> = groups
        .iter()
        .flat_map(|group| {
            group.violations.iter().map(|violation| {
                let mut message = String::new();
                // Writing into a `String` never returns an error.
                let _ = write_violation_message(&mut message, group.index, violation);
                JsonViolation {
                    code: violation.rule.code(),
                    severity: violation.severity.name(),
                    path: group
                        .paths
                        .display(find_violation_path(group.index, violation.file)),
                    line: violation.location.line(),
                    message,
                }
            })
        })
        .collect();
    serde_json::to_writer_pretty(&mut *output, &json_violations)?;
    writeln!(output)
}

/// A spinner on standard error, which appears only after 100 ms and only when standard
/// error is a terminal.
pub struct Spinner {
    /// The channel that stops the spinner thread.
    stop_sender: Option<Sender<()>>,
    /// The spinner thread.
    thread: Option<JoinHandle<()>>,
}

impl Spinner {
    /// The time before the spinner appears.
    const DELAY: Duration = Duration::from_millis(100);

    /// Starts a spinner with a message, or creates an inactive spinner when `is_enabled`
    /// is false.
    pub fn start(message: &'static str, is_enabled: bool) -> Spinner {
        if !is_enabled {
            return Spinner {
                stop_sender: None,
                thread: None,
            };
        }
        let (stop_sender, stop_receiver) = mpsc::channel::<()>();
        let thread = thread::spawn(move || {
            if stop_receiver.recv_timeout(Spinner::DELAY) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            let bar = indicatif::ProgressBar::new_spinner().with_message(message);
            bar.enable_steady_tick(Duration::from_millis(80));
            // The receiver returns when the sender sends or is dropped.
            let _ = stop_receiver.recv();
            bar.finish_and_clear();
        });
        Spinner {
            stop_sender: Some(stop_sender),
            thread: Some(thread),
        }
    }

    /// Stops the spinner and removes it from the terminal.
    pub fn finish(mut self) {
        self.stop();
    }

    /// Stops the spinner thread, if it runs.
    fn stop(&mut self) {
        if let Some(sender) = self.stop_sender.take() {
            // The thread can already be stopped, so a failed send is no error.
            let _ = sender.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    //! Shows how the terminal output is styled, counted, and formatted.
    use super::{
        PathDisplay, Spinner, StatusWriter, ViolationGroup, format_duration, write_styled_markdown,
        write_violations_json, write_violations_text,
    };
    use crate::index::to_module_id;
    use crate::project_testing::{DEMO_FILES, load_memory_project};
    use crate::rules::Rule;
    use crate::rules::Severity;
    use crate::testing::{FailingWriter, assert_write_errors_are_returned};
    use crate::violations::{RuleViolation, ViolationFile, ViolationLocation};
    use anstream::AutoStream;
    use anstream::ColorChoice;
    use std::path::Path;
    use std::thread;
    use std::time::Duration;

    fn status_writer(choice: ColorChoice, is_quiet: bool) -> StatusWriter<Vec<u8>> {
        StatusWriter {
            stream: AutoStream::new(Vec::new(), choice),
            is_quiet,
        }
    }

    fn written(writer: StatusWriter<Vec<u8>>) -> String {
        String::from_utf8(writer.stream.into_inner()).unwrap()
    }

    /// The styled Markdown output colors struck text, inserted text, and changed lines in diffs.
    #[test]
    fn quoted_code_and_changed_text_have_colors() {
        let markdown = "> ### ~~a~~ <ins>b</ins> {#c}\n>\n> ```diff\n>  -context\n> -old\n\
                        > +new\n> ```\nText ~~open\n- item";
        let mut output = Vec::new();
        write_styled_markdown(&mut output, markdown).unwrap();
        let expected = "\x1b[1m> ### \x1b[0m\x1b[1m\x1b[31m~~a~~\x1b[0m\x1b[1m \x1b[0m\
                        \x1b[1m\x1b[32m<ins>b</ins>\x1b[0m\x1b[1m {#c}\x1b[0m\n>\n> ```diff\n\
                        >  -context\n\x1b[31m> -old\x1b[0m\n\x1b[32m> +new\x1b[0m\n> ```\n\
                        Text ~~open\n- item\n";
        assert_eq!(String::from_utf8(output).unwrap(), expected);
        assert_write_errors_are_returned(|output| write_styled_markdown(output, markdown));
    }

    /// A status line writes its verb in bold green, right aligned to 12 columns.
    #[test]
    fn status_lines_have_a_colored_verb() {
        let mut writer = status_writer(ColorChoice::Always, false);
        writer
            .write_status("Checked", format_args!("3 modules in 4ms"))
            .unwrap();
        assert_eq!(
            written(writer),
            "\u{1b}[1m\u{1b}[32m     Checked\u{1b}[0m 3 modules in 4ms\n"
        );
    }

    /// Quiet mode writes warnings and errors, and drops status lines and summaries.
    #[test]
    fn quiet_mode_keeps_only_warnings_and_errors() {
        let mut writer = status_writer(ColorChoice::Never, true);
        writer
            .write_status("Checked", format_args!("3 modules"))
            .unwrap();
        writer.write_violation_summary(1, 2).unwrap();
        writer
            .write_warning(format_args!("The report is old."))
            .unwrap();
        writer.write_error(format_args!("No project.")).unwrap();
        assert_eq!(
            written(writer),
            "warning: The report is old.\nerror: No project.\n"
        );
    }

    /// The violation summary counts errors and warnings in singular and plural forms.
    #[test]
    fn the_summary_counts_errors_and_warnings() {
        let mut writer = status_writer(ColorChoice::Never, false);
        writer.write_violation_summary(0, 0).unwrap();
        writer.write_violation_summary(1, 2).unwrap();
        writer.write_violation_summary(2, 1).unwrap();
        assert_eq!(
            written(writer),
            "All checks passed.\nFound 1 error and 2 warnings.\nFound 2 errors and 1 warning.\n"
        );
    }

    /// Durations below one second are formatted in milliseconds, and longer ones in seconds.
    #[test]
    fn durations_use_milliseconds_below_one_second() {
        assert_eq!(format_duration(Duration::from_millis(41)), "41ms");
        assert_eq!(format_duration(Duration::from_millis(1500)), "1.50s");
    }

    /// Paths are shown relative to the current directory, with `..` when needed.
    #[test]
    fn paths_are_relative_to_the_current_directory() {
        // The directories exist, so that each path is absolute on every platform.
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("a").join("b");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let same = PathDisplay::new(&root, &root);
        assert_eq!(same.display("src/x.py"), "src/x.py");
        let inside = PathDisplay::new(&root, &root.join("src"));
        assert_eq!(inside.display("src/x.py"), "../src/x.py");
        let outside = PathDisplay::new(&root, &directory.path().join("a"));
        assert_eq!(outside.display("src/x.py"), "b/src/x.py");
    }

    /// Paths with no common ancestor with the base directory are shown as absolute paths.
    #[test]
    fn paths_without_common_ancestor_are_absolute() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let display = PathDisplay::new(Path::new("relative"), &root);
        assert_eq!(display.display("x.py"), "relative/x.py");
        let display = PathDisplay::new(&root, Path::new("relative"));
        assert_eq!(display.display("x.py"), root.join("x.py").to_string_lossy());
    }

    fn sample_violations<'a>() -> Vec<RuleViolation<'a>> {
        vec![
            RuleViolation {
                rule: Rule::UnresolvedInterfaceItem,
                severity: Severity::Error,
                file: ViolationFile::SourceModule {
                    module: to_module_id(1),
                },
                location: ViolationLocation::Line(6),
                subject: Some("missing".into()),
            },
            RuleViolation {
                rule: Rule::MissingTestModuleDocs,
                severity: Severity::Warning,
                file: ViolationFile::TestFile { test_file: 0 },
                location: ViolationLocation::File,
                subject: None,
            },
        ]
    }

    /// The text output writes one line for each violation, and it returns write errors.
    #[test]
    fn text_output_has_one_line_for_each_violation() {
        let project = load_memory_project(DEMO_FILES);
        let mut stream = AutoStream::new(Vec::new(), ColorChoice::Never);
        let paths = PathDisplay::new(Path::new("/a"), Path::new("/a"));
        write_violations_text(&mut stream, &project.index, &paths, &sample_violations()).unwrap();
        let module_path = project.index.module_file(to_module_id(1));
        let failing_writer: Box<dyn std::io::Write> = Box::new(FailingWriter::new(0));
        let mut failing_stream = AutoStream::new(failing_writer, ColorChoice::Never);
        let result = write_violations_text(
            &mut failing_stream,
            &project.index,
            &paths,
            &sample_violations(),
        );
        assert!(result.is_err());
        assert_eq!(
            String::from_utf8(stream.into_inner()).unwrap(),
            format!(
                "{module_path}:6: error[PMI003] `__all__` contains `missing`, which the module does not define or import.\n\
                 tests/test_tokens.py:1: warning[PMD003] The test file has no docstring.\n"
            )
        );
    }

    /// The JSON output is one list with one object for each violation, also for more than one group.
    #[test]
    fn json_output_is_a_list_of_objects() {
        let project = load_memory_project(DEMO_FILES);
        let mut output = Vec::new();
        let paths = PathDisplay::new(Path::new("/a"), Path::new("/a"));
        let violations = sample_violations();
        let group = ViolationGroup {
            index: &project.index,
            paths: &paths,
            violations: &violations,
        };
        write_violations_json(&mut output, &[group]).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(value[1]["code"], "PMD003");
        assert_eq!(value[1]["severity"], "warning");
        assert_eq!(value[1]["path"], "tests/test_tokens.py");
        assert_eq!(value[1]["line"], 1);
        assert_eq!(value[1]["message"], "The test file has no docstring.");
        let mut output = Vec::new();
        let groups = [
            ViolationGroup {
                index: &project.index,
                paths: &paths,
                violations: &violations,
            },
            ViolationGroup {
                index: &project.index,
                paths: &paths,
                violations: &violations[..1],
            },
        ];
        write_violations_json(&mut output, &groups).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(value.as_array().unwrap().len(), 3);
        assert_eq!(value[2]["code"], "PMI003");
    }

    /// A spinner stops when it finishes or when it is dropped, with or without a delay.
    #[test]
    fn a_spinner_stops_before_and_after_its_delay() {
        Spinner::start("Scanning", false).finish();
        Spinner::start("Scanning", true).finish();
        let spinner = Spinner::start("Scanning", true);
        thread::sleep(Duration::from_millis(150));
        drop(spinner);
    }
}
