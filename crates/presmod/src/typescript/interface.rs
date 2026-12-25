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
