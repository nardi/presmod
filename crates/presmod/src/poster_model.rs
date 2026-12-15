//! Contains the poster types, which borrow from the parsed files and the project index.
//!
//! A poster contains the content of each section, but no rendered text. The renderers in
//! `markdown.rs` and `html.rs` write the text from these types, so the types contain the
//! decisions that both renderers share: which sections a poster has, which demonstrations
//! refer to an entry, and which rule violation explains a missing part. The `python`
//! package creates the sections, and `posters.rs` combines them.

use ruff_python_ast::Stmt;
use ruff_text_size::TextRange;

use crate::docstrings::Docstring;
use crate::imports::{ImportBinding, ImportSummary};
use crate::index::{ContentsEntry, ModuleId};
use crate::rules::{Rule, RuleLevel};
use crate::settings::RuleLevels;
use crate::sources::SourceFile;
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
    /// The variadic positional parameter, as in `*args`, without the star.
    VariadicPositional(&'a str),
    /// The variadic keyword parameter, as in `**kwargs`, without the stars.
    VariadicKeyword(&'a str),
    /// The `/` marker after the positional-only parameters.
    PositionalOnlyMarker,
    /// The `*` marker before the keyword-only parameters.
    KeywordOnlyMarker,
}

/// The kind of a defined name, with the content that depends on it.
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
    /// The packages whose `__all__` re-exports the name, with the name in each package.
    pub reexporting_packages: Vec<(ModuleId, &'a str)>,
    /// The demonstrations that refer to the name, as indexes in the demonstration order.
    pub demonstrations: Vec<u16>,
    /// The share of lines that the module's own tests execute.
    pub coverage: CoverageState,
    /// The range from the first decorator to the end of the definition.
    pub full_range: TextRange,
}

/// Where a name in `__all__` comes from, with the content that the entry shows.
#[derive(Clone, Debug, PartialEq)]
pub enum EntryOrigin<'a> {
    /// The module defines the name.
    Definition(Definition<'a>),
    /// The module imports the name from another source module in the project.
    Reexport {
        module: ModuleId,
        definition_name: &'a str,
    },
    /// The name is a module in the project, which the module imports or contains.
    ModuleReexport { module: ModuleId },
    /// The module imports the name, and the import does not resolve to a definition in
    /// the project. The path is the imported module, and the name if the import has one.
    ExternalImport {
        module: &'a str,
        name: Option<&'a str>,
    },
    /// The module does not define or import the name.
    Unresolved,
}

/// A name in `__all__`, as it appears in the public interface section.
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceEntry<'a> {
    /// The name as it is written in `__all__`.
    pub name: &'a str,
    /// The line of the name in `__all__`.
    pub line: u32,
    /// Where the name comes from, with the content that the entry shows.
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
    pub body: Option<IndentedCode<'a>>,
    /// The statements in the body without the docstring.
    pub statements: &'a [Stmt],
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
    /// One chapter, with the numbers 1, 2, 3.
    SingleChapter,
    /// Two or more chapters, with the numbers 1.1, 1.2, 2.1.
    MultipleChapters,
}

/// The demonstrations section, which depends on the test file.
#[derive(Clone, Debug, PartialEq)]
pub enum DemonstrationsSection<'a> {
    /// The module has no defined name in `__all__` and no test file.
    NotNeeded,
    /// The module has a defined name in `__all__` and no test file.
    MissingTestFile { expected_path: &'a str },
    /// The test file name is the same for this module and the other modules.
    SharedTestFile { others: &'a [ModuleId] },
    /// The test file exists and contains no tests.
    NoTests,
    /// The test file for the module.
    TestFile {
        /// The test file docstring.
        introduction: Option<Docstring<'a>>,
        /// The numbering of the demonstrations.
        numbering: Numbering,
        /// The code and the chapters in source order.
        items: Vec<TestFileItem<'a>>,
    },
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

#[cfg(test)]
mod tests {
    //! Shows how the poster model finds the origin of an imported name.
    use super::*;
    use crate::imports::ImportLocation;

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
        }
    }

    /// An imported name has an external origin, and the last import of a name wins.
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
    }
}
