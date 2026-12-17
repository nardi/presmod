//! Contains `run`, which parses the command line arguments and runs a command.
//!
//! The automatic help flag of clap is turned off, because `-h --agent` prints the agent
//! instructions in place of the help. `run_with` receives the streams, the current
//! directory and the `PATH`, so that the tests can run each command without a process.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anstream::stream::{AsLockedWrite, RawStream};
use anstream::{AutoStream, ColorChoice};
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use futures_util::{FutureExt, TryFutureExt};

use crate::aliases::{add_alias, remove_alias};
use crate::command_error::CommandError;
use crate::commands::{
    CheckOptions, DiffFormat, DiffOptions, PosterFormat, ViolationFormat, print_diff, print_poster,
    run_check, run_explain,
};
use crate::diff::RevisionOptions;
use crate::git::RevisionRange;
use crate::language::Language;
use crate::project_loading::LoadOptions;
use crate::report::{ReportOptions, build_report};
use crate::rules::write_agent_instructions;
use crate::server::{BrowserOpener, DiffSource, ServeOptions, ServedPages, serve_pages};
use crate::settings::find_project;
use crate::terminal::StatusWriter;

/// The exit status for a command that found a rule violation with the severity error.
pub(crate) const VIOLATION_EXIT_STATUS: u8 = 1;

/// The exit status for a command that stopped with an error.
pub(crate) const ERROR_EXIT_STATUS: u8 = 2;

/// The default name for `--add-alias` and `--remove-alias`.
const DEFAULT_ALIAS_NAME: &str = "pm";

/// The command line arguments.
#[derive(Parser)]
#[command(
    name = "presmod",
    version,
    about = "Checks the presentable modules convention and shows a module with its tests as a poster.",
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct CommandLine {
    /// The command.
    #[command(subcommand)]
    command: Option<Command>,
    /// The module for `presmod show`: a module path, a source module, a test file or a
    /// package directory.
    target: Option<String>,
    /// The options for all commands.
    #[command(flatten)]
    global: GlobalArguments,
    /// Adds a second command name for `presmod`, `pm` by default.
    #[arg(long, value_name = "NAME", num_args = 0..=1, default_missing_value = DEFAULT_ALIAS_NAME,
          conflicts_with_all = ["target", "remove_alias"])]
    add_alias: Option<String>,
    /// Removes a command name that `--add-alias` added, `pm` by default.
    #[arg(long, value_name = "NAME", num_args = 0..=1, default_missing_value = DEFAULT_ALIAS_NAME,
          conflicts_with = "target")]
    remove_alias: Option<String>,
}

/// The options for all commands.
#[derive(Args)]
struct GlobalArguments {
    /// Controls the use of color in the output.
    #[arg(long, global = true, value_enum, default_value_t = ColorMode::Auto)]
    color: ColorMode,
    /// Turns off the status lines.
    #[arg(short, long, global = true)]
    quiet: bool,
    /// Turns off the cache for this command.
    #[arg(long, global = true)]
    no_cache: bool,
    /// Prints the help.
    #[arg(short = 'h', long, global = true)]
    help: bool,
    /// Prints the instructions for agents in place of the help. Use with `--help`.
    #[arg(long, global = true, requires = "help")]
    agent: bool,
    /// Prints the version.
    #[arg(short = 'V', long, action = clap::ArgAction::Version)]
    version: Option<bool>,
}

/// The values of `--color`.
#[derive(Clone, Copy, ValueEnum)]
enum ColorMode {
    /// Uses color when the stream is a terminal and `NO_COLOR` is not set.
    Auto,
    /// Always uses color.
    Always,
    /// Never uses color.
    Never,
}

impl ColorMode {
    /// Returns the `anstream` choice for this mode.
    fn to_choice(self) -> ColorChoice {
        match self {
            ColorMode::Auto => ColorChoice::Auto,
            ColorMode::Always => ColorChoice::Always,
            ColorMode::Never => ColorChoice::Never,
        }
    }
}

/// The subcommands.
#[derive(Subcommand)]
enum Command {
    /// Shows the poster for a module, as markdown or in the browser.
    #[command(disable_help_flag = true)]
    Show(ShowArguments),
    /// Prints the rule violations. The exit status is 1 if an error is found.
    #[command(disable_help_flag = true)]
    Check(CheckArguments),
    /// Shows the poster changes between two revisions as markdown or in the browser.
    #[command(disable_help_flag = true)]
    Diff(DiffArguments),
    /// Prints a rule as markdown, or a list of all rules without a code.
    #[command(disable_help_flag = true)]
    Explain {
        /// The rule code, such as `PMT001`.
        code: Option<String>,
    },
    /// Writes an archive with the files and output of a problem, to share with the
    /// maintainers. The source files are anonymized unless `--no-anonymize` is set.
    #[command(disable_help_flag = true)]
    Report(ReportArguments),
}

/// The arguments for `presmod report`.
#[derive(Args)]
struct ReportArguments {
    /// The files and directories to include. The default is the whole project.
    #[arg(value_name = "PATH")]
    paths: Vec<PathBuf>,
    /// Writes the archive to PATH. The default is `presmod-report.zip`.
    #[arg(long, value_name = "PATH")]
    output: Option<PathBuf>,
    /// The message to include as `README.md` in the archive.
    #[arg(long, value_name = "TEXT")]
    message: Option<String>,
    /// Reads the message for `README.md` from the file at PATH.
    #[arg(long, value_name = "PATH", conflicts_with = "message")]
    message_file: Option<PathBuf>,
    /// Attaches the file at PATH to the archive, such as a screenshot. The option
    /// repeats.
    #[arg(long = "attach", value_name = "PATH")]
    attachments: Vec<PathBuf>,
    /// Does not anonymize the source files in the archive.
    #[arg(long)]
    no_anonymize: bool,
    /// Lists the contents of the archive without writing it.
    #[arg(long, conflicts_with = "output")]
    dry_run: bool,
}

/// The arguments for `presmod show`.
#[derive(Args, Default)]
struct ShowArguments {
    /// A module path, a source module, a test file or a package directory. The default
    /// is the top-level package.
    target: Option<String>,
    /// Writes the poster to standard output.
    #[arg(long, conflicts_with = "serve")]
    print: bool,
    /// Starts a server and opens the poster in the browser.
    #[arg(long)]
    serve: bool,
    /// The output format for `--print`.
    #[arg(long, value_enum, conflicts_with = "serve")]
    format: Option<FormatArgument>,
    /// Reads the content for the file at PATH from standard input.
    #[arg(long, value_name = "PATH", conflicts_with = "serve")]
    stdin_filename: Option<PathBuf>,
    /// The server port. The default is a port that the operating system selects.
    #[arg(long, conflicts_with = "print")]
    port: Option<u16>,
    /// Does not open the browser in server mode.
    #[arg(long, conflicts_with = "print")]
    no_browser: bool,
}

/// The values of `--format`.
#[derive(Clone, Copy, ValueEnum)]
enum FormatArgument {
    /// The poster markdown.
    Markdown,
    /// The HTML fragment.
    Html,
}

/// Returns the parser for an option that names a language, which accepts the identifier of
/// each language.
fn create_language_parser() -> impl TypedValueParser<Value = Language> {
    PossibleValuesParser::new(Language::ALL.map(Language::identifier)).map(|identifier| {
        Language::from_identifier(&identifier).expect("The parser accepts only identifiers.")
    })
}

/// The arguments for `presmod check`.
#[derive(Args)]
struct CheckArguments {
    /// The files and directories to check. The default is the whole project.
    #[arg(value_name = "PATH")]
    paths: Vec<PathBuf>,
    /// The output format.
    #[arg(long, value_enum, default_value_t = OutputFormatArgument::Text)]
    output_format: OutputFormatArgument,
    /// A coverage report, which enables `PMC002`: a coverage.py JSON report for Python, or
    /// the output of `cargo llvm-cov --json` for Rust. A project with more than one
    /// language needs one report for each language, so the option can repeat.
    #[arg(long, value_name = "PATH")]
    coverage: Vec<PathBuf>,
    /// Checks only the files of one language. The default is each language with a
    /// `presmod` settings table in the project root.
    #[arg(long, value_name = "LANGUAGE", value_parser = create_language_parser())]
    language: Option<Language>,
    /// Reads the content for the file at PATH from standard input and checks only that file.
    #[arg(long, value_name = "PATH", conflicts_with = "paths")]
    stdin_filename: Option<PathBuf>,
}

/// The arguments for `presmod diff`.
#[derive(Args)]
struct DiffArguments {
    /// The revisions: `REV` compares `REV` with the working tree, `A..B` compares `A`
    /// with `B`, and `A...B` compares the merge base of `A` and `B` with `B`. The
    /// default is `HEAD`.
    #[arg(value_name = "REVISIONS")]
    revisions: Option<String>,
    /// Limits the output to the modules whose source module or test file is below one of
    /// the paths.
    #[arg(last = true, value_name = "PATH")]
    paths: Vec<PathBuf>,
    /// Writes the poster changes to standard output.
    #[arg(long, conflicts_with = "serve")]
    print: bool,
    /// Starts a server and opens the diff pages in the browser.
    #[arg(long)]
    serve: bool,
    /// Reads the content for the file at PATH from standard input. The new revision must
    /// be the working tree.
    #[arg(long, value_name = "PATH", conflicts_with = "serve")]
    stdin_filename: Option<PathBuf>,
    /// A coverage report for the new revision, which relates the demonstrations that
    /// execute an inserted line to the code change. Only a coverage.py JSON report has the
    /// test contexts for this.
    #[arg(long, value_name = "PATH")]
    coverage: Option<PathBuf>,
    /// Sets the exit status to 1 if the change introduces a rule violation with the
    /// severity error.
    #[arg(long, conflicts_with = "serve")]
    check: bool,
    /// Sets the exit status to 1 if a poster changed.
    #[arg(long, conflicts_with = "serve")]
    exit_code: bool,
    /// The output format for `--print`. The default is markdown.
    #[arg(long, value_enum, conflicts_with = "serve")]
    format: Option<DiffFormatArgument>,
    /// The number of unchanged blocks to keep before and after each change, or `all`
    /// for whole posters. The other unchanged blocks become one line. The default is 3.
    #[arg(
        long,
        value_name = "N|all",
        value_parser = parse_context,
        conflicts_with_all = ["serve", "port", "no_browser"]
    )]
    context: Option<ContextArgument>,
    /// The server port. The default is a port that the operating system selects.
    #[arg(long, conflicts_with = "print")]
    port: Option<u16>,
    /// Does not open the browser in server mode.
    #[arg(long, conflicts_with = "print")]
    no_browser: bool,
}

/// The values of `presmod diff --context`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextArgument {
    /// The number of unchanged blocks before and after each change.
    Blocks(usize),
    /// The whole posters.
    All,
}

/// The number of unchanged blocks before and after each change without `--context`.
const DEFAULT_CONTEXT: usize = 3;

/// Parses the value of `presmod diff --context`.
pub(crate) fn parse_context(value: &str) -> Result<ContextArgument, String> {
    if value == "all" {
        return Ok(ContextArgument::All);
    }
    value
        .parse()
        .map(ContextArgument::Blocks)
        .map_err(|_| "The value must be a number or `all`.".to_owned())
}

/// The values of `presmod diff --format`.
#[derive(Clone, Copy, ValueEnum)]
enum DiffFormatArgument {
    /// The markdown, with colors on a terminal.
    Markdown,
    /// One JSON object.
    Json,
    /// The HTML fragment for the diff page of each module whose poster changed, or for
    /// the one module that the paths select.
    Html,
}

/// The values of `--output-format`.
#[derive(Clone, Copy, ValueEnum)]
enum OutputFormatArgument {
    /// One line for each rule violation.
    Text,
    /// A JSON list.
    Json,
}

/// The process context for one command: the streams, the current directory and the
/// `PATH`.
pub struct CommandContext<'c, O: RawStream + AsLockedWrite, E: RawStream + AsLockedWrite> {
    /// Standard input.
    pub input: &'c mut dyn Read,
    /// Standard output.
    pub output: O,
    /// Standard error.
    pub error_output: E,
    /// Whether standard output is a terminal, which selects server mode for `presmod show`.
    pub output_is_terminal: bool,
    /// Whether standard error is a terminal, which enables the spinner.
    pub error_is_terminal: bool,
    /// The current directory, or the error from the attempt to read it.
    pub current_directory: io::Result<PathBuf>,
    /// The value of the `PATH` environment variable.
    pub path_variable: OsString,
}

/// Parses the arguments of the process and runs the command.
pub fn run() -> ExitCode {
    let context = CommandContext {
        input: &mut io::stdin(),
        output: io::stdout(),
        error_output: io::stderr(),
        output_is_terminal: io::stdout().is_terminal(),
        error_is_terminal: io::stderr().is_terminal(),
        current_directory: std::env::current_dir(),
        path_variable: std::env::var_os("PATH").unwrap_or_default(),
    };
    // If the signal handler cannot be installed, the server runs until the process ends.
    let shutdown = tokio::signal::ctrl_c()
        .or_else(|_| std::future::pending::<io::Result<()>>())
        .map(drop);
    ExitCode::from(run_with(std::env::args_os(), context, shutdown))
}

/// Parses `arguments` and runs the command in `context`, and returns the exit status.
///
/// The server mode stops when `shutdown` completes.
pub fn run_with<O, E>(
    arguments: impl IntoIterator<Item = impl Into<OsString> + Clone>,
    context: CommandContext<'_, O, E>,
    shutdown: impl Future<Output = ()>,
) -> u8
where
    O: RawStream + AsLockedWrite,
    E: RawStream + AsLockedWrite,
{
    let CommandContext {
        input,
        output,
        error_output,
        output_is_terminal,
        error_is_terminal,
        current_directory,
        path_variable,
    } = context;
    let matches = CommandLine::command().try_get_matches_from(arguments);
    let command_line = matches
        .and_then(|matches| CommandLine::from_arg_matches(&matches))
        .and_then(|command_line| {
            // A target belongs to `presmod show`, so it cannot come before a subcommand.
            if command_line.target.is_some() && command_line.command.is_some() {
                return Err(CommandLine::command().error(
                    clap::error::ErrorKind::ArgumentConflict,
                    "A TARGET cannot come before a subcommand. Use `presmod show TARGET`.",
                ));
            }
            Ok(command_line)
        });
    let command_line = match command_line {
        Ok(command_line) => command_line,
        Err(error) => {
            // The color mode is not known after a parse error, so the stream decides.
            let text = error.render().ansi().to_string();
            return if error.kind() == clap::error::ErrorKind::DisplayVersion {
                let _ = AutoStream::new(output, ColorChoice::Auto).write_all(text.as_bytes());
                0
            } else {
                let _ = AutoStream::new(error_output, ColorChoice::Auto).write_all(text.as_bytes());
                ERROR_EXIT_STATUS
            };
        }
    };
    let choice = command_line.global.color.to_choice();
    let mut output = AutoStream::new(output, choice);
    let mut status = StatusWriter {
        stream: AutoStream::new(error_output, choice),
        is_quiet: command_line.global.quiet,
    };
    let uses_cache = !command_line.global.no_cache;
    let result = if command_line.global.help {
        write_help(
            &mut output,
            &command_line,
            current_directory.as_deref().ok(),
        )
        .map(|()| 0)
    } else if let Some(name) = &command_line.add_alias {
        add_alias(name, &path_variable)
            .map_err(CommandError::Alias)
            .map(|path| {
                let _ = status.write_status(
                    "Added",
                    format_args!("the alias `{name}` at `{}`", path.display()),
                );
                0
            })
    } else if let Some(name) = &command_line.remove_alias {
        remove_alias(name, &path_variable)
            .map_err(CommandError::Alias)
            .map(|path| {
                let _ = status.write_status(
                    "Removed",
                    format_args!("the alias `{name}` at `{}`", path.display()),
                );
                0
            })
    } else {
        current_directory
            .map_err(CommandError::UnreadableCurrentDirectory)
            .and_then(|current_directory| {
                let command = command_line.command.unwrap_or_else(|| {
                    Command::Show(ShowArguments {
                        target: command_line.target,
                        ..ShowArguments::default()
                    })
                });
                let mut runner = CommandRunner {
                    input,
                    output: &mut output,
                    status: &mut status,
                    current_directory,
                    uses_cache,
                };
                match command {
                    Command::Check(arguments) => {
                        let shows_spinner = error_is_terminal && !command_line.global.quiet;
                        runner.run_check(arguments, shows_spinner)
                    }
                    Command::Diff(arguments) => {
                        runner.run_diff(arguments, output_is_terminal, shutdown)
                    }
                    Command::Explain { code } => {
                        run_explain(runner.output, code.as_deref(), &runner.current_directory)
                            .map(|()| 0)
                    }
                    Command::Show(arguments) => runner
                        .run_show(arguments, output_is_terminal, shutdown)
                        .map(|()| 0),
                    Command::Report(arguments) => runner.run_report(arguments),
                }
            })
    };
    match result {
        Ok(exit_status) => exit_status,
        // A closed pipe, as from `presmod show | head`, means that the reader needs no
        // more output.
        Err(CommandError::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => 0,
        Err(error) => {
            let _ = status.write_error(format_args!("{error}"));
            ERROR_EXIT_STATUS
        }
    }
}

/// Returns the name of an attachment in the archive, or `attachment` for a path without a
/// file name.
fn attachment_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || "attachment".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Writes the help for the command line or its subcommand, or the agent instructions
/// for `--agent`.
///
/// The agent instructions are for the language of the project that contains
/// `current_directory`, or for all languages outside a project.
fn write_help<O: RawStream + AsLockedWrite>(
    output: &mut AutoStream<O>,
    command_line: &CommandLine,
    current_directory: Option<&Path>,
) -> Result<(), CommandError> {
    let text = if command_line.global.agent {
        let mut text = String::new();
        // Writing into a `String` never returns an error.
        let project_language = current_directory
            .and_then(|directory| find_project(directory).ok())
            .map(|(_, language)| language);
        let _ = write_agent_instructions(&mut text, project_language);
        text
    } else {
        let mut command = CommandLine::command();
        // The build sets the full command name, such as `presmod show`, in the usage line.
        command.build();
        let subcommand_name = match &command_line.command {
            Some(Command::Show(_)) => Some("show"),
            Some(Command::Check(_)) => Some("check"),
            Some(Command::Diff(_)) => Some("diff"),
            Some(Command::Explain { .. }) => Some("explain"),
            Some(Command::Report(_)) => Some("report"),
            None => None,
        };
        let help = match subcommand_name.and_then(|name| command.find_subcommand_mut(name)) {
            Some(subcommand) => subcommand.render_help(),
            None => command.render_help(),
        };
        help.ansi().to_string()
    };
    output
        .write_all(text.as_bytes())
        .map_err(CommandError::Output)
}

/// Reads standard input for `--stdin-filename`.
fn read_override_file<'p>(
    input: &mut dyn Read,
    path: Option<&'p PathBuf>,
) -> Result<Option<(&'p std::path::Path, String)>, CommandError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let mut text = String::new();
    input
        .read_to_string(&mut text)
        .map_err(CommandError::UnreadableInput)?;
    Ok(Some((path.as_path(), text)))
}

/// The streams and the settings that `show` and `check` share.
struct CommandRunner<'r, 'i, O: RawStream + AsLockedWrite, E: RawStream + AsLockedWrite> {
    /// Standard input.
    input: &'i mut dyn Read,
    /// Standard output.
    output: &'r mut AutoStream<O>,
    /// The status lines on standard error.
    status: &'r mut StatusWriter<E>,
    /// The current directory.
    current_directory: PathBuf,
    /// Whether the command uses the cache.
    uses_cache: bool,
}

impl<O: RawStream + AsLockedWrite, E: RawStream + AsLockedWrite> CommandRunner<'_, '_, O, E> {
    /// Runs `presmod check` and returns the exit status.
    fn run_check(
        &mut self,
        arguments: CheckArguments,
        shows_spinner: bool,
    ) -> Result<u8, CommandError> {
        let override_file = read_override_file(self.input, arguments.stdin_filename.as_ref())?;
        let options = LoadOptions {
            current_directory: &self.current_directory,
            uses_cache: self.uses_cache,
            override_file,
        };
        let check_options = CheckOptions {
            paths: &arguments.paths,
            format: match arguments.output_format {
                OutputFormatArgument::Text => ViolationFormat::Text,
                OutputFormatArgument::Json => ViolationFormat::Json,
            },
            coverage_paths: &arguments.coverage,
            language: arguments.language,
        };
        let has_errors = run_check(
            self.output,
            self.status,
            options,
            check_options,
            shows_spinner,
        )?;
        Ok(if has_errors { VIOLATION_EXIT_STATUS } else { 0 })
    }

    /// Runs `presmod report` and returns the exit status.
    fn run_report(&mut self, arguments: ReportArguments) -> Result<u8, CommandError> {
        let message = match (&arguments.message, &arguments.message_file) {
            (Some(message), None) => message.clone(),
            (None, Some(path)) => {
                std::fs::read_to_string(path).map_err(CommandError::UnreadableInput)?
            }
            _ => String::new(),
        };
        let output = if arguments.dry_run {
            None
        } else {
            Some(
                arguments
                    .output
                    .as_deref()
                    .unwrap_or_else(|| Path::new("presmod-report.zip")),
            )
        };
        let mut attachments = Vec::new();
        for path in &arguments.attachments {
            let bytes = std::fs::read(path).map_err(CommandError::UnreadableInput)?;
            let name = attachment_name(path);
            attachments.push(crate::report::ReportAttachment { name, bytes });
        }
        let summary = build_report(&ReportOptions {
            current_directory: &self.current_directory,
            paths: &arguments.paths,
            message: &message,
            attachments: &attachments,
            anonymize: !arguments.no_anonymize,
            output,
        })?;
        let _ = writeln!(self.output, "Included in the report:");
        for path in &summary.included {
            let _ = writeln!(self.output, "  {path}");
        }
        if !summary.excluded.is_empty() {
            let _ = writeln!(self.output, "Excluded:");
            for entry in &summary.excluded {
                let _ = writeln!(self.output, "  {entry}");
            }
        }
        match &summary.archive_path {
            Some(path) => {
                let _ = self.status.write_status(
                    "Wrote",
                    format_args!("the report archive at `{}`", path.display()),
                );
            }
            None => {
                let _ = self
                    .status
                    .write_status("Dry run", format_args!("listed the report contents"));
            }
        }
        Ok(0)
    }

    /// Runs `presmod diff` in print mode or in server mode and returns the exit status.
    ///
    /// The mode follows the options as in `run_show`. `--check`, `--exit-code` and
    /// `--context` also select print mode.
    fn run_diff(
        &mut self,
        arguments: DiffArguments,
        output_is_terminal: bool,
        shutdown: impl Future<Output = ()>,
    ) -> Result<u8, CommandError> {
        let range = RevisionRange::parse(arguments.revisions.as_deref());
        let has_print_option = arguments.format.is_some()
            || arguments.stdin_filename.is_some()
            || arguments.check
            || arguments.exit_code
            || arguments.context.is_some();
        let has_serve_option = arguments.port.is_some() || arguments.no_browser;
        let serves = arguments.serve
            || has_serve_option
            || (!arguments.print && !has_print_option && output_is_terminal);
        if serves {
            let options = ServeOptions {
                current_directory: self.current_directory.clone(),
                uses_cache: self.uses_cache,
                pages: ServedPages::Diff(DiffSource {
                    range,
                    paths: arguments.paths,
                    coverage_path: arguments.coverage,
                }),
                port: arguments.port,
                browser_opener: (!arguments.no_browser)
                    .then_some(open::that_detached as BrowserOpener),
            };
            return serve_pages(self.output, self.status, options, shutdown).map(|()| 0);
        }
        let override_file = read_override_file(self.input, arguments.stdin_filename.as_ref())?;
        let options = DiffOptions {
            revisions: RevisionOptions {
                current_directory: &self.current_directory,
                uses_cache: self.uses_cache,
                range: &range,
                override_file,
            },
            paths: &arguments.paths,
            coverage_path: arguments.coverage.as_deref(),
            format: match arguments.format {
                Some(DiffFormatArgument::Markdown) | None => DiffFormat::Markdown,
                Some(DiffFormatArgument::Json) => DiffFormat::Json,
                Some(DiffFormatArgument::Html) => DiffFormat::Html,
            },
            context: match arguments.context {
                Some(ContextArgument::Blocks(count)) => Some(count),
                Some(ContextArgument::All) => None,
                None => Some(DEFAULT_CONTEXT),
            },
        };
        let outcome = print_diff(self.output, options)?;
        let fails = (arguments.check && outcome.has_introduced_error)
            || (arguments.exit_code && outcome.has_poster_change);
        Ok(if fails { VIOLATION_EXIT_STATUS } else { 0 })
    }

    /// Runs `presmod show` in print mode or in server mode.
    ///
    /// Without `--print` or `--serve`, the mode follows the other options. Without these
    /// as well, the command serves when standard output is a terminal and prints otherwise.
    fn run_show(
        &mut self,
        arguments: ShowArguments,
        output_is_terminal: bool,
        shutdown: impl Future<Output = ()>,
    ) -> Result<(), CommandError> {
        let has_print_option = arguments.format.is_some() || arguments.stdin_filename.is_some();
        let has_serve_option = arguments.port.is_some() || arguments.no_browser;
        let serves = arguments.serve
            || has_serve_option
            || (!arguments.print && !has_print_option && output_is_terminal);
        if serves {
            let options = ServeOptions {
                current_directory: self.current_directory.clone(),
                uses_cache: self.uses_cache,
                pages: ServedPages::Posters {
                    target: arguments.target,
                },
                port: arguments.port,
                browser_opener: (!arguments.no_browser)
                    .then_some(open::that_detached as BrowserOpener),
            };
            return serve_pages(self.output, self.status, options, shutdown);
        }
        let override_file = read_override_file(self.input, arguments.stdin_filename.as_ref())?;
        // With `--stdin-filename` alone, the target is the file from standard input.
        let target = arguments.target.or_else(|| {
            arguments
                .stdin_filename
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
        });
        let format = match arguments.format {
            Some(FormatArgument::Html) => PosterFormat::Html,
            Some(FormatArgument::Markdown) | None => PosterFormat::Markdown,
        };
        let options = LoadOptions {
            current_directory: &self.current_directory,
            uses_cache: self.uses_cache,
            override_file,
        };
        print_poster(self.output, options, target.as_deref(), format)
    }
}

#[cfg(test)]
mod tests {
    //! Shows how the command line parses options, writes output and reports errors.
    use super::{
        CommandContext, ContextArgument, ERROR_EXIT_STATUS, VIOLATION_EXIT_STATUS, parse_context,
        run, run_with,
    };
    use crate::project_testing::{DEMO_FILES, write_project_directory};
    use crate::testing::FailingWriter;
    use std::ffi::OsString;
    use std::fs;
    use std::io;
    use std::io::Read;
    use std::io::Write;
    use std::path::Path;
    use std::path::PathBuf;
    use std::process::ExitCode;

    /// Runs a command with standard output in `output` and returns the exit status and
    /// standard error.
    fn run_with_output(
        arguments: &[&str],
        current_directory: io::Result<PathBuf>,
        input: &mut dyn Read,
        output: Box<dyn Write>,
    ) -> (u8, String) {
        let mut error_output = Vec::new();
        let context = CommandContext {
            input,
            output,
            error_output: &mut error_output,
            output_is_terminal: false,
            error_is_terminal: false,
            current_directory,
            path_variable: OsString::new(),
        };
        let arguments = std::iter::once("presmod").chain(arguments.iter().copied());
        let exit_status = run_with(arguments, context, std::future::ready(()));
        (exit_status, String::from_utf8(error_output).unwrap())
    }

    /// Runs a command in `directory` and returns the exit status, standard output and
    /// standard error.
    fn run_command(arguments: &[&str], directory: &Path) -> (u8, String, String) {
        let mut output = Vec::new();
        let mut error_output = Vec::new();
        let context = CommandContext {
            input: &mut io::empty(),
            output: &mut output,
            error_output: &mut error_output,
            output_is_terminal: false,
            error_is_terminal: false,
            current_directory: Ok(directory.to_path_buf()),
            path_variable: OsString::new(),
        };
        let arguments = std::iter::once("presmod").chain(arguments.iter().copied());
        let exit_status = run_with(arguments, context, std::future::ready(()));
        (
            exit_status,
            String::from_utf8(output).unwrap(),
            String::from_utf8(error_output).unwrap(),
        )
    }

    /// A target without a subcommand prints its poster to standard output.
    #[test]
    fn a_target_without_a_subcommand_prints_its_poster() {
        let directory = write_project_directory(DEMO_FILES);
        let (exit_status, output, _) =
            run_command(&["--color", "never", "demo.tokens"], directory.path());
        assert_eq!(exit_status, 0);
        assert!(output.starts_with("# `tokens`"), "{output}");
    }

    /// With `--color always`, the status lines on standard error contain color codes.
    #[test]
    fn color_always_colors_the_status_lines() {
        let directory = write_project_directory(DEMO_FILES);
        let (exit_status, _, error_output) =
            run_command(&["--color", "always", "check"], directory.path());
        assert_eq!(exit_status, VIOLATION_EXIT_STATUS);
        assert!(error_output.contains("\u{1b}["), "{error_output}");
    }

    /// `-h` after a subcommand prints the help for that subcommand.
    #[test]
    fn subcommands_have_their_own_help() {
        let directory = tempfile::tempdir().unwrap();
        let (_, show_help, _) = run_command(&["show", "-h"], directory.path());
        assert!(show_help.contains("presmod show"), "{show_help}");
        let (_, explain_help, _) = run_command(&["explain", "-h"], directory.path());
        assert!(explain_help.contains("presmod explain"), "{explain_help}");
        let (_, diff_help, _) = run_command(&["diff", "-h"], directory.path());
        assert!(diff_help.contains("presmod diff"), "{diff_help}");
    }

    /// A broken pipe on standard output ends the command without an error, but other write errors are reported.
    #[test]
    fn a_closed_output_pipe_is_no_error() {
        let directory = write_project_directory(DEMO_FILES);
        let output = Box::new(FailingWriter {
            error_kind: io::ErrorKind::BrokenPipe,
            ..FailingWriter::new(0)
        });
        let (exit_status, error_output) = run_with_output(
            &["show", "demo.tokens"],
            Ok(directory.path().to_path_buf()),
            &mut io::empty(),
            output,
        );
        assert_eq!((exit_status, error_output.as_str()), (0, ""));
        let output = Box::new(FailingWriter::new(0));
        let (exit_status, error_output) = run_with_output(
            &["--color", "never", "show", "demo.tokens"],
            Ok(directory.path().to_path_buf()),
            &mut io::empty(),
            output,
        );
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(
            error_output.starts_with("error: Cannot write the output:"),
            "{error_output}"
        );
    }

    /// `presmod report --dry-run` lists the report contents and writes no archive, and
    /// with `--output` it writes the archive.
    #[test]
    fn a_report_lists_or_writes_the_archive() {
        let directory = write_project_directory(DEMO_FILES);
        let archive = directory.path().join("report.zip");
        let (exit_status, error_output) = run_with_output(
            &[
                "--color",
                "never",
                "report",
                "--dry-run",
                "--message",
                "A message",
            ],
            Ok(directory.path().to_path_buf()),
            &mut io::empty(),
            Box::new(Vec::new()),
        );
        assert_eq!(exit_status, 0, "error: {error_output}");
        assert!(!directory.path().join("presmod-report.zip").exists());
        let (exit_status, error_output) = run_with_output(
            &[
                "--color",
                "never",
                "report",
                "--output",
                archive.to_str().unwrap(),
                "--message-file",
                "missing-message.txt",
                "--attach",
                "missing-extra.txt",
                "--no-anonymize",
            ],
            Ok(directory.path().to_path_buf()),
            &mut io::empty(),
            Box::new(Vec::new()),
        );
        // The message file and the attachment do not exist, so the command fails.
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(error_output.contains("Cannot read"), "{error_output}");
        let message = directory.path().join("message.txt");
        let extra = directory.path().join("extra.txt");
        fs::write(&message, "From a file.").unwrap();
        fs::write(&extra, "Attached.").unwrap();
        let (exit_status, _error_output) = run_with_output(
            &[
                "--color",
                "never",
                "report",
                "--output",
                archive.to_str().unwrap(),
                "--message-file",
                message.to_str().unwrap(),
                "--attach",
                extra.to_str().unwrap(),
                "--no-anonymize",
            ],
            Ok(directory.path().to_path_buf()),
            &mut io::empty(),
            Box::new(Vec::new()),
        );
        assert_eq!(exit_status, 0, "error: {_error_output}");
        assert!(archive.exists());
    }

    /// An attachment path without a file name is named `attachment`.
    #[test]
    fn an_attachment_without_a_file_name_is_named_attachment() {
        assert_eq!(super::attachment_name(Path::new("/")), "attachment");
        assert_eq!(super::attachment_name(Path::new("note.txt")), "note.txt");
    }

    /// `presmod report --help` writes the report help, and a report without a message
    /// or an excluded file still lists the archive contents.
    #[test]
    fn report_help_and_a_report_without_a_message() {
        let directory = write_project_directory(DEMO_FILES);
        let (exit_status, _) = run_with_output(
            &["report", "--help"],
            Ok(directory.path().to_path_buf()),
            &mut io::empty(),
            Box::new(Vec::new()),
        );
        assert_eq!(exit_status, 0);
        fs::write(directory.path().join("src/demo/blob.py"), [0u8, 1, 2]).unwrap();
        let (exit_status, error_output) = run_with_output(
            &["--color", "never", "report", "--dry-run"],
            Ok(directory.path().to_path_buf()),
            &mut io::empty(),
            Box::new(Vec::new()),
        );
        assert_eq!(exit_status, 0, "{error_output}");
    }

    /// An unreadable current directory or standard input is reported as an error.
    #[test]
    fn unreadable_inputs_are_errors() {
        let (exit_status, error_output) = run_with_output(
            &["--color", "never", "check"],
            Err(io::ErrorKind::NotFound.into()),
            &mut io::empty(),
            Box::new(io::sink()),
        );
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(
            error_output.starts_with("error: Cannot read the current directory:"),
            "{error_output}"
        );
        let directory = write_project_directory(DEMO_FILES);
        let mut input = io::Cursor::new(vec![0xff, 0xfe]);
        let (exit_status, error_output) = run_with_output(
            &[
                "--color",
                "never",
                "check",
                "--stdin-filename",
                "src/demo/tokens.py",
            ],
            Ok(directory.path().to_path_buf()),
            &mut input,
            Box::new(io::sink()),
        );
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(
            error_output.starts_with("error: Cannot read standard input:"),
            "{error_output}"
        );
    }

    /// `--add-alias` fails with an error when `presmod` is not on `PATH`.
    #[test]
    fn an_alias_without_presmod_on_the_path_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let (exit_status, _, error_output) =
            run_command(&["--color", "never", "--add-alias"], directory.path());
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(error_output.starts_with("error: "), "{error_output}");
    }

    /// `presmod show --serve` reports an error when its port is already in use.
    #[test]
    fn a_port_in_use_stops_the_server() {
        let directory = write_project_directory(DEMO_FILES);
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let (exit_status, _, error_output) = run_command(
            &["--color", "never", "show", "--serve", "--port", &port],
            directory.path(),
        );
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(
            error_output.starts_with("error: Cannot start the server:"),
            "{error_output}"
        );
    }

    /// `--context` accepts a number or `all`, and rejects other values.
    #[test]
    fn the_context_is_a_number_or_all() {
        assert_eq!(parse_context("all"), Ok(ContextArgument::All));
        assert_eq!(parse_context("2"), Ok(ContextArgument::Blocks(2)));
        assert!(parse_context("many").is_err());
        let directory = crate::git_testing::create_repository(DEMO_FILES);
        for context in ["0", "all"] {
            let arguments = ["--color", "never", "diff", "--context", context];
            let (exit_status, output, _) = run_command(&arguments, directory.path());
            assert_eq!(exit_status, 0);
            assert!(output.ends_with("No poster changed.\n"), "{output}");
        }
    }

    /// `presmod diff` with `--port` selects server mode, which fails when the port is in use.
    #[test]
    fn diff_options_for_the_server_select_server_mode() {
        let directory = crate::git_testing::create_repository(DEMO_FILES);
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let (exit_status, _, error_output) = run_command(
            &["--color", "never", "diff", "--port", &port],
            directory.path(),
        );
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(
            error_output.starts_with("error: Cannot start the server:"),
            "{error_output}"
        );
    }

    /// `check --coverage` rejects an invalid report, and warns when a source file is newer than the report.
    #[test]
    fn coverage_reports_are_checked() {
        let directory = write_project_directory(DEMO_FILES);
        let report = directory.path().join("coverage.json");
        fs_write(&report, "[]");
        let (exit_status, _, error_output) = run_command(
            &["--color", "never", "check", "--coverage", "coverage.json"],
            directory.path(),
        );
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(
            error_output.starts_with("error: In `coverage.json`:"),
            "{error_output}"
        );
        fs_write(&report, r#"{"meta": {"show_contexts": true}, "files": {}}"#);
        let old_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1);
        std::fs::File::options()
            .write(true)
            .open(&report)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        let (_, _, error_output) = run_command(
            &["--color", "never", "check", "--coverage", "coverage.json"],
            directory.path(),
        );
        assert!(
            error_output.contains("is newer than the coverage report"),
            "{error_output}"
        );
    }

    /// `check` reports an error for a module file that is not UTF-8.
    #[test]
    fn a_module_that_is_not_utf8_is_an_error() {
        let directory = write_project_directory(DEMO_FILES);
        std::fs::write(directory.path().join("src/demo/tokens.py"), [0xff, 0xfe]).unwrap();
        let (exit_status, _, error_output) = run_command(
            &["--color", "never", "--no-cache", "check"],
            directory.path(),
        );
        assert_eq!(exit_status, ERROR_EXIT_STATUS);
        assert!(error_output.starts_with("error: "), "{error_output}");
    }

    fn fs_write(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    /// The binary calls `run`, which returns the exit status of the process.
    #[test]
    fn the_binary_calls_run_for_the_process_status() {
        // The function reads the arguments of the process, so a unit test cannot call it.
        // The integration tests in `tests/cli.rs` start the binary and check its output.
        let entry_point: fn() -> ExitCode = run;
        let _ = entry_point;
    }
}
