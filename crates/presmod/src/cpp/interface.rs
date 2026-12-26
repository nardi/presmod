//! Contains `summarize_cpp_file`, which creates the summary of a C/C++ file,
//! `create_cpp_interface_section`, which applies the interface rules to a module, and
//! `read_cpp_module_docstring`, which reads the documentation at the start of a file.
//!
//! The interface of a C/C++ module is the set of declarations at namespace level that do
//! not have internal linkage. The header of a module declares them, so the header is the
//! primary file. The implementation files of a module are its companions, and they add
//! only their includes to the summary.

use ruff_text_size::{TextRange, TextSize};

use crate::cpp::imports::{IncludeScope, collect_cpp_includes};
use crate::cpp::layout::is_header_name;
use crate::cpp_syntax::{CppDeclaration, CppFile, CppKind};
use crate::docstrings::{Docstring, StringKind, create_summary};
use crate::index::{ModuleId, ProjectIndex};
use crate::poster_model::{
    CoverageState, Definition, DefinitionKind, EntryOrigin, InterfaceEntry, InterfaceSection,
};
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::summaries::{
    AllItem, AllItems, CInterface, DefinitionSummary, FileRole, FileSummary, TestModule,
};
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// Returns the documentation at the start of the file as a docstring.
///
/// The docstring has indentation 0, because the scanner removes the comment markers and
/// the common indentation.
pub fn read_cpp_module_docstring(source: &SourceFile) -> Option<Docstring<'_>> {
    let file = source.cpp()?;
    Some(Docstring {
        text: file.module_docs.as_deref()?,
        indentation: 0,
        line: file.module_docs_line,
        kind: StringKind::Raw,
    })
}

/// Returns the documentation above a declaration as a docstring.
fn read_declaration_docstring(declaration: &CppDeclaration) -> Option<Docstring<'_>> {
    Some(Docstring {
        text: declaration.docs.as_deref()?,
        indentation: 0,
        line: declaration.docs_line,
        kind: StringKind::Raw,
    })
}

/// Returns the declarations that form the interface of a file, in source order.
///
/// A name that has several declarations, such as the overloads of a function or a
/// declaration and its definition, appears once. The result contains the first
/// declaration with documentation, or the first declaration if none has documentation.
fn select_interface_declarations(file: &CppFile) -> Vec<&CppDeclaration> {
    let mut selected: Vec<&CppDeclaration> = Vec::new();
    for declaration in file
        .declarations
        .iter()
        .filter(|declaration| !declaration.private && declaration.owner.is_none())
    {
        match selected
            .iter_mut()
            .find(|existing| existing.name == declaration.name)
        {
            Some(existing) => {
                if existing.docs.is_none() && declaration.docs.is_some() {
                    *existing = declaration;
                }
            }
            None => selected.push(declaration),
        }
    }
    selected
}

/// Returns the word that the poster shows for a kind of declaration.
fn read_kind_label(kind: CppKind) -> &'static str {
    match kind {
        CppKind::Function => "function",
        CppKind::Type => "type",
        CppKind::Alias => "alias",
        CppKind::Variable => "variable",
        CppKind::Constant => "constant",
    }
}

/// Returns the name of the top-level package in a module path.
fn read_package(module_path: &str) -> &str {
    module_path.split('.').next().unwrap_or(module_path)
}

/// Creates the summary for a C/C++ file.
///
/// A source module has the interface names, the definitions and the includes. A
/// companion file has only its includes, because the header declares the interface. A
/// test file has the anchors of its demonstrations and its includes.
pub fn summarize_cpp_file(source: &SourceFile, role: FileRole<'_>) -> FileSummary {
    let Some(file) = source.cpp() else {
        return FileSummary {
            docstring_summary: None,
            all_items: AllItems::Undeclared,
            definitions: Vec::new(),
            imports: Vec::new(),
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        };
    };
    let is_header = is_header_name(source.path.rsplit('/').next().unwrap_or_default());
    let (package, module_path) = match role {
        FileRole::CppModule { module_path } | FileRole::CppCompanion { module_path } => {
            (read_package(module_path), Some(module_path))
        }
        FileRole::CppTests { package } | FileRole::SourceModule { package } => (package, None),
        FileRole::TestFile | FileRole::RustModule { .. } | FileRole::RustTests { .. } => ("", None),
    };
    let scope = IncludeScope {
        package,
        module_path,
    };
    let imports = collect_cpp_includes(&file.includes, &scope, is_header);
    match role {
        FileRole::CppModule { .. } => {
            let declarations = select_interface_declarations(file);
            FileSummary {
                docstring_summary: read_cpp_module_docstring(source)
                    .map(|docstring| create_summary(&docstring)),
                all_items: AllItems::Declared(
                    declarations
                        .iter()
                        .map(|declaration| AllItem {
                            name: declaration.name.clone(),
                            line: declaration.line,
                        })
                        .collect(),
                ),
                definitions: declarations
                    .iter()
                    .map(|declaration| DefinitionSummary {
                        name: declaration.name.clone(),
                        kind: declaration.kind.definition_kind(),
                        summary: read_declaration_docstring(declaration)
                            .map(|docstring| create_summary(&docstring)),
                        line: declaration.line,
                        method_names: Vec::new(),
                    })
                    .collect(),
                imports,
                extern_items: Vec::new(),
                c_interface: CInterface::Empty,
                tests: Vec::new(),
                extern_headers: Vec::new(),
                has_macro_items: !file.macro_calls.is_empty(),
                test_module: TestModule::Absent,
            }
        }
        FileRole::CppTests { .. } => FileSummary {
            docstring_summary: None,
            all_items: AllItems::Undeclared,
            definitions: Vec::new(),
            imports,
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: crate::cpp::demonstrations::collect_demonstration_anchors(file),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        },
        _ => FileSummary {
            docstring_summary: None,
            all_items: AllItems::Undeclared,
            definitions: Vec::new(),
            imports,
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        },
    }
}

/// Creates the interface section for a C/C++ module and reports `PMD002`.
///
/// The entries have no demonstrations and no coverage yet, because these depend on the
/// demonstrations section.
pub fn create_cpp_interface_section<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    sink: &mut ViolationSink<'a>,
) -> InterfaceSection<'a> {
    let file = ViolationFile::SourceModule { module };
    let declarations = source
        .cpp()
        .map(select_interface_declarations)
        .unwrap_or_default();
    let entries = index
        .module(module)
        .summary
        .all_items
        .items()
        .iter()
        .filter_map(|entry| {
            let name = entry.name.as_str();
            let declaration = declarations
                .iter()
                .find(|declaration| declaration.name == name)?;
            let docstring = read_declaration_docstring(declaration);
            if docstring.is_none() {
                sink.report(
                    Rule::MissingItemDocs,
                    file,
                    ViolationLocation::Line(declaration.line),
                    Some(name.into()),
                );
            }
            Some(InterfaceEntry {
                name,
                line: entry.line,
                origin: EntryOrigin::Definition(Definition {
                    kind: DefinitionKind::Source {
                        label: read_kind_label(declaration.kind),
                        text: &declaration.signature,
                    },
                    line: declaration.line,
                    docstring,
                    reexporting_packages: index.find_reexporting_packages(module, name),
                    demonstrations: Vec::new(),
                    coverage: CoverageState::NotMeasured,
                    full_range: TextRange::new(
                        TextSize::new(declaration.start),
                        TextSize::new(declaration.end),
                    ),
                }),
            })
        })
        .collect();
    InterfaceSection::Declared(entries)
}

#[cfg(test)]
mod tests {
    //! Tests for the interface and the summary of C/C++ files.

    use super::{create_cpp_interface_section, read_cpp_module_docstring, summarize_cpp_file};
    use crate::poster_model::{EntryOrigin, InterfaceEntry, InterfaceSection};
    use crate::project_testing::{DEMO_FILES, load_memory_project, render_markdown_poster};
    use crate::rules::Rule;
    use crate::settings::RuleLevels;
    use crate::summaries::{AllItems, DefinitionKindName, FileRole};
    use crate::violations::ViolationSink;

    /// A header with documented, undocumented, private and repeated declarations.
    const HEADER: &str = "/// Parses text.\n\n#include \"lexer.h\"\n#include <vector>\n\n/// Parses `text`.\nint parse(const char* text);\n\nint parse(int number);\n\nint scan(int x);\n\n/// Scans with a mode.\nint scan(int x, int mode);\n\nstatic int hidden(int x);\n\nnamespace detail {\nint internal_helper();\n}\n\nclass Parser {\npublic:\n    int run();\n};\n\nint Parser::run() { return 1; }\n\nconstexpr int kLimit = 3;\nusing Index = unsigned;\nint counter = 0;\n";

    /// Returns the project with the header `HEADER` and the files `extra`.
    fn load_project(extra: &[(&'static str, &'static str)]) -> crate::project::Project {
        let mut files = vec![
            ("presmod.toml", "[cpp]\npackage = \"demo\"\n"),
            ("src/parser.h", HEADER),
            ("src/lexer.h", "/// Lexes.\nint lex();\n"),
        ];
        files.extend_from_slice(extra);
        load_memory_project(&files)
    }

    /// The summary of a header lists each public name once, with its kind and the
    /// documentation, and the includes that the header contains.
    #[test]
    fn a_header_summary_lists_the_public_names() {
        let project = load_project(&[]);
        let module = project.index.find_module("demo.parser").unwrap();
        let summary = &project.index.module(module).summary;
        assert_eq!(summary.docstring_summary.as_deref(), Some("Parses text."));
        let names: Vec<(&str, DefinitionKindName, Option<&str>)> = summary
            .definitions
            .iter()
            .map(|definition| {
                (
                    definition.name.as_str(),
                    definition.kind,
                    definition.summary.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                (
                    "parse",
                    DefinitionKindName::Function,
                    Some("Parses `text`.")
                ),
                (
                    "scan",
                    DefinitionKindName::Function,
                    Some("Scans with a mode.")
                ),
                ("Parser", DefinitionKindName::Class, None),
                ("kLimit", DefinitionKindName::Attribute, None),
                ("Index", DefinitionKindName::Attribute, None),
                ("counter", DefinitionKindName::Attribute, None),
            ]
        );
        assert!(matches!(&summary.all_items, AllItems::Declared(declared) if declared.len() == 6));
        assert_eq!(summary.imports.len(), 1);
        assert!(summary.imports[0].used_by_interface);
    }

    /// The poster for a header reports each public name without documentation, and shows
    /// the label of each kind of declaration.
    #[test]
    fn the_interface_reports_undocumented_names() {
        let (markdown, violations) = render_markdown_poster(
            &[
                ("presmod.toml", "[cpp]\npackage = \"demo\"\n"),
                ("src/parser.h", HEADER),
                ("src/lexer.h", "/// Lexes.\nint lex();\n"),
            ],
            "demo.parser",
        );
        let undocumented: Vec<&str> = violations
            .iter()
            .filter(|(rule, _)| *rule == Rule::MissingItemDocs)
            .filter_map(|(_, subject)| subject.as_deref())
            .collect();
        assert_eq!(undocumented, ["Parser", "kLimit", "Index", "counter"]);
        assert!(markdown.contains("### `scan` {#scan}"), "{markdown}");
        assert!(!markdown.contains("hidden"));
        assert!(!markdown.contains("internal_helper"));
        assert!(markdown.contains("int scan(int x, int mode)"));
    }

    /// The function `create_cpp_interface_section` creates an entry for each public name,
    /// without demonstrations.
    #[test]
    fn the_interface_section_has_an_entry_for_each_public_name() {
        let project = load_project(&[]);
        let module = project.index.find_module("demo.parser").unwrap();
        let levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        let mut sink = ViolationSink::new(levels, levels);
        let section = create_cpp_interface_section(
            &project.index,
            module,
            project.module_source(module).unwrap(),
            &mut sink,
        );
        let is_plain_definition = |entry: &InterfaceEntry<'_>| {
            matches!(
                &entry.origin,
                EntryOrigin::Definition(definition) if definition.demonstrations.is_empty()
            )
        };
        assert!(matches!(
            &section,
            InterfaceSection::Declared(entries)
                if entries.len() == 6 && entries.iter().all(is_plain_definition)
        ));
    }

    /// The function `read_cpp_module_docstring` returns the comment at the start of a file,
    /// and `None` for a file without it or for a file that is not C/C++.
    #[test]
    fn the_module_docstring_is_the_comment_at_the_start() {
        let project = load_project(&[("src/plain.h", "int plain();\n")]);
        let docs = |path: &str| {
            let module = project.index.find_module(path).unwrap();
            read_cpp_module_docstring(project.module_source(module).unwrap())
                .map(|docstring| docstring.text.to_owned())
        };
        assert_eq!(docs("demo.parser").as_deref(), Some("Parses text."));
        assert_eq!(docs("demo.plain"), None);
        let python = load_memory_project(DEMO_FILES);
        let module = python.index.find_module("demo.tokens").unwrap();
        assert!(read_cpp_module_docstring(python.module_source(module).unwrap()).is_none());
    }

    /// The summary of a companion, a test file and another role has no definitions, and a
    /// file that is not C/C++ has an empty summary.
    #[test]
    fn the_summary_depends_on_the_role() {
        let project = load_project(&[(
            "src/parser.cc",
            "#include \"parser.h\"\n#include \"lexer.h\"\nint parse(int n) { return n; }\n",
        )]);
        let module = project.index.find_module("demo.parser").unwrap();
        let source = project.module_source(module).unwrap();
        let companion = summarize_cpp_file(
            project.companion_sources(module)[0],
            FileRole::CppCompanion {
                module_path: "demo.parser",
            },
        );
        assert!(companion.definitions.is_empty());
        assert_eq!(companion.imports.len(), 1);
        assert!(!companion.imports[0].used_by_interface);
        let tests = summarize_cpp_file(source, FileRole::CppTests { package: "demo" });
        assert!(tests.definitions.is_empty());
        assert_eq!(tests.imports.len(), 1);
        for role in [
            FileRole::TestFile,
            FileRole::SourceModule { package: "demo" },
            FileRole::RustModule {
                module_path: "demo.parser",
            },
            FileRole::RustTests {
                module_path: "demo.parser",
            },
        ] {
            let summary = summarize_cpp_file(source, role);
            assert!(summary.definitions.is_empty());
        }
        let python = load_memory_project(DEMO_FILES);
        let python_module = python.index.find_module("demo.tokens").unwrap();
        let empty = summarize_cpp_file(
            python.module_source(python_module).unwrap(),
            FileRole::TestFile,
        );
        assert!(empty.imports.is_empty() && empty.definitions.is_empty());
    }
}
