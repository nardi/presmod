//! Contains `check_project`, which finds the rule violations in a project, and
//! `CheckSelection`, which selects the modules to check.
//!
//! The rules themselves are applied where the data is created: the interface rules in
//! the interface modules of the frontends, the test file rules in their demonstration
//! modules and so on. This module collects the rule violations from those modules,
//! applies the rule levels and sorts the result for the output.

use std::borrow::Cow;
use std::fmt::{self, Write};

use crate::coverage::CoverageReport;
use crate::cpp::{IncludeScope, resolve_include};
use crate::cpp_syntax::CppInclude;
use crate::frontend::report_module_placement;
use crate::imports::{ImportBinding, ImportSummary, ModuleFile};
use crate::index::{ModuleId, ProjectIndex, TestFileState};
use crate::language::Language;
use crate::markdown::write_poster_markdown;
use crate::posters::{PosterInputs, create_poster};
use crate::project::Project;
use crate::rules::Rule;
use crate::settings::{RuleLevels, SettingsError};
use crate::summaries::{AllItems, CInterface, ExternHeader};
use crate::violations::{RuleViolation, ViolationFile, ViolationLocation, ViolationSink};

/// The files for which `check_project` reports rule violations.
pub enum CheckSelection {
    /// All files in the linter scope.
    All,
    /// The files at these paths and the files in these directories, relative to the
    /// project root. An empty path selects the whole project.
    Paths(Vec<String>),
}

impl CheckSelection {
    /// Returns whether the selection contains the file at `path`.
    pub fn contains(&self, path: &str) -> bool {
        match self {
            CheckSelection::All => true,
            CheckSelection::Paths(paths) => paths.iter().any(|selected| {
                selected.is_empty()
                    || path == selected
                    || path
                        .strip_prefix(selected.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }),
        }
    }
}

/// A writer that discards its input. `check_project` writes each poster into it to find
/// the rule violations in the docstrings.
struct DiscardingWriter;

impl Write for DiscardingWriter {
    fn write_str(&mut self, _text: &str) -> fmt::Result {
        Ok(())
    }
}

/// Returns the path of the file that contains a rule violation, relative to the project
/// root.
pub fn find_violation_path(index: &ProjectIndex, file: ViolationFile) -> &str {
    match file {
        ViolationFile::SourceModule { module } => index.module_file(module),
        ViolationFile::Companion { module, companion } => {
            &index.layout.source_modules[module.index()].companions[companion].path
        }
        ViolationFile::TestFile { test_file } => &index.layout.test_files[test_file].path,
    }
}

/// Returns whether the linter checks the file at `path`, which is in the linter scope
/// and in the selection.
pub fn is_checked(project: &Project, selection: &CheckSelection, path: &str) -> bool {
    project.settings.lint.scope.contains(path) && selection.contains(path)
}

/// Returns the modules whose posters `check_project` creates for a selection.
///
/// A poster is necessary when the linter checks its source module or its test file.
/// The project must parse the files for these modules before `check_project` runs.
pub fn select_checked_modules(project: &Project, selection: &CheckSelection) -> Vec<ModuleId> {
    let index = &project.index;
    index
        .module_ids()
        .filter(|module| {
            let source = &index.layout.source_modules[module.index()];
            let test_path = index
                .test_file(*module)
                .map(|test_file| index.layout.test_files[test_file].path.as_str());
            is_checked(project, selection, &source.file.path)
                || source
                    .companions
                    .iter()
                    .any(|companion| is_checked(project, selection, &companion.path))
                || test_path.is_some_and(|path| is_checked(project, selection, path))
        })
        .collect()
}

/// Returns the rule violations in the selected files, sorted by path, line and code.
///
/// Each module in `modules` must be parsed. The function creates the poster for each
/// module and writes its markdown, so that the rules for docstrings are applied as well.
/// It also reports `PMT003` for each test file without a source module, `PMS003` for each
/// module in an import cycle, and `PMS001` and `PMS002` for the imports in each file.
pub fn check_project<'a>(
    project: &'a Project,
    modules: &[ModuleId],
    selection: &CheckSelection,
    coverage: Option<&'a CoverageReport>,
) -> Result<Vec<RuleViolation<'a>>, SettingsError> {
    let index = &project.index;
    let lint = &project.settings.lint;
    let mut violations = Vec::new();
    for &module in modules {
        let module_levels = lint.levels_for(index.module_file(module))?;
        let test_file = index.test_file(module);
        let test_levels = match test_file {
            Some(test_file) => lint.levels_for(&index.layout.test_files[test_file].path)?,
            None => module_levels,
        };
        let mut sink = ViolationSink::new(module_levels, test_levels);
        let source = project
            .module_source(module)
            .expect("The caller parses each module before the check.");
        let inputs = PosterInputs {
            index,
            module,
            source,
            test_source: test_file.and_then(|test_file| project.test_source(test_file)),
            coverage,
        };
        let poster = create_poster(&inputs, &mut sink);
        report_module_placement(index, module, source, &mut sink);
        // A `DiscardingWriter` never returns an error.
        let _ = write_poster_markdown(&mut DiscardingWriter, index, &poster, &mut sink);
        violations.append(&mut sink.violations);
    }
    for test_file in 0..index.layout.test_files.len() {
        if index.test_file_modules(test_file).next().is_none() {
            let levels = lint.levels_for(&index.layout.test_files[test_file].path)?;
            let mut sink = ViolationSink::new(levels, levels);
            sink.report(
                Rule::OrphanTestFile,
                ViolationFile::TestFile { test_file },
                ViolationLocation::File,
                None,
            );
            violations.append(&mut sink.violations);
        }
    }
    for cycle in index.find_import_cycles() {
        for &module in &cycle {
            let levels = lint.levels_for(index.module_file(module))?;
            let mut sink = ViolationSink::new(levels, levels);
            let mut others = String::new();
            // Writing into a `String` never returns an error.
            let other_names: Vec<String> = cycle
                .iter()
                .filter(|other| **other != module)
                .map(|other| index.format_module_path(index.module_path(*other)))
                .collect();
            let _ = write_item_list(&mut others, other_names.iter().map(String::as_str));
            sink.report(
                Rule::ImportCycle,
                ViolationFile::SourceModule { module },
                ViolationLocation::File,
                Some(Cow::Owned(others)),
            );
            violations.append(&mut sink.violations);
        }
    }
    for module in index.module_ids() {
        let primary_levels = lint.levels_for(index.module_file(module))?;
        let companions = &index.layout.source_modules[module.index()].companions;
        let mut companion_levels = Vec::with_capacity(companions.len());
        for companion in companions {
            companion_levels.push(lint.levels_for(&companion.path)?);
        }
        for import in &index.module(module).summary.imports {
            let (file, levels) =
                select_module_file(module, import.file, primary_levels, &companion_levels);
            let mut sink = ViolationSink::new(levels, levels);
            report_single_import_violation(index, module, import, file, &mut sink);
            violations.append(&mut sink.violations);
        }
        for header in &index.module(module).summary.extern_headers {
            let (file, levels) =
                select_module_file(module, header.file, primary_levels, &companion_levels);
            let mut sink = ViolationSink::new(levels, levels);
            report_extern_header_violation(index, module, header, file, &mut sink);
            violations.append(&mut sink.violations);
        }
    }
    for test_file in 0..index.layout.test_files.len() {
        // A test file is checked as if it were its source module.
        let Some(module) = index.test_file_modules(test_file).next() else {
            continue;
        };
        let levels = lint.levels_for(&index.layout.test_files[test_file].path)?;
        let mut sink = ViolationSink::new(levels, levels);
        let file = ViolationFile::TestFile { test_file };
        for import in &index.test_summaries[test_file].imports {
            report_single_import_violation(index, module, import, file, &mut sink);
        }
        violations.append(&mut sink.violations);
    }
    violations.retain(|violation| {
        is_checked(
            project,
            selection,
            find_violation_path(index, violation.file),
        )
    });
    violations.sort_by(|first, second| {
        find_violation_path(index, first.file)
            .cmp(find_violation_path(index, second.file))
            .then(first.location.line().cmp(&second.location.line()))
            .then(first.rule.cmp(&second.rule))
    });
    violations.dedup();
    Ok(violations)
}

/// Returns the violation file and rule levels for `module_file` in `module`.
fn select_module_file(
    module: ModuleId,
    module_file: ModuleFile,
    primary_levels: RuleLevels,
    companion_levels: &[RuleLevels],
) -> (ViolationFile, RuleLevels) {
    match module_file {
        ModuleFile::Primary => (ViolationFile::SourceModule { module }, primary_levels),
        ModuleFile::Companion(companion) => {
            let companion = usize::from(companion);
            (
                ViolationFile::Companion { module, companion },
                companion_levels[companion],
            )
        }
    }
}

/// Returns whether the package `ancestor` is the package `package` or contains it.
fn is_package_or_ancestor(ancestor: &str, package: &str) -> bool {
    package
        .strip_prefix(ancestor)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Reports `PMS001` and `PMS002` for one import in a file of `module`, or in a test file
/// for which `module` is the source module.
///
/// Only imports of modules in the project count.
fn report_single_import_violation<'a>(
    index: &ProjectIndex,
    module: ModuleId,
    import: &ImportSummary,
    file: ViolationFile,
    sink: &mut ViolationSink<'a>,
) {
    let own_package = index.containing_package(module);
    let location = ViolationLocation::Line(import.line);
    let target = match &import.binding {
        ImportBinding::Module { module, .. } | ImportBinding::Star { module } => {
            index.find_module(module)
        }
        ImportBinding::Name {
            module: imported_module,
            name,
            ..
        } => {
            let submodule = index.find_module(&format!("{imported_module}.{name}"));
            let parent = index.find_module(imported_module);
            if let (None, Some(parent)) = (submodule, parent) {
                let parent_summary = &index.module(parent).summary;
                let is_hidden = if import.cimport {
                    match &parent_summary.c_interface {
                        CInterface::Empty => true,
                        CInterface::Unchecked => false,
                        CInterface::Declared(names) => !names.iter().any(|entry| entry == name),
                    }
                } else {
                    matches!(&parent_summary.all_items, AllItems::Declared(_))
                        && !parent_summary.has_macro_items
                        && !parent_summary.all_items.contains(name)
                };
                // The compiler of some languages rejects such an import itself.
                if is_hidden && Rule::HiddenItemImport.applies_to(index.language()) {
                    sink.report(
                        Rule::HiddenItemImport,
                        file,
                        location,
                        Some(Cow::Owned(
                            index.format_module_path(&format!("{imported_module}.{name}")),
                        )),
                    );
                }
            }
            submodule.or(parent)
        }
    };
    let Some(target) = target else {
        return;
    };
    let target_path = index.module_path(target);
    // The top-level package has no parent, and every module may import it.
    if let Some((target_parent, _)) = target_path.rsplit_once('.')
        && !is_package_or_ancestor(target_parent, own_package)
    {
        sink.report(
            Rule::DownwardImport,
            file,
            location,
            Some(Cow::Owned(index.format_module_path(target_path))),
        );
    }
}

/// Reports `PMS001` for `header` from a `cdef extern from` statement in a file for `module`.
///
/// The header is not read, and its path is resolved like an `#include` directive. Only quoted
/// headers inside a package directory in the project count, so library headers and `<...>`
/// headers are ignored.
fn report_extern_header_violation<'a>(
    index: &ProjectIndex,
    module: ModuleId,
    header: &ExternHeader,
    file: ViolationFile,
    sink: &mut ViolationSink<'a>,
) {
    if header.angle {
        return;
    }
    let own_package = index.containing_package(module);
    // The resolution takes the directory of the including module from the last component.
    let module_path = if index.is_package(module) {
        format!("{}.__init__", index.module_path(module))
    } else {
        index.module_path(module).to_owned()
    };
    let scope = IncludeScope {
        package: &index.layout.package,
        module_path: Some(&module_path),
    };
    let include = CppInclude {
        target: header.header.clone(),
        angle: false,
        line: header.line,
    };
    let Some(target_path) = resolve_include(&include, &scope) else {
        return;
    };
    // The path always has the package as its first component, so it has a parent.
    let target_parent = target_path
        .rsplit_once('.')
        .map_or("", |(parent, _)| parent);
    let is_project_package = index
        .find_module(target_parent)
        .is_some_and(|parent| index.is_package(parent));
    if is_project_package && !is_package_or_ancestor(target_parent, own_package) {
        sink.report(
            Rule::DownwardImport,
            file,
            ViolationLocation::Line(header.line),
            Some(Cow::Owned(header.header.clone())),
        );
    }
}

/// Writes names in backticks as a list, such as `` `a`, `b` and `c` ``.
pub fn write_item_list<'n, W: Write>(
    output: &mut W,
    names: impl Iterator<Item = &'n str>,
) -> fmt::Result {
    let mut names = names.peekable();
    let mut is_first = true;
    while let Some(name) = names.next() {
        if !is_first {
            let separator = if names.peek().is_some() {
                ", "
            } else {
                " and "
            };
            output.write_str(separator)?;
        }
        write!(output, "`{name}`")?;
        is_first = false;
    }
    Ok(())
}

/// Returns whether a `PMS002` violation comes from a `cimport` or `cython.cimports`
/// statement on the violation line.
fn is_cimport_violation(
    index: &ProjectIndex,
    violation: &RuleViolation<'_>,
    subject: &str,
) -> bool {
    let (imports, expected_file) = match violation.file {
        ViolationFile::SourceModule { module } => {
            (&index.module(module).summary.imports, ModuleFile::Primary)
        }
        ViolationFile::Companion { module, companion } => (
            &index.module(module).summary.imports,
            ModuleFile::Companion(companion as u16),
        ),
        ViolationFile::TestFile { test_file } => (
            &index.test_summaries[test_file].imports,
            ModuleFile::Primary,
        ),
    };
    let line = violation.location.line();
    imports.iter().any(|import| {
        import.cimport
            && import.line == line
            && import.file == expected_file
            && matches!(
                &import.binding,
                ImportBinding::Name { module, name, .. }
                    if index.format_module_path(&format!("{module}.{name}")) == subject
            )
    })
}

/// Writes the message for a rule violation, as one or two sentences.
pub fn write_violation_message<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    violation: &RuleViolation<'_>,
) -> fmt::Result {
    let subject = violation.subject.as_deref().unwrap_or_default();
    let language = index.layout.language;
    match violation.rule {
        Rule::MissingModuleDocs => {
            write!(output, "The module has no {}.", language.module_docs_term())
        }
        Rule::MissingAll => output.write_str("The module has no `__all__`."),
        Rule::NonLiteralAll => output
            .write_str("The value of `__all__` is not a list or tuple with only string literals."),
        Rule::UnresolvedInterfaceItem => {
            let interface = match language {
                Language::Python => "`__all__`",
                Language::Rust | Language::Cpp | Language::TypeScript => "The interface",
            };
            write!(
                output,
                "{interface} contains `{subject}`, which the module does not define or import."
            )
        }
        Rule::MissingTestModule => {
            write!(output, "The module has no {}.", language.test_module_term())?;
            if let ViolationFile::SourceModule { module } = violation.file
                && let TestFileState::Missing { expected_path } = &index.module(module).test_file
            {
                write!(output, " The expected path is `{expected_path}`.")?;
            }
            Ok(())
        }
        Rule::OrphanTestFile => output.write_str("The test file has no source module."),
        Rule::SharedTestFile => {
            let ViolationFile::SourceModule { module } = violation.file else {
                return output.write_str("Several modules map to the same test file name.");
            };
            let source = &index.layout.source_modules[module.index()];
            let mut modules: Vec<ModuleId> = match &index.module(module).test_file {
                TestFileState::Shared { others } => others.clone(),
                _ => Vec::new(),
            };
            modules.push(module);
            modules.sort();
            let names = modules.iter().map(|module| index.module_path(*module));
            output.write_str("The modules ")?;
            write_item_list(output, names)?;
            write!(
                output,
                " map to the same test file name `{}`.",
                source.test_file_name
            )
        }
        Rule::MissingTestModuleDocs => {
            let test_module = language.test_module_term();
            let module_docs = language.module_docs_term();
            write!(output, "The {test_module} has no {module_docs}.")
        }
        Rule::MissingTestDocs => write!(
            output,
            "The test `{subject}` has no {}.",
            language.item_docs_term()
        ),
        Rule::GeneratedTitle => write!(
            output,
            "The first paragraph of the {} for `{subject}` is not one sentence.",
            language.item_docs_term()
        ),
        Rule::NestedChapter => write!(
            output,
            "The chapter `{subject}` is nested in another chapter."
        ),
        Rule::UndemonstratedItem => write!(output, "No demonstration refers to `{subject}`."),
        Rule::UnresolvedReference => write!(output, "The reference `{subject}` does not resolve."),
        Rule::ImportCycle => write!(output, "The module is in an import cycle with {subject}."),
        Rule::UncoveredItem => write!(
            output,
            "No test in the module's own {} executes `{subject}`.",
            language.test_module_term()
        ),
        Rule::EscapedMath => write!(
            output,
            "The math contains the escape sequence `{subject}`, which Python reads as a control character. Use a raw string."
        ),
        Rule::MultiSentenceSummary => write!(
            output,
            "The first paragraph of the {} is not one sentence.",
            language.module_docs_term()
        ),
        Rule::MissingItemDocs => {
            write!(output, "`{subject}` has no {}.", language.item_docs_term())
        }
        Rule::LateTestDefinition => write!(
            output,
            "`{subject}` is used before the file defines it further down."
        ),
        Rule::DownwardImport => write!(
            output,
            "The import of `{subject}` goes down into a package that does not contain the module."
        ),
        Rule::HiddenItemImport => {
            let (module, name) = subject
                .rsplit_once(language.path_separator())
                .unwrap_or(("", subject));
            let interface = if is_cimport_violation(index, violation, subject) {
                "C interface"
            } else {
                language.interface_term()
            };
            write!(output, "`{name}` is not in the {interface} of `{module}`.")
        }
        Rule::InlineModule => write!(
            output,
            "The module `{subject}` has an inline body or a `#[path]` attribute."
        ),
        Rule::MisplacedTestModule => output.write_str(
            "The `tests` module is not an inline `#[cfg(test)] mod tests` at the end of the file.",
        ),
        Rule::GlobReexport => output.write_str(match language {
            Language::TypeScript => {
                "The `export *` statement re-exports items without their names."
            }
            Language::Python | Language::Rust | Language::Cpp => {
                "The `pub use` item re-exports items with a glob."
            }
        }),
        Rule::DisplacedInherentImpl => write!(
            output,
            "The `impl` block for `{subject}` is not in the module that defines the type."
        ),
        Rule::DisplacedTraitImpl => write!(
            output,
            "The `impl {subject}` block is not in the package of the trait or of the type."
        ),
        Rule::GlobTestImport => match language {
            Language::Cpp => output.write_str("The test file has a `using namespace` directive."),
            Language::Python | Language::Rust | Language::TypeScript => {
                output.write_str("The `tests` module imports items with a glob.")
            }
        },
    }
}

#[cfg(test)]
mod tests {
    //! Shows how violation messages are written.
    use super::{is_checked, select_checked_modules, write_item_list, write_violation_message};
    use crate::checks::CheckSelection;
    use crate::index::to_module_id;
    use crate::project::Project;
    use crate::project_testing::{DEMO_FILES, load_memory_project};
    use crate::rules::Rule;
    use crate::rules::Severity;
    use crate::violations::RuleViolation;
    use crate::violations::ViolationFile;
    use crate::violations::ViolationLocation;

    fn write_names(names: &[&str]) -> String {
        let mut output = String::new();
        write_item_list(&mut output, names.iter().copied()).unwrap();
        output
    }

    /// A name list joins the names with commas and puts `and` before the last name.
    #[test]
    fn name_lists_use_commas_and_a_final_and() {
        assert_eq!(write_names(&["a"]), "`a`");
        assert_eq!(write_names(&["a", "b"]), "`a` and `b`");
        assert_eq!(write_names(&["a", "b", "c"]), "`a`, `b` and `c`");
    }

    fn write_message(rule: Rule, file: ViolationFile) -> String {
        let project = load_memory_project(DEMO_FILES);
        let violation = RuleViolation {
            rule,
            severity: Severity::Warning,
            file,
            location: ViolationLocation::File,
            subject: None,
        };
        let mut output = String::new();
        write_violation_message(&mut output, &project.index, &violation).unwrap();
        output
    }

    /// Messages name the modules only for a shared test file reported on a source module.
    #[test]
    fn test_file_messages_without_a_module_state_are_general() {
        let test_file = ViolationFile::TestFile { test_file: 0 };
        assert_eq!(
            write_message(Rule::MissingTestModule, test_file),
            "The module has no test file."
        );
        assert_eq!(
            write_message(Rule::SharedTestFile, test_file),
            "Several modules map to the same test file name."
        );
        let module = ViolationFile::SourceModule {
            module: to_module_id(1),
        };
        let tokens = ViolationFile::SourceModule {
            module: to_module_id(2),
        };
        assert_eq!(
            write_message(Rule::MissingTestModule, tokens),
            "The module has no test file."
        );
        assert!(
            write_message(Rule::SharedTestFile, module)
                .starts_with("The modules `demo.parse` map to the same test file name")
        );
    }

    /// The files of a Rust project with one module.
    const RUST_FILES: &[(&str, &str)] = &[
        ("Cargo.toml", "[package]\nname = \"demo\"\n"),
        ("src/lib.rs", "//! Contains nothing.\n"),
    ];

    /// Returns the message for `rule` on the first source module of the project with
    /// `files`, with `subject` if given.
    fn write_project_message(files: &[(&str, &str)], rule: Rule, subject: Option<&str>) -> String {
        let project = load_memory_project(files);
        let violation = RuleViolation {
            rule,
            severity: Severity::Warning,
            file: ViolationFile::SourceModule {
                module: to_module_id(0),
            },
            location: ViolationLocation::File,
            subject: subject.map(Into::into),
        };
        let mut output = String::new();
        write_violation_message(&mut output, &project.index, &violation).unwrap();
        output
    }

    /// Returns the message for `rule` on a source module of the demo project, with `subject` if given.
    fn write_subject_message(rule: Rule, subject: Option<&str>) -> String {
        write_project_message(DEMO_FILES, rule, subject)
    }

    /// Each Rust rule message names its subject in the text, or states the rule when it has none.
    #[test]
    fn rust_rule_messages_name_their_subject() {
        assert_eq!(
            write_subject_message(Rule::InlineModule, Some("demo.inner")),
            "The module `demo.inner` has an inline body or a `#[path]` attribute."
        );
        assert_eq!(
            write_subject_message(Rule::MisplacedTestModule, None),
            "The `tests` module is not an inline `#[cfg(test)] mod tests` at the end of the file."
        );
        assert_eq!(
            write_subject_message(Rule::GlobReexport, None),
            "The `pub use` item re-exports items with a glob."
        );
        assert_eq!(
            write_subject_message(Rule::DisplacedInherentImpl, Some("Thing")),
            "The `impl` block for `Thing` is not in the module that defines the type."
        );
        assert_eq!(
            write_subject_message(Rule::DisplacedTraitImpl, Some("Display")),
            "The `impl Display` block is not in the package of the trait or of the type."
        );
        assert_eq!(
            write_subject_message(Rule::GlobTestImport, None),
            "The `tests` module imports items with a glob."
        );
    }

    /// The message for a glob import in a C/C++ test file names the `using namespace` directive.
    #[test]
    fn a_cpp_glob_import_message_names_the_directive() {
        let files = [
            ("presmod.toml", "[cpp]\npackage = \"demo\"\n"),
            ("src/a.h", "/// Declares a.\nint a();\n"),
        ];
        assert_eq!(
            write_project_message(&files, Rule::GlobTestImport, None),
            "The test file has a `using namespace` directive."
        );
    }

    /// A message for a shared rule names the docs, the interface and the test module in
    /// the syntax of the project language.
    #[test]
    fn shared_rule_messages_use_the_terms_of_the_language() {
        let cases: [(Rule, Option<&str>, &str, &str); 9] = [
            (
                Rule::MissingModuleDocs,
                None,
                "The module has no docstring.",
                "The module has no `//!` comments.",
            ),
            (
                Rule::UnresolvedInterfaceItem,
                Some("gone"),
                "`__all__` contains `gone`, which the module does not define or import.",
                "The interface contains `gone`, which the module does not define or import.",
            ),
            (
                Rule::MissingTestModuleDocs,
                None,
                "The test file has no docstring.",
                "The `tests` module has no `//!` comments.",
            ),
            (
                Rule::MissingTestDocs,
                Some("empty"),
                "The test `empty` has no docstring.",
                "The test `empty` has no `///` comments.",
            ),
            (
                Rule::GeneratedTitle,
                Some("empty"),
                "The first paragraph of the docstring for `empty` is not one sentence.",
                "The first paragraph of the `///` comments for `empty` is not one sentence.",
            ),
            (
                Rule::UncoveredItem,
                Some("count"),
                "No test in the module's own test file executes `count`.",
                "No test in the module's own `tests` module executes `count`.",
            ),
            (
                Rule::MultiSentenceSummary,
                None,
                "The first paragraph of the docstring is not one sentence.",
                "The first paragraph of the `//!` comments is not one sentence.",
            ),
            (
                Rule::MissingItemDocs,
                Some("count"),
                "`count` has no docstring.",
                "`count` has no `///` comments.",
            ),
            (
                Rule::NestedChapter,
                Some("Inner"),
                "The chapter `Inner` is nested in another chapter.",
                "The chapter `Inner` is nested in another chapter.",
            ),
        ];
        for (rule, subject, python_message, rust_message) in cases {
            assert_eq!(write_subject_message(rule, subject), python_message);
            assert_eq!(
                write_project_message(RUST_FILES, rule, subject),
                rust_message
            );
        }
        assert_eq!(
            write_project_message(RUST_FILES, Rule::MissingTestModule, None),
            "The module has no `tests` module."
        );
    }

    /// A hidden name import names `__all__` in Python and the interface in Rust.
    #[test]
    fn hidden_name_messages_name_the_interface() {
        assert_eq!(
            write_subject_message(Rule::HiddenItemImport, Some("demo.helper")),
            "`helper` is not in the `__all__` of `demo`."
        );
        assert_eq!(
            write_project_message(RUST_FILES, Rule::HiddenItemImport, Some("demo::helper")),
            "`helper` is not in the interface of `demo`."
        );
        assert_eq!(
            write_subject_message(Rule::HiddenItemImport, Some("helper")),
            "`helper` is not in the `__all__` of ``."
        );
    }

    /// Returns the demo project with a `pyproject.toml` that excludes `src/demo/parse.py` from the linter.
    fn load_project_with_exclusion() -> Project {
        let project_file = "[project]\nname = \"demo\"\n\n[tool.presmod.lint]\nexclude = [\"src/demo/parse.py\"]\n";
        let mut files = DEMO_FILES.to_vec();
        files[0] = ("pyproject.toml", project_file);
        load_memory_project(&files)
    }

    /// A file is checked when the linter scope and the selection both contain it.
    #[test]
    fn a_file_is_checked_when_the_scope_and_the_selection_contain_it() {
        let project = load_project_with_exclusion();
        let tests_only = CheckSelection::Paths(vec!["tests".to_owned()]);
        assert!(is_checked(
            &project,
            &CheckSelection::All,
            "src/demo/tokens.py"
        ));
        assert!(!is_checked(
            &project,
            &CheckSelection::All,
            "src/demo/parse.py"
        ));
        assert!(is_checked(&project, &tests_only, "tests/test_tokens.py"));
        assert!(!is_checked(&project, &tests_only, "src/demo/tokens.py"));
    }

    /// A module is selected when the linter checks its source file or its test file.
    #[test]
    fn a_module_is_selected_when_its_source_or_test_file_is_checked() {
        let project = load_project_with_exclusion();
        let package = project.index.find_module("demo").unwrap();
        let tokens = project.index.find_module("demo.tokens").unwrap();
        let all = select_checked_modules(&project, &CheckSelection::All);
        assert_eq!(all, [package, tokens]);
        let test_only = CheckSelection::Paths(vec!["tests/test_tokens.py".to_owned()]);
        assert_eq!(select_checked_modules(&project, &test_only), [tokens]);
        let source_only = CheckSelection::Paths(vec!["src/demo/__init__.py".to_owned()]);
        assert_eq!(select_checked_modules(&project, &source_only), [package]);
    }

    /// Shows which import violations the project check reports.
    mod imports {
        use crate::checks::{CheckSelection, check_project, find_violation_path};
        use crate::index::ModuleId;
        use crate::project_testing::load_memory_project;
        use crate::rules::Rule;

        /// Returns the `PMS001` and `PMS002` violations in a project with the package `pkg`,
        /// with the rule, the path and the subject for each.
        fn find_import_violations(files: &[(&str, &str)]) -> Vec<(Rule, String, String)> {
            let mut all_files = vec![("pyproject.toml", "[project]\nname = \"pkg\"\n")];
            all_files.extend_from_slice(files);
            let project = load_memory_project(&all_files);
            let modules: Vec<ModuleId> = project.index.module_ids().collect();
            let violations = check_project(&project, &modules, &CheckSelection::All, None).unwrap();
            violations
                .iter()
                .filter(|violation| {
                    matches!(
                        violation.rule,
                        Rule::DownwardImport | Rule::HiddenItemImport
                    )
                })
                .map(|violation| {
                    (
                        violation.rule,
                        find_violation_path(&project.index, violation.file).to_owned(),
                        violation.subject.as_deref().unwrap_or_default().to_owned(),
                    )
                })
                .collect()
        }

        /// A package with a subpackage, a module with a hidden name and a module whose
        /// `__all__` is not a literal list.
        const PACKAGE_FILES: &[(&str, &str)] = &[
            ("src/pkg/__init__.py", "\"\"\"Doc.\"\"\"\n\n__all__ = []\n"),
            (
                "src/pkg/sub/__init__.py",
                "\"\"\"Doc.\"\"\"\n\nfrom pkg.sub.inner import shown\n\n__all__ = [\"shown\"]\n",
            ),
            (
                "src/pkg/sub/inner.py",
                "\"\"\"Doc.\"\"\"\n\n__all__ = [\"shown\"]\n\n\ndef shown():\n    \"\"\"Doc.\"\"\"\n\n\ndef hidden():\n    \"\"\"Doc.\"\"\"\n",
            ),
            (
                "src/pkg/loose.py",
                "\"\"\"Doc.\"\"\"\n\n__all__ = sorted([\"value\"])\n\nvalue = 1\n",
            ),
        ];

        /// Returns the violations for `PACKAGE_FILES`, with `files` added or replaced.
        fn find_violations_with(files: &[(&str, &str)]) -> Vec<(Rule, String, String)> {
            let mut all_files = PACKAGE_FILES.to_vec();
            all_files.retain(|(path, _)| files.iter().all(|(other, _)| other != path));
            all_files.extend_from_slice(files);
            find_import_violations(&all_files)
        }

        /// Returns an expected `PMS001` violation.
        fn downward(path: &str, subject: &str) -> (Rule, String, String) {
            (Rule::DownwardImport, path.to_owned(), subject.to_owned())
        }

        /// Returns an expected `PMS002` violation.
        fn hidden(path: &str, subject: &str) -> (Rule, String, String) {
            (Rule::HiddenItemImport, path.to_owned(), subject.to_owned())
        }

        /// An `__init__.py` file may import its package and subpackages, but not a module inside a subpackage.
        #[test]
        fn an_init_file_imports_its_own_modules_and_subpackages() {
            assert_eq!(find_violations_with(&[]), []);
            let violations = find_violations_with(&[(
                "src/pkg/__init__.py",
                "\"\"\"Doc.\"\"\"\n\nimport pkg\nfrom pkg import sub\nfrom pkg.sub import shown\nfrom pkg.sub.inner import shown\n\n__all__ = []\n",
            )]);
            assert_eq!(
                violations,
                [downward("src/pkg/__init__.py", "pkg.sub.inner")]
            );
        }

        /// Imports inside functions and `TYPE_CHECKING` blocks count for the import checks.
        #[test]
        fn imports_in_functions_and_type_checking_blocks_count() {
            let violations = find_violations_with(&[(
                "src/pkg/user.py",
                "\"\"\"Doc.\"\"\"\n\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import pkg.sub.inner\n\n__all__ = []\n\n\ndef run():\n    from pkg.sub.inner import *\n    import json\n",
            )]);
            assert_eq!(
                violations,
                [
                    downward("src/pkg/user.py", "pkg.sub.inner"),
                    downward("src/pkg/user.py", "pkg.sub.inner"),
                ]
            );
        }

        /// Relative imports resolve to absolute names before the import checks run.
        #[test]
        fn relative_imports_resolve_before_the_check() {
            let violations = find_violations_with(&[(
                "src/pkg/user.py",
                "\"\"\"Doc.\"\"\"\n\nfrom .sub import shown\nfrom .sub.inner import hidden\nfrom .loose import value\n\n__all__ = []\n",
            )]);
            assert_eq!(
                violations,
                [
                    downward("src/pkg/user.py", "pkg.sub.inner"),
                    hidden("src/pkg/user.py", "pkg.sub.inner.hidden"),
                ]
            );
        }

        /// A header in a `cdef extern from` statement is a downward import when it is in the
        /// directory of a package that does not contain the module, and other headers are ignored.
        #[test]
        fn an_extern_header_in_another_package_is_a_downward_import() {
            let cython = "\"\"\"Doc.\"\"\"\n\n__all__ = []\n\ncdef extern from \"{header}\":\n    int value()\n";
            let violations = |header: &str| {
                find_violations_with(&[("src/pkg/user.pyx", &cython.replace("{header}", header))])
            };
            assert_eq!(
                violations("sub/inner.h"),
                [downward("src/pkg/user.pyx", "sub/inner.h")]
            );
            assert_eq!(
                violations("pkg/sub/inner.h"),
                [downward("src/pkg/user.pyx", "pkg/sub/inner.h")]
            );
            assert_eq!(violations("loose.h"), []);
            assert_eq!(violations("numpy/arrayobject.h"), []);
            assert_eq!(violations("stdlib.h"), []);
            assert_eq!(violations("sub/data.inc"), []);
            let angle = cython.replace("\"{header}\"", "<sub/inner.h>");
            assert_eq!(find_violations_with(&[("src/pkg/user.pyx", &angle)]), []);
            let package = find_violations_with(&[(
                "src/pkg/other/__init__.pyx",
                &cython.replace("{header}", "../sub/inner.h"),
            )]);
            assert_eq!(
                package,
                [downward("src/pkg/other/__init__.pyx", "../sub/inner.h")]
            );
            let own = find_violations_with(&[(
                "src/pkg/sub/user.pyx",
                &cython.replace("{header}", "inner.h"),
            )]);
            assert_eq!(own, []);
            let companion = find_violations_with(&[(
                "src/pkg/__init__.pxd",
                "cdef extern from \"sub/inner.h\":\n    int value()\n",
            )]);
            assert_eq!(companion, [downward("src/pkg/__init__.pxd", "sub/inner.h")]);
        }

        /// A test file is checked as its source module, and a test file without one is skipped.
        #[test]
        fn a_test_file_is_checked_as_its_source_module() {
            let violations = find_violations_with(&[
                (
                    "src/pkg/sub/test_inner.py",
                    "\"\"\"Doc.\"\"\"\n\nfrom pkg.sub.inner import hidden, shown\nfrom pkg import loose\n",
                ),
                (
                    "src/pkg/test_orphan.py",
                    "\"\"\"Doc.\"\"\"\n\nfrom pkg.sub.inner import hidden\n",
                ),
            ]);
            assert_eq!(
                violations,
                [hidden("src/pkg/sub/test_inner.py", "pkg.sub.inner.hidden")]
            );
        }

        /// A `from` cimport with several names reports each hidden item once.
        #[test]
        fn a_from_cimport_with_several_names_reports_each_item_once() {
            let violations = find_violations_with(&[(
                "src/pkg/sub/use.pyx",
                "\"\"\"Doc.\"\"\"\n\nfrom pkg.sub.inner cimport hidden, missing\n\n__all__ = []\n",
            )]);
            assert_eq!(
                violations,
                [
                    hidden("src/pkg/sub/use.pyx", "pkg.sub.inner.hidden"),
                    hidden("src/pkg/sub/use.pyx", "pkg.sub.inner.missing"),
                ]
            );
        }

        /// `PMS002` checks `cimport` and `cython.cimports` against the `.pxd` C interface,
        /// checks Python `import` against `__all__`, and reports companion violations at the
        /// companion path.
        #[test]
        fn cimports_are_checked_against_the_pxd_c_interface() {
            let files: &[(&str, &str)] = &[
                ("pyproject.toml", "[project]\nname = \"pkg\"\n"),
                ("src/pkg/__init__.py", "\"\"\"Doc.\"\"\"\n\n__all__ = []\n"),
                (
                    "src/pkg/__init__.pxd",
                    concat!(
                        "from pkg._clock cimport Clock, read_clock, tick_t, CLOCK_RATE, hw_clock\n",
                        "from pkg._clock cimport clock_name\n",
                        "from pkg cimport sub\n",
                    ),
                ),
                (
                    "src/pkg/_clock.py",
                    concat!(
                        "\"\"\"Doc.\"\"\"\n",
                        "import cython\n",
                        "__all__ = [\"clock_name\"]\n",
                        "\n\ndef clock_name():\n    \"\"\"Doc.\"\"\"\n",
                    ),
                ),
                (
                    "src/pkg/_clock.pxd",
                    concat!(
                        "cdef struct Clock:\n",
                        "    double seconds\n",
                        "cdef double read_clock(Clock* clock)\n",
                        "ctypedef int tick_t\n",
                        "cdef enum:\n",
                        "    CLOCK_RATE = 1\n",
                        "cdef extern from \"clock.h\":\n",
                        "    double hw_clock()\n",
                    ),
                ),
                (
                    "src/pkg/sub/__init__.py",
                    "\"\"\"Doc.\"\"\"\n\n__all__ = []\n",
                ),
                (
                    "src/pkg/limited.pxd",
                    "\"\"\"Doc.\"\"\"\n__all__ = [\"shown\"]\ncdef int shown\ncdef int hidden\n",
                ),
                (
                    "src/pkg/dynamic.pxd",
                    "\"\"\"Doc.\"\"\"\n__all__ = sorted([\"a\"])\ncdef int a\n",
                ),
                (
                    "src/pkg/star.pxd",
                    "\"\"\"Doc.\"\"\"\nfrom pkg._clock cimport *\n",
                ),
                (
                    "src/pkg/pure.py",
                    concat!(
                        "\"\"\"Doc.\"\"\"\n",
                        "from cython.cimports.pkg._clock import read_clock, clock_name\n",
                        "from pkg._clock import Clock, clock_name\n",
                        "__all__ = []\n",
                    ),
                ),
                (
                    "src/pkg/consumer.pyx",
                    concat!(
                        "\"\"\"Doc.\"\"\"\n",
                        "from pkg.limited cimport shown, hidden\n",
                        "from pkg.dynamic cimport anything\n",
                        "from pkg.star cimport anything_else\n",
                        "__all__ = []\n",
                    ),
                ),
                (
                    "src/pkg/test_pure.py",
                    "\"\"\"Doc.\"\"\"\nfrom cython.cimports.pkg._clock import clock_name\n",
                ),
            ];
            let project = load_memory_project(files);
            let modules: Vec<ModuleId> = project.index.module_ids().collect();
            let violations = check_project(&project, &modules, &CheckSelection::All, None).unwrap();
            let rendered: Vec<(String, String)> = violations
                .iter()
                .filter(|violation| violation.rule == Rule::HiddenItemImport)
                .map(|violation| {
                    let mut message = String::new();
                    crate::checks::write_violation_message(&mut message, &project.index, violation)
                        .unwrap();
                    (
                        find_violation_path(&project.index, violation.file).to_owned(),
                        message,
                    )
                })
                .collect();
            assert_eq!(
                rendered,
                [
                    (
                        "src/pkg/__init__.pxd".to_owned(),
                        "`clock_name` is not in the C interface of `pkg._clock`.".to_owned(),
                    ),
                    (
                        "src/pkg/consumer.pyx".to_owned(),
                        "`hidden` is not in the C interface of `pkg.limited`.".to_owned(),
                    ),
                    (
                        "src/pkg/pure.py".to_owned(),
                        "`clock_name` is not in the C interface of `pkg._clock`.".to_owned(),
                    ),
                    (
                        "src/pkg/pure.py".to_owned(),
                        "`Clock` is not in the `__all__` of `pkg._clock`.".to_owned(),
                    ),
                    (
                        "src/pkg/test_pure.py".to_owned(),
                        "`clock_name` is not in the C interface of `pkg._clock`.".to_owned(),
                    ),
                ]
            );
        }
    }

    /// The message for `PMI004` names the `export *` statement in a JavaScript/TypeScript
    /// project.
    #[test]
    fn the_glob_message_for_typescript_names_the_export_statement() {
        let files = [
            ("presmod.toml", "[typescript]\npackage = \"demo\"\n"),
            ("src/index.ts", "export const sides = 3;\n"),
        ];
        assert_eq!(
            write_project_message(&files, Rule::GlobReexport, None),
            "The `export *` statement re-exports items without their names."
        );
    }
}
