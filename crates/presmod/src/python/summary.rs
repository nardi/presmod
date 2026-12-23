//! Contains `summarize_python_file`, which creates the `FileSummary` for a Python file,
//! and the pytest naming rules for test functions and test classes.
//!
//! The summary has the facts that the project index and the other posters need, so a
//! command that reads a cached summary does not parse the file.

use std::collections::HashSet;

use crate::cython::CythonFile;
use crate::docstrings::{create_summary, read_body_docstring};
use crate::imports::{ImportBinding, ImportLocation, ImportSummary, mark_interface_imports};
use crate::python::imports::{RelativeImportBase, collect_imports, resolve_relative_module};
use crate::python::interface::{
    DefinitionStatement, collect_declaration_names, collect_definitions, read_all_items,
};
use crate::sources::SourceFile;
use crate::summaries::{DefinitionKindName, DefinitionSummary, FileRole, FileSummary};

/// Returns whether a function name is a test function name for pytest.
pub fn is_test_function_name(name: &str) -> bool {
    name.starts_with("test")
}

/// Returns whether a class name is a test class name for pytest.
pub fn is_test_class_name(name: &str) -> bool {
    name.starts_with("Test")
}

/// Creates the summary for a parsed Python file.
pub fn summarize_python_file(source: &SourceFile, role: FileRole<'_>) -> FileSummary {
    let statements = source.statements();
    let docstring_summary =
        read_body_docstring(source, statements).map(|docstring| create_summary(&docstring));
    let all_items = read_all_items(source);
    let mut definition_nodes = collect_definitions(statements);
    definition_nodes.retain(|definition| !source.is_in_cython_extern(definition.name_start()));
    let mut definitions: Vec<DefinitionSummary> = definition_nodes
        .iter()
        .map(|definition| DefinitionSummary {
            name: definition.name.to_owned(),
            kind: match definition.statement {
                DefinitionStatement::Class(_) => DefinitionKindName::Class,
                DefinitionStatement::Function(_) => DefinitionKindName::Function,
                DefinitionStatement::Attribute { .. } => DefinitionKindName::Attribute,
            },
            summary: definition
                .docstring(source)
                .map(|docstring| create_summary(&docstring)),
            line: source.line_number(definition.name_start()),
        })
        .collect();
    let base = match role {
        FileRole::SourceModule { package } => RelativeImportBase::Package(package),
        FileRole::TestFile | FileRole::RustModule { .. } | FileRole::RustTests { .. } => {
            RelativeImportBase::TestFile
        }
    };
    let mut imports = collect_imports(source, base);
    let mut extern_items = Vec::new();
    if let Some(cython) = &source.cython {
        // The recovered Python parse reads `from m cimport a, b` as `from m import
        // cimport, a, b`, so each import on the line of a `cimport` statement is removed
        // before the Cython imports are added.
        let cimport_lines: HashSet<u32> = cython.imports.iter().map(|import| import.line).collect();
        imports.retain(|import| !cimport_lines.contains(&import.line));
        imports.extend(cython_imports(cython, base));
        imports.sort_by_key(|import| import.line);
        extern_items = cython.extern_items.clone();
        for definition in &cython.definitions {
            if !definitions
                .iter()
                .any(|existing| existing.name == definition.name)
            {
                definitions.push(DefinitionSummary {
                    name: definition.name.clone(),
                    kind: definition.kind,
                    summary: definition.docstring.clone(),
                    line: definition.line,
                });
            }
        }
    }
    let mut tests = Vec::new();
    match role {
        FileRole::SourceModule { .. } => {
            let declaration_names =
                collect_declaration_names(source, &definition_nodes, &all_items);
            let names: HashSet<&str> = all_items
                .items()
                .iter()
                .map(|entry| entry.name.as_str())
                .collect();
            mark_interface_imports(&mut imports, &names, &declaration_names);
        }
        FileRole::TestFile | FileRole::RustModule { .. } | FileRole::RustTests { .. } => {
            for definition in &definition_nodes {
                match definition.statement {
                    DefinitionStatement::Function(_) if is_test_function_name(definition.name) => {
                        tests.push(definition.name.to_owned());
                    }
                    DefinitionStatement::Class(class) if is_test_class_name(definition.name) => {
                        tests.push(definition.name.to_owned());
                        for member in collect_definitions(&class.body) {
                            if matches!(member.statement, DefinitionStatement::Function(_))
                                && is_test_function_name(member.name)
                            {
                                tests.push(format!("{}.{}", definition.name, member.name));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    FileSummary {
        docstring_summary,
        all_items,
        definitions,
        imports,
        extern_items,
        tests,
        has_macro_items: false,
    }
}

/// Returns the `cimport` statements of a Cython file as import summaries.
fn cython_imports(cython: &CythonFile, base: RelativeImportBase<'_>) -> Vec<ImportSummary> {
    cython
        .imports
        .iter()
        .flat_map(|import| {
            if import.names.is_empty() {
                let (bound_name, bound_module) = match &import.alias {
                    Some(alias) => (alias.clone(), import.module.clone()),
                    None => {
                        let first = import
                            .module
                            .split('.')
                            .next()
                            .unwrap_or_default()
                            .to_owned();
                        (first.clone(), first)
                    }
                };
                vec![ImportSummary {
                    binding: ImportBinding::Module {
                        module: import.module.clone(),
                        bound_name,
                        bound_module,
                    },
                    location: ImportLocation::ModuleLevel,
                    used_by_interface: false,
                    line: import.line,
                }]
            } else {
                let leading_dots = import
                    .module
                    .bytes()
                    .take_while(|byte| *byte == b'.')
                    .count();
                let rest = &import.module[leading_dots..];
                let module = resolve_relative_module(
                    base,
                    leading_dots as u32,
                    (!rest.is_empty()).then_some(rest),
                );
                import
                    .names
                    .iter()
                    .map(|(name, bound_name)| {
                        let binding = if name == "*" {
                            ImportBinding::Star {
                                module: module.clone(),
                            }
                        } else {
                            ImportBinding::Name {
                                module: module.clone(),
                                name: name.clone(),
                                bound_name: bound_name.clone(),
                            }
                        };
                        ImportSummary {
                            binding,
                            location: ImportLocation::ModuleLevel,
                            used_by_interface: false,
                            line: import.line,
                        }
                    })
                    .collect()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! Shows which names count as tests and what the summary of a Python file contains.
    use super::{is_test_class_name, is_test_function_name, summarize_python_file};
    use crate::language::Language;
    use crate::sources::SourceFile;
    use crate::summaries::FileRole;

    /// Pytest collects functions that start with `test` and classes that start with `Test`.
    #[test]
    fn test_names_follow_the_pytest_rules() {
        assert!(is_test_function_name("test_tokens"));
        assert!(!is_test_function_name("helper"));
        assert!(is_test_class_name("TestTokens"));
        assert!(!is_test_class_name("Tokens"));
    }

    /// The summary lists the definitions, the imports and the first docstring paragraph.
    #[test]
    fn a_summary_lists_definitions_and_imports() {
        let source = SourceFile::parse(
            Language::Python,
            "demo.py".to_owned(),
            "\"\"\"Does a thing.\n\nMore.\"\"\"\nimport os\n__all__ = [\"run\"]\n\n\ndef run():\n    \"\"\"Runs.\"\"\"\n".to_owned(),
        );
        let summary = summarize_python_file(&source, FileRole::SourceModule { package: "demo" });
        assert_eq!(summary.docstring_summary.as_deref(), Some("Does a thing."));
        assert_eq!(summary.definitions.len(), 1);
        assert_eq!(summary.definitions[0].name, "run");
        assert!(summary.all_items.contains("run"));
        assert_eq!(summary.imports.len(), 1);
    }

    /// The summary of a test file lists the anchors of its tests.
    #[test]
    fn a_test_file_summary_lists_the_tests() {
        let source = SourceFile::parse(
            Language::Python,
            "test_demo.py".to_owned(),
            "def test_a():\n    pass\n\n\nclass TestB:\n    def test_c(self):\n        pass\n"
                .to_owned(),
        );
        let summary = summarize_python_file(&source, FileRole::TestFile);
        assert!(!summary.tests.is_empty());
    }

    /// A `cimport` with several names replaces the recovered Python imports on its line,
    /// and relative and star `from` cimports resolve like Python imports.
    #[test]
    fn cimports_replace_recovered_imports_and_resolve_relative_modules() {
        let source = SourceFile::parse(
            Language::Python,
            "use.pyx".to_owned(),
            concat!(
                "cimport a.b as c\n",
                "from demo._clock cimport Clock, read_clock\n",
                "from ._local cimport *\n",
                "from . cimport sub\n",
                "import sys\n",
            )
            .to_owned(),
        );
        let summary = summarize_python_file(&source, FileRole::SourceModule { package: "demo" });
        let bindings: Vec<&crate::imports::ImportBinding> = summary
            .imports
            .iter()
            .map(|import| &import.binding)
            .collect();
        assert_eq!(
            bindings,
            [
                &crate::imports::ImportBinding::Module {
                    module: "a.b".to_owned(),
                    bound_name: "c".to_owned(),
                    bound_module: "a.b".to_owned(),
                },
                &crate::imports::ImportBinding::Name {
                    module: "demo._clock".to_owned(),
                    name: "Clock".to_owned(),
                    bound_name: "Clock".to_owned(),
                },
                &crate::imports::ImportBinding::Name {
                    module: "demo._clock".to_owned(),
                    name: "read_clock".to_owned(),
                    bound_name: "read_clock".to_owned(),
                },
                &crate::imports::ImportBinding::Star {
                    module: "demo._local".to_owned(),
                },
                &crate::imports::ImportBinding::Name {
                    module: "demo".to_owned(),
                    name: "sub".to_owned(),
                    bound_name: "sub".to_owned(),
                },
                &crate::imports::ImportBinding::Module {
                    module: "sys".to_owned(),
                    bound_name: "sys".to_owned(),
                    bound_module: "sys".to_owned(),
                },
            ]
        );
    }
}
