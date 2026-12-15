//! Contains `FileSummary`, the facts about one file that the index and the other posters
//! need, and the types that it contains.
//!
//! The summaries do not contain syntax trees. The code in the `python` package creates
//! them from the syntax tree of a file, and the code after it reads only these types.

use serde::{Deserialize, Serialize};

use crate::imports::ImportSummary;

/// A name in `__all__`, with the line on which it is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllName {
    /// The name.
    pub name: String,
    /// The line, counted from 1.
    pub line: u32,
}

/// The `__all__` assignment in a module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AllNames {
    /// The module has no `__all__`.
    Undeclared,
    /// The `__all__` value is not a list or tuple with only string literals.
    NotLiteral { line: u32 },
    /// The names in `__all__` order.
    Declared(Vec<AllName>),
}

impl AllNames {
    /// Returns the names, which is an empty slice unless `__all__` is a literal.
    pub fn names(&self) -> &[AllName] {
        match self {
            AllNames::Declared(names) => names,
            _ => &[],
        }
    }

    /// Returns whether `__all__` contains `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.names().iter().any(|entry| entry.name == name)
    }
}

/// The kind of a module-level definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefinitionKindName {
    Class,
    Function,
    Attribute,
}

/// A module-level definition, as other posters need it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefinitionSummary {
    /// The defined name.
    pub name: String,
    /// The kind of definition.
    pub kind: DefinitionKindName,
    /// The first docstring paragraph, with collapsed whitespace.
    pub summary: Option<String>,
}

/// The facts about one file that the index and the other posters need.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSummary {
    /// The first paragraph of the module docstring, with collapsed whitespace.
    pub docstring_summary: Option<String>,
    /// The `__all__` assignment.
    pub all_names: AllNames,
    /// The module-level definitions.
    pub definitions: Vec<DefinitionSummary>,
    /// The names that the imports bind.
    pub imports: Vec<ImportSummary>,
    /// For a test file, the anchors for the test classes and test functions.
    pub tests: Vec<String>,
}

/// The role of a file in the project, which sets the base for relative imports.
#[derive(Clone, Copy)]
pub enum FileRole<'p> {
    /// A source module, with the dotted path of the package that contains it.
    SourceModule { package: &'p str },
    /// A test file.
    TestFile,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `AllNames::names` is empty unless `__all__` is a literal, and `contains` reads it.
    #[test]
    fn only_a_literal_all_has_names() {
        let declared = AllNames::Declared(vec![AllName {
            name: "run".to_owned(),
            line: 3,
        }]);
        assert_eq!(declared.names().len(), 1);
        assert!(declared.contains("run"));
        assert!(!declared.contains("stop"));
        assert!(AllNames::Undeclared.names().is_empty());
        assert!(AllNames::NotLiteral { line: 1 }.names().is_empty());
        assert!(!AllNames::NotLiteral { line: 1 }.contains("run"));
    }
}
