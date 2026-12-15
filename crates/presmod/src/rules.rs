//! Contains `Rule`, the rules of the convention with their text, and the agent
//! instructions, which `presmod explain` and `presmod -h --agent` print.
//!
//! The agent instructions contain one line for each rule, from the same text as
//! `presmod explain`. The instructions therefore always match the installed version.

use std::fmt::{self, Write};

impl Rule {
    /// Returns the level of the rule when `pyproject.toml` does not set one.
    pub fn default_level(self) -> RuleLevel {
        match self {
            Rule::MissingTestFileDocstring
            | Rule::MissingTestDocstring
            | Rule::GeneratedTitle
            | Rule::UndemonstratedName
            | Rule::UnresolvedReference
            | Rule::UncoveredName
            | Rule::MultiSentenceSummary
            | Rule::MissingEntryDocstring
            | Rule::LateTestDefinition => RuleLevel::Reported(Severity::Warning),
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

/// The configured level of a rule for one file, from the defaults or `[tool.presmod.lint]`.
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
    /// The reason for the rule and the details, as markdown paragraphs.
    pub explanation: &'static str,
    /// The usual fix, as markdown.
    pub fix: &'static str,
}

/// Returns the text for a rule.
pub fn describe_rule(rule: Rule) -> &'static RuleText {
    &RULE_TEXTS[rule.index()]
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
        fix: $fix:literal $(,)?
    }),* $(,)?) => {
        /// A rule of the convention.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub enum Rule {
            $(
                #[doc = concat!(
                    "`", $code, "` `", $name, "`: ", $summary,
                    "\n\n# Explanation\n\n", $explanation, "\n\n# Fix\n\n", $fix
                )]
                $variant,
            )*
        }

        impl Rule {
            /// The number of rules.
            pub const COUNT: usize = [$($code),*].len();

            /// All rules, in the order of their codes.
            pub const ALL: [Rule; Rule::COUNT] = [$(Rule::$variant),*];

            /// Returns the rule code, such as `PM001`.
            pub fn code(self) -> &'static str {
                const CODES: [&str; Rule::COUNT] = [$($code),*];
                CODES[self.index()]
            }
        }

        /// The text for each rule, in the order of the rule codes.
        static RULE_TEXTS: [RuleText; Rule::COUNT] = [$(RuleText {
            name: $name,
            summary: $summary,
            explanation: $explanation,
            fix: $fix,
        }),*];
    };
}

define_rules! {
    MissingModuleDocstring {
        code: "PM001",
        name: "missing-module-docstring",
        summary: "A source module has no module docstring.",
        explanation: "The module docstring is the overview on the poster. Its first paragraph is also the \
                      summary of the module in the table of contents and in the navigation.",
        fix: "Add a docstring at the top of the module. Start with one sentence that says what the module \
              contains, such as `\"\"\"Contains `tokenize`, which splits text into tokens.\"\"\"`.",
    },
    MissingAll {
        code: "PM002",
        name: "missing-all",
        summary: "A source module has no `__all__`.",
        explanation: "`__all__` is the public interface of the module. The poster shows an entry for each \
                      name in `__all__`, in the same order. A module without public names has the value `[]`.",
        fix: "Add `__all__ = [\"name\", ...]` after the imports, with the names that other modules use.",
    },
    NonLiteralAll {
        code: "PM003",
        name: "non-literal-all",
        summary: "A source module assigns a value to `__all__` that is not a list or tuple with only \
                  string literals.",
        explanation: "`presmod` reads the code and does not run it. It can therefore read `__all__` only \
                      when the value is a list or tuple of string literals. A computed value, or a later \
                      change with `+=` or `extend`, is not visible.",
        fix: "Write the names as string literals in one list, such as `__all__ = [\"parse\", \"tokenize\"]`.",
    },
    UnresolvedAllName {
        code: "PM004",
        name: "unresolved-all-name",
        summary: "`__all__` contains a name that the module does not define or import.",
        explanation: "A name in `__all__` that the module does not define or import causes an error in \
                      `from module import *`. The poster shows the entry with only its name.",
        fix: "Remove the name from `__all__`, or define or import it in the module. Check the spelling of \
              the name.",
    },
    MissingTestFile {
        code: "PM005",
        name: "missing-test-file",
        summary: "A source module has a defined name in `__all__` and no test file. A name that the module \
                  only re-exports does not count.",
        explanation: "The tests in the test file are the demonstrations on the poster. A test file is in \
                      the mirrored location under the test root, or next to the module. The message gives \
                      the expected path.",
        fix: "Create the test file at the expected path. Add a module docstring and one test for each \
              behavior that a reader must know.",
    },
    OrphanTestFile {
        code: "PM006",
        name: "orphan-test-file",
        summary: "A test file has no source module.",
        explanation: "A test file maps to the source module with the same name, in the mirrored location \
                      or next to it. A test file without a source module is not on a poster. This often \
                      occurs after a module is renamed or moved.",
        fix: "Rename or move the test file so that it matches its source module, as in `src/demo/tokens.py` \
              and `tests/demo/test_tokens.py`. Exclude the file in `[tool.presmod.lint]` if it is not a \
              test file for one module, such as an integration test.",
    },
    SharedTestFile {
        code: "PM007",
        name: "shared-test-file",
        summary: "Two source modules map to the same test file name.",
        explanation: "The modules `_tokens.py` and `tokens.py` both map to `test_tokens.py`, because the test \
                      file name does not contain the leading underscore. The test file then cannot belong to \
                      one poster, so neither poster has demonstrations.",
        fix: "Rename one of the modules.",
    },
    MissingTestFileDocstring {
        code: "PM008",
        name: "missing-test-file-docstring",
        summary: "A test file has no module docstring.",
        explanation: "The docstring of the test file is the introduction to the demonstrations on the \
                      poster.",
        fix: "Add a docstring that says what the demonstrations show, such as \
              `\"\"\"Demonstrations for `tokenize`.\"\"\"`.",
    },
    MissingTestDocstring {
        code: "PM009",
        name: "missing-test-docstring",
        summary: "A test function or test class has no docstring.",
        explanation: "The first docstring paragraph is the title of the demonstration or the chapter. \
                      Without a docstring, the poster shows a title that `presmod` creates from the function \
                      name, such as `Empty input` for `test_empty_input`.",
        fix: "Add a docstring that starts with one sentence that says what the test shows, such as \
              `\"\"\"Empty input returns no tokens.\"\"\"`.",
    },
    GeneratedTitle {
        code: "PM010",
        name: "generated-title",
        summary: "The first docstring paragraph for a test function or test class is not one sentence.",
        explanation: "The title of a demonstration is the first docstring paragraph when it is one sentence. \
                      Otherwise the poster shows a title that `presmod` creates from the function name, and \
                      the paragraph becomes the description.",
        fix: "Start the docstring with one sentence, and put the details in the next paragraphs.",
    },
    NestedTestClass {
        code: "PM011",
        name: "nested-test-class",
        summary: "A test file contains a nested test class.",
        explanation: "A test class is a chapter on the poster, and a chapter cannot contain another chapter. \
                      The poster shows the nested class as code.",
        fix: "Move the nested test class to the module level of the test file.",
    },
    UndemonstratedName {
        code: "PM012",
        name: "undemonstrated-name",
        summary: "A defined name in `__all__` has no demonstration that refers to it.",
        explanation: "Each interface entry links to the demonstrations that refer to the name. A \
                      demonstration refers to a name when its body uses the name and the test file imports \
                      the name from the module itself, as in `from demo.tokens import tokenize`. An import \
                      through a package that re-exports the name, as in `from demo import tokenize`, does \
                      not count.",
        fix: "Add a test that uses the name, or use the name in an existing test. Import the name from \
              the module itself.",
    },
    UnresolvedReference {
        code: "PM013",
        name: "unresolved-reference",
        summary: "A reference link label or code span does not resolve.",
        explanation: "A docstring can refer to a name with a reference link, such as `[parse][]`, or with a \
                      code span that contains a dotted path in the project, such as `` `demo.parse` ``. The \
                      poster shows the link only when the name resolves. A reference link label is a name in \
                      the namespace of the module or a full dotted path. A label that starts with `.` does \
                      not resolve.",
        fix: "Correct the name, or write the path from the top-level package.",
    },
    ImportCycle {
        code: "PM014",
        name: "import-cycle",
        summary: "Modules in one package form an import cycle that the removal steps do not remove.",
        explanation: "The storyline orders the modules in a package so that each module comes after the \
                      modules that it imports. An import inside a function does not count. In a cycle, the \
                      removal steps first remove each dependency whose imported names the interface \
                      declarations do not use. Then they remove each dependency whose imports are only in \
                      an `if TYPE_CHECKING:` block. The modules in a cycle that remains have no order in the \
                      storyline.",
        fix: "Move the shared code into a new module that both modules import, or move one import into the \
              function that uses it.",
    },
    UncoveredName {
        code: "PM015",
        name: "uncovered-name",
        summary: "No test in the module's own test file executes a defined name in `__all__`. This check \
                  needs a coverage report.",
        explanation: "`presmod check --coverage PATH` reads a coverage.py JSON report with test contexts. \
                      Create one with `pytest --cov --cov-context=test` and `coverage json --show-contexts`. \
                      Only the tests in the module's own test file count.",
        fix: "Add a test to the module's own test file that calls the name.",
    },
    EscapedMath {
        code: "PM016",
        name: "escaped-math",
        summary: "A docstring that is not a raw string contains math with a control character from an \
                  escape sequence, such as `\\f` in `\\frac`.",
        explanation: "In a docstring that is not a raw string, Python reads `\\f` as a form feed and `\\b` as \
                      a backspace. The math on the poster then contains a control character in place of the \
                      LaTeX command.",
        fix: "Add the prefix `r` to the docstring, as in `r\"\"\"...\"\"\"`.",
    },
    MultiSentenceSummary {
        code: "PM017",
        name: "multi-sentence-summary",
        summary: "The first paragraph of the module docstring of a source module is not one sentence.",
        explanation: "The first paragraph of the module docstring is the summary of the module. The table \
                      of contents and the navigation show the summary without the rest of the docstring. A \
                      paragraph is one sentence when it ends with `.`, `?` or `!` and has no other sentence \
                      end outside code spans.",
        fix: "Start the module docstring with one sentence that says what the module contains, and put \
              the details in the next paragraphs.",
    },
    MissingEntryDocstring {
        code: "PM018",
        name: "missing-entry-docstring",
        summary: "A defined name in `__all__` has no docstring.",
        explanation: "The docstring of a name is the text of its entry on the poster. A class or function \
                      has its docstring in its body. A module-level attribute has it as a string on the line \
                      below its assignment. A name that the module only re-exports does not count, because \
                      its docstring is in the module that defines it.",
        fix: "Add a docstring that says what the object is and what its purpose is. For an attribute, \
              add a string on the line below the assignment.",
    },
    LateTestDefinition {
        code: "PM019",
        name: "late-test-definition",
        summary: "A test, fixture or helper in a test file uses a module-level name that the file defines \
                  further down.",
        explanation: "A test file reads from top to bottom, and its helpers and fixtures are part of the \
                      demonstrations at their positions in the file. A use is a name in the body, the \
                      decorators or the default values of a top-level function or class. A parameter of a \
                      test or fixture is also a use when a module-level fixture has its name. The first \
                      binding of each module-level name counts.",
        fix: "Move the definition above the first test, fixture or helper that uses it.",
    },
    DownwardImport {
        code: "PM020",
        name: "downward-import",
        summary: "A module imports a module whose parent package is not its own package or one of its \
                  ancestors.",
        explanation: "An import goes up or sideways in the package tree, never down into another package. \
                      Code outside a package then uses only the names that the `__init__.py` file of the \
                      package re-exports. All project imports count, also imports in \
                      `if TYPE_CHECKING:` blocks and inside functions. The package of an `__init__.py` file \
                      is its own package, so it can import its own modules and subpackages. A test file is \
                      checked as if it were its source module.",
        fix: "Import the name from the package that contains the module, and re-export the name in the \
              `__init__.py` file of that package.",
    },
    HiddenNameImport {
        code: "PM021",
        name: "hidden-name-import",
        summary: "A project import takes a name that is not in the `__all__` of the module that it imports \
                  from.",
        explanation: "`__all__` is the public interface of a module, and an import of another name depends \
                      on a detail of the module. Only `from m import n` is checked. An import of a \
                      submodule, as in `from demo import tokens`, and a star import do not violate the rule. \
                      A module without a literal `__all__` is skipped, because `PM002` or `PM003` reports \
                      it. A test file also violates the rule when it imports a name from its own source \
                      module that is not in `__all__`, because a demonstration shows the interface.",
        fix: "Import a name that is in `__all__`, or add the name to the `__all__` of the module that \
              defines it.",
    },
}

impl Rule {
    /// Returns the position of the rule in `Rule::ALL`.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Returns the rule with the code `code`, if a rule has this code.
    ///
    /// The comparison ignores the letter case, so `pm001` is also a code.
    pub fn from_code(code: &str) -> Option<Rule> {
        Rule::ALL
            .into_iter()
            .find(|rule| rule.code().eq_ignore_ascii_case(code))
    }
}

/// Writes a rule level as a word.
fn write_level<W: Write>(output: &mut W, level: RuleLevel) -> fmt::Result {
    output.write_str(match level {
        RuleLevel::Off => "off",
        RuleLevel::Reported(Severity::Error) => "error",
        RuleLevel::Reported(Severity::Warning) => "warning",
    })
}

/// Writes the explanation for one rule as markdown, with the default level and the level
/// in the project.
pub fn write_rule_explanation<W: Write>(
    output: &mut W,
    rule: Rule,
    project_level: Option<RuleLevel>,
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
    if let Some(level) = project_level {
        output.write_str(". Level in this project: ")?;
        write_level(output, level)?;
    }
    write!(
        output,
        ".\n\n## Explanation\n\n{}\n\n## Fix\n\n{}\n",
        text.explanation, text.fix
    )
}

/// Writes a table with all rules as markdown.
pub fn write_rule_list<W: Write>(output: &mut W) -> fmt::Result {
    output.write_str(
        "| Code | Name | Rule violation | Default level |\n| --- | --- | --- | --- |\n",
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
        write_level(output, rule.default_level())?;
        output.write_str(" |\n")?;
    }
    Ok(())
}

/// The agent instructions before the rule list.
const AGENT_INSTRUCTIONS: &str = "\
# presmod instructions for agents

This project follows the presentable modules convention. `presmod` checks the convention \
and shows a poster for each module.

## Convention

- Each source module has a module docstring that says what the module contains. The first \
paragraph of the docstring is one sentence.
- Each source module has a literal `__all__`, which is its public interface. Each name that \
the module defines in `__all__` has a docstring.
- A module imports modules only from its own package and from the packages that contain it. \
It imports only the names in the `__all__` of a module.
- Each source module with a defined name in `__all__` has a test file. The test file is in \
the mirrored location under the test root, or next to the module.
- Each test has a docstring that starts with one sentence. This sentence is the title of \
the demonstration on the poster.
- The order of the tests in the test file tells a storyline. Put the basic use first and \
the edge cases later. A test class is a chapter.
- A test file imports each name that it demonstrates from the module that defines it. It \
defines each helper and fixture above the tests that use it.

## Workflow

1. Before you change a module, run `presmod show TARGET` and read the poster. TARGET is a \
dotted module path or a file path. The poster contains the interface, the docstrings and the \
tests, so you do not need to read the full source and test file.
2. Change the code, the docstrings and the tests together.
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

/// Writes the agent instructions as markdown, with one line for each rule.
pub fn write_agent_instructions<W: Write>(output: &mut W) -> fmt::Result {
    output.write_str(AGENT_INSTRUCTIONS)?;
    for rule in Rule::ALL {
        let text = describe_rule(rule);
        writeln!(
            output,
            "- `{}` {} Fix: {}",
            rule.code(),
            text.summary,
            text.fix
        )?;
    }
    write!(
        output,
        "\nRun `presmod explain CODE` for the full text of a rule.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::assert_write_errors_are_returned;

    #[test]
    fn write_errors_are_returned() {
        assert_write_errors_are_returned(|output| {
            write_rule_explanation(output, Rule::MissingTestFile, Some(RuleLevel::Off))
        });
        assert_write_errors_are_returned(write_rule_list);
        assert_write_errors_are_returned(write_agent_instructions);
    }

    #[test]
    fn an_explanation_contains_both_levels() {
        let mut output = String::new();
        write_rule_explanation(&mut output, Rule::MissingTestFile, Some(RuleLevel::Off)).unwrap();
        assert!(
            output.starts_with("# PM005 (missing-test-file)\n\nA source module has a defined name")
        );
        assert!(
            output.contains("Default level: error. Level in this project: off.\n\n## Explanation")
        );
        assert!(output.contains("## Fix\n\nCreate the test file"));
    }

    #[test]
    fn an_explanation_without_a_project_has_only_the_default_level() {
        let mut output = String::new();
        write_rule_explanation(&mut output, Rule::GeneratedTitle, None).unwrap();
        assert!(output.contains("Default level: warning.\n"));
    }

    #[test]
    fn the_rule_list_has_a_row_for_each_rule() {
        let mut output = String::new();
        write_rule_list(&mut output).unwrap();
        assert_eq!(output.lines().count(), 2 + Rule::COUNT);
        assert!(output.contains("| `PM021` | `hidden-name-import` |"));
    }

    #[test]
    fn the_agent_instructions_list_each_rule() {
        let mut output = String::new();
        write_agent_instructions(&mut output).unwrap();
        for rule in Rule::ALL {
            assert!(output.contains(&format!("- `{}` ", rule.code())));
        }
    }

    #[test]
    fn rule_names_are_unique() {
        let mut names: Vec<&str> = Rule::ALL
            .iter()
            .map(|rule| describe_rule(*rule).name)
            .collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Rule::COUNT);
    }
}
