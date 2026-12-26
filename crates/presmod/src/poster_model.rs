//! Contains the poster types, which borrow from the parsed files and the project index.
//!
//! A poster contains the content of each section, but no rendered text. The renderers in
//! `markdown.rs` and `html.rs` write the text from these types, so the types contain the
//! decisions that both renderers share: which sections a poster has, which demonstrations
//! refer to an entry, and which rule violation explains a missing part. The frontends
//! create the sections, and `posters.rs` combines them.

use std::borrow::Cow;

use ruff_python_ast::Stmt;
use ruff_text_size::TextRange;

use crate::docstrings::Docstring;
use crate::imports::{ImportBinding, ImportSummary};
use crate::index::{ContentsEntry, ModuleId};
use crate::rules::{Rule, RuleLevel};
use crate::settings::RuleLevels;
use crate::sources::SourceFile;
use crate::summaries::ExternItem;
use crate::titles::Title;

/// Source text with the indentation that the renderer removes from each line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IndentedCode<'a> {
    /// The source text, from the start of its first line.
    pub text: &'a str,
    /// The number of columns that the renderer removes from each line.
    pub indentation: u16,
}

/// A function signature as slices of the source.
#[derive(Clone, Debug, PartialEq)]
pub struct Signature<'a> {
    /// Whether the function is a coroutine function, defined with `async def`.
    pub is_async: bool,
    /// The function name.
    pub name: &'a str,
    /// The source text for the type parameters, with the brackets, if the function has them.
    pub type_parameters: Option<&'a str>,
    /// The parameters, with the markers for positional-only and keyword-only parameters.
    pub parameters: Vec<SignatureParameter<'a>>,
    /// The source text for the return annotation, if the function has one.
    pub return_annotation: Option<&'a str>,
}

/// A part of a parameter list in a signature.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SignatureParameter<'a> {
    /// A parameter, with its annotation and default value, as in `text: str = ""`.
    Parameter(&'a str),
    /// The variadic positional parameter, as in `*args`. The text can start with the star.
    VariadicPositional(&'a str),
    /// The variadic keyword parameter, as in `**kwargs`. The text can start with the stars.
    VariadicKeyword(&'a str),
    /// The `/` marker after the positional-only parameters.
    PositionalOnlyMarker,
    /// The `*` marker before the keyword-only parameters.
    KeywordOnlyMarker,
}

/// The kind of a defined item, with the content that depends on it.
#[derive(Clone, Debug, PartialEq)]
pub enum DefinitionKind<'a> {
    /// A class.
    Class {
        /// The class name.
        name: &'a str,
        /// The source text for the type parameters, with the brackets, if the class has them.
        type_parameters: Option<&'a str>,
        /// The source text for the base classes and keywords, without the parentheses.
        bases: Option<&'a str>,
    },
    /// A function.
    Function {
        /// The signature for the function definition.
        signature: Signature<'a>,
        /// The signatures for the `@overload` definitions before it. The poster shows
        /// these in place of `signature` when the list is not empty.
        overloads: Vec<Signature<'a>>,
    },
    /// An attribute.
    Attribute {
        /// The source text for the annotation, if the attribute has one.
        annotation: Option<&'a str>,
    },
    /// An item in a language other than Python, as a label and a slice of the source.
    Source {
        /// The keyword that introduces the item, such as `fn` or `struct`.
        label: &'a str,
        /// The declaration, as the source text from the visibility to the end of the
        /// signature or of the item.
        text: &'a str,
    },
    /// A type alias from a `type` statement.
    TypeAlias {
        /// The source text for the type parameters, with the brackets, if the alias has them.
        type_parameters: Option<&'a str>,
        /// The source text for the aliased type.
        value: &'a str,
    },
}

/// The share of lines in a definition that the module's own tests execute.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CoverageState {
    /// `presmod` received no coverage report.
    NotMeasured,
    /// The definition has no lines that coverage.py measures.
    NoStatements,
    /// The share of lines that the module's own tests execute, in percent.
    Measured(u8),
}

/// A class, function or attribute that the module defines.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition<'a> {
    /// The kind of definition, with the content that depends on it.
    pub kind: DefinitionKind<'a>,
    /// The line of the definition, counted from 1.
    pub line: u32,
    /// The docstring, if the definition has one.
    pub docstring: Option<Docstring<'a>>,
    /// The packages whose `__all__` re-exports the item, with the name of the item in each package.
    pub reexporting_packages: Vec<(ModuleId, &'a str)>,
    /// The demonstrations that refer to the item, as indexes in the demonstration order.
    pub demonstrations: Vec<u16>,
    /// The share of lines that the module's own tests execute.
    pub coverage: CoverageState,
    /// The range from the first decorator to the end of the definition.
    pub full_range: TextRange,
}

/// Where an item in `__all__` comes from, with the content that the entry shows.
#[derive(Clone, Debug, PartialEq)]
pub enum EntryOrigin<'a> {
    /// The module defines the item.
    Definition(Definition<'a>),
    /// The module imports the item from another source module in the project.
    Reexport {
        module: ModuleId,
        definition_name: &'a str,
    },
    /// The name is a module in the project, which the module imports or contains.
    ModuleReexport { module: ModuleId },
    /// The module imports the item, and the import does not resolve to a definition in
    /// the project. The path is the imported module, and the name of the item if the import has one.
    ExternalImport {
        module: &'a str,
        name: Option<&'a str>,
    },
    /// The module declares the item in a Cython `cdef extern` block. `header` is the
    /// header name in `cdef extern from`, or `None` when the statement names no header.
    Extern { header: Option<&'a str> },
    /// The module does not define or import the item.
    Unresolved,
}

/// A name in `__all__`, as it appears in the public interface section.
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceEntry<'a> {
    /// The name as it is written in `__all__`.
    pub name: &'a str,
    /// The line of the item in `__all__`.
    pub line: u32,
    /// Where the item comes from, with the content that the entry shows.
    pub origin: EntryOrigin<'a>,
}

/// The public interface section, which depends on the `__all__` assignment in the module.
#[derive(Clone, Debug, PartialEq)]
pub enum InterfaceSection<'a> {
    /// The module has no `__all__`.
    Undeclared,
    /// The `__all__` value is not a list or tuple with only string literals.
    NotLiteral { line: u32 },
    /// The entries in `__all__` order.
    Declared(Vec<InterfaceEntry<'a>>),
}

/// A test function, as it appears in the demonstrations section.
#[derive(Clone, Debug, PartialEq)]
pub struct Demonstration<'a> {
    /// The anchor, which is the test function name, after the class name for a method.
    pub anchor: DemonstrationAnchor<'a>,
    /// The line of the `def` statement in the test file.
    pub line: u32,
    /// The demonstration title.
    pub title: Title<'a>,
    /// The docstring paragraphs that are not the title.
    pub description: Option<Docstring<'a>>,
    /// The function body without the docstring, or `None` if the body is only the docstring.
    /// For a test function in a `proptest!` call, this is the function without its
    /// attributes, because the body uses names that the strategies in the header define.
    pub body: Option<IndentedCode<'a>>,
    /// The statements in the body without the docstring. The list is empty for a
    /// Rust test function.
    pub statements: &'a [Stmt],
    /// The identifiers in the body of a Rust test function, which includes the tokens in
    /// macro calls. For a test function in a `proptest!` call, it also includes the
    /// tokens in the arguments. The list is empty for a Python test function.
    pub identifiers: Vec<String>,
}

/// Returns the name of an anchor, with `-` in place of each character that is not an ASCII
/// letter, a digit, `_`, `-` or `.`.
///
/// A Python or Rust name is unchanged. The name of a C/C++ test case is a string, so it can
/// contain spaces and punctuation that a link cannot contain.
pub fn format_anchor_name(name: &str) -> Cow<'_, str> {
    if name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
    {
        return Cow::Borrowed(name);
    }
    Cow::Owned(
        name.chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || "_-.".contains(character) {
                    character
                } else {
                    '-'
                }
            })
            .collect(),
    )
}

/// The anchor for a demonstration, which is unique on its poster.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DemonstrationAnchor<'a> {
    /// The test class name, for a test function in a class.
    pub class_name: Option<&'a str>,
    /// The test function name.
    pub function_name: &'a str,
}

/// The heading of a chapter.
#[derive(Clone, Debug, PartialEq)]
pub enum ChapterHeading<'a> {
    /// Test functions outside a class, which have no heading.
    Untitled,
    /// A test class.
    TestClass {
        /// The class name, which is also the anchor.
        name: &'a str,
        /// The line of the `class` statement in the test file.
        line: u32,
        /// The chapter title.
        title: Title<'a>,
        /// The docstring paragraphs that are not the title.
        introduction: Option<Docstring<'a>>,
    },
}

/// An item in a chapter, in source order.
#[derive(Clone, Debug, PartialEq)]
pub enum ChapterItem<'a> {
    /// Code that is not a test function.
    Code(IndentedCode<'a>),
    /// A test function.
    Demonstration(Demonstration<'a>),
}

/// A test class, or a group of consecutive test functions outside a class.
#[derive(Clone, Debug, PartialEq)]
pub struct Chapter<'a> {
    /// The heading.
    pub heading: ChapterHeading<'a>,
    /// The code and the demonstrations in source order.
    pub items: Vec<ChapterItem<'a>>,
}

impl<'a> Chapter<'a> {
    /// Returns the demonstrations in the chapter.
    pub fn demonstrations(&self) -> impl Iterator<Item = &Demonstration<'a>> {
        self.items.iter().filter_map(|item| match item {
            ChapterItem::Demonstration(demonstration) => Some(demonstration),
            ChapterItem::Code(_) => None,
        })
    }
}

/// An item in the test file, in source order.
#[derive(Clone, Debug, PartialEq)]
pub enum TestFileItem<'a> {
    /// Module-level code that is not a test.
    Code(IndentedCode<'a>),
    /// A chapter.
    Chapter(Chapter<'a>),
}

/// The numbering of the demonstrations, which depends on the number of chapters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Numbering {
    /// No chapter or one chapter, with the numbers 1, 2, 3.
    SingleChapter,
    /// Two or more chapters, with the numbers 1.1, 1.2, 2.1.
    MultipleChapters,
}

/// The demonstrations section, which depends on the test file.
#[derive(Clone, Debug, PartialEq)]
pub enum DemonstrationsSection<'a> {
    /// The module has no defined item in its interface and no test module.
    NotNeeded,
    /// The module has a defined item in its interface and no test module. The path is the
    /// expected path of the test file, or `None` when the test module is part of the
    /// source file.
    MissingTestModule { expected_path: Option<&'a str> },
    /// The Rust module declares its `tests` module with `mod tests;`, so the tests are in
    /// another file.
    ExternalTestModule,
    /// The test file name is the same for this module and the other modules.
    SharedTestFile { others: &'a [ModuleId] },
    /// The test file exists and contains no tests. A Rust `tests` module without tests has
    /// this variant only when it also has no docs and no code.
    NoTests,
    /// The test file for the module.
    TestFile {
        /// The test file docstring.
        introduction: Option<Docstring<'a>>,
        /// The numbering of the demonstrations.
        numbering: Numbering,
        /// The code and the chapters in source order.
        items: Vec<TestFileItem<'a>>,
        /// The statements in the code blocks of a Python test file, without the imports
        /// and the tests. The list is empty for a Rust file.
        setup_statements: Vec<&'a Stmt>,
        /// The identifiers in the code blocks of a Rust `tests` module, without the `use`
        /// items and the tests. The list is empty for a Python file.
        setup_identifiers: Vec<String>,
    },
}

/// The places on a poster where a defined item is used.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemUse {
    /// The demonstrations that use the item, as indexes in the demonstration order.
    pub demonstrations: Vec<u16>,
    /// Whether a code block between the demonstrations uses the item.
    pub in_setup_code: bool,
}

impl<'a> DemonstrationsSection<'a> {
    /// Returns the chapters in source order.
    pub fn chapters(&self) -> impl Iterator<Item = &Chapter<'a>> {
        let items: &[TestFileItem<'a>] = match self {
            DemonstrationsSection::TestFile { items, .. } => items,
            _ => &[],
        };
        items.iter().filter_map(|item| match item {
            TestFileItem::Chapter(chapter) => Some(chapter),
            TestFileItem::Code(_) => None,
        })
    }

    /// Returns the demonstrations in source order.
    pub fn demonstrations(&self) -> impl Iterator<Item = &Demonstration<'a>> {
        self.chapters().flat_map(Chapter::demonstrations)
    }

    /// Returns the numbering, which is `Numbering::SingleChapter` without demonstrations.
    pub fn numbering(&self) -> Numbering {
        let has_multiple_chapters = matches!(
            self,
            DemonstrationsSection::TestFile {
                numbering: Numbering::MultipleChapters,
                ..
            }
        );
        if has_multiple_chapters {
            Numbering::MultipleChapters
        } else {
            Numbering::SingleChapter
        }
    }
}

/// The kind of poster, which sets whether it has a table of contents.
#[derive(Clone, Debug, PartialEq)]
pub enum PosterKind<'a> {
    /// A module that is not an `__init__.py` file.
    Module,
    /// An `__init__.py` file, with the table of contents along the storyline.
    Package {
        table_of_contents: &'a [ContentsEntry],
    },
}

/// The test file on a poster, with its index in the project layout.
#[derive(Clone, Copy)]
pub struct PosterTestFile<'a> {
    /// The index of the test file in the project layout.
    pub index: usize,
    /// The parsed test file.
    pub source: &'a SourceFile,
}

/// The poster for a source module.
pub struct Poster<'a> {
    /// The module.
    pub module: ModuleId,
    /// The rule levels for the source module, which set whether a note appears.
    pub module_levels: RuleLevels,
    /// The parsed source module.
    pub source: &'a SourceFile,
    /// The test file, if the module has one of its own.
    pub test_file: Option<PosterTestFile<'a>>,
    /// The kind of poster.
    pub kind: PosterKind<'a>,
    /// The module docstring, if the module has one.
    pub overview: Option<Docstring<'a>>,
    /// The public interface section.
    pub interface: InterfaceSection<'a>,
    /// The demonstrations section.
    pub demonstrations: DemonstrationsSection<'a>,
}

impl Poster<'_> {
    /// Returns whether the poster shows a note for a rule violation in the source module.
    pub fn shows_note(&self, rule: Rule) -> bool {
        self.module_levels.level(rule) != RuleLevel::Off
    }
}

/// Returns the origin of an imported name that does not resolve to a definition in the
/// project, or `None` if no import binds the name.
pub fn find_external_import<'a>(
    imports: &'a [ImportSummary],
    name: &'a str,
) -> Option<EntryOrigin<'a>> {
    for import in imports.iter().rev() {
        match &import.binding {
            ImportBinding::Module {
                bound_name,
                bound_module,
                ..
            } if bound_name == name => {
                return Some(EntryOrigin::ExternalImport {
                    module: bound_module,
                    name: None,
                });
            }
            ImportBinding::Name {
                module,
                name: imported,
                bound_name,
            } if bound_name == name => {
                return Some(EntryOrigin::ExternalImport {
                    module,
                    name: Some(imported),
                });
            }
            _ => {}
        }
    }
    imports.iter().find_map(|import| match &import.binding {
        ImportBinding::Star { module } => Some(EntryOrigin::ExternalImport {
            module,
            name: Some(name),
        }),
        _ => None,
    })
}

/// Returns the origin of an item that a Cython `cdef extern` statement declares, or
/// `None` if no such statement declares `name`.
pub fn find_extern_item<'a>(items: &'a [ExternItem], name: &str) -> Option<EntryOrigin<'a>> {
    items
        .iter()
        .rfind(|item| item.name == name)
        .map(|item| EntryOrigin::Extern {
            header: item.header.as_deref(),
        })
}

#[cfg(test)]
mod tests {
    //! Shows the parts of the posters for Python and Rust modules and the origin of an imported name.
    use super::{
        Chapter, ChapterHeading, ChapterItem, CoverageState, Definition, DefinitionKind,
        Demonstration, DemonstrationAnchor, DemonstrationsSection, EntryOrigin, IndentedCode,
        InterfaceEntry, InterfaceSection, ItemUse, Numbering, Poster, PosterKind, PosterTestFile,
        Signature, SignatureParameter, TestFileItem, find_extern_item, find_external_import,
        format_anchor_name,
    };
    use crate::imports::ImportBinding;
    use crate::imports::ImportSummary;
    use crate::rules::Rule;
    use crate::rules::RuleLevel;
    use crate::settings::RuleLevels;
    use crate::summaries::ExternItem;
    use crate::titles::Title;
    use std::collections::HashMap;

    use crate::coverage::CoverageReport;
    use crate::frontend::find_demonstrated_items;
    use crate::imports::ImportLocation;
    use crate::posters::{PosterInputs, create_poster};
    use crate::project::Project;
    use crate::project_testing::{DEMO_FILES, load_memory_project};
    use crate::violations::ViolationSink;

    /// A Python module with each kind of definition.
    const SHAPES_SOURCE: &str = concat!(
        "\"\"\"Contains shapes.\"\"\"\n\n",
        "__all__ = [\"LIMIT\", \"Shape\", \"area\", \"Number\"]\n\n",
        "LIMIT: int = 10\n\n",
        "type Number = int | float\n\n\n",
        "class Shape[T](Base, metaclass=Meta):\n",
        "    \"\"\"A shape.\"\"\"\n\n\n",
        "def area(shape, /, scale: float = 1.0, *args, flag, **options) -> float:\n",
        "    \"\"\"Returns the area.\"\"\"\n",
    );

    /// A test file with a loose test function, a test class and code between them.
    const SHAPES_TESTS: &str = concat!(
        "\"\"\"Demonstrations for shapes.\"\"\"\n\n",
        "from demo.shapes import LIMIT, Shape, area\n\n",
        "SIDE = LIMIT\n\n\n",
        "def test_a_function_outside_a_class():\n",
        "    \"\"\"A square has an area.\"\"\"\n",
        "    assert area(SIDE) == 100\n\n\n",
        "class TestShape:\n",
        "    \"\"\"Shape objects.\n\n    More text.\"\"\"\n\n",
        "    def make_shape(self):\n",
        "        return Shape()\n\n",
        "    def test_a_shape_exists(self):\n",
        "        \"\"\"A shape exists.\"\"\"\n",
        "        assert Shape\n",
    );

    /// A Rust crate with a struct, a function and a `tests` module with a helper.
    const COUNTER_SOURCE: &str = concat!(
        "//! Contains a counter.\n\n",
        "/// Counts things.\n",
        "pub struct Counter {\n    pub count: u32,\n}\n\n",
        "/// Returns a new counter.\n",
        "pub fn start() -> Counter {\n    Counter { count: 0 }\n}\n\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    //! Shows the counter.\n\n",
        "    const LIMIT: u32 = 3;\n\n",
        "    /// A new counter has the count zero.\n",
        "    #[test]\n",
        "    fn a_new_counter_is_zero() {\n",
        "        assert_eq!(start().count, 0);\n",
        "    }\n",
        "}\n",
    );

    /// Returns the project with the shapes module and its test file.
    fn load_shapes_project(extra_files: &[(&'static str, &'static str)]) -> Project {
        let mut files = DEMO_FILES.to_vec();
        files.push(("src/demo/shapes.py", SHAPES_SOURCE));
        files.push(("tests/test_shapes.py", SHAPES_TESTS));
        files.extend_from_slice(extra_files);
        load_memory_project(&files)
    }

    /// Returns the poster for the module `module_path`.
    fn create_demo_poster<'a>(
        project: &'a Project,
        module_path: &str,
        coverage: Option<&'a CoverageReport>,
    ) -> Poster<'a> {
        let module = project.index.find_module(module_path).unwrap();
        let test_source = project
            .index
            .test_file(module)
            .and_then(|test_file| project.test_source(test_file));
        let inputs = PosterInputs {
            index: &project.index,
            project_root: &project.settings.project_root,
            module,
            source: project.module_source(module).unwrap(),
            test_source,
            coverage,
        };
        let levels = project
            .settings
            .lint
            .levels_for(project.index.module_file(module))
            .unwrap();
        let mut sink = ViolationSink::new(levels, levels);
        create_poster(&inputs, &mut sink)
    }

    /// Returns the entries in the interface of a poster, which are empty unless `__all__` is a literal.
    fn list_entries<'a, 'p>(poster: &'a Poster<'p>) -> &'a [InterfaceEntry<'p>] {
        match &poster.interface {
            InterfaceSection::Declared(entries) => entries,
            _ => &[],
        }
    }

    /// Returns the definitions in the interface of a poster, in the order of the entries.
    fn list_definitions<'a, 'p>(poster: &'a Poster<'p>) -> Vec<&'a Definition<'p>> {
        list_entries(poster)
            .iter()
            .filter_map(|entry| match &entry.origin {
                EntryOrigin::Definition(definition) => Some(definition),
                _ => None,
            })
            .collect()
    }

    fn name_import(module: &str, name: &str, bound_name: &str) -> ImportSummary {
        ImportSummary {
            binding: ImportBinding::Name {
                module: module.to_owned(),
                name: name.to_owned(),
                bound_name: bound_name.to_owned(),
            },
            line: 1,
            location: ImportLocation::ModuleLevel,
            used_by_interface: false,
            cimport: false,
            file: crate::imports::ModuleFile::Primary,
        }
    }

    /// An imported or `cdef extern` name has an external origin, and the last declaration
    /// of a name wins.
    #[test]
    fn the_last_import_of_a_name_is_its_origin() {
        let imports = vec![name_import("a", "x", "x"), name_import("b", "x", "x")];
        assert_eq!(
            find_external_import(&imports, "x"),
            Some(EntryOrigin::ExternalImport {
                module: "b",
                name: Some("x"),
            })
        );
        assert_eq!(find_external_import(&imports, "y"), None);
        let externs = vec![
            ExternItem {
                name: "read_clock".to_owned(),
                header: None,
            },
            ExternItem {
                name: "read_clock".to_owned(),
                header: Some("clock.h".to_owned()),
            },
        ];
        assert_eq!(
            find_extern_item(&externs, "read_clock"),
            Some(EntryOrigin::Extern {
                header: Some("clock.h"),
            })
        );
        assert_eq!(find_extern_item(&externs, "missing"), None);
    }

    /// A `Definition` has the kind `DefinitionKind::Class`, `Attribute` or `TypeAlias` with the source text of its parts.
    #[test]
    fn a_definition_kind_contains_the_source_text_of_its_parts() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo.shapes", None);
        let kinds: Vec<&DefinitionKind> = list_definitions(&poster)
            .into_iter()
            .map(|definition| &definition.kind)
            .collect();
        assert_eq!(
            kinds[0],
            &DefinitionKind::Attribute {
                annotation: Some("int")
            }
        );
        assert_eq!(
            kinds[1],
            &DefinitionKind::Class {
                name: "Shape",
                type_parameters: Some("[T]"),
                bases: Some("Base, metaclass=Meta"),
            }
        );
        assert!(matches!(kinds[2], DefinitionKind::Function { .. }));
        assert_eq!(
            kinds[3],
            &DefinitionKind::TypeAlias {
                type_parameters: None,
                value: "int | float",
            }
        );
    }

    /// A `Signature` lists the parameters of a function with the markers for the parameter kinds.
    #[test]
    fn a_signature_lists_the_parameters_with_markers() {
        let project = load_shapes_project(&[(
            "src/demo/keywords.py",
            "__all__ = [\"search\"]\n\n\nasync def search(*, query: str, **options): ...\n",
        )]);
        let poster = create_demo_poster(&project, "demo.shapes", None);
        let definitions = list_definitions(&poster);
        let expected = Signature {
            is_async: false,
            name: "area",
            type_parameters: None,
            parameters: vec![
                SignatureParameter::Parameter("shape"),
                SignatureParameter::PositionalOnlyMarker,
                SignatureParameter::Parameter("scale: float = 1.0"),
                SignatureParameter::VariadicPositional("*args"),
                SignatureParameter::Parameter("flag"),
                SignatureParameter::VariadicKeyword("**options"),
            ],
            return_annotation: Some("float"),
        };
        assert_eq!(
            definitions[2].kind,
            DefinitionKind::Function {
                signature: expected,
                overloads: Vec::new(),
            }
        );
        let keywords = create_demo_poster(&project, "demo.keywords", None);
        let signature = &list_definitions(&keywords)[0].kind;
        assert!(matches!(
            signature,
            DefinitionKind::Function {
                signature: Signature { is_async: true, parameters, .. },
                ..
            } if parameters[0] == SignatureParameter::KeywordOnlyMarker
        ));
    }

    /// A `Definition` has its line, its docstring and the demonstrations that refer to it.
    #[test]
    fn a_definition_has_a_line_a_docstring_and_demonstrations() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo.shapes", None);
        let definitions = list_definitions(&poster);
        assert_eq!(definitions[1].line, 10);
        assert_eq!(definitions[1].docstring.unwrap().text, "A shape.");
        // The demonstration indexes follow the order of the demonstrations on the poster.
        assert_eq!(definitions[2].demonstrations, [0]);
        assert_eq!(definitions[1].demonstrations, [1]);
        assert!(definitions[0].demonstrations.is_empty());
        assert!(definitions[0].docstring.is_none());
    }

    /// A `Definition` lists the packages that re-export it.
    #[test]
    fn a_definition_lists_the_packages_that_re_export_it() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo.tokens", None);
        let package = project.index.top_package();
        let definitions = list_definitions(&poster);
        assert_eq!(definitions[0].reexporting_packages, [(package, "tokenize")]);
        assert_eq!(definitions[0].demonstrations, [0]);
    }

    /// A `Definition` has a `CoverageState` that depends on the lines that the tests execute.
    #[test]
    fn a_definition_has_a_coverage_state() {
        let project = load_shapes_project(&[]);
        let without_report = create_demo_poster(&project, "demo.shapes", None);
        assert_eq!(
            list_definitions(&without_report)[0].coverage,
            CoverageState::NotMeasured
        );
        let report = CoverageReport::parse(concat!(
            "{\"files\": {\"src/demo/shapes.py\": {",
            "\"executed_lines\": [5, 10, 14, 15], \"missing_lines\": [11],",
            "\"contexts\": {\"5\": [\"\"], \"10\": [\"\"], \"14\": [\"\"],",
            "\"15\": [\"tests/test_shapes.py::test_a_function_outside_a_class|run\"]}}}}"
        ))
        .unwrap();
        let poster = create_demo_poster(&project, "demo.shapes", Some(&report));
        let states: Vec<CoverageState> = list_definitions(&poster)
            .into_iter()
            .map(|definition| definition.coverage)
            .collect();
        assert_eq!(
            states,
            [
                CoverageState::NoStatements,
                CoverageState::Measured(0),
                CoverageState::Measured(100),
                CoverageState::NoStatements,
            ]
        );
    }

    /// A definition that a `.pxd` companion declares is measured in the companion file
    /// when the coverage report does not contain the module file itself.
    #[test]
    fn a_companion_definition_is_measured_in_the_companion_file() {
        let files = [
            ("pyproject.toml", "[project]\nname = \"cydemo\"\n"),
            (
                "src/cydemo/__init__.py",
                "\"\"\"Demo.\"\"\"\n__all__ = []\n",
            ),
            (
                "src/cydemo/_native.pyx",
                "\"\"\"Native module.\"\"\"\n\n__all__ = [\"run\"]\n\n\ncdef int run\n",
            ),
            ("src/cydemo/_native.pxd", "\n\n\n\n\ncdef int run\n"),
            (
                "tests/test_native.py",
                "\"\"\"Docs.\"\"\"\n\n\ndef test_run():\n    \"\"\"Runs.\"\"\"\n    pass\n",
            ),
        ];
        let project = load_memory_project(&files);
        let report = CoverageReport::parse(
            "{\"files\": {\"src/cydemo/_native.pxd\": {\"executed_lines\": [6], \"missing_lines\": []}}}",
        )
        .unwrap();
        let poster = create_demo_poster(&project, "cydemo._native", Some(&report));
        assert!(matches!(
            list_definitions(&poster)[0].coverage,
            CoverageState::Measured(_)
        ));
        // When the report contains the module file itself, the companions are not tried.
        let report = CoverageReport::parse(
            "{\"files\": {\"src/cydemo/_native.pyx\": {\"executed_lines\": [6], \"missing_lines\": []}}}",
        )
        .unwrap();
        let poster = create_demo_poster(&project, "cydemo._native", Some(&report));
        assert!(matches!(
            list_definitions(&poster)[0].coverage,
            CoverageState::Measured(_)
        ));
    }

    /// An `InterfaceSection` depends on the `__all__` assignment, and an `InterfaceEntry` has a name and an origin.
    #[test]
    fn an_interface_section_depends_on_the_all_assignment() {
        let project = load_shapes_project(&[
            ("src/demo/plain.py", "def run(): ...\n"),
            ("src/demo/computed.py", "__all__ = names()\n"),
        ]);
        let plain = create_demo_poster(&project, "demo.plain", None);
        assert_eq!(plain.interface, InterfaceSection::Undeclared);
        assert!(list_entries(&plain).is_empty());
        let computed = create_demo_poster(&project, "demo.computed", None);
        assert_eq!(computed.interface, InterfaceSection::NotLiteral { line: 1 });
        let package = create_demo_poster(&project, "demo", None);
        let entry: &InterfaceEntry = &list_entries(&package)[0];
        assert_eq!(entry.name, "tokenize");
        assert_eq!(entry.line, 6);
        assert!(matches!(entry.origin, EntryOrigin::Reexport { .. }));
        assert!(list_definitions(&package).is_empty());
    }

    /// A `DemonstrationsSection` depends on the test file of the module.
    #[test]
    fn a_demonstrations_section_depends_on_the_test_file() {
        let project = load_shapes_project(&[
            ("src/demo/plain.py", "def run(): ...\n"),
            ("src/demo/_parse.py", ""),
            (
                "src/demo/sub.py",
                "__all__ = [\"run\"]\n\n\ndef run(): ...\n",
            ),
            (
                "tests/test_sub.py",
                "\"\"\"Demonstrations for `run`.\"\"\"\n",
            ),
        ]);
        let plain = create_demo_poster(&project, "demo.plain", None);
        assert_eq!(plain.demonstrations, DemonstrationsSection::NotNeeded);
        let sub = create_demo_poster(&project, "demo.sub", None);
        assert_eq!(sub.demonstrations, DemonstrationsSection::NoTests);
        assert_eq!(sub.demonstrations.numbering(), Numbering::SingleChapter);
        assert_eq!(sub.demonstrations.chapters().count(), 0);
        let parse = create_demo_poster(&project, "demo.parse", None);
        let hidden_parse = project.index.find_module("demo._parse").unwrap();
        assert_eq!(
            parse.demonstrations,
            DemonstrationsSection::SharedTestFile {
                others: &[hidden_parse]
            }
        );
        let missing = load_memory_project(DEMO_FILES);
        let package = create_demo_poster(&missing, "demo.parse", None);
        assert_eq!(
            package.demonstrations,
            DemonstrationsSection::MissingTestModule {
                expected_path: Some("tests/test_parse.py")
            }
        );
    }

    /// A test file with a test class and loose test functions has chapters with multiple chapter numbering.
    #[test]
    fn a_test_file_with_two_chapters_has_multiple_chapter_numbering() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo.shapes", None);
        assert_eq!(
            poster.demonstrations.numbering(),
            Numbering::MultipleChapters
        );
        let chapters: Vec<&Chapter> = poster.demonstrations.chapters().collect();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].heading, ChapterHeading::Untitled);
        assert!(matches!(
            chapters[1].heading,
            ChapterHeading::TestClass {
                name: "TestShape",
                line: 13,
                title: Title::Docstring("Shape objects."),
                introduction: Some(_),
            }
        ));
        assert_eq!(poster.demonstrations.demonstrations().count(), 2);
        assert_eq!(chapters[1].demonstrations().count(), 1);
    }

    /// A chapter contains the code and the demonstrations in source order, and the file contains code before the chapters.
    #[test]
    fn chapters_contain_code_and_demonstrations_in_source_order() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo.shapes", None);
        // The setup statements are the import, the assignment and the helper method.
        assert!(matches!(
            &poster.demonstrations,
            DemonstrationsSection::TestFile {
                introduction: Some(introduction),
                items,
                setup_statements,
                setup_identifiers,
                ..
            } if introduction.text == "Demonstrations for shapes."
                && items[0] == TestFileItem::Code(IndentedCode {
                    text: "from demo.shapes import LIMIT, Shape, area\n\nSIDE = LIMIT",
                    indentation: 0,
                })
                && matches!(items[1], TestFileItem::Chapter(_))
                && setup_statements.len() == 3
                && setup_identifiers.is_empty()
        ));
        let chapters: Vec<&Chapter> = poster.demonstrations.chapters().collect();
        assert!(matches!(chapters[1].items[0], ChapterItem::Code(_)));
        assert!(matches!(
            chapters[1].items[1],
            ChapterItem::Demonstration(_)
        ));
    }

    /// A `Demonstration` has an anchor, a line, a title and the body of the test function.
    #[test]
    fn a_demonstration_has_an_anchor_a_title_and_a_body() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo.shapes", None);
        let demonstrations: Vec<&Demonstration> = poster.demonstrations.demonstrations().collect();
        let in_class: &Demonstration = demonstrations[1];
        assert_eq!(
            in_class.anchor,
            DemonstrationAnchor {
                class_name: Some("TestShape"),
                function_name: "test_a_shape_exists",
            }
        );
        assert_eq!(in_class.line, 21);
        assert_eq!(in_class.title, Title::Docstring("A shape exists."));
        assert!(in_class.description.is_none());
        assert_eq!(
            in_class.body,
            Some(IndentedCode {
                text: "        assert Shape",
                indentation: 8,
            })
        );
        assert_eq!(in_class.statements.len(), 1);
        assert!(in_class.identifiers.is_empty());
        assert_eq!(demonstrations[0].anchor.class_name, None);
    }

    /// An `ItemUse` lists the demonstrations that use an item and whether the setup code uses it.
    #[test]
    fn a_name_use_lists_demonstrations_and_setup_code() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo.shapes", None);
        let module = poster.module;
        let test_file = poster.test_file.as_ref().unwrap().index;
        let mut name_uses: HashMap<&str, ItemUse> =
            find_demonstrated_items(&project.index, module, test_file, &poster.demonstrations);
        assert_eq!(
            name_uses.remove("area"),
            Some(ItemUse {
                demonstrations: vec![0],
                in_setup_code: false,
            })
        );
        let limit = name_uses.remove("LIMIT").unwrap();
        assert!(limit.in_setup_code);
        assert!(limit.demonstrations.is_empty());
        assert_eq!(ItemUse::default().demonstrations, Vec::<u16>::new());
    }

    /// A `Poster` has the module, the overview and the test file with its index in the project layout.
    #[test]
    fn a_poster_has_a_module_an_overview_and_a_test_file() {
        let project = load_shapes_project(&[]);
        let poster: Poster = create_demo_poster(&project, "demo.shapes", None);
        assert_eq!(
            poster.module,
            project.index.find_module("demo.shapes").unwrap()
        );
        assert_eq!(poster.overview.unwrap().text, "Contains shapes.");
        assert_eq!(poster.source.path, "src/demo/shapes.py");
        let test_file: PosterTestFile = poster.test_file.unwrap();
        assert_eq!(test_file.index, 0);
        assert_eq!(test_file.source.path, "tests/test_shapes.py");
        assert!(poster.shows_note(Rule::MissingTestModule));
        assert!(matches!(poster.kind, PosterKind::Module));
        assert_eq!(
            poster.demonstrations.numbering(),
            Numbering::MultipleChapters
        );
        let off = RuleLevels([RuleLevel::Off; Rule::COUNT]);
        let silent = Poster {
            module_levels: off,
            ..poster
        };
        assert!(!silent.shows_note(Rule::MissingTestModule));
    }

    /// A package poster has the table of contents along the storyline.
    #[test]
    fn a_package_poster_has_a_table_of_contents() {
        let project = load_shapes_project(&[]);
        let poster = create_demo_poster(&project, "demo", None);
        assert!(matches!(
            poster.kind,
            PosterKind::Package { table_of_contents }
                if table_of_contents.len() == 3
                    && table_of_contents == project.index.contents(poster.module)
        ));
    }

    /// The poster for a Rust module shows the declarations as source text and the identifiers in its tests.
    #[test]
    fn a_rust_poster_has_declarations_and_identifiers() {
        let project = load_memory_project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", COUNTER_SOURCE),
        ]);
        let poster = create_demo_poster(&project, "demo", None);
        let definitions = list_definitions(&poster);
        assert_eq!(
            definitions[1].kind,
            DefinitionKind::Source {
                label: "fn",
                text: "pub fn start() -> Counter",
            }
        );
        assert!(matches!(
            &poster.demonstrations,
            DemonstrationsSection::TestFile { setup_identifiers, .. }
                if setup_identifiers.contains(&"LIMIT".to_owned())
        ));
        let demonstration = poster.demonstrations.demonstrations().next().unwrap();
        assert!(demonstration.identifiers.contains(&"start".to_owned()));
        assert!(demonstration.statements.is_empty());
    }

    /// The function `format_anchor_name` keeps a name that a link can contain and replaces
    /// each other character with `-`.
    #[test]
    fn anchor_names_contain_only_link_characters() {
        assert!(matches!(
            format_anchor_name("Suite.test_a-b"),
            std::borrow::Cow::Borrowed("Suite.test_a-b")
        ));
        assert_eq!(format_anchor_name("parses a word!"), "parses-a-word-");
    }
}
