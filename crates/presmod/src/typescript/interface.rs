//! Contains `summarize_typescript_file`, which creates the summary of a file,
//! `create_typescript_interface_section`, which applies the interface rules to a module,
//! and `read_typescript_module_docstring`, which reads the documentation of a file.
//!
//! The interface of a module is the set of its exports, in the order of the export
//! statements. The overloads of a function are one entry.

use std::collections::{HashMap, HashSet};

use ruff_text_size::{TextRange, TextSize};

use crate::docstrings::{Docstring, StringKind, create_summary};
use crate::imports::mark_interface_imports;
use crate::index::{ModuleId, NameTarget, ProjectIndex};
use crate::js_syntax::{JsDeclaration, JsDocs, JsExport, JsExportSource, JsFile, JsKind};
use crate::poster_model::{
    CoverageState, Definition, DefinitionKind, EntryOrigin, InterfaceEntry, InterfaceSection,
    find_external_import,
};
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::summaries::{AllItem, AllItems, DefinitionSummary, FileRole, FileSummary};
use crate::typescript::demonstrations::collect_demonstration_anchors;
use crate::typescript::imports::collect_typescript_imports;
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// Returns a comment as a docstring.
pub(crate) fn create_docstring(docs: &JsDocs) -> Docstring<'_> {
    Docstring {
        text: &docs.text,
        indentation: 0,
        line: docs.line,
        kind: StringKind::Raw,
    }
}

/// Returns the documentation comment for the whole file as a docstring.
pub fn read_typescript_module_docstring(source: &SourceFile) -> Option<Docstring<'_>> {
    source
        .typescript()?
        .module_docs
        .as_ref()
        .map(create_docstring)
}

/// Returns the word that the poster shows for a kind of declaration.
fn read_kind_label(kind: JsKind) -> &'static str {
    match kind {
        JsKind::Function => "function",
        JsKind::Class => "class",
        JsKind::Interface => "interface",
        JsKind::TypeAlias => "type",
        JsKind::Enum => "enum",
        JsKind::Namespace => "namespace",
        JsKind::Variable => "variable",
    }
}

/// Returns the declaration that stands for `name`: the first one with documentation, or
/// the first one if none has documentation.
fn find_declaration<'f>(file: &'f JsFile, name: &str) -> Option<&'f JsDeclaration> {
    let mut declarations = file
        .declarations
        .iter()
        .filter(|declaration| declaration.name == name);
    let first = declarations.clone().next()?;
    Some(
        declarations
            .find(|declaration| declaration.docs.is_some())
            .unwrap_or(first),
    )
}

/// Returns the exports that have a name, without repeated names.
fn select_named_exports(file: &JsFile) -> Vec<&JsExport> {
    let mut seen = HashSet::new();
    file.exports
        .iter()
        .filter(|export| !matches!(export.source, JsExportSource::Star { .. }))
        .filter(|export| seen.insert(export.name.as_str()))
        .collect()
}

/// Returns one definition for each name that the file declares.
fn summarize_definitions(file: &JsFile) -> Vec<DefinitionSummary> {
    let mut seen = HashSet::new();
    file.declarations
        .iter()
        .filter(|declaration| seen.insert(declaration.name.as_str()))
        .filter_map(|first| find_declaration(file, &first.name))
        .map(|declaration| DefinitionSummary {
            name: declaration.name.clone(),
            kind: declaration.kind.definition_kind(),
            summary: declaration
                .docs
                .as_ref()
                .map(|docs| create_summary(&create_docstring(docs))),
            line: declaration.line,
        })
        .collect()
}

/// Creates the summary for a JavaScript/TypeScript file.
///
/// A source module has the exported names, the definitions and the imports. A test file
/// has the anchors of its demonstrations and its imports.
pub fn summarize_typescript_file(source: &SourceFile, role: FileRole<'_>) -> FileSummary {
    let Some(file) = source.typescript() else {
        return FileSummary::default();
    };
    match role {
        FileRole::TypeScriptModule(scope) => {
            let exports = select_named_exports(file);
            let definitions = summarize_definitions(file);
            let mut imports = collect_typescript_imports(file, &source.path, &scope);
            let names: HashSet<&str> = exports.iter().map(|export| export.name.as_str()).collect();
            let declared: std::collections::HashSet<String> = definitions
                .iter()
                .map(|definition| definition.name.clone())
                .collect();
            mark_interface_imports(&mut imports, &names, &declared);
            FileSummary {
                docstring_summary: read_typescript_module_docstring(source)
                    .map(|docstring| create_summary(&docstring)),
                all_items: AllItems::Declared(
                    exports
                        .iter()
                        .map(|export| AllItem {
                            name: export.name.clone(),
                            line: export.line,
                        })
                        .collect(),
                ),
                definitions,
                imports,
                default_export: file.default_export.clone(),
                ..FileSummary::default()
            }
        }
        FileRole::TypeScriptTests(scope) => FileSummary {
            imports: collect_typescript_imports(file, &source.path, &scope),
            tests: collect_demonstration_anchors(file),
            ..FileSummary::default()
        },
        FileRole::SourceModule { .. }
        | FileRole::TestFile
        | FileRole::RustModule { .. }
        | FileRole::RustTests { .. }
        | FileRole::CppModule { .. }
        | FileRole::CppCompanion { .. }
        | FileRole::CppTests { .. } => FileSummary::default(),
    }
}

/// Creates the interface section for a module and reports `PMD002` and `PMI003`.
///
/// The entries have no demonstrations and no coverage yet, because these depend on the
/// demonstrations section.
pub fn create_typescript_interface_section<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    sink: &mut ViolationSink<'a>,
) -> InterfaceSection<'a> {
    let file = ViolationFile::SourceModule { module };
    let Some(syntax) = source.typescript() else {
        return InterfaceSection::Declared(Vec::new());
    };
    let exports: HashMap<&str, &JsExport> = select_named_exports(syntax)
        .into_iter()
        .map(|export| (export.name.as_str(), export))
        .collect();
    let summary = &index.module(module).summary;
    let entries = summary
        .all_items
        .items()
        .iter()
        .filter_map(|entry| {
            let name = entry.name.as_str();
            let export = exports.get(name)?;
            // The name under which the file knows the exported object.
            let local = match &export.source {
                JsExportSource::Local { name: local } => local.as_str(),
                _ => name,
            };
            let origin = match find_declaration(syntax, local) {
                Some(declaration) if matches!(export.source, JsExportSource::Local { .. }) => {
                    let docstring = declaration.docs.as_ref().map(create_docstring);
                    if docstring.is_none() {
                        sink.report(
                            Rule::MissingItemDocs,
                            file,
                            ViolationLocation::Line(declaration.line),
                            Some(name.into()),
                        );
                    }
                    EntryOrigin::Definition(Definition {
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
                    })
                }
                _ => match index.resolve_import_binding(&summary.imports, local, 0) {
                    Some(NameTarget::Definition {
                        module: defining_module,
                        name: definition_name,
                    }) if defining_module != module => EntryOrigin::Reexport {
                        module: defining_module,
                        definition_name,
                    },
                    Some(NameTarget::Module(submodule)) => {
                        EntryOrigin::ModuleReexport { module: submodule }
                    }
                    _ => find_external_import(&summary.imports, local)
                        .unwrap_or(EntryOrigin::Unresolved),
                },
            };
            if origin == EntryOrigin::Unresolved {
                sink.report(
                    Rule::UnresolvedInterfaceItem,
                    file,
                    ViolationLocation::Line(entry.line),
                    Some(name.into()),
                );
            }
            Some(InterfaceEntry {
                name,
                line: entry.line,
                origin,
            })
        })
        .collect();
    for export in &syntax.exports {
        if matches!(export.source, JsExportSource::Star { .. }) {
            sink.report(
                Rule::GlobReexport,
                file,
                ViolationLocation::Line(export.line),
                None,
            );
        }
    }
    InterfaceSection::Declared(entries)
}

#[cfg(test)]
mod tests {
    //! Tests for the summary and the interface of JavaScript and TypeScript files.

    use super::{
        create_docstring, create_typescript_interface_section, read_typescript_module_docstring,
        summarize_typescript_file,
    };
    use crate::js_syntax::parse_js;
    use crate::language::Language;
    use crate::poster_model::{
        Definition, DefinitionKind, EntryOrigin, InterfaceEntry, InterfaceSection,
    };
    use crate::project::Project;
    use crate::project_testing::load_memory_project;
    use crate::rules::Rule;
    use crate::sources::SourceFile;
    use crate::summaries::{FileRole, SpecifierScope};
    use crate::violations::ViolationSink;

    /// The project file that selects TypeScript with the package `demo`.
    const PROJECT: (&str, &str) = ("presmod.toml", "[typescript]\npackage = \"demo\"\n");

    /// The scope of the package `demo` in the directory `src`.
    const SCOPE: SpecifierScope<'static> = SpecifierScope {
        package: "demo",
        package_root: "src",
    };

    /// Returns the entries of the interface of the module `module_path` and the rules that
    /// the interface reports.
    fn render_interface<'a>(
        project: &'a Project,
        module_path: &str,
    ) -> (Vec<InterfaceEntry<'a>>, Vec<Rule>) {
        let module = project.index.find_module(module_path).unwrap();
        let source = project.module_source(module).unwrap();
        let levels = project
            .settings
            .lint
            .levels_for(project.index.module_file(module))
            .unwrap();
        let mut sink = ViolationSink::new(levels, levels);
        let section =
            create_typescript_interface_section(&project.index, module, source, &mut sink);
        let rules = sink
            .violations
            .iter()
            .map(|violation| violation.rule)
            .collect();
        (list_declared(section), rules)
    }

    /// Returns the entries of a declared interface, or no entries for another interface.
    fn list_declared(section: InterfaceSection<'_>) -> Vec<InterfaceEntry<'_>> {
        match section {
            InterfaceSection::Declared(entries) => entries,
            _ => Vec::new(),
        }
    }

    /// An interface section without declared entries has no entries to list.
    #[test]
    fn an_undeclared_interface_has_no_entries() {
        assert!(list_declared(InterfaceSection::Undeclared).is_empty());
    }

    /// Returns the label that the poster shows for the source definition of an entry.
    fn read_label<'a>(origin: &EntryOrigin<'a>) -> &'a str {
        let mut label = "";
        if let EntryOrigin::Definition(Definition {
            kind: DefinitionKind::Source { label: found, .. },
            ..
        }) = origin
        {
            label = found;
        }
        label
    }

    /// A `/** */` comment at the start of a file is the documentation of the module.
    #[test]
    fn the_module_comment_is_the_module_docstring() {
        let source = SourceFile::parse(
            Language::TypeScript,
            "src/a.ts".to_owned(),
            "/** Adds numbers. */\n\nexport const add = 1;\n".to_owned(),
        );
        let docstring = read_typescript_module_docstring(&source).unwrap();
        assert_eq!(docstring.text, "Adds numbers.");
        assert_eq!(docstring.line, 1);
        let source = SourceFile::parse(
            Language::TypeScript,
            "src/a.ts".to_owned(),
            "export const add = 1;\n".to_owned(),
        );
        assert!(read_typescript_module_docstring(&source).is_none());
        let python = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "\"\"\"Adds.\"\"\"\n".to_owned(),
        );
        assert!(read_typescript_module_docstring(&python).is_none());
    }

    /// `create_docstring` keeps the text, the line and the indentation of a comment.
    #[test]
    fn a_comment_becomes_a_docstring_at_its_line() {
        let file = parse_js("src/a.ts", "\n/** Adds one. */\nexport const add = 1;\n");
        let docs = file.declarations[0].docs.as_ref().unwrap();
        let docstring = create_docstring(docs);
        assert_eq!(docstring.text, "Adds one.");
        assert_eq!(docstring.line, 2);
        assert_eq!(docstring.indentation, 0);
    }

    /// The summary of a source module has its exports, its definitions and its docstring.
    #[test]
    fn the_summary_of_a_module_has_its_exports_and_definitions() {
        let source = SourceFile::parse(
            Language::TypeScript,
            "src/a.ts".to_owned(),
            "/** Shapes. */\n\nimport { helper } from \"./helper\";\n\n/** Draws. */\nexport function draw() {}\n\nexport default draw;\n\nfunction hidden() {}\n"
                .to_owned(),
        );
        let summary = summarize_typescript_file(&source, FileRole::TypeScriptModule(SCOPE));
        assert_eq!(summary.docstring_summary.as_deref(), Some("Shapes."));
        let exports: Vec<&str> = summary
            .all_items
            .items()
            .iter()
            .map(|item| item.name.as_str())
            .collect();
        assert_eq!(exports, ["draw"]);
        let definitions: Vec<&str> = summary
            .definitions
            .iter()
            .map(|definition| definition.name.as_str())
            .collect();
        assert_eq!(definitions, ["draw", "hidden"]);
        assert_eq!(summary.default_export.as_deref(), Some("draw"));
        assert_eq!(summary.imports.len(), 1);
        assert!(summary.tests.is_empty());
    }

    /// The summary of a test file has its imports and the anchors of its demonstrations.
    #[test]
    fn the_summary_of_a_test_file_has_its_imports_and_anchors() {
        let source = SourceFile::parse(
            Language::TypeScript,
            "src/a.test.ts".to_owned(),
            "import { draw } from \"./a\";\n\ndescribe(\"drawing\", () => {\n    test(\"a circle\", () => {\n        draw();\n    });\n});\n"
                .to_owned(),
        );
        let summary = summarize_typescript_file(&source, FileRole::TypeScriptTests(SCOPE));
        assert_eq!(summary.imports.len(), 1);
        assert_eq!(summary.tests, ["drawing", "drawing.a-circle"]);
        assert!(summary.all_items.items().is_empty());
    }

    /// A summary with another role or another language is empty.
    #[test]
    fn a_summary_for_another_role_or_language_is_empty() {
        let source = SourceFile::parse(
            Language::TypeScript,
            "src/a.ts".to_owned(),
            "export const add = 1;\n".to_owned(),
        );
        let summary = summarize_typescript_file(&source, FileRole::TestFile);
        assert!(summary.all_items.items().is_empty());
        assert!(summary.definitions.is_empty());
        let python = SourceFile::parse(Language::Python, "a.py".to_owned(), "x = 1\n".to_owned());
        let summary = summarize_typescript_file(&python, FileRole::TypeScriptModule(SCOPE));
        assert!(summary.all_items.items().is_empty());
        assert!(summary.imports.is_empty());
    }

    /// Each kind of declaration has its own label in the interface.
    #[test]
    fn each_kind_of_declaration_has_its_label() {
        let project = load_memory_project(&[
            PROJECT,
            (
                "src/kinds.ts",
                "/** Makes a box. */\nexport function make() {}\n\n/** A box. */\nexport class Box {}\n\n/** A shape. */\nexport interface Shape {}\n\n/** A pair. */\nexport type Pair = [number, number];\n\n/** A color. */\nexport enum Color {}\n\n/** A space. */\nexport namespace Space {}\n\n/** The limit. */\nexport const LIMIT = 1;\n",
            ),
        ]);
        let (entries, rules) = render_interface(&project, "demo.kinds");
        let labels: Vec<(&str, &str)> = entries
            .iter()
            .map(|entry| (entry.name, read_label(&entry.origin)))
            .collect();
        assert_eq!(
            labels,
            [
                ("make", "function"),
                ("Box", "class"),
                ("Shape", "interface"),
                ("Pair", "type"),
                ("Color", "enum"),
                ("Space", "namespace"),
                ("LIMIT", "variable"),
            ]
        );
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// An exported declaration without a comment reports `PMD002`.
    #[test]
    fn an_undocumented_export_reports_missing_item_docs() {
        let project = load_memory_project(&[PROJECT, ("src/a.ts", "export function bare() {}\n")]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert_eq!(entries.len(), 1);
        assert!(matches!(
            &entries[0].origin,
            EntryOrigin::Definition(definition) if definition.docstring.is_none()
        ));
        assert_eq!(rules, [Rule::MissingItemDocs]);
    }

    /// An overloaded function has one entry, and the documentation of the first overload with a comment.
    #[test]
    fn an_overload_uses_the_first_declaration_with_a_comment() {
        let project = load_memory_project(&[
            PROJECT,
            (
                "src/a.ts",
                "export function parse(text: string): void;\n/** Parses text. */\nexport function parse(text: unknown) {}\n",
            ),
        ]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert_eq!(entries.len(), 1);
        assert!(matches!(
            &entries[0].origin,
            EntryOrigin::Definition(definition)
                if definition.docstring.as_ref().is_some_and(|docstring| docstring.text == "Parses text.")
        ));
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// An exported name with another local name uses the declaration of the local name.
    #[test]
    fn a_local_export_under_another_name_uses_the_declaration() {
        let project = load_memory_project(&[
            PROJECT,
            (
                "src/a.ts",
                "/** Adds. */\nfunction add() {}\n\nexport { add as plus };\n",
            ),
        ]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert_eq!(
            entries.iter().map(|entry| entry.name).collect::<Vec<_>>(),
            ["plus"]
        );
        assert_eq!(read_label(&entries[0].origin), "function");
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// An export of an imported definition in the project is a re-export of that definition.
    #[test]
    fn an_export_of_an_imported_definition_is_a_reexport() {
        let project = load_memory_project(&[
            PROJECT,
            (
                "src/helper.ts",
                "/** Helps. */\nexport function help() {}\n",
            ),
            (
                "src/a.ts",
                "import { help } from \"./helper\";\n\nexport { help };\n",
            ),
        ]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert!(matches!(
            &entries[0].origin,
            EntryOrigin::Reexport { module, definition_name }
                if project.index.module_path(*module) == "demo.helper" && *definition_name == "help"
        ));
        assert_eq!(read_label(&entries[0].origin), "");
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// A namespace export of a module in the project is a re-export of that module.
    #[test]
    fn a_namespace_export_of_a_module_is_a_module_reexport() {
        let project = load_memory_project(&[
            PROJECT,
            (
                "src/tokens.ts",
                "/** Splits. */\nexport function split() {}\n",
            ),
            ("src/a.ts", "export * as tokens from \"./tokens\";\n"),
        ]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert!(matches!(
            &entries[0].origin,
            EntryOrigin::ModuleReexport { module } if project.index.module_path(*module) == "demo.tokens"
        ));
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// An export of an imported name from a package outside the project is an external import.
    #[test]
    fn an_export_of_a_package_import_is_an_external_import() {
        let project = load_memory_project(&[
            PROJECT,
            (
                "src/a.ts",
                "import { thing } from \"external-lib\";\n\nexport { thing };\n",
            ),
        ]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert!(matches!(
            &entries[0].origin,
            EntryOrigin::ExternalImport { module, name: Some(name) }
                if *module == "external-lib" && *name == "thing"
        ));
        assert!(rules.is_empty(), "{rules:?}");
    }

    /// An export of a name that no declaration or import binds is unresolved.
    #[test]
    fn an_export_that_nothing_binds_is_unresolved() {
        let project = load_memory_project(&[PROJECT, ("src/a.ts", "export { missing };\n")]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert!(matches!(entries[0].origin, EntryOrigin::Unresolved));
        assert_eq!(rules, [Rule::UnresolvedInterfaceItem]);
    }

    /// A star export reports `PMI004` and adds no entry to the interface.
    #[test]
    fn a_star_export_reports_a_glob_reexport() {
        let project = load_memory_project(&[
            PROJECT,
            ("src/b.ts", "/** B. */\nexport function b() {}\n"),
            (
                "src/a.ts",
                "/** A. */\nexport * from \"./b\";\n\n/** Own. */\nexport function own() {}\n",
            ),
        ]);
        let (entries, rules) = render_interface(&project, "demo.a");
        assert_eq!(
            entries.iter().map(|entry| entry.name).collect::<Vec<_>>(),
            ["own"]
        );
        assert_eq!(rules, [Rule::GlobReexport]);
    }

    /// The interface of a source that is not TypeScript is empty.
    #[test]
    fn the_interface_of_a_python_source_is_empty() {
        let project = load_memory_project(&[PROJECT, ("src/a.ts", "export const add = 1;\n")]);
        let module = project.index.find_module("demo.a").unwrap();
        let python = SourceFile::parse(Language::Python, "a.py".to_owned(), "x = 1\n".to_owned());
        let levels = project
            .settings
            .lint
            .levels_for(project.index.module_file(module))
            .unwrap();
        let mut sink = ViolationSink::new(levels, levels);
        let section =
            create_typescript_interface_section(&project.index, module, &python, &mut sink);
        assert!(list_declared(section).is_empty());
        assert!(sink.violations.is_empty());
    }
}
