//! Contains the functions that select the Python, Rust or C/C++ frontend for a file, such as `summarize_file`, `create_interface_section` and `discover_layout`.
//!
//! The base modules, such as the index and the poster model, do not depend on a language.
//! The `python` and `rust` packages depend on the base modules. This module is above both
//! packages, so a base module can call a frontend without an import cycle.

use std::collections::HashMap;

use crate::cpp::{
    create_cpp_demonstrations_section, create_cpp_interface_section, discover_cpp_layout,
    read_cpp_module_docstring, summarize_cpp_file,
};
use crate::docstrings::{Docstring, read_body_docstring};
use crate::index::{ModuleId, ProjectIndex};
use crate::language::Language;
use crate::layout::{ExternalTestFile, LayoutError, ProjectFile, ProjectLayout};
use crate::poster_model::{DemonstrationsSection, InterfaceSection, ItemUse, PosterTestFile};
use crate::python::{
    create_python_demonstrations_section, create_python_interface_section, discover_python_layout,
    find_python_demonstrated_items, summarize_python_file,
};
use crate::rust::{
    create_rust_demonstrations_section, create_rust_interface_section, discover_rust_layout,
    find_external_test_files, find_rust_demonstrated_items, find_test_module,
    read_rust_module_docstring, report_placement_violations, summarize_rust_file,
};
use crate::settings::Settings;
use crate::sources::SourceFile;
use crate::summaries::{FileRole, FileSummary};
use crate::violations::ViolationSink;

/// Finds the package, the source modules and the test files in the project files.
pub fn discover_layout(
    settings: &Settings,
    files: Vec<ProjectFile>,
) -> Result<ProjectLayout, LayoutError> {
    match settings.language {
        Language::Python => discover_python_layout(settings, files),
        Language::Rust => discover_rust_layout(settings, files),
        Language::Cpp => discover_cpp_layout(settings, files),
    }
}

/// Returns the files that the summaries of the source modules declare as an external
/// `tests` module. Only a Rust project has such files.
pub fn find_test_module_files(
    layout: &ProjectLayout,
    summaries: &[FileSummary],
) -> Vec<ExternalTestFile> {
    match layout.language {
        Language::Python | Language::Cpp => Vec::new(),
        Language::Rust => find_external_test_files(layout, summaries),
    }
}

/// Returns the summary of a parsed file, with the frontend for the language of the file.
pub fn summarize_file(source: &SourceFile, role: FileRole<'_>) -> FileSummary {
    match source.language() {
        Language::Python => summarize_python_file(source, role),
        Language::Rust => summarize_rust_file(source, role),
        Language::Cpp => summarize_cpp_file(source, role),
    }
}

/// Returns the documentation of a source module: the docstring of a Python module, the
/// inner documentation comments of a Rust module, or the comment at the start of a
/// C/C++ file.
pub fn read_module_docstring(source: &SourceFile) -> Option<Docstring<'_>> {
    match source.language() {
        Language::Python => read_body_docstring(source, source.statements()),
        Language::Rust => read_rust_module_docstring(source),
        Language::Cpp => read_cpp_module_docstring(source),
    }
}

/// Returns whether a source file contains its own tests. This is the case for a Rust
/// module with a `tests` module, and never the case for a Python module.
pub fn has_inline_tests(source: &SourceFile) -> bool {
    source
        .rust()
        .is_some_and(|syntax| find_test_module(&syntax.file.items).is_some())
}

/// Creates the interface section of a module and reports the interface rules.
pub fn create_interface_section<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    sink: &mut ViolationSink<'a>,
) -> InterfaceSection<'a> {
    match source.language() {
        Language::Python => create_python_interface_section(index, module, source, sink),
        Language::Rust => create_rust_interface_section(index, module, source, sink),
        Language::Cpp => create_cpp_interface_section(index, module, source, sink),
    }
}

/// Creates the demonstrations section for a test file and reports `PMD003` to `PMT005` and
/// `PMT006`.
pub fn create_demonstrations_section<'a>(
    test_file: PosterTestFile<'a>,
    sink: &mut ViolationSink<'a>,
) -> DemonstrationsSection<'a> {
    match test_file.source.language() {
        Language::Python => create_python_demonstrations_section(test_file, sink),
        Language::Rust => create_rust_demonstrations_section(test_file, sink),
        Language::Cpp => create_cpp_demonstrations_section(test_file, sink),
    }
}

/// Returns where the demonstrations section uses each definition in `module`.
pub fn find_demonstrated_items<'i>(
    index: &'i ProjectIndex,
    module: ModuleId,
    test_file: usize,
    section: &DemonstrationsSection<'_>,
) -> HashMap<&'i str, ItemUse> {
    match index.layout.language {
        Language::Python => find_python_demonstrated_items(index, module, test_file, section),
        // The C/C++ frontend compares identifiers in the same way as the Rust frontend.
        Language::Rust | Language::Cpp => find_rust_demonstrated_items(index, module, section),
    }
}

/// Reports the rule violations about the placement of items in a source module.
///
/// Only the Rust frontend has such rules. For a Python module, the function reports
/// nothing.
pub fn report_module_placement<'a>(
    index: &ProjectIndex,
    module: ModuleId,
    source: &SourceFile,
    sink: &mut ViolationSink<'a>,
) {
    report_placement_violations(index, module, source, sink);
}

#[cfg(test)]
mod tests {
    //! Shows that each function selects the frontend for the language of the file.
    use super::{
        create_demonstrations_section, create_interface_section, discover_layout,
        find_demonstrated_items, find_test_module_files, has_inline_tests, read_module_docstring,
        report_module_placement, summarize_file,
    };
    use crate::language::Language;
    use crate::layout::ProjectFile;
    use crate::layout::TestLayout;
    use crate::poster_model::{InterfaceSection, ItemUse, PosterTestFile};
    use crate::project_testing::{DEMO_FILES, load_memory_project};
    use crate::rules::{Rule, RuleLevel, Severity};
    use crate::settings::RuleLevels;
    use crate::summaries::{FileRole, TestModule};
    use crate::violations::ViolationSink;

    /// Returns a Rust project with a documented module and a test module.
    fn rust_files() -> [(&'static str, &'static str); 2] {
        [
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Demo module.\n\n/// Adds one.\npub fn add(x: u32) -> u32 {\n    x + 1\n}\n\n#[cfg(test)]\nmod tests {\n    //! Shows `add`.\n    use super::*;\n\n    /// Adds one.\n    #[test]\n    fn adds() {\n        assert_eq!(add(1), 2);\n    }\n}\n",
            ),
        ]
    }

    /// The module docstring comes from the language of the file.
    #[test]
    fn module_docstrings_are_read_for_both_languages() {
        let python = load_memory_project(DEMO_FILES);
        let module = python.index.find_module("demo.tokens").unwrap();
        let source = python.module_source(module).unwrap();
        assert!(read_module_docstring(source).is_some());
        assert!(!has_inline_tests(source));
        let rust = load_memory_project(&rust_files());
        let module = rust.index.find_module("demo").unwrap();
        let source = rust.module_source(module).unwrap();
        let docstring = read_module_docstring(source).unwrap();
        assert!(docstring.text.starts_with("Demo module."));
        assert!(has_inline_tests(source));
    }

    /// Returns project files with the given paths, which have no size and no modification time.
    fn list_project_files(paths: &[&str]) -> Vec<ProjectFile> {
        paths
            .iter()
            .map(|path| ProjectFile {
                path: (*path).to_owned(),
                size: 0,
                modified: 0,
            })
            .collect()
    }

    /// Returns rule levels that report each rule as a warning.
    fn create_warning_levels() -> RuleLevels {
        RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT])
    }

    /// The layout discovery and the summaries follow the language of the settings.
    #[test]
    fn layouts_are_discovered_for_both_languages() {
        let python = load_memory_project(DEMO_FILES);
        assert_eq!(python.index.layout.language, Language::Python);
        let python_layout = discover_layout(
            &python.settings,
            list_project_files(&[
                "src/demo/__init__.py",
                "src/demo/tokens.py",
                "tests/test_tokens.py",
            ]),
        )
        .unwrap();
        assert_eq!(python_layout.package, "demo");
        assert_eq!(python_layout.source_modules.len(), 2);
        let rust = load_memory_project(&rust_files());
        assert_eq!(rust.index.layout.language, Language::Rust);
        let rust_layout =
            discover_layout(&rust.settings, list_project_files(&["src/lib.rs"])).unwrap();
        assert_eq!(rust_layout.test_layout, TestLayout::Inline);
        let module = rust.index.find_module("demo").unwrap();
        let summary = summarize_file(
            rust.module_source(module).unwrap(),
            FileRole::RustModule {
                module_path: "demo",
            },
        );
        assert!(
            summary
                .definitions
                .iter()
                .any(|definition| definition.name == "add")
        );
        let python_module = python.index.find_module("demo.tokens").unwrap();
        let summary = summarize_file(
            python.module_source(python_module).unwrap(),
            FileRole::SourceModule { package: "demo" },
        );
        assert_eq!(summary.definitions[0].name, "tokenize");
        assert!(
            rust.index
                .module(module)
                .summary
                .definitions
                .iter()
                .any(|definition| definition.name == "add")
        );
    }

    /// Each language has an interface section, a demonstrations section and a demonstrated name.
    #[test]
    fn sections_are_created_for_both_languages() {
        let python = load_memory_project(DEMO_FILES);
        let rust = load_memory_project(&rust_files());
        for (project, module_path, name) in
            [(&python, "demo.tokens", "tokenize"), (&rust, "demo", "add")]
        {
            let module = project.index.find_module(module_path).unwrap();
            let source = project.module_source(module).unwrap();
            let levels = create_warning_levels();
            let mut sink = ViolationSink::new(levels, levels);
            let interface = create_interface_section(&project.index, module, source, &mut sink);
            assert!(matches!(
                &interface,
                InterfaceSection::Declared(entries) if entries.iter().any(|entry| entry.name == name)
            ));
            let test_file = project.index.test_file(module).unwrap();
            let section = create_demonstrations_section(
                PosterTestFile {
                    index: test_file,
                    source: project.test_source(test_file).unwrap(),
                },
                &mut sink,
            );
            assert_eq!(section.demonstrations().count(), 1);
            let demonstrated = find_demonstrated_items(&project.index, module, test_file, &section);
            assert_eq!(
                demonstrated[name],
                ItemUse {
                    demonstrations: vec![0],
                    in_setup_code: false
                }
            );
        }
    }

    /// A Rust module with an inline module violates a placement rule, and a Python module does not.
    #[test]
    fn placement_is_checked_only_for_rust_modules() {
        let rust = load_memory_project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", "//! Demo module.\n\nmod inline {\n}\n"),
        ]);
        let python = load_memory_project(DEMO_FILES);
        for (project, module_path, expected) in [
            (&rust, "demo", vec![Rule::InlineModule]),
            (&python, "demo.tokens", Vec::new()),
        ] {
            let module = project.index.find_module(module_path).unwrap();
            let levels = create_warning_levels();
            let mut sink = ViolationSink::new(levels, levels);
            report_module_placement(
                &project.index,
                module,
                project.module_source(module).unwrap(),
                &mut sink,
            );
            let reported: Vec<Rule> = sink
                .violations
                .iter()
                .map(|violation| violation.rule)
                .collect();
            assert_eq!(reported, expected);
        }
    }

    /// Only a Rust module can declare its tests in another file.
    #[test]
    fn external_tests_exist_only_in_a_rust_project() {
        let rust = load_memory_project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", "#[cfg(test)]\nmod tests;\n"),
        ]);
        let lib = rust.index.find_module("demo").unwrap();
        let declaration = rust.index.module(lib).summary.clone();
        let files = list_project_files(&["src/lib.rs", "src/tests.rs"]);
        let mut layout = discover_layout(&rust.settings, files).unwrap();
        let mut undeclared = declaration.clone();
        undeclared.test_module = TestModule::Absent;
        let summaries = [declaration, undeclared];
        let test_files = find_test_module_files(&layout, &summaries);
        assert_eq!(test_files.len(), 1);
        assert_eq!(test_files[0].path, "src/tests.rs");
        layout.language = Language::Python;
        assert!(find_test_module_files(&layout, &summaries).is_empty());
    }
}
