//! Contains `FileSummary`, the facts about one file that the index and the other posters
//! need, and the types that it contains.
//!
//! The summaries do not depend on the language of the file. Each frontend creates them
//! from its own syntax tree, and the code after the frontends reads only these types.

use serde::{Deserialize, Serialize};

use crate::imports::{ImportSummary, ModuleFile};

/// A name in `__all__`, with the line on which it is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllItem {
    /// The name.
    pub name: String,
    /// The line, counted from 1.
    pub line: u32,
}

/// The `__all__` assignment in a module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AllItems {
    /// The module has no `__all__`.
    Undeclared,
    /// The `__all__` value is not a list or tuple with only string literals.
    NotLiteral { line: u32 },
    /// The items in `__all__` order.
    Declared(Vec<AllItem>),
}

impl AllItems {
    /// Returns the items, which is an empty slice unless `__all__` is a literal.
    pub fn items(&self) -> &[AllItem] {
        match self {
            AllItems::Declared(names) => names,
            _ => &[],
        }
    }

    /// Returns whether `__all__` contains `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.items().iter().any(|entry| entry.name == name)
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
    /// The defined item.
    pub name: String,
    /// The kind of definition.
    pub kind: DefinitionKindName,
    /// The first docstring paragraph, with collapsed whitespace.
    pub summary: Option<String>,
    /// The line of the definition, counted from 1.
    #[serde(default)]
    pub line: u32,
    /// The names of the methods of a Rust trait. It is empty for other definitions.
    #[serde(default)]
    pub method_names: Vec<String>,
}

/// An item that a `cdef extern` statement declares in a Cython file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternItem {
    /// The declared name in Cython.
    pub name: String,
    /// The header name in `cdef extern from`, or `None` when the statement names no
    /// header, as in `cdef extern from *`.
    pub header: Option<String>,
}

/// The header that a `cdef extern from` statement names, with the line of the statement.
///
/// The statement is the link from a Cython module to a C/C++ header, as `#include` is for
/// C/C++ and `cimport` is for Cython.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternHeader {
    /// The name between the quotes or the angle brackets.
    pub header: String,
    /// Whether the name is between angle brackets.
    pub angle: bool,
    /// Which file in the logical module contains the statement.
    pub file: ModuleFile,
    /// The line, counted from 1.
    pub line: u32,
}

/// The Cython C interface that a `.pxd` file declares for a module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CInterface {
    /// The module has no `.pxd` file, so it exports no C items.
    Empty,
    /// The `.pxd` file has a non-literal `__all__` or a star `cimport`, so `PMS002`
    /// skips `cimport` checks against the module.
    Unchecked,
    /// The item names in the C interface, in declaration order.
    Declared(Vec<String>),
}

/// The `tests` module with `#[cfg(test)]` in a Rust file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestModule {
    /// The file has no such module, or the file is not a Rust source module.
    Absent,
    /// The module has its body in the file.
    Inline,
    /// The file has the declaration `mod tests;`, and the body is in another file. The
    /// path is the value of the `#[path]` attribute, or `None` without the attribute.
    External { path: Option<String> },
}

/// The facts about one file that the index and the other posters need.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSummary {
    /// The first paragraph of the module docstring, with collapsed whitespace.
    pub docstring_summary: Option<String>,
    /// The `__all__` assignment.
    pub all_items: AllItems,
    /// The module-level definitions.
    pub definitions: Vec<DefinitionSummary>,
    /// The names that the imports bind.
    pub imports: Vec<ImportSummary>,
    /// The items that `cdef extern` statements declare in a Cython file.
    pub extern_items: Vec<ExternItem>,
    /// The Cython C interface from the `.pxd` file for the module.
    pub c_interface: CInterface,
    /// For a test file, the anchors for the test classes and test functions.
    pub tests: Vec<String>,
    /// Whether a Rust file has a macro at module level. A macro can define items that
    /// the summary does not list, so the checks for imported names skip such a module.
    #[serde(default)]
    pub has_macro_items: bool,
    /// The `tests` module in a Rust source module.
    ///
    /// The field has no `serde` default. A cached summary without the field therefore
    /// does not load, and `presmod` reads the file again.
    pub test_module: TestModule,
    /// The headers that `cdef extern from` statements name in a Cython file. The index does
    /// not resolve them, because the headers are modules of another language.
    pub extern_headers: Vec<ExternHeader>,
}

/// Merges the summary of a companion file, such as a `.pxd` or `.pyi` file, into the
/// summary of its source module.
///
/// The definitions, imports and extern items of the companion extend the module, and the
/// docstring and the `__all__` names of the companion fill the gaps of the module file. A
/// `.pxd` companion declares the exported API of a Cython module, so its declarations
/// satisfy `PMI001` when the module file has no `__all__`, and its `c_interface` becomes
/// the C interface of the module.
pub fn merge_companion_summary(
    module: &mut FileSummary,
    companion_path: &str,
    companion_index: usize,
    companion: FileSummary,
) {
    if module.docstring_summary.is_none() {
        module.docstring_summary = companion.docstring_summary;
    }
    if companion_path.ends_with(".pxd") {
        module.c_interface = companion.c_interface;
    }
    match (&module.all_items, &companion.all_items) {
        (AllItems::Undeclared, AllItems::Declared(_)) => {
            module.all_items = companion.all_items.clone();
        }
        (AllItems::Undeclared, _) if companion_path.ends_with(".pxd") => {
            module.all_items = AllItems::Declared(
                companion
                    .definitions
                    .iter()
                    .map(|definition| AllItem {
                        name: definition.name.clone(),
                        line: definition.line,
                    })
                    .collect(),
            );
        }
        _ => {}
    }
    for definition in companion.definitions {
        if !module
            .definitions
            .iter()
            .any(|existing| existing.name == definition.name)
        {
            module.definitions.push(definition);
        }
    }
    let file = ModuleFile::Companion(u16::try_from(companion_index).unwrap_or(u16::MAX));
    for mut import in companion.imports {
        import.file = file;
        module.imports.push(import);
    }
    module.extern_items.extend(companion.extern_items);
    for mut header in companion.extern_headers {
        header.file = file;
        module.extern_headers.push(header);
    }
}

/// The role of a file in the project, which sets the base for relative imports.
#[derive(Clone, Copy)]
pub enum FileRole<'p> {
    /// A source module, with the dotted path of the package that contains it.
    SourceModule { package: &'p str },
    /// A test file.
    TestFile,
    /// A Rust source module, with its dotted module path.
    RustModule { module_path: &'p str },
    /// The tests module in the file of a Rust source module, with the dotted module
    /// path of the source module.
    RustTests { module_path: &'p str },
    /// The primary file of a C/C++ module, with its dotted module path.
    CppModule { module_path: &'p str },
    /// A companion file of a C/C++ module, such as the implementation file of a header.
    /// It contributes its includes to the module, and no definitions.
    CppCompanion { module_path: &'p str },
    /// A C/C++ test file, with the name of the top-level package.
    CppTests { package: &'p str },
}

#[cfg(test)]
mod tests {
    //! Shows how the items in `__all__` are read.
    use super::{
        AllItem, AllItems, CInterface, DefinitionKindName, DefinitionSummary, ExternHeader,
        ExternItem, FileRole, FileSummary, TestModule, merge_companion_summary,
    };
    use crate::imports::{ImportBinding, ImportLocation, ImportSummary, ModuleFile};
    use crate::language::Language;

    /// A companion summary fills the docstring, the `__all__` items, the definitions, the
    /// imports, the extern items and the C interface for a module that does not declare them.
    #[test]
    fn a_companion_summary_fills_the_gaps_of_the_module() {
        let mut module = FileSummary {
            docstring_summary: None,
            all_items: AllItems::Undeclared,
            definitions: vec![DefinitionSummary {
                name: "run".to_owned(),
                kind: DefinitionKindName::Function,
                summary: Some("Runs.".to_owned()),
                line: 4,
                method_names: Vec::new(),
            }],
            imports: Vec::new(),
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        };
        let companion = FileSummary {
            docstring_summary: Some("Companion docs.".to_owned()),
            all_items: AllItems::Undeclared,
            definitions: vec![
                DefinitionSummary {
                    name: "run".to_owned(),
                    kind: DefinitionKindName::Function,
                    summary: None,
                    line: 1,
                    method_names: Vec::new(),
                },
                DefinitionSummary {
                    name: "Native".to_owned(),
                    kind: DefinitionKindName::Class,
                    summary: Some("A type.".to_owned()),
                    line: 2,
                    method_names: Vec::new(),
                },
            ],
            imports: vec![ImportSummary {
                binding: ImportBinding::Name {
                    module: "demo._clock".to_owned(),
                    name: "read_clock".to_owned(),
                    bound_name: "read_clock".to_owned(),
                },
                location: ImportLocation::ModuleLevel,
                used_by_interface: false,
                cimport: true,
                file: ModuleFile::Primary,
                line: 1,
            }],
            extern_items: vec![ExternItem {
                name: "read_clock".to_owned(),
                header: Some("clock.h".to_owned()),
            }],
            c_interface: CInterface::Declared(vec![
                "run".to_owned(),
                "Native".to_owned(),
                "read_clock".to_owned(),
            ]),
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        };
        merge_companion_summary(&mut module, "src/demo/_native.pxd", 0, companion);
        assert_eq!(module.docstring_summary.as_deref(), Some("Companion docs."));
        assert!(module.all_items.contains("Native"));
        assert!(module.all_items.contains("run"));
        assert!(!module.all_items.contains("read_clock"));
        assert_eq!(module.definitions.len(), 2);
        assert_eq!(module.definitions[0].summary.as_deref(), Some("Runs."));
        assert_eq!(module.imports.len(), 1);
        assert_eq!(module.imports[0].file, ModuleFile::Companion(0));
        assert_eq!(
            module.extern_items,
            [ExternItem {
                name: "read_clock".to_owned(),
                header: Some("clock.h".to_owned()),
            }]
        );
        assert_eq!(
            module.c_interface,
            CInterface::Declared(vec![
                "run".to_owned(),
                "Native".to_owned(),
                "read_clock".to_owned(),
            ])
        );
    }

    /// A companion with a declared `__all__` gives its names to a module without one, and a
    /// `.pyi` companion does not set the C interface.
    #[test]
    fn a_declared_companion_all_becomes_the_module_all() {
        let mut module = FileSummary {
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
        let companion = FileSummary {
            docstring_summary: None,
            all_items: AllItems::Declared(vec![AllItem {
                name: "run".to_owned(),
                line: 1,
            }]),
            definitions: Vec::new(),
            imports: Vec::new(),
            extern_items: Vec::new(),
            c_interface: CInterface::Declared(vec!["ignored".to_owned()]),
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        };
        merge_companion_summary(&mut module, "src/demo/_native.pyi", 0, companion);
        assert!(module.all_items.contains("run"));
        assert_eq!(module.c_interface, CInterface::Empty);
    }

    /// `AllItems::names` is empty unless `__all__` is a literal, and `contains` reads it.
    #[test]
    fn only_a_literal_all_has_names() {
        let declared = AllItems::Declared(vec![AllItem {
            name: "run".to_owned(),
            line: 3,
        }]);
        assert_eq!(declared.items().len(), 1);
        assert!(declared.contains("run"));
        assert!(!declared.contains("stop"));
        assert!(AllItems::Undeclared.items().is_empty());
        assert!(AllItems::NotLiteral { line: 1 }.items().is_empty());
        assert!(!AllItems::NotLiteral { line: 1 }.contains("run"));
    }

    /// A `FileSummary` for a Python source module lists the definitions with their kind and summary.
    #[test]
    fn a_python_module_summary_lists_definitions_by_kind() {
        let source = crate::sources::SourceFile::parse(
            Language::Python,
            "demo.py".to_owned(),
            concat!(
                "\"\"\"Does a thing.\"\"\"\n",
                "__all__ = [\"run\"]\n",
                "LIMIT = 3\n",
                "\n\n",
                "class Runner:\n    \"\"\"Runs.\"\"\"\n",
                "\n\n",
                "def run():\n    \"\"\"Starts.\"\"\"\n",
            )
            .to_owned(),
        );
        let summary: FileSummary = crate::python::summarize_python_file(
            &source,
            FileRole::SourceModule { package: "demo" },
        );
        assert_eq!(summary.docstring_summary.as_deref(), Some("Does a thing."));
        assert_eq!(
            summary.definitions,
            vec![
                DefinitionSummary {
                    name: "LIMIT".to_owned(),
                    kind: DefinitionKindName::Attribute,
                    summary: None,
                    line: 3,
                    method_names: Vec::new(),
                },
                DefinitionSummary {
                    name: "Runner".to_owned(),
                    kind: DefinitionKindName::Class,
                    summary: Some("Runs.".to_owned()),
                    line: 6,
                    method_names: Vec::new(),
                },
                DefinitionSummary {
                    name: "run".to_owned(),
                    kind: DefinitionKindName::Function,
                    summary: Some("Starts.".to_owned()),
                    line: 10,
                    method_names: Vec::new(),
                },
            ]
        );
    }

    /// The `FileRole` of a test file selects the anchors of the tests for the summary.
    #[test]
    fn the_role_of_a_test_file_selects_the_tests() {
        let text = "def test_a():\n    pass\n\n\ndef helper():\n    pass\n";
        let source = crate::sources::SourceFile::parse(
            Language::Python,
            "test_demo.py".to_owned(),
            text.to_owned(),
        );
        let test_summary = crate::python::summarize_python_file(&source, FileRole::TestFile);
        assert_eq!(test_summary.tests, ["test_a"]);
        let module_summary = crate::python::summarize_python_file(
            &source,
            FileRole::SourceModule { package: "demo" },
        );
        assert!(module_summary.tests.is_empty());
    }

    /// A `FileRole` for a Rust file selects the items or the tests module that the summary reads.
    #[test]
    fn the_role_of_a_rust_file_selects_the_items_or_the_tests() {
        let text = concat!(
            "//! Does a thing.\n\n",
            "/// Starts.\n",
            "pub fn run() {}\n\n",
            "/// A point.\n",
            "pub struct Point;\n\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    //! Shows.\n",
            "    /// Shows `run`.\n",
            "    #[test]\n",
            "    fn run_starts() {}\n",
            "}\n",
        );
        let source = crate::sources::SourceFile::parse(
            Language::Rust,
            "demo.rs".to_owned(),
            text.to_owned(),
        );
        let module_summary = crate::rust::summarize_rust_file(
            &source,
            FileRole::RustModule {
                module_path: "demo",
            },
        );
        let kinds: Vec<DefinitionKindName> = module_summary
            .definitions
            .iter()
            // The `tests` module is also a definition, and the assertion skips it.
            .filter(|definition| definition.name != "tests")
            .map(|definition| definition.kind)
            .collect();
        assert_eq!(
            kinds,
            [DefinitionKindName::Function, DefinitionKindName::Class]
        );
        assert!(module_summary.tests.is_empty());
        let tests_summary = crate::rust::summarize_rust_file(
            &source,
            FileRole::RustTests {
                module_path: "demo",
            },
        );
        assert_eq!(tests_summary.tests, ["run_starts"]);
        assert!(tests_summary.definitions.is_empty());
    }

    /// The function `merge_companion_summary` adds the extern headers of a `.pxd` companion
    /// to the headers of the module.
    #[test]
    fn a_companion_adds_its_extern_headers() {
        let header = |name: &str, file: ModuleFile| ExternHeader {
            header: name.to_owned(),
            angle: false,
            file,
            line: 1,
        };
        let create = |headers: Vec<ExternHeader>| FileSummary {
            docstring_summary: None,
            all_items: AllItems::Undeclared,
            definitions: Vec::new(),
            imports: Vec::new(),
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: Vec::new(),
            extern_headers: headers,
            has_macro_items: false,
            test_module: TestModule::Absent,
        };
        let mut module = create(vec![header("a.h", ModuleFile::Primary)]);
        merge_companion_summary(
            &mut module,
            "src/demo/_native.pxd",
            0,
            create(vec![header("b.h", ModuleFile::Primary)]),
        );
        assert_eq!(
            module.extern_headers,
            [
                header("a.h", ModuleFile::Primary),
                header("b.h", ModuleFile::Companion(0)),
            ]
        );
    }
}
