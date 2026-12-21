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
        FileRole::TestFile | FileRole::RustModule { .. } | FileRole::RustTests { .. } => {
            RelativeImportBase::TestFile
        }
    };
    let mut imports = collect_imports(source, base);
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
        tests,
        has_macro_items: false,
    }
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
}
