//! Contains `summarize_python_file`, which creates the `FileSummary` for a Python file,
//! and the pytest naming rules for test functions and test classes.
//!
//! The summary has the facts that the project index and the other posters need, so a
//! command that reads a cached summary does not parse the file.

use std::collections::HashSet;

use crate::docstrings::{create_summary, read_body_docstring};
use crate::imports::mark_interface_imports;
use crate::python::imports::{RelativeImportBase, collect_imports};
use crate::python::interface::{
    DefinitionStatement, collect_declaration_names, collect_definitions, read_all_names,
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
    let all_names = read_all_names(source);
    let definition_nodes = collect_definitions(statements);
    let definitions = definition_nodes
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
        })
        .collect();
    let base = match role {
        FileRole::SourceModule { package } => RelativeImportBase::Package(package),
        FileRole::TestFile => RelativeImportBase::TestFile,
    };
    let mut imports = collect_imports(source, base);
    let mut tests = Vec::new();
    match role {
        FileRole::SourceModule { .. } => {
            let declaration_names =
                collect_declaration_names(source, &definition_nodes, &all_names);
            let names: HashSet<&str> = all_names
                .names()
                .iter()
                .map(|entry| entry.name.as_str())
                .collect();
            mark_interface_imports(&mut imports, &names, &declaration_names);
        }
        FileRole::TestFile => {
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
        all_names,
        definitions,
        imports,
        tests,
    }
}
