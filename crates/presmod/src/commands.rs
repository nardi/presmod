//! Contains the commands `show`, `check`, `diff` and `explain`, and the steps that they share:
//! the loading of a project and the rendering of a poster.
//!
//! The functions in this module write to the streams that they receive, so that the
//! tests can run them without a terminal. The parsing of the command line arguments is
//! in `cli.rs`, and the server mode is in `server.rs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use anstream::AutoStream;
use anstream::stream::{AsLockedWrite, RawStream};

use crate::cache::RenderedKind;
use crate::checks::{CheckSelection, check_project, collect_checked_paths, select_checked_modules};
use crate::command_error::CommandError;
use crate::coverage::CoverageReport;
use crate::diff::{
    ModuleChange, NewModuleId, RevisionOptions, RevisionProject, create_project_diff,
    load_revisions,
};
use crate::diff_json::create_diff_json;
use crate::diff_markdown::{ModulePosters, write_diff_markdown};
use crate::diff_pages::{find_old_path, list_changed_posters, write_diff_fragments};
use crate::html::PageTheme;
use crate::index::{ModuleId, to_module_id};
use crate::language::Language;
use crate::layout::relative_project_path;
use crate::loaded_diff::LoadedDiff;
use crate::poster_output::{create_poster_markdown, render_poster};
use crate::project::DiskReader;
use crate::project_loading::{
    LoadOptions, LoadedProject, TargetBase, load_projects, load_target_project,
};
use crate::rules::Rule;
use crate::rules::Severity;
use crate::rules::{ProjectRuleSetting, write_rule_explanation, write_rule_list};
use crate::settings::load_settings;
use crate::terminal::{
    PathDisplay, Spinner, StatusWriter, ViolationGroup, format_duration, write_styled_markdown,
    write_violations_json, write_violations_text,
};

/// The output of `presmod show --print`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PosterFormat {
    /// The poster markdown.
    Markdown,
    /// The HTML fragment.
    Html,
}

/// Returns the module for a command line target in a loaded project.
pub fn resolve_module(
    loaded: &LoadedProject,
    target: Option<&str>,
    current_directory: &Path,
) -> Result<ModuleId, CommandError> {
    let project = &loaded.project;
    let index = project.index.layout.resolve_target(
        target,
        &project.settings.project_root,
        current_directory,
    )?;
    Ok(to_module_id(index))
}

/// Writes the poster for a target to `output`, for `presmod show --print`.
pub fn print_poster<W: Write>(
    output: &mut W,
    options: LoadOptions<'_>,
    target: Option<&str>,
    format: PosterFormat,
) -> Result<(), CommandError> {
    let current_directory = options.current_directory;
    let mut loaded = load_target_project(options, target, TargetBase::CurrentDirectory)?;
    let module = resolve_module(&loaded, target, current_directory)?;
    let kind = match format {
        PosterFormat::Markdown => RenderedKind::Markdown,
        PosterFormat::Html => RenderedKind::Fragment,
    };
    let content = render_poster(&mut loaded, module, kind, PageTheme::Auto)?;
    // A cache that cannot be written is no error, as `Cache` describes.
    let _ = loaded.cache.save();
    output
        .write_all(content.as_bytes())
        .map_err(CommandError::Output)
}

/// The output format of `presmod check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViolationFormat {
    /// One line for each rule violation, with a summary on standard error.
    Text,
    /// A JSON list.
    Json,
}

/// The options for `presmod check`.
pub struct CheckOptions<'o> {
    /// The files and directories to check, relative to the current directory. An empty
    /// list checks the whole project.
    pub paths: &'o [PathBuf],
    /// The output format.
    pub format: ViolationFormat,
    /// The paths to the coverage reports, which contain the files of all languages.
    pub coverage_paths: &'o [PathBuf],
    /// The language to check, or `None` to check each language that the project root
    /// sets.
    pub language: Option<Language>,
}

/// Returns the modification time of a file in nanoseconds since the Unix epoch, or 0.
fn read_modification_time(path: &Path) -> u128 {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos())
}

/// Reads the coverage report for `presmod check --coverage`.
///
/// `path` is relative to `current_directory`. The error messages contain `path` as given.
fn read_coverage(path: &Path, current_directory: &Path) -> Result<CoverageReport, CommandError> {
    let text = fs::read_to_string(current_directory.join(path)).map_err(|error| {
        CommandError::UnreadableCoverage {
            path: path.to_path_buf(),
            message: error.to_string(),
        }
    })?;
    CoverageReport::parse(&text).map_err(|error| CommandError::InvalidCoverage {
        path: path.to_path_buf(),
        error,
    })
}

/// Reads the coverage reports for `presmod check --coverage` and merges them into one
/// report, or returns `None` for no path.
fn read_coverage_reports(
    paths: &[PathBuf],
    current_directory: &Path,
) -> Result<Option<CoverageReport>, CommandError> {
    let mut merged: Option<CoverageReport> = None;
    for path in paths {
        let report = read_coverage(path, current_directory)?;
        match &mut merged {
            Some(merged_report) => merged_report.merge(report),
            None => merged = Some(report),
        }
    }
    Ok(merged)
}

/// Returns the selection for paths relative to the current directory. An empty list
/// selects the whole project.
fn select_paths(
    project_root: &Path,
    current_directory: &Path,
    paths: &[PathBuf],
) -> Result<CheckSelection, CommandError> {
    if paths.is_empty() {
        return Ok(CheckSelection::All);
    }
    let mut relative_paths = Vec::new();
    for path in paths {
        let relative = relative_project_path(project_root, &current_directory.join(path))
            .ok_or_else(|| CommandError::OutsideProject { path: path.clone() })?;
        relative_paths.push(relative);
    }
    Ok(CheckSelection::Paths(relative_paths))
}

/// Returns each selected path that no checked file matches, with the packages that select
/// it, as the display path and the package names.
///
/// A path is checked when any loaded project checks a file at the path or below it, so a
/// path that one language checks is not skipped. The empty path selects the whole project
/// and is never skipped.
fn find_skipped_paths<'a>(
    loaded_projects: &'a [LoadedProject],
    checked_projects: &[(CheckSelection, Vec<ModuleId>)],
    checked_sets: &[BTreeSet<&str>],
    path_displays: &[PathDisplay],
) -> Vec<(String, Vec<&'a str>)> {
    let mut skipped: Vec<(String, Vec<&'a str>)> = Vec::new();
    let projects = loaded_projects
        .iter()
        .zip(checked_projects)
        .zip(path_displays);
    for ((loaded, (selection, _)), paths) in projects {
        let CheckSelection::Paths(selected) = selection else {
            continue;
        };
        let package = loaded.project.index.layout.package.as_str();
        for path in selected.iter().filter(|path| !path.is_empty()) {
            let is_checked = checked_sets.iter().any(|checked| {
                checked.iter().any(|file| {
                    *file == path
                        || file
                            .strip_prefix(path.as_str())
                            .is_some_and(|rest| rest.starts_with('/'))
                })
            });
            if is_checked {
                continue;
            }
            let display = paths.display(path);
            match skipped.iter_mut().find(|(known, _)| *known == display) {
                Some((_, packages)) => {
                    if !packages.contains(&package) {
                        packages.push(package);
                    }
                }
                None => skipped.push((display, vec![package])),
            }
        }
    }
    skipped
}

/// Runs `presmod check`, writes the rule violations to `output` and the status lines to
/// `status`, and returns whether it found an error.
///
/// The check reads each language that the project root sets, or only the language in
/// `check_options`. The output contains the rule violations of all languages as one
/// list, and the summary counts them together.
pub fn run_check<O, S>(
    output: &mut AutoStream<O>,
    status: &mut StatusWriter<S>,
    options: LoadOptions<'_>,
    check_options: CheckOptions<'_>,
    shows_spinner: bool,
) -> Result<bool, CommandError>
where
    O: RawStream + AsLockedWrite,
    S: RawStream + AsLockedWrite,
{
    let start = Instant::now();
    let current_directory = options.current_directory;
    let spinner = Spinner::start("Checking the project", shows_spinner);
    let mut loaded_projects = load_projects(options, check_options.language)?;
    let has_error = check_loaded_projects(
        output,
        status,
        &mut loaded_projects,
        &check_options,
        current_directory,
        start,
        spinner,
    )?;
    for loaded in &mut loaded_projects {
        let _ = loaded.cache.save();
    }
    Ok(has_error)
}

/// Checks the projects that are already loaded, with the output, the status lines and the
/// result of `run_check`. The caller starts the `spinner` and the timer `start` before it
/// loads the projects, and saves the caches afterwards. A caller can call the function
/// again with the same projects to write another format, without a second load.
pub fn check_loaded_projects<O, S>(
    output: &mut AutoStream<O>,
    status: &mut StatusWriter<S>,
    loaded_projects: &mut [LoadedProject],
    check_options: &CheckOptions<'_>,
    current_directory: &Path,
    start: Instant,
    spinner: Spinner,
) -> Result<bool, CommandError>
where
    O: RawStream + AsLockedWrite,
    S: RawStream + AsLockedWrite,
{
    let coverage_report = read_coverage_reports(check_options.coverage_paths, current_directory)?;
    let mut checked_projects = Vec::new();
    for loaded in loaded_projects.iter_mut() {
        let project_root = loaded.project.settings.project_root.clone();
        let selection = match &loaded.override_file {
            Some((path, _)) => CheckSelection::Paths(vec![path.clone()]),
            None => select_paths(&project_root, current_directory, check_options.paths)?,
        };
        let modules = select_checked_modules(&loaded.project, &selection);
        let mut reader = DiskReader {
            project_root: &project_root,
            override_file: loaded.override_file.clone(),
        };
        for &module in &modules {
            loaded.project.parse_module(module, &mut reader)?;
        }
        checked_projects.push((selection, modules));
    }
    let path_displays: Vec<PathDisplay> = loaded_projects
        .iter()
        .map(|loaded| PathDisplay::new(&loaded.project.settings.project_root, current_directory))
        .collect();
    let violations = loaded_projects
        .iter()
        .zip(&checked_projects)
        .map(|(loaded, (selection, modules))| {
            check_project(
                &loaded.project,
                modules,
                selection,
                coverage_report.as_ref(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    spinner.finish();
    let groups: Vec<ViolationGroup<'_, '_>> = loaded_projects
        .iter()
        .zip(&path_displays)
        .zip(&violations)
        .map(|((loaded, paths), violations)| ViolationGroup {
            index: &loaded.project.index,
            paths,
            violations,
        })
        .collect();
    let write_result = match check_options.format {
        ViolationFormat::Text => groups.iter().try_for_each(|group| {
            write_violations_text(output, group.index, group.paths, group.violations)
        }),
        ViolationFormat::Json => write_violations_json(output, &groups),
    };
    write_result.map_err(CommandError::Output)?;
    let checked_sets: Vec<BTreeSet<&str>> = loaded_projects
        .iter()
        .zip(&checked_projects)
        .map(|(loaded, (selection, _))| collect_checked_paths(&loaded.project, selection))
        .collect();
    let file_count: usize = checked_sets.iter().map(BTreeSet::len).sum();
    if !check_options.coverage_paths.is_empty() {
        let report_time = check_options
            .coverage_paths
            .iter()
            .map(|path| read_modification_time(&current_directory.join(path)))
            .min()
            .unwrap_or_default();
        let newest = loaded_projects
            .iter()
            .zip(&path_displays)
            .flat_map(|(loaded, paths)| loaded.files.iter().map(move |file| (file, paths)))
            .max_by_key(|(file, _)| file.modified);
        if let Some((file, paths)) = newest.filter(|(file, _)| file.modified > report_time) {
            let _ = status.write_warning(format_args!(
                "The source file `{}` is newer than the coverage report, so the coverage can be out of date.",
                paths.display(&file.path)
            ));
        }
    }
    let violation_count: usize = violations.iter().map(Vec::len).sum();
    let error_count = violations
        .iter()
        .flatten()
        .filter(|violation| violation.severity == Severity::Error)
        .count();
    let file_noun = if file_count == 1 { "file" } else { "files" };
    // The paths of external test files have their own warning, which names the reason.
    let mut test_paths: HashSet<String> = HashSet::new();
    let projects = loaded_projects
        .iter()
        .zip(&checked_projects)
        .zip(&path_displays);
    for ((loaded, (selection, _)), paths) in projects {
        for (path, declaring_file) in find_skipped_test_paths(loaded, selection) {
            let display = paths.display(path);
            let _ = status.write_warning(format_args!(
                "Skipped `{display}`, because it contains the tests of `{}`.",
                paths.display(declaring_file)
            ));
            test_paths.insert(display);
        }
    }
    // A selected path that no checked file matches is reported with its package, so that a
    // silent pass stays visible in CI.
    let mut skipped_paths = find_skipped_paths(
        loaded_projects,
        &checked_projects,
        &checked_sets,
        &path_displays,
    );
    skipped_paths.retain(|(display, _)| !test_paths.contains(display));
    for (display, packages) in &skipped_paths {
        let (package_noun, names) = if packages.len() == 1 {
            ("package", format!("`{}`", packages[0]))
        } else {
            let quoted: Vec<String> = packages.iter().map(|name| format!("`{name}`")).collect();
            ("packages", quoted.join(", "))
        };
        let _ = status.write_warning(format_args!(
            "`{display}` matches no checked file of the selected {package_noun} {names}."
        ));
    }
    // The status lines are optional output, so an error that writes them is ignored.
    let _ = status.write_status(
        "Checked",
        format_args!(
            "{file_count} {file_noun} in {}",
            format_duration(start.elapsed())
        ),
    );
    if check_options.format == ViolationFormat::Text {
        let _ = status.write_violation_summary(error_count, violation_count - error_count);
    }
    Ok(error_count > 0)
}

/// Returns each selected path whose source files are all external test files, with the path
/// of the file that declares the `tests` module.
///
/// The linter does not check an external test file, so these paths give no violations.
fn find_skipped_test_paths<'l>(
    loaded: &'l LoadedProject,
    selection: &'l CheckSelection,
) -> Vec<(&'l str, &'l str)> {
    let CheckSelection::Paths(paths) = selection else {
        return Vec::new();
    };
    let external_test_files = &loaded.project.index.layout.external_test_files;
    let find_external_test_file = |path: &str| {
        external_test_files
            .iter()
            .find(|external| external.path == path)
    };
    paths
        .iter()
        .filter_map(|path| {
            let mut selected_files = loaded
                .files
                .iter()
                .filter(|file| file.path == *path || file.path.starts_with(&format!("{path}/")));
            let first = find_external_test_file(&selected_files.next()?.path)?;
            selected_files
                .all(|file| find_external_test_file(&file.path).is_some())
                .then_some((path.as_str(), first.declaring_file.as_str()))
        })
        .collect()
}

/// The options for `presmod diff`.
pub struct DiffOptions<'o> {
    /// The revisions and the options for their loading.
    pub revisions: RevisionOptions<'o>,
    /// The files and directories whose modules the output contains, relative to the
    /// current directory. An empty list selects the whole project.
    pub paths: &'o [PathBuf],
    /// The path to a coverage report for the new revision.
    pub coverage_path: Option<&'o Path>,
    /// The output format.
    pub format: DiffFormat,
    /// The number of unchanged blocks that stay before and after each changed block in
    /// the markdown and the HTML output, or `None` for whole posters.
    pub context: Option<usize>,
}

/// The output formats for `presmod diff --print`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffFormat {
    /// The markdown, with color codes for a terminal.
    Markdown,
    /// One JSON object.
    Json,
    /// The HTML fragment for the diff page of each module.
    Html,
}

/// The facts about the poster changes that set the exit status of `presmod diff`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffOutcome {
    /// Whether a poster or a storyline changed.
    pub has_poster_change: bool,
    /// Whether the new revision has a rule violation with the severity error that the
    /// old revision does not have.
    pub has_introduced_error: bool,
}

/// Loads the two revisions and compares the modules in `paths`, for `presmod diff`.
///
/// The paths are relative to the current directory, and an empty list selects the whole
/// project.
pub fn load_diff(
    revisions: RevisionOptions<'_>,
    paths: &[PathBuf],
    coverage_path: Option<&Path>,
) -> Result<LoadedDiff, CommandError> {
    let current_directory = revisions.current_directory;
    let coverage = coverage_path
        .map(|path| read_coverage(path, current_directory))
        .transpose()?;
    let mut loaded = load_revisions(revisions, paths)?;
    let project_root = loaded.new.project.settings.project_root.clone();
    let selection = select_paths(&project_root, current_directory, paths)?;
    let diff = create_project_diff(&mut loaded, &selection, coverage.as_ref())?;
    Ok(LoadedDiff {
        revisions: loaded,
        diff,
        selection,
    })
}

/// Returns the poster markdown for a module in one revision.
fn create_revision_markdown(
    revision: &mut RevisionProject,
    module: ModuleId,
) -> Result<String, CommandError> {
    revision.parse_module(module)?;
    let (_, markdown) = create_poster_markdown(&revision.project, module)?;
    Ok(markdown)
}

/// Returns the poster markdown for each added module.
fn create_added_posters(
    loaded: &mut LoadedDiff,
) -> Result<HashMap<NewModuleId, String>, CommandError> {
    let mut added_posters = HashMap::new();
    for change in &loaded.diff.modules {
        if let ModuleChange::Added { new: module } = change {
            let markdown = create_revision_markdown(&mut loaded.revisions.new, module.0)?;
            added_posters.insert(*module, markdown);
        }
    }
    Ok(added_posters)
}

/// Returns the posters for the page of each module whose poster changed, as
/// `list_changed_posters` describes, in the same order.
fn create_module_posters(loaded: &mut LoadedDiff) -> Result<Vec<ModulePosters>, CommandError> {
    let mut pages = Vec::new();
    for pair in list_changed_posters(loaded) {
        let revisions = &mut loaded.revisions;
        let moved_from = find_old_path(revisions, pair).map(str::to_owned);
        let old = pair
            .old
            .map(|module| create_revision_markdown(&mut revisions.old, module.0))
            .transpose()?;
        let new = pair
            .new
            .map(|module| create_revision_markdown(&mut revisions.new, module.0))
            .transpose()?;
        let posters = match (old, new) {
            (Some(old), Some(new)) => ModulePosters::Matched {
                old,
                new,
                moved_from,
            },
            (None, Some(new)) => ModulePosters::Added { new },
            (old, _) => ModulePosters::Removed {
                old: old.unwrap_or_default(),
            },
        };
        pages.push(posters);
    }
    Ok(pages)
}

/// Writes the poster changes between two revisions to `output`, for
/// `presmod diff --print`.
///
/// The markdown contains color codes for the line diffs and the headings. An `output`
/// that is an `AutoStream` removes them when the stream is not a terminal.
pub fn print_diff<W: Write>(
    output: &mut W,
    options: DiffOptions<'_>,
) -> Result<DiffOutcome, CommandError> {
    let range = options.revisions.range;
    let mut loaded = load_diff(options.revisions, options.paths, options.coverage_path)?;
    let added_posters = match options.format {
        DiffFormat::Json => create_added_posters(&mut loaded)?,
        DiffFormat::Markdown | DiffFormat::Html => HashMap::new(),
    };
    let outcome = DiffOutcome {
        has_poster_change: loaded.diff.has_poster_change(
            &loaded.revisions.old.project.index,
            &loaded.revisions.new.project.index,
        ),
        has_introduced_error: loaded.diff.has_introduced_error(),
    };
    match options.format {
        DiffFormat::Markdown => {
            let pages = create_module_posters(&mut loaded)?;
            let mut markdown = String::new();
            // Writing into a `String` never returns an error.
            let _ = write_diff_markdown(&mut markdown, range, &pages, options.context);
            write_styled_markdown(output, markdown.trim_end()).map_err(CommandError::Output)?;
        }
        DiffFormat::Json => {
            let json = create_diff_json(&loaded.create_document(range, &added_posters));
            writeln!(output, "{json:#}").map_err(CommandError::Output)?;
        }
        DiffFormat::Html => {
            let mut html = String::new();
            write_diff_fragments(&mut html, &mut loaded, options.context)?;
            output
                .write_all(html.as_bytes())
                .map_err(CommandError::Output)?;
        }
    }
    // A cache that cannot be written is no error, as `Cache` describes.
    let _ = loaded.revisions.cache.save();
    Ok(outcome)
}

/// Writes the explanation for a rule, or the list of all rules without a code, for
/// `presmod explain`.
///
/// The explanation contains the level in the project when the current directory is in a
/// project with valid settings.
pub fn run_explain<W: Write>(
    output: &mut W,
    code: Option<&str>,
    current_directory: &Path,
) -> Result<(), CommandError> {
    let mut text = String::new();
    match code {
        None => {
            // Writing into a `String` never returns an error.
            let _ = write_rule_list(&mut text);
        }
        Some(code) => {
            let rule = Rule::from_code(&code.to_ascii_uppercase()).ok_or_else(|| {
                CommandError::UnknownRule {
                    code: code.to_owned(),
                }
            })?;
            let project =
                load_settings(current_directory)
                    .ok()
                    .map(|settings| ProjectRuleSetting {
                        language: settings.language,
                        level: settings.lint.project_level(rule),
                    });
            let _ = write_rule_explanation(&mut text, rule, project);
        }
    }
    output
        .write_all(text.as_bytes())
        .map_err(CommandError::Output)
}

#[cfg(test)]
mod tests {
    //! Shows how the commands load projects, print posters and explain rules.
    use super::{
        CheckOptions, DiffFormat, DiffOptions, DiffOutcome, PosterFormat, ViolationFormat,
        check_loaded_projects, load_diff, print_diff, print_poster, resolve_module, run_check,
        run_explain,
    };
    use crate::cache::RenderedKind;
    use crate::command_error::CommandError;
    use crate::diff::RevisionOptions;
    use crate::git::RevisionRange;
    use crate::git_testing::{create_repository, write_files};
    use crate::html::PageTheme;
    use crate::poster_output::render_poster;
    use crate::project_loading::LoadOptions;
    use crate::project_loading::{load_project, load_projects};
    use crate::project_testing::{DEMO_FILES, WORKSPACE_FILES, write_project_directory};
    use crate::terminal::{Spinner, StatusWriter};
    use anstream::AutoStream;
    use anstream::ColorChoice;
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;
    use std::time::Instant;

    /// Returns the options that load the project in `directory` with the cache.
    fn cached_options(directory: &Path) -> LoadOptions<'_> {
        LoadOptions {
            current_directory: directory,
            uses_cache: true,
            override_file: None,
        }
    }

    /// A file edit that keeps the size and modified time reuses the cached poster.
    #[test]
    fn a_file_change_with_the_same_size_and_time_keeps_the_cached_poster() {
        let directory = write_project_directory(DEMO_FILES);
        let path = directory.path().join("src/demo/tokens.py");
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let mut loaded = load_project(cached_options(directory.path())).unwrap();
        let module = resolve_module(&loaded, Some("demo.tokens"), directory.path()).unwrap();
        let first =
            render_poster(&mut loaded, module, RenderedKind::Markdown, PageTheme::Auto).unwrap();
        loaded.cache.save().unwrap();
        // The new text has the same length as the old text.
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("Splits", "Breaks")).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let mut loaded = load_project(cached_options(directory.path())).unwrap();
        let second =
            render_poster(&mut loaded, module, RenderedKind::Markdown, PageTheme::Auto).unwrap();
        assert_eq!(first, second);
    }

    /// An HTML poster is printed as an `article` fragment.
    #[test]
    fn html_posters_are_fragments() {
        let directory = write_project_directory(DEMO_FILES);
        let mut output = Vec::new();
        print_poster(
            &mut output,
            cached_options(directory.path()),
            Some("demo.tokens"),
            PosterFormat::Html,
        )
        .unwrap();
        let html = String::from_utf8(output).unwrap();
        assert!(html.starts_with("<article class=\"poster\">"), "{html}");
    }

    /// Standard input with a path outside the project is rejected with an outside-project error.
    #[test]
    fn standard_input_must_have_a_path_in_the_project() {
        let directory = write_project_directory(DEMO_FILES);
        let options = LoadOptions {
            override_file: Some((Path::new("../outside.py"), String::new())),
            ..cached_options(directory.path())
        };
        let error = load_project(options).err().unwrap();
        assert!(
            matches!(error, CommandError::OutsideProject { .. }),
            "{error}"
        );
    }

    /// The `explain` command accepts lowercase rule codes and rejects unknown codes.
    #[test]
    fn explanations_accept_lowercase_codes() {
        let directory = write_project_directory(DEMO_FILES);
        let mut output = Vec::new();
        run_explain(&mut output, Some("pmd001"), directory.path()).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("PMD001"), "{text}");
        let error = run_explain(&mut Vec::new(), Some("PM999"), directory.path())
            .err()
            .unwrap();
        assert!(matches!(error, CommandError::UnknownRule { .. }), "{error}");
    }

    /// Runs `presmod check` with `check_options` in `directory` and returns the result, the output and the status lines.
    fn run_check_in(
        directory: &Path,
        check_options: CheckOptions<'_>,
    ) -> (Result<bool, CommandError>, String, String) {
        let mut output = AutoStream::new(Vec::new(), ColorChoice::Never);
        let mut status = StatusWriter {
            stream: AutoStream::new(Vec::new(), ColorChoice::Never),
            is_quiet: false,
        };
        let result = run_check(
            &mut output,
            &mut status,
            cached_options(directory),
            check_options,
            false,
        );
        (
            result,
            String::from_utf8(output.into_inner()).unwrap(),
            String::from_utf8(status.stream.into_inner()).unwrap(),
        )
    }

    /// The text format of `run_check` writes one line for each violation, and the result states that an error exists.
    #[test]
    fn the_text_format_lists_the_violations() {
        let directory = write_project_directory(DEMO_FILES);
        let check_options = CheckOptions {
            paths: &[],
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (result, output, status) = run_check_in(directory.path(), check_options);
        assert!(result.unwrap());
        assert!(output.contains("PM"), "{output}");
        assert!(!output.starts_with('['), "{output}");
        assert!(status.contains("Checked"), "{status}");
    }

    /// A selected path that matches no checked file produces a warning for each path, and
    /// the warning names the selected package.
    #[test]
    fn a_selected_path_without_checked_files_is_a_warning_with_the_package() {
        let directory = write_project_directory(DEMO_FILES);
        let one = CheckOptions {
            paths: &[PathBuf::from("README.md")],
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (result, _, status) = run_check_in(directory.path(), one);
        assert!(!result.unwrap());
        assert!(
            status.contains(
                "warning: `README.md` matches no checked file of the selected package `demo`."
            ),
            "{status}"
        );
        assert!(status.contains("Checked 0 files in"), "{status}");
        let two = CheckOptions {
            paths: &[PathBuf::from("README.md"), PathBuf::from("LICENSE")],
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (_, _, status) = run_check_in(directory.path(), two);
        assert!(
            status.contains("`README.md` matches no checked file"),
            "{status}"
        );
        assert!(
            status.contains("`LICENSE` matches no checked file"),
            "{status}"
        );
    }

    /// A Python file outside the package is walked but not checked, so the warning names
    /// its path.
    #[test]
    fn a_selected_file_outside_the_package_is_a_warning() {
        let mut files = DEMO_FILES.to_vec();
        files.push(("scripts/tool.py", "print('tool')\n"));
        let directory = write_project_directory(&files);
        let check_options = CheckOptions {
            paths: &[PathBuf::from("scripts/tool.py")],
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (_, _, status) = run_check_in(directory.path(), check_options);
        assert!(
            status.contains(
                "`scripts/tool.py` matches no checked file of the selected package `demo`."
            ),
            "{status}"
        );
    }

    /// A selected path with a checked file and the project root have no warning.
    #[test]
    fn a_selected_path_with_checked_files_has_no_warning() {
        let directory = write_project_directory(DEMO_FILES);
        for path in ["src/demo/tokens.py", "src/demo", "."] {
            let check_options = CheckOptions {
                paths: &[PathBuf::from(path)],
                format: ViolationFormat::Text,
                coverage_paths: &[],
                language: None,
            };
            let (_, _, status) = run_check_in(directory.path(), check_options);
            assert!(!status.contains("warning:"), "{path}: {status}");
        }
    }

    /// A path that only the Rust project checks has no warning in a mixed Python and Rust
    /// project.
    #[test]
    fn a_path_checked_by_one_language_has_no_warning() {
        let mut files = DEMO_FILES.to_vec();
        files[0] = (
            "pyproject.toml",
            "[project]\nname = \"demo\"\n\n[tool.presmod]\n",
        );
        files.push((
            "Cargo.toml",
            "[package]\nname = \"other\"\n\n[package.metadata.presmod]\n",
        ));
        files.push(("src/lib.rs", "//! Other.\n"));
        let directory = write_project_directory(&files);
        let paths = [
            PathBuf::from("src/lib.rs"),
            PathBuf::from("src/demo/tokens.py"),
        ];
        let check_options = CheckOptions {
            paths: &paths,
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (_, _, status) = run_check_in(directory.path(), check_options);
        assert!(!status.contains("warning:"), "{status}");
        let paths = [PathBuf::from("README.md")];
        let check_options = CheckOptions {
            paths: &paths,
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (_, _, status) = run_check_in(directory.path(), check_options);
        assert!(
            status.contains(
                "`README.md` matches no checked file of the selected packages `demo`, `other`."
            ),
            "{status}"
        );
    }

    /// A path in one workspace member has no warning, although the other members do not check
    /// it.
    ///
    /// The warning for a path without a checked file names the crates, or only the crate in the
    /// `package` setting.
    #[test]
    fn a_path_in_one_workspace_member_has_no_warning() {
        let check = |files: &[(&str, &str)], path: &str| {
            let directory = write_project_directory(files);
            let paths = [PathBuf::from(path)];
            let check_options = CheckOptions {
                paths: &paths,
                format: ViolationFormat::Text,
                coverage_paths: &[],
                language: None,
            };
            let (result, output, status) = run_check_in(directory.path(), check_options);
            result.unwrap();
            assert!(
                output.lines().all(|line| line.starts_with(path)),
                "{output}"
            );
            status
        };
        let status = check(WORKSPACE_FILES, "crates/second");
        assert!(!status.contains("warning:"), "{status}");
        assert!(status.contains("Checked 1 file in"), "{status}");
        let status = check(WORKSPACE_FILES, "crates/tool");
        assert!(
            status.contains("packages `first`, `second_crate`."),
            "{status}"
        );
        let mut files = WORKSPACE_FILES.to_vec();
        files[0].1 = "[workspace]\nmembers = [\"crates/*\"]\n[workspace.metadata.presmod]\npackage = \"first\"\n";
        let status = check(&files, "crates/second");
        assert!(status.contains("selected package `first`."), "{status}");
    }

    /// A file from standard input that is a checked file produces no warning.
    #[test]
    fn a_checked_standard_input_file_has_no_warning() {
        let directory = write_project_directory(DEMO_FILES);
        let options = LoadOptions {
            override_file: Some((Path::new("src/demo/tokens.py"), String::new())),
            ..cached_options(directory.path())
        };
        let mut output = AutoStream::new(Vec::new(), ColorChoice::Never);
        let mut status = StatusWriter {
            stream: AutoStream::new(Vec::new(), ColorChoice::Never),
            is_quiet: false,
        };
        let check_options = CheckOptions {
            paths: &[],
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        run_check(&mut output, &mut status, options, check_options, false).unwrap();
        let status = String::from_utf8(status.stream.into_inner()).unwrap();
        assert!(!status.contains("warning:"), "{status}");
    }

    /// The file count of `run_check` counts each Rust file once, although the layout lists
    /// each Rust file as its own test file.
    #[test]
    fn the_file_count_counts_each_rust_file_once() {
        let directory = write_project_directory(&[
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\n\n[package.metadata.presmod]\n",
            ),
            ("src/lib.rs", "//! Demo.\n\nmod tokens;\n"),
            ("src/tokens.rs", "//! Tokens.\n"),
        ]);
        let check_options = CheckOptions {
            paths: &[],
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (_, _, status) = run_check_in(directory.path(), check_options);
        assert!(status.contains("Checked 2 files in"), "{status}");
    }

    /// The JSON format of `run_check` writes a JSON list and no violation summary.
    #[test]
    fn the_json_format_writes_a_list() {
        let directory = write_project_directory(DEMO_FILES);
        let check_options = CheckOptions {
            paths: &[],
            format: ViolationFormat::Json,
            coverage_paths: &[],
            language: None,
        };
        let (result, output, status) = run_check_in(directory.path(), check_options);
        assert!(result.unwrap());
        let violations: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert!(violations.as_array().is_some_and(|list| !list.is_empty()));
        assert!(status.contains("Checked"), "{status}");
    }

    /// `check_loaded_projects` can check the same loaded projects twice, as in the two formats of a report.
    #[test]
    fn loaded_projects_can_be_checked_again() {
        let directory = write_project_directory(DEMO_FILES);
        let mut loaded_projects = load_projects(cached_options(directory.path()), None).unwrap();
        let mut results = Vec::new();
        for format in [ViolationFormat::Text, ViolationFormat::Json] {
            let mut output = AutoStream::new(Vec::new(), ColorChoice::Never);
            let mut status = StatusWriter {
                stream: AutoStream::new(Vec::new(), ColorChoice::Never),
                is_quiet: true,
            };
            let check_options = CheckOptions {
                paths: &[],
                format,
                coverage_paths: &[],
                language: None,
            };
            let has_error = check_loaded_projects(
                &mut output,
                &mut status,
                &mut loaded_projects,
                &check_options,
                directory.path(),
                Instant::now(),
                Spinner::start("Checking the project", false),
            )
            .unwrap();
            results.push((has_error, output.into_inner().is_empty()));
        }
        assert_eq!(results, [(true, false), (true, false)]);
    }

    /// The paths in `CheckOptions` limit the check to the files at those paths, and a path outside the project is an error.
    #[test]
    fn the_check_options_select_the_paths_to_check() {
        let directory = write_project_directory(DEMO_FILES);
        let paths = [PathBuf::from("src/demo/tokens.py")];
        let check_options = CheckOptions {
            paths: &paths,
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (_, output, status) = run_check_in(directory.path(), check_options);
        assert!(
            output.lines().all(|line| line.contains("tokens")),
            "{output}"
        );
        assert!(status.contains("1 file in"), "{status}");
        let outside_paths = [PathBuf::from("../outside.py")];
        let check_options = CheckOptions {
            paths: &outside_paths,
            format: ViolationFormat::Text,
            coverage_paths: &[],
            language: None,
        };
        let (result, _, _) = run_check_in(directory.path(), check_options);
        assert!(matches!(result, Err(CommandError::OutsideProject { .. })));
    }

    /// Returns a repository with `DEMO_FILES` in a commit, and with `tokens.py` changed in the working tree.
    fn create_changed_repository(tokens_text: &str) -> tempfile::TempDir {
        let directory = create_repository(DEMO_FILES);
        write_files(directory.path(), &[("src/demo/tokens.py", tokens_text)]);
        directory
    }

    /// Returns the options for `presmod diff` from `HEAD` to the working tree in `directory`.
    fn diff_options<'o>(
        directory: &'o Path,
        range: &'o RevisionRange,
        format: DiffFormat,
    ) -> DiffOptions<'o> {
        DiffOptions {
            revisions: RevisionOptions {
                current_directory: directory,
                uses_cache: false,
                range,
                override_file: None,
            },
            paths: &[],
            coverage_path: None,
            format,
            context: Some(1),
        }
    }

    /// `print_diff` returns a `DiffOutcome` that states a poster change and a rule error that the working tree introduces.
    #[test]
    fn a_diff_outcome_states_the_poster_change_and_the_introduced_error() {
        let range = RevisionRange::parse(None);
        let unchanged = create_repository(DEMO_FILES);
        let options = diff_options(unchanged.path(), &range, DiffFormat::Markdown);
        let outcome = print_diff(&mut Vec::new(), options).unwrap();
        assert_eq!(
            outcome,
            DiffOutcome {
                has_poster_change: false,
                has_introduced_error: false,
            }
        );
        let reworded = DEMO_FILES[2].1.replace("Splits", "Breaks");
        let changed = create_changed_repository(&reworded);
        let options = diff_options(changed.path(), &range, DiffFormat::Markdown);
        let mut output = Vec::new();
        let outcome = print_diff(&mut output, options).unwrap();
        assert_eq!(
            outcome,
            DiffOutcome {
                has_poster_change: true,
                has_introduced_error: false,
            }
        );
        assert!(String::from_utf8(output).unwrap().contains("Breaks"));
        let without_all = DEMO_FILES[2].1.replace("__all__ = [\"tokenize\"]\n\n", "");
        let broken = create_changed_repository(&without_all);
        let options = diff_options(broken.path(), &range, DiffFormat::Markdown);
        let outcome = print_diff(&mut Vec::new(), options).unwrap();
        assert!(outcome.has_introduced_error);
    }

    /// Each `DiffFormat` writes the changes in its own form.
    #[test]
    fn each_diff_format_writes_its_own_form() {
        let range = RevisionRange::parse(None);
        let reworded = DEMO_FILES[2].1.replace("Splits", "Breaks");
        let directory = create_changed_repository(&reworded);
        let write_diff = |format| {
            let mut output = Vec::new();
            print_diff(&mut output, diff_options(directory.path(), &range, format)).unwrap();
            String::from_utf8(output).unwrap()
        };
        let markdown = write_diff(DiffFormat::Markdown);
        assert!(markdown.contains("Breaks"), "{markdown}");
        assert!(!markdown.starts_with('{'), "{markdown}");
        let json = write_diff(DiffFormat::Json);
        let document: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(document.is_object(), "{json}");
        let html = write_diff(DiffFormat::Html);
        assert!(html.contains("<ins>Breaks</ins>"), "{html}");
    }

    /// `load_diff` returns the changes for the modules at the given paths, and a path outside the project is an error.
    #[test]
    fn load_diff_selects_the_modules_at_the_paths() {
        let range = RevisionRange::parse(None);
        let reworded = DEMO_FILES[2].1.replace("Splits", "Breaks");
        let directory = create_changed_repository(&reworded);
        let revisions = || RevisionOptions {
            current_directory: directory.path(),
            uses_cache: false,
            range: &range,
            override_file: None,
        };
        let loaded = load_diff(revisions(), &[], None).unwrap();
        assert_eq!(loaded.diff.modules.len(), 1);
        let paths = [PathBuf::from("src/demo/parse.py")];
        let loaded = load_diff(revisions(), &paths, None).unwrap();
        assert!(loaded.diff.modules.is_empty());
        let outside_paths = [PathBuf::from("../outside.py")];
        let error = load_diff(revisions(), &outside_paths, None).err().unwrap();
        assert!(
            matches!(error, CommandError::OutsideProject { .. }),
            "{error}"
        );
    }
}
