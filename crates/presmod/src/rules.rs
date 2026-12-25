//! Contains `Rule`, the rules of the convention with their text, and the agent
//! instructions, which `presmod explain` and `presmod -h --agent` print.
//!
//! The text of a rule has a part that is the same for all languages and a profile for
//! each language that the rule applies to. A profile contains the details and the fix in
//! the syntax of its language, so the list of profiles is also the list of languages.
//! The agent instructions contain one line for each rule, from the same text as
//! `presmod explain`. The instructions therefore always match the installed version.

use std::fmt::{self, Write};

use crate::language::Language;

impl Rule {
    /// Returns whether the rule applies to projects in `language`.
    pub fn applies_to(self, language: Language) -> bool {
        self.languages().contains(&language)
    }

    /// Returns the level of the rule when the project file does not set one.
    pub fn default_level(self) -> RuleLevel {
        match self {
            Rule::MissingTestModuleDocs
            | Rule::MissingTestDocs
            | Rule::GeneratedTitle
            | Rule::UndemonstratedItem
            | Rule::UnresolvedReference
            | Rule::UncoveredItem
            | Rule::MultiSentenceSummary
            | Rule::MissingItemDocs
            | Rule::LateTestDefinition
            | Rule::GlobTestImport => RuleLevel::Reported(Severity::Warning),
            _ => RuleLevel::Reported(Severity::Error),
        }
    }
}

/// The severity of a rule violation, which sets the exit status of `presmod check`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    /// Returns the name of the severity in lower case, as in the JSON output.
    pub fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// The configured level of a rule for one file, from the defaults or the `lint` table.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RuleLevel {
    Off,
    Reported(Severity),
}

/// The text that explains one rule.
pub struct RuleText {
    /// The rule name, as a short noun phrase in kebab case.
    pub name: &'static str,
    /// The rule violation in one sentence, as in the rule table.
    pub summary: &'static str,
    /// The reason for the rule and the details that are the same in all languages, as
    /// markdown paragraphs.
    pub explanation: &'static str,
    /// The text for each language that the rule applies to, in the order of
    /// `Language::ALL`.
    pub profiles: &'static [RuleProfile],
}

impl RuleText {
    /// Returns the profile for `language`, or `None` if the rule does not apply to it.
    pub fn profile(&self, language: Language) -> Option<&'static RuleProfile> {
        self.profiles
            .iter()
            .find(|profile| profile.language == language)
    }
}

/// The text of a rule for one language.
pub struct RuleProfile {
    /// The language that the text is for.
    pub language: Language,
    /// The details that apply only to this language, as markdown paragraphs.
    pub details: Option<&'static str>,
    /// The usual fix, as markdown.
    pub fix: &'static str,
}

/// Returns the text for a rule.
pub fn describe_rule(rule: Rule) -> &'static RuleText {
    &RULE_TEXTS[rule.index()]
}

/// Returns `Some` with the text, or `None` without a text, for an optional macro
/// argument.
macro_rules! optional_text {
    () => {
        None
    };
    ($text:literal) => {
        Some($text)
    };
}

/// Defines `Rule`, with a doc comment for each variant from its rule text, and the rule
/// texts in `RULE_TEXTS`.
///
/// The doc comments and `presmod explain` contain the same text, so the two cannot differ.
macro_rules! define_rules {
    ($($variant:ident {
        code: $code:literal,
        name: $name:literal,
        summary: $summary:literal,
        explanation: $explanation:literal,
        profiles: {
            $($language:ident: {
                $(details: $details:literal,)?
                fix: $fix:literal $(,)?
            }),+ $(,)?
        } $(,)?
    }),* $(,)?) => {
        /// A rule of the convention.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub enum Rule {
            $(
                #[doc = concat!(
                    "`", $code, "` `", $name, "`: ", $summary,
                    "\n\n# Explanation\n\n", $explanation,
                    $(
                        "\n\n# ", stringify!($language), $("\n\n", $details,)?
                        "\n\nFix: ", $fix,
                    )+
                )]
                $variant,
            )*
        }

        impl Rule {
            /// The number of rules.
            pub const COUNT: usize = [$($code),*].len();

            /// All rules, in the order of their codes.
            pub const ALL: [Rule; Rule::COUNT] = [$(Rule::$variant),*];

            /// Returns the rule code, such as `PMD001`.
            pub fn code(self) -> &'static str {
                const CODES: [&str; Rule::COUNT] = [$($code),*];
                CODES[self.index()]
            }

            /// Returns the languages that the rule applies to, in the order of
            /// `Language::ALL`.
            pub fn languages(self) -> &'static [Language] {
                const LANGUAGES: [&[Language]; Rule::COUNT] =
                    [$(&[$(Language::$language),+]),*];
                LANGUAGES[self.index()]
            }
        }

        /// The text for each rule, in the order of the rule codes.
        static RULE_TEXTS: [RuleText; Rule::COUNT] = [$(RuleText {
            name: $name,
            summary: $summary,
            explanation: $explanation,
            profiles: &[$(RuleProfile {
                language: Language::$language,
                details: optional_text!($($details)?),
                fix: $fix,
            }),+],
        }),*];
    };
}

define_rules! {
    MissingModuleDocs {
        code: "PMD001",
        name: "missing-module-docs",
        summary: "A source module has no module docs.",
        explanation: "The module docs are the overview on the poster. Their first paragraph is also \
                      the summary of the module in the table of contents and in the navigation.",
        profiles: {
            Python: {
                details: "The module docs are the module docstring.",
                fix: "Add a docstring at the top of the module. Start with one sentence that says what \
                      the module contains, such as \
                      ``\"\"\"Contains `tokenize`, which splits text into tokens.\"\"\"``.",
            },
            Rust: {
                details: "The module docs are the `//!` comments at the top of the file.",
                fix: "Add `//!` comments at the top of the file. Start with one sentence that says what \
                      the module contains, such as ``//! Contains `tokenize`, which splits text into \
                      tokens.``.",
            },
            Cpp: {
                details: "The module docs are the first comment block of the header, before its \
                          first declaration. A license header does not count.",
                fix: "Add a comment block at the top of the header. Start with one sentence that \
                      says what the module contains, such as ``/// Contains `tokenize`, which splits \
                      text into tokens.``.",
            },
            TypeScript: {
                details: "The module docs are the first `/** */` comment in the file, above the \
                          first statement. A comment that is directly above a declaration belongs \
                          to the declaration, unless another `/** */` comment follows it.",
                fix: "Add a `/** */` comment at the top of the file, with an empty line below it. \
                      Start with one sentence that says what the module contains, such as ``/** \
                      Contains `tokenize`, which splits text into tokens. */``.",
            },
        },
    },
    MissingItemDocs {
        code: "PMD002",
        name: "missing-item-docs",
        summary: "A defined item in the public interface has no item docs.",
        explanation: "The item docs of a defined item are the text of its entry on the poster. An item that the module only re-exports does not count, because its docs are in the module that \
                      defines it.",
        profiles: {
            Python: {
                details: "A class or function has its docstring in its body. A module-level attribute \
                          has it as a string on the line below its assignment.",
                fix: "Add a docstring that says what the object is and what its purpose is. For an \
                      attribute, add a string on the line below the assignment.",
            },
            Rust: {
                details: "The item docs are the `///` comments above the item.",
                fix: "Add `///` comments that say what the item is and what its purpose is.",
            },
            Cpp: {
                details: "The item docs are the comment above the declaration. A name that has \
                          several declarations, such as the overloads of a function, counts as \
                          documented when one of them has docs.",
                fix: "Add a comment above the declaration that says what the item is and what its \
                      purpose is.",
            },
            TypeScript: {
                details: "The item docs are the `/** */` comment above the declaration. A \
                          function that has several overload signatures counts as documented when \
                          one of them has docs.",
                fix: "Add a `/** */` comment above the declaration that says what the item is and \
                      what its purpose is.",
            },
        },
    },
    MissingTestModuleDocs {
        code: "PMD003",
        name: "missing-test-module-docs",
        summary: "A test module has no module docs.",
        explanation: "The module docs of the test module are the introduction to the demonstrations on \
                      the poster.",
        profiles: {
            Python: {
                fix: "Add a docstring that says what the demonstrations show, such as \
                      ``\"\"\"Demonstrations for `tokenize`.\"\"\"``.",
            },
            Rust: {
                fix: "Add `//!` comments at the top of the `tests` module that say what the \
                      demonstrations show, such as ``//! Demonstrations for `tokenize`.``.",
            },
            Cpp: {
                fix: "Add a comment block at the top of the test file that says what the \
                      demonstrations show, such as ``/// Demonstrations for `tokenize`.``.",
            },
            TypeScript: {
                fix: "Add a `/** */` comment at the top of the test file that says what the \
                      demonstrations show, such as ``/** Demonstrations for `tokenize`. */``.",
            },
        },
    },
    MissingTestDocs {
        code: "PMD004",
        name: "missing-test-docs",
        summary: "A test or a chapter has no docs.",
        explanation: "The first paragraph of the docs is the title of the demonstration or the chapter. \
                      Without docs, the poster shows a title that `presmod` creates from the name, such \
                      as `Empty input` for `test_empty_input`.",
        profiles: {
            Python: {
                details: "A test function is a demonstration, and a test class is a chapter. Their docs \
                          are their docstrings.",
                fix: "Add a docstring that starts with one sentence that says what the test shows, such \
                      as `\"\"\"Empty input returns no tokens.\"\"\"`.",
            },
            Rust: {
                details: "A `#[test]` function is a demonstration, and a module in the `tests` module is \
                          a chapter. The docs of a test are its `///` comments. The docs of a chapter are \
                          its `///` comments or the `//!` comments in its body.",
                fix: "Add `///` comments that start with one sentence that says what the test shows, \
                      such as `/// Empty input returns no tokens.`.",
            },
            Cpp: {
                details: "A test macro is a demonstration. In Catch2 and doctest, a test case with \
                          `SECTION` blocks at its top level is a chapter. In GoogleTest, the tests \
                          of one suite are a chapter. In Boost.Test, a test suite is a chapter. The \
                          docs of a test are the comment above it.",
                fix: "Add a comment above the test that starts with one sentence that says what the \
                      test shows, such as ``/// Empty input returns no tokens.``.",
            },
            TypeScript: {
                details: "A `test` or `it` call is a demonstration, and a `describe` call is a \
                          chapter. A string literal in the first argument is the title, so a test \
                          with such a title does not violate the rule. A `/** */` comment above \
                          the call takes precedence over the string.",
                fix: "Write the title of the test as a string literal, or add a `/** */` comment \
                      above the test that starts with one sentence that says what the test shows.",
            },
        },
    },
    MultiSentenceSummary {
        code: "PMD005",
        name: "multi-sentence-summary",
        summary: "The first paragraph of the module docs of a source module is not one sentence.",
        explanation: "The first paragraph of the module docs is the summary of the module. The table of \
                      contents and the navigation show the summary without the rest of the module docs. \
                      A paragraph is one sentence when it ends with `.`, `?` or `!` and has no other \
                      sentence end outside code spans.",
        profiles: {
            Python: {
                fix: "Start the module docstring with one sentence that says what the module contains, \
                      and put the details in the next paragraphs.",
            },
            Rust: {
                fix: "Start the `//!` comments with one sentence that says what the module contains, \
                      and put the details in the next paragraphs.",
            },
            Cpp: {
                fix: "Start the comment block at the top of the header with one sentence that says \
                      what the module contains, and put the details in the next paragraphs.",
            },
            TypeScript: {
                fix: "Start the `/** */` comment at the top of the file with one sentence that \
                      says what the module contains, and put the details in the next paragraphs.",
            },
        },
    },
    GeneratedTitle {
        code: "PMD006",
        name: "generated-title",
        summary: "The first paragraph of the docs for a test or a chapter is not one sentence.",
        explanation: "The title of a demonstration is the first paragraph of its docs when it is one \
                      sentence. Otherwise the poster shows a title that `presmod` creates from the \
                      function name, and the paragraph becomes the description.",
        profiles: {
            Python: {
                fix: "Start the docstring with one sentence, and put the details in the next paragraphs.",
            },
            Rust: {
                fix: "Start the `///` comments with one sentence, and put the details in the next \
                      paragraphs.",
            },
            Cpp: {
                fix: "Start the comment with one sentence, and put the details in the next \
                      paragraphs.",
            },
            TypeScript: {
                fix: "Start the `/** */` comment with one sentence, and put the details in the \
                      next paragraphs.",
            },
        },
    },
    UnresolvedReference {
        code: "PMD007",
        name: "unresolved-reference",
        summary: "A reference link label or code span does not resolve.",
        explanation: "Docs can refer to an item with a reference link, such as `[parse][]`, or with a \
                      code span that contains a module path in the project. The poster shows the link \
                      only when the name resolves. A reference link label is a name in the namespace of \
                      the module or a full module path.",
        profiles: {
            Python: {
                details: "A module path is a dotted path, such as `` `demo.parse` ``. A label that starts \
                          with `.` does not resolve.",
                fix: "Correct the name, or write the path from the top-level package.",
            },
            Rust: {
                details: "A module path has `::` as the separator and starts with `crate`, `self`, \
                          `super` or the crate name, such as `` `crate::parse` ``.",
                fix: "Correct the name, or write the path from `crate`.",
            },
            Cpp: {
                details: "A module path has `::` as the separator and starts with the name of the \
                          project, such as `` `demo::tokens` ``.",
                fix: "Correct the name, or write the path from the name of the project.",
            },
            TypeScript: {
                details: "A module path has `/` as the separator and starts with the package name \
                          from `package.json` without its scope, such as `` `demo/tokens` ``. The \
                          name of an item follows a dot, as in `` `demo/tokens.tokenize` ``. A \
                          label that starts with `.` does not resolve.",
                fix: "Correct the name, or write the path from the package name.",
            },
        },
    },
    EscapedMath {
        code: "PMD008",
        name: "escaped-math",
        summary: "A docstring that is not a raw string contains math with a control character from an \
                  escape sequence, such as `\\f` in `\\frac`.",
        explanation: "In a docstring that is not a raw string, Python reads `\\f` as a form feed and `\\b` as \
                      a backspace. The math on the poster then contains a control character in place of the \
                      LaTeX command.",
        profiles: {
            Python: {
                fix: "Add the prefix `r` to the docstring, as in `r\"\"\"...\"\"\"`.",
            },
        },
    },
    MissingAll {
        code: "PMI001",
        name: "missing-all",
        summary: "A source module has no `__all__`.",
        explanation: "`__all__` is the public interface of the module. The poster shows an entry for each item in `__all__`, in the same order. A module without public items has the value `[]`.",
        profiles: {
            Python: {
                fix: "Add `__all__ = [\"name\", ...]` after the imports, with the items that other modules use.",
            },
        },
    },
    NonLiteralAll {
        code: "PMI002",
        name: "non-literal-all",
        summary: "A source module assigns a value to `__all__` that is not a list or tuple with only \
                  string literals.",
        explanation: "`presmod` reads the code and does not run it. It can therefore read `__all__` only \
                      when the value is a list or tuple of string literals. A computed value, or a later \
                      change with `+=` or `extend`, is not visible.",
        profiles: {
            Python: {
                fix: "Write the names as string literals in one list, such as \
                      `__all__ = [\"parse\", \"tokenize\"]`.",
            },
        },
    },
    UnresolvedInterfaceItem {
        code: "PMI003",
        name: "unresolved-interface-item",
        summary: "The public interface contains an item that the module does not define or import.",
        explanation: "The poster shows an entry for each item in the public interface. The entry for an item that the module does not define or import shows only the name.",
        profiles: {
            Python: {
                details: "An item in `__all__` that the module does not define or import also causes an \
                          error in `from module import *`. In a Cython file, a declaration in a `cdef extern` \
                          block also resolves the name.",
                fix: "Remove the item from `__all__`, or define or import it in the module. Check the \
                      spelling of the name.",
            },
            Rust: {
                details: "A `pub mod` item with an inline body has no file, so its name does not \
                          resolve.",
                fix: "Move the body of the module into its own file, and declare the module with \
                      `pub mod name;`.",
            },
            TypeScript: {
                details: "The rule applies to a name in an `export { ... }` list.",
                fix: "Remove the name from the `export` list, or declare or import it in the \
                      module.",
            },
        },
    },
    GlobReexport {
        code: "PMI004",
        name: "glob-reexport",
        summary: "A file re-exports the items of a module with a glob, as in `pub use path::*` in Rust \
                  or `export * from \"./path\"` in TypeScript.",
        explanation: "A re-export with a glob adds items to the interface that the file does not list. \
                      The poster and the checks for imports then cannot show which items the file exports.",
        profiles: {
            Rust: {
                details: "A `use` item with a glob and with private visibility does not violate the rule.",
                fix: "Name each item in the `pub use` item, as in `pub use path::{first, second}`.",
            },
            TypeScript: {
                details: "The rule applies to `export * from`. The statement `export * as name \
                          from` exports one name, so it does not violate the rule.",
                fix: "Name each item in the statement, as in `export { first, second } from \
                      \"./path\"`.",
            },
        },
    },
    MissingTestModule {
        code: "PMT001",
        name: "missing-test-module",
        summary: "A source module has a defined item in its public interface and no test module. An item that the module only re-exports does not count.",
        explanation: "The tests in the test module are the demonstrations on the poster.",
        profiles: {
            Python: {
                details: "The test module is a test file in the mirrored location under the test root, \
                          or next to the module. The message gives the expected path.",
                fix: "Create the test file at the expected path. Add a module docstring and one test for \
                      each behavior that a reader must know.",
            },
            Rust: {
                details: "The test module is the `tests` module at the end of the file.",
                fix: "Add `#[cfg(test)] mod tests { ... }` at the end of the file. Add `//!` comments \
                      and one `#[test]` function for each behavior that a reader must know.",
            },
            Cpp: {
                details: "The test module is a test file in the test root. The name of the file is \
                          `test_` and the stem of the header, or the stem with the suffix `_test` or \
                          `_tests`. The message gives the expected path.",
                fix: "Create the test file at the expected path. Add a comment block at the top and \
                      one test for each behavior that a reader must know.",
            },
            TypeScript: {
                details: "The test module is a test file next to the module, in the directory \
                          `__tests__` next to the module, or in the mirrored location under the \
                          test root. The name of the file is the name of the module with the \
                          suffix `.test` or `.spec`. The message gives the expected path.",
                fix: "Create the test file at the expected path. Add a `/** */` comment at the \
                      top and one test for each behavior that a reader must know.",
            },
        },
    },
    MisplacedTestModule {
        code: "PMT002",
        name: "misplaced-test-module",
        summary: "A Rust file has a `tests` module that is not an inline `#[cfg(test)] mod tests` at the end \
                  of the file.",
        explanation: "The `tests` module of a file contains its demonstrations, and the poster reads it \
                      as the test module of the file. The module must have a body in the same file, the \
                      attribute `#[cfg(test)]` and the last position in the file, so that the \
                      demonstrations follow the code that they show.",
        profiles: {
            Rust: {
                fix: "Write `#[cfg(test)] mod tests { ... }` as the last item of the file.",
            },
        },
    },
    OrphanTestFile {
        code: "PMT003",
        name: "orphan-test-file",
        summary: "A test file has no source module.",
        explanation: "A test file maps to the source module with the same name, in the mirrored location \
                      or next to it. A test file without a source module is not on a poster. This often \
                      occurs after a module is renamed or moved.",
        profiles: {
            Python: {
                fix: "Rename or move the test file so that it matches its source module, as in \
                      `src/demo/tokens.py` and `tests/demo/test_tokens.py`. Exclude the file in \
                      `[tool.presmod.lint]` if it is not a test file for one module, such as an \
                      integration test.",
            },
            Cpp: {
                fix: "Rename or move the test file so that it matches its source module, as in \
                      `src/tokens.h` and `tests/test_tokens.cc`. Exclude the file in `[cpp.lint]` if \
                      it is not a test file for one module, such as an integration test.",
            },
            TypeScript: {
                fix: "Rename or move the test file so that it matches its source module, as in \
                      `src/tokens.ts` and `src/tokens.test.ts`. Exclude the file in \
                      `[typescript.lint]` if it is not a test file for one module, such as an \
                      integration test.",
            },
        },
    },
    SharedTestFile {
        code: "PMT004",
        name: "shared-test-file",
        summary: "Two source modules map to the same test file name.",
        explanation: "The modules `_tokens.py` and `tokens.py` both map to `test_tokens.py`, because the test \
                      file name does not contain the leading underscore. The test file then cannot belong to \
                      one poster, so neither poster has demonstrations.",
        profiles: {
            Python: {
                fix: "Rename one of the modules.",
            },
        },
    },
    NestedChapter {
        code: "PMT005",
        name: "nested-chapter",
        summary: "A chapter contains another chapter.",
        explanation: "A chapter on the poster cannot contain another chapter. The poster shows the \
                      nested chapter as code.",
        profiles: {
            Python: {
                details: "A chapter is a test class.",
                fix: "Move the nested test class to the module level of the test file.",
            },
            Rust: {
                details: "A chapter is a module with a body in the `tests` module.",
                fix: "Move the nested module to the top level of the `tests` module.",
            },
            TypeScript: {
                details: "A chapter is a `describe` call.",
                fix: "Move the nested `describe` call to the top level of the test file.",
            },
        },
    },
    LateTestDefinition {
        code: "PMT006",
        name: "late-test-definition",
        summary: "A test, fixture or helper in a test file uses a module-level name that the file defines \
                  further down.",
        explanation: "A test file reads from top to bottom, and its helpers and fixtures are part of the \
                      demonstrations at their positions in the file. A use is a name in the body, the \
                      decorators or the default values of a top-level function or class. A parameter of a \
                      test or fixture is also a use when a module-level fixture has its name. The first \
                      binding of each module-level name counts.",
        profiles: {
            Python: {
                fix: "Move the definition above the first test, fixture or helper that uses it.",
            },
        },
    },
    GlobTestImport {
        code: "PMT007",
        name: "glob-test-import",
        summary: "A test module imports items with a glob, as in `use super::*` in Rust, or a C/C++ test \
                  file has a `using namespace` directive.",
        explanation: "A glob import does not show which items of the module under test the \
                      demonstrations use, and each chapter repeats it. Glob imports in other modules \
                      do not violate the rule.",
        profiles: {
            Rust: {
                details: "The rule checks the `tests` module of a file and each module in it.",
                fix: "Import the module under test, as in `use crate::tokens;`, and write the path of each item, as in `tokens::tokenize`. You can also import each item that the tests use.",
            },
            Cpp: {
                details: "A `using` declaration of one name does not violate the rule.",
                fix: "Write the namespace in front of each name, as in `tokens::tokenize`, or add a \
                      `using` declaration for each name that the tests use.",
            },
        },
    },    UndemonstratedItem {
        code: "PMC001",
        name: "undemonstrated-item",
        summary: "A defined item in the public interface has no demonstration that refers to it.",
        explanation: "Each interface entry links to the demonstrations that refer to the item. A use in \
                      the code between the demonstrations, such as a helper in the test module, also \
                      counts. A use in another file does not count, because the poster does not show \
                      that file.",
        profiles: {
            Python: {
                details: "A demonstration refers to an item when its body uses the item and the test file \
                          imports the item from the module itself, as in \
                          `from demo.tokens import tokenize`. An import through a package that re-exports the item, as in `from demo import tokenize`, does not count. A fixture can also use the item, but an import alone does not count.",
                fix: "Add a test that uses the item, or use the item in an existing test or in the code between the tests. Import the item from the module itself.",
            },
            Rust: {
                details: "A demonstration refers to an item when its body contains the name of the item as an \
                          identifier, also in the arguments of a macro. A local variable with the same \
                          name also counts, but a `use` item does not.",
                fix: "Add a `#[test]` function that uses the item, or use the item in an existing test \
                      or in a helper in the `tests` module.",
            },
            Cpp: {
                details: "A demonstration refers to an item when its body contains the name of the item as an \
                          identifier. Code between the tests, such as a helper, also counts.",
                fix: "Add a test that uses the item, or use the item in an existing test or in a \
                      helper in the test file.",
            },
            TypeScript: {
                details: "A demonstration refers to an item when its body contains the name of \
                          the item as an identifier. Code between the tests, such as a helper, \
                          also counts.",
                fix: "Add a test that uses the item, or use the item in an existing test or in a \
                      helper in the test file.",
            },
        },
    },
    UncoveredItem {
        code: "PMC002",
        name: "uncovered-item",
        summary: "No test in the module's own test module executes a defined item in the public \
                  interface. This check needs a coverage report.",
        explanation: "`presmod check --coverage PATH` reads a coverage report. Only the tests in the \
                      module's own test module count.",
        profiles: {
            Python: {
                details: "The report is a coverage.py JSON report with test contexts. Create one with \
                          `pytest --cov --cov-context=test` and `coverage json --show-contexts`.",
                fix: "Add a test to the module's own test file that calls the item.",
            },
            Rust: {
                details: "The report is the JSON report from `cargo llvm-cov --json`. This report does \
                          not record which test executes a line, so a test in another module can also cover the item. To check one module only, run its tests alone, as in \
                          `cargo llvm-cov --json -- module::tests`.",
                fix: "Add a `#[test]` function to the `tests` module of the file that calls the item.",
            },
            TypeScript: {
                details: "The report is an Istanbul JSON report, such as \
                          `coverage/coverage-final.json` from Vitest, Jest or `nyc`. This report \
                          does not record which test executes a line, so a test in another file \
                          can also cover the item. To check one module only, run its test file \
                          alone.",
                fix: "Add a test to the module's own test file that calls the item.",
            },
        },
    },
    DownwardImport {
        code: "PMS001",
        name: "downward-import",
        summary: "A module imports a module that does not belong to the package of the importing module \
                  or to an ancestor of that package.",
        explanation: "An import goes up or sideways in the package tree, never down into another package. \
                      Code outside a package then uses only the items that the package re-exports. All \
                      project imports count. The package module of a package belongs to that package, so it can \
                      import its own modules and subpackages.",
        profiles: {
            Python: {
                details: "The package module is `__init__.py`. Imports in `if TYPE_CHECKING:` blocks and \
                          inside functions also count. A test file is checked as if it were its source \
                          module. A quoted header in a `cdef extern from` statement counts when its path \
                          is in the directory of a package of the project. The check does not read the \
                          header.",
                fix: "Import the item from the package that contains the module, and re-export the item \
                      in the `__init__.py` file of that package.",
            },
            Rust: {
                details: "The package module is `lib.rs`, a `mod.rs` file, or the file `x.rs` next to the \
                          directory `x/`. Only the `use` items at the top level of the file count.",
                fix: "Import the item from the package that contains the module, and re-export the item \
                      with `pub use` in the package module.",
            },
            Cpp: {
                details: "The package module is the header with the name of a directory, next to the \
                          directory, as in `parser.h` next to `parser/`. Only the `#include` \
                          directives that name a project header count.",
                fix: "Include the package module of the package that contains the module, and declare \
                      the name in the package module.",
            },
            TypeScript: {
                details: "The package module is the `index` file in a directory. The rule checks \
                          `import` and `export ... from` statements with a relative path. It also \
                          checks `import()` calls that have a string literal.",
                fix: "Import the item from the package that contains the module, and re-export \
                      the item in the `index` file of that package.",
            },
        },
    },
    HiddenItemImport {
        code: "PMS002",
        name: "hidden-item-import",
        summary: "A project import takes an item that is not part of the public interface of the module that \
                  it imports from.",
        explanation: "An import of an item outside the public interface depends on a detail of the \
                      module. An import of a submodule does not violate the rule.",
        profiles: {
            Python: {
                details: "Only `from m import n` is checked, and a star import does not violate the \
                          rule. A module without a literal `__all__` is skipped, because `PMI001` or \
                          `PMI002` reports it. A test file also violates the rule when it imports an item from its own source module that is not in `__all__`, because a demonstration \
                          shows the interface. A `from m cimport n` statement or `from cython.cimports.m import n` \
                          import is checked against the C interface in the `.pxd` file for `m`. The C interface \
                          contains the names that the `.pxd` file declares or cimports, or only the names in its \
                          `__all__` when present.",
                fix: "Import an item that is in `__all__`, or add the item to the `__all__` of the module \
                      that defines it. For a `cimport`, declare or cimport the item in the `.pxd` file \
                      for the target module.",
            },
            Rust: {
                details: "An import from a module that contains a macro item is skipped, because \
                          `presmod` does not expand macros.",
                fix: "Import an item that is in the interface, or make the item `pub` in the module that \
                      defines it.",
            },
        },
    },
    ImportCycle {
        code: "PMS003",
        name: "import-cycle",
        summary: "Modules in one package form an import cycle that the removal steps do not remove.",
        explanation: "The storyline orders the modules in a package so that each module comes after the \
                      modules that it imports. In a cycle, the removal steps first remove each dependency \
                      whose imported items the interface declarations do not use. The modules in a cycle \
                      that remains have no order in the storyline.",
        profiles: {
            Python: {
                details: "An import inside a function does not count. A second removal step removes each \
                          dependency whose imports are only in an `if TYPE_CHECKING:` block.",
                fix: "Move the shared code into a new module that both modules import, or move one \
                      import into the function that uses it.",
            },
            Rust: {
                details: "Only the `use` items at the top level of the file count.",
                fix: "Move the shared code into a new module that both modules import, or move one \
                      `use` item into the function that uses it.",
            },
            Cpp: {
                details: "Only the `#include` directives that name a project header count. A \
                          directive that names a header of the standard library or of another \
                          project does not count.",
                fix: "Move the shared code into a new header that both modules include, or remove an \
                      `#include` directive that the header does not need.",
            },
            TypeScript: {
                details: "An `import()` call does not count. A second removal step removes each \
                          dependency whose imports are only `import type` statements.",
                fix: "Move the shared code into a new module that both modules import, or use \
                      `import type` for an import that contains only types.",
            },
        },
    },
    InlineModule {
        code: "PMS004",
        name: "inline-module",
        summary: "A Rust file declares a module with an inline body or a `#[path]` attribute, and the module \
                  is not the `tests` module.",
        explanation: "Each Rust module is in its own file, so the module tree is the same as the file tree. \
                      A reader finds a module from its path alone. An inline module and a `#[path]` \
                      attribute break this link. The `tests` module of a file is the only exception, \
                      because it is part of the demonstrations of the file. A module that a macro \
                      declares is not checked.",
        profiles: {
            Rust: {
                fix: "Move the body of the module into its own file, such as `name.rs` next to the file \
                      that declares it, and declare the module with `mod name;`.",
            },
        },
    },
    DisplacedInherentImpl {
        code: "PMS005",
        name: "displaced-inherent-impl",
        summary: "An inherent `impl` block is in another module than the type that it extends.",
        explanation: "The methods of a type are part of its definition, and a reader looks for them \
                      next to the type. Only an `impl` block for a type that the project defines is \
                      checked. The check resolves the name of the type through the `use` items of the \
                      file, and a path with several segments is not resolved.",
        profiles: {
            Rust: {
                fix: "Move the `impl` block into the module that defines the type.",
            },
        },
    },
    DisplacedTraitImpl {
        code: "PMS006",
        name: "displaced-trait-impl",
        summary: "A trait `impl` block is not directly in the package of its trait or of its type.",
        explanation: "A trait implementation is in the module that defines the trait, in the module that \
                      defines the type, or in the file of the package that contains one of these. \
                      Otherwise a reader cannot find it from either name. The check applies only when \
                      the project defines the trait or the type. The check resolves names through the \
                      `use` items of the file, and a path with several segments is not resolved.",
        profiles: {
            Rust: {
                fix: "Move the `impl` block into one of the modules above.",
            },
        },
    },

}

impl Rule {
    /// Returns the position of the rule in `Rule::ALL`.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Returns the rule with the code `code`, if a rule has this code.
    ///
    /// The comparison ignores the letter case, so `pmd001` is also a code.
    pub fn from_code(code: &str) -> Option<Rule> {
        Rule::ALL
            .into_iter()
            .find(|rule| rule.code().eq_ignore_ascii_case(code))
    }
}

/// The language of a project and the level of one rule in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProjectRuleSetting {
    /// The language of the project.
    pub language: Language,
    /// The level of the rule in the project.
    pub level: RuleLevel,
}

/// Writes a rule level as a word.
fn write_level<W: Write>(output: &mut W, level: RuleLevel) -> fmt::Result {
    output.write_str(match level {
        RuleLevel::Off => "off",
        RuleLevel::Reported(Severity::Error) => "error",
        RuleLevel::Reported(Severity::Warning) => "warning",
    })
}

/// Writes the names of `languages`, separated by commas.
fn write_language_names<W: Write>(output: &mut W, languages: &[Language]) -> fmt::Result {
    for (position, language) in languages.iter().enumerate() {
        if position > 0 {
            output.write_str(", ")?;
        }
        output.write_str(language.name())?;
    }
    Ok(())
}

/// Writes the explanation for one rule as markdown, with the default level.
///
/// In a project, the explanation also contains the level in the project and only the text
/// for the project language. Otherwise, and for a rule that does not apply to the project
/// language, it contains the text for each language that the rule applies to.
pub fn write_rule_explanation<W: Write>(
    output: &mut W,
    rule: Rule,
    project: Option<ProjectRuleSetting>,
) -> fmt::Result {
    let text = describe_rule(rule);
    write!(
        output,
        "# {} ({})\n\n{}\n\nDefault level: ",
        rule.code(),
        text.name,
        text.summary
    )?;
    write_level(output, rule.default_level())?;
    let project_profile = project.and_then(|project| text.profile(project.language));
    if let Some(project) = project {
        match project_profile {
            Some(_) => {
                output.write_str(". Level in this project: ")?;
                write_level(output, project.level)?;
            }
            None => write!(
                output,
                ". The rule does not apply to {} projects",
                project.language.name()
            )?,
        }
    }
    write!(output, ".\n\n## Explanation\n\n{}\n", text.explanation)?;
    if let Some(profile) = project_profile {
        if let Some(details) = profile.details {
            write!(output, "\n{details}\n")?;
        }
        return write!(output, "\n## Fix\n\n{}\n", profile.fix);
    }
    for profile in text.profiles {
        write!(output, "\n## {}\n\n", profile.language.name())?;
        if let Some(details) = profile.details {
            write!(output, "{details}\n\n")?;
        }
        writeln!(output, "Fix: {}", profile.fix)?;
    }
    Ok(())
}

/// Writes a table with all rules as markdown.
pub fn write_rule_list<W: Write>(output: &mut W) -> fmt::Result {
    output.write_str(
        "| Code | Name | Rule violation | Languages | Default level |\n\
         | --- | --- | --- | --- | --- |\n",
    )?;
    for rule in Rule::ALL {
        let text = describe_rule(rule);
        write!(
            output,
            "| `{}` | `{}` | {} | ",
            rule.code(),
            text.name,
            text.summary
        )?;
        write_language_names(output, rule.languages())?;
        output.write_str(" | ")?;
        write_level(output, rule.default_level())?;
        output.write_str(" |\n")?;
    }
    Ok(())
}

/// The agent instructions before the language profiles.
const AGENT_INSTRUCTIONS: &str = "\
# presmod instructions for agents

This project follows the presentable modules convention. `presmod` checks the convention \
and shows a poster for each module.

## Convention

- Each source module has module docs that say what the module contains. The first \
paragraph of the module docs is one sentence.
- Each source module declares its public interface in a form that `presmod` can read \
without running the code. Each item that the module defines in its interface has item docs.
- A module imports modules only from its own package and from the packages that contain it. \
It imports only the items in the public interface of a module.
- Each source module with a defined item in its interface has a test module.
- Each test has docs that start with one sentence. This sentence is the title of the \
demonstration on the poster.
- The order of the tests in the test module tells a storyline. Put the basic use first and \
the edge cases later. A group of tests is a chapter.

";

/// The agent instructions after the language profiles and before the rule list.
const AGENT_WORKFLOW: &str = "\
## Workflow

1. Before you change a module, run `presmod show TARGET` and read the poster. TARGET is a \
module path or a file path. The poster contains the interface, the docs and the tests, so \
you do not need to read the full source and test module.
2. Change the code, the docs and the tests together.
3. Run `presmod check PATH ...` for the changed files, and fix each rule violation. Run \
`presmod explain CODE` for the details of a rule.
4. Run `presmod diff --print` and read the poster changes. Check that each changed function \
has a demonstration that calls it.

## Commands

- `presmod show TARGET` prints the poster for a module as markdown. Without TARGET, it \
prints the poster for the top-level package.
- `presmod check [PATH ...]` prints the rule violations. The exit status is 1 if it prints \
an error. Add `--output-format json` for a JSON list.
- `presmod diff [REVISION] [-- PATH ...]` prints the poster changes since REVISION as \
markdown. Without REVISION, it compares `HEAD` with the working tree. Add `--print` in a \
terminal.
- `presmod explain CODE` prints the full rule, its level and a fix.

## Rules

";

/// Returns the agent instructions for one language, as a markdown list.
fn describe_language_profile(language: Language) -> &'static str {
    match language {
        Language::Python => {
            "\
- The module docs are the module docstring, and the item docs are the docstrings of the \
classes, functions and attributes.
- The public interface is the literal `__all__` of the module, in its order.
- The test module is a test file in the mirrored location under the test root, or next to \
the module. A test function is a demonstration, and a test class is a chapter.
- A test file imports each item that it demonstrates from the module that defines it. It \
defines each helper and fixture above the tests that use it.
- The settings are in `[tool.presmod]` in `pyproject.toml`.
"
        }
        Language::Rust => {
            "\
- The module docs are the `//!` comments at the top of the file, and the item docs are the \
`///` comments above an item.
- The public interface contains the items that are not private and the items that `pub use` \
items bind, in the order of their declarations.
- The test module is the inline `#[cfg(test)] mod tests` at the end of the file. A \
`#[test]` function is a demonstration, and a module in `tests` is a chapter.
- Each module is in its own file. An `impl` block is in the module of its type, or for a \
trait `impl`, in the package of the trait or of the type.
- The settings are in `[package.metadata.presmod]` or `[workspace.metadata.presmod]` in \
`Cargo.toml`.
"
        }
        Language::Cpp => {
            "\
- The module docs are the first comment block in the header, and the item docs are the \
comment blocks above a declaration.
- The public interface contains the declarations at namespace level that are not `static`, \
not in an anonymous namespace and not in a `detail` or `internal` namespace, in the order \
of their declarations.
- The test module is a test file in the mirrored location under the test root. A test \
case is a demonstration, and a suite is a chapter.
- A header and the implementation files with the same name are one module.
- The settings are in `[cpp]` in `presmod.toml`.
"
        }
        Language::TypeScript => {
            "\
- The module docs are the first `/** */` comment in the file, and the item docs are the \
`/** */` comments above a declaration.
- The public interface contains the exported items, in the order of the exports. The `index` \
file in a directory is the package module.
- The test module is a test file with the suffix `.test` or `.spec`, next to the module, in \
`__tests__` or in the mirrored location under the test root. A `test` or `it` call is a \
demonstration, and a `describe` call is a chapter. The string in the call is its title.
- A module path has `/` as the separator, as in `demo/tokens`.
- The settings are in `[typescript]` in `presmod.toml`.
"
        }
    }
}

/// Writes the agent instructions as markdown, with one line for each rule.
///
/// With a project language, the instructions contain its profile and the rules that apply
/// to it, each with its fix. Without one, they contain every profile and every rule with
/// its languages.
pub fn write_agent_instructions<W: Write>(
    output: &mut W,
    project_language: Option<Language>,
) -> fmt::Result {
    output.write_str(AGENT_INSTRUCTIONS)?;
    match project_language {
        Some(language) => write!(
            output,
            "## Language profile\n\nThis is a {} project.\n\n{}\n",
            language.name(),
            describe_language_profile(language)
        )?,
        None => {
            output.write_str("## Language profiles\n\n")?;
            for language in Language::ALL {
                write!(
                    output,
                    "### {}\n\n{}\n",
                    language.name(),
                    describe_language_profile(language)
                )?;
            }
        }
    }
    output.write_str(AGENT_WORKFLOW)?;
    for rule in Rule::ALL {
        let text = describe_rule(rule);
        match project_language {
            Some(language) => {
                if let Some(profile) = text.profile(language) {
                    writeln!(
                        output,
                        "- `{}` {} Fix: {}",
                        rule.code(),
                        text.summary,
                        profile.fix
                    )?;
                }
            }
            None => {
                write!(output, "- `{}` {} Languages: ", rule.code(), text.summary)?;
                write_language_names(output, rule.languages())?;
                output.write_str(".\n")?;
            }
        }
    }
    write!(
        output,
        "\nRun `presmod explain CODE` for the full text of a rule.\n"
    )
}

#[cfg(test)]
mod tests {
    //! Shows how rule explanations, the rule list and the agent instructions are written.
    use super::{
        ProjectRuleSetting, Rule, RuleLevel, RuleProfile, RuleText, Severity, describe_rule,
        write_agent_instructions, write_rule_explanation, write_rule_list,
    };
    use crate::language::Language;
    use crate::testing::assert_write_errors_are_returned;

    /// Returns the setting for a project in `language` with the rule turned off.
    fn turned_off_in(language: Language) -> Option<ProjectRuleSetting> {
        Some(ProjectRuleSetting {
            language,
            level: RuleLevel::Off,
        })
    }

    /// The rule writers return the write errors of the output.
    #[test]
    fn write_errors_are_returned() {
        for project in [None, turned_off_in(Language::Python)] {
            for rule in [Rule::MissingModuleDocs, Rule::GeneratedTitle] {
                assert_write_errors_are_returned(|output| {
                    write_rule_explanation(output, rule, project)
                });
            }
        }
        assert_write_errors_are_returned(|output| {
            write_rule_explanation(output, Rule::MissingAll, turned_off_in(Language::Rust))
        });
        assert_write_errors_are_returned(write_rule_list);
        for language in [None, Some(Language::Rust)] {
            assert_write_errors_are_returned(|output| write_agent_instructions(output, language));
        }
    }

    /// In a project, a rule explanation shows both levels and the fix for the project language.
    #[test]
    fn an_explanation_in_a_project_has_its_level_and_fix() {
        let mut output = String::new();
        write_rule_explanation(
            &mut output,
            Rule::MissingTestModule,
            turned_off_in(Language::Rust),
        )
        .unwrap();
        assert!(
            output.starts_with(
                "# PMT001 (missing-test-module)\n\nA source module has a defined item"
            )
        );
        assert!(
            output.contains("Default level: error. Level in this project: off.\n\n## Explanation")
        );
        assert!(output.contains("The test module is the `tests` module"));
        assert!(output.contains("## Fix\n\nAdd `#[cfg(test)] mod tests"));
        assert!(!output.contains("test root"));
    }

    /// Without a project, a rule explanation shows the default level and each language.
    #[test]
    fn an_explanation_without_a_project_has_each_language() {
        let mut output = String::new();
        write_rule_explanation(&mut output, Rule::GeneratedTitle, None).unwrap();
        assert!(output.contains("Default level: warning.\n"));
        assert!(output.contains("## Python\n\nFix: Start the docstring"));
        assert!(output.contains("## Rust\n\nFix: Start the `///` comments"));
    }

    /// A rule that does not apply to the project language says so and shows its languages.
    #[test]
    fn an_explanation_for_another_language_says_so() {
        let mut output = String::new();
        write_rule_explanation(&mut output, Rule::MissingAll, turned_off_in(Language::Rust))
            .unwrap();
        assert!(output.contains("The rule does not apply to Rust projects.\n"));
        assert!(output.contains("## Python\n\nFix: Add `__all__"));
    }

    /// The rule list has one table row for each rule, after the two header lines.
    #[test]
    fn the_rule_list_has_a_row_for_each_rule() {
        let mut output = String::new();
        write_rule_list(&mut output).unwrap();
        assert_eq!(output.lines().count(), 2 + Rule::COUNT);
        assert!(output.contains("| `PMS002` | `hidden-item-import` |"));
        assert!(output.contains(" | Python, Rust | error |\n"));
    }

    /// In a project, the agent instructions list the rules for its language, each with a fix.
    #[test]
    fn the_agent_instructions_list_the_rules_for_the_language() {
        let mut output = String::new();
        write_agent_instructions(&mut output, Some(Language::Rust)).unwrap();
        assert!(output.contains("This is a Rust project."));
        assert!(!output.contains("### Python"));
        for rule in Rule::ALL {
            let line = format!("- `{}` ", rule.code());
            assert_eq!(output.contains(&line), rule.applies_to(Language::Rust));
        }
        assert!(output.contains("Fix: Add `///` comments"));
    }

    /// Without a project, the agent instructions contain every profile and every rule.
    #[test]
    fn the_agent_instructions_without_a_project_list_each_rule() {
        let mut output = String::new();
        write_agent_instructions(&mut output, None).unwrap();
        for language in Language::ALL {
            assert!(output.contains(&format!("### {}\n", language.name())));
        }
        for rule in Rule::ALL {
            assert!(output.contains(&format!("- `{}` ", rule.code())));
        }
        assert!(output.contains("Languages: Python, Rust.\n"));
    }

    /// A rule lists the languages that it has a profile for, such as only Python for `__all__`.
    #[test]
    fn a_rule_applies_to_its_languages() {
        assert_eq!(Rule::MissingModuleDocs.languages(), Language::ALL);
        assert!(Rule::MissingAll.applies_to(Language::Python));
        assert!(!Rule::MissingAll.applies_to(Language::Rust));
        assert!(Rule::GlobTestImport.applies_to(Language::Cpp));
        assert!(!Rule::HiddenItemImport.applies_to(Language::Cpp));
        assert_eq!(
            Rule::GlobReexport.languages(),
            [Language::Rust, Language::TypeScript]
        );
        assert!(!Rule::HiddenItemImport.applies_to(Language::TypeScript));
        for rule in Rule::ALL {
            let profiles = describe_rule(rule).profiles.iter();
            let languages: Vec<Language> = profiles.map(|profile| profile.language).collect();
            assert_eq!(languages, rule.languages());
        }
    }

    /// Each rule has a different name.
    #[test]
    fn rule_names_are_unique() {
        let texts: Vec<&RuleText> = Rule::ALL.iter().map(|rule| describe_rule(*rule)).collect();
        let mut names: Vec<&str> = texts.iter().map(|text| text.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Rule::COUNT);
    }

    /// A `RuleText` has a name, a summary, an explanation and a profile with a fix.
    #[test]
    fn a_rule_text_has_no_empty_part() {
        let text: &RuleText = describe_rule(Rule::MissingTestModule);
        assert_eq!(text.name, "missing-test-module");
        assert!(!text.summary.is_empty());
        assert!(!text.explanation.is_empty());
        let profile: &RuleProfile = text.profile(Language::Python).unwrap();
        assert!(profile.fix.starts_with("Create the test file"));
        assert!(
            describe_rule(Rule::MissingAll)
                .profile(Language::Rust)
                .is_none()
        );
    }

    /// A `Severity` has a lower case name, and the default level of a rule contains one.
    #[test]
    fn a_severity_has_a_name_and_is_part_of_a_default_level() {
        assert_eq!(Severity::Error.name(), "error");
        assert_eq!(Severity::Warning.name(), "warning");
        assert_eq!(
            Rule::MissingTestModule.default_level(),
            RuleLevel::Reported(Severity::Error)
        );
        assert_eq!(
            Rule::GeneratedTitle.default_level(),
            RuleLevel::Reported(Severity::Warning)
        );
    }
}
