# presmod

[![Documentation](https://img.shields.io/badge/docs-rustdoc-blue)](https://nardi.github.io/presmod/)

The *Presentable Modules* convention, or *PresMod* for short, is a way to structure a Python package so that its module layout reflects the architecture and behavior of the code in a systematic manner, which makes the code more accessible and easier to review.

The convention sets guidelines around how a module should be documented, how it should be tested, and how it should relate to other modules. If these are followed, a module (or package) can be effectively summarized into a document called a *poster*, which introduces the module, presents its public interface, and demonstrates its behavior. The hoped-for side effect is that the compilation of this poster as one document encourages developers to tie description, interface and tests together into a *storyline* that provides a better way for an unfamiliar reader to familiarize themselves with the code.

The `presmod` command line tool in this repository supports application of the convention by supplying a *linter* that checks whether it is followed, and a *viewer* that renders the poster for complying modules. It also provides a mode for viewing diffs, and a VS Code extension with linting and preview functionality.

This README introduces the tool and the convention, along with some examples. It also contains a [detailed definition of the convention](#the-presmod-convention), and a [section that motivates its design](#motivation) and expands on the principles behind it.

## Installation

`presmod` is written in Rust and installed from PyPI as a binary. It processes all code statically and does not run it, so has no dependency on the Python environment. Install it as a tool with `uv` or `pipx`, or run it once with `uvx`:

```sh
uv tool install presmod
pipx install presmod
uvx presmod check
```

`presmod` runs on Linux and macOS on x86-64 and ARM64, and on Windows on x86-64.

If you would like to use `pm` in place of `presmod`, you can add it as an alias:

```bash
presmod --add-alias
```

Use `presmod --remove-alias` to remove it.

The VS Code extension is on the Visual Studio Marketplace and on Open VSX under the name `nardi.presmod`.

## Usage

`presmod` offers the following:

- `presmod check`, which checks a project against [the convention](#the-presmod-convention) and reports each rule violation as an error or warning.
- `presmod show`, which shows the poster for a module as markdown or as an HTML page.
- `presmod diff`, which shows how a module poster changed between two git revisions, so a change can be reviewed at the level of the posters.
- A VS Code extension, with poster preview and linting functionality.

### Example project

The examples in this section use a project with the package `demo`, with the test files next to the source modules:

```text
pyproject.toml
src/
└── demo/
    ├── __init__.py
    ├── tokens.py
    └── test_tokens.py
```

The module `src/demo/tokens.py` contains this code:

```python
"""Splits source text into tokens for the parser."""

from dataclasses import dataclass

__all__ = ["tokenize", "Token"]


@dataclass
class Token:
    """A word in the source text."""

    text: str
    """The characters of the word."""


def tokenize(text: str) -> list[Token]:
    """Split `text` at whitespace."""
    return [Token(word) for word in text.split()]
```

Its test file `src/demo/test_tokens.py` has three tests divided over two classes, one for the basic use and one for edge cases:

```python
"""How `tokenize` turns source text into tokens."""

from demo.tokens import Token, tokenize

SAMPLE_TEXT = "a bc"


class TestBasics:
    """Plain input without surprises."""

    def test_words(self) -> None:
        """Words become tokens.

        Whitespace separates tokens and does not appear in the output.
        """
        assert [token.text for token in tokenize(SAMPLE_TEXT)] == ["a", "bc"]


class TestEdgeCases:
    """Inputs that tend to break tokenizers."""

    def test_empty(self) -> None:
        """Empty input returns no tokens."""
        assert tokenize("") == []

    def test_token(self):
        assert Token("a") == Token("a")
```

`src/demo/__init__.py` re-exports `tokenize` and `Token`. `presmod` finds the project root from the current directory, by looking for the nearest directory with a `pyproject.toml` file.

### Linting

`presmod check [path ...]` checks the files and directories that you give on the command line, or the whole project by default, against the PresMod convention rules. In the example, the last test has no docstring:

```console
$ presmod check
src/demo/test_tokens.py:26: warning[PM009] The test `test_token` has no docstring.
     Checked 3 files in 0ms
Found 0 errors and 1 warning.
```

The exit status is 0 when `presmod check` finds no error, and 1 when it finds an error. It is 2 when the command itself fails, for example because the configuration is invalid. With `--output-format json`, the result is a list of objects that can be processed by other tools:

```console
$ presmod check --output-format json --quiet
[
  {
    "code": "PM009",
    "severity": "warning",
    "path": "src/demo/test_tokens.py",
    "line": 26,
    "message": "The test `test_token` has no docstring."
  }
]
```

`presmod explain [rule]` can be used to get information on a rule and how to fix it.

### Posters

`presmod show [module path or file path]` shows the poster for a module. If given a test file, `presmod show` shows the poster for its source module, and without a target it shows the poster for the top-level package. `presmod demo.tokens` is short for `presmod show demo.tokens`.

In an interactive terminal, `presmod show` starts a local server and opens the poster in the browser, otherwise it prints the poster as markdown. `--print` and `--serve` select the mode explicitly:

````markdown
$ presmod show --print demo.tokens
# `tokens`

`demo.tokens`\
`src/demo/tokens.py`

Splits source text into tokens for the parser.

## Public interface

### `tokenize` {#tokenize}

```python
def tokenize(text: str) -> list[Token]
```

Split `text` at whitespace.

Re-exported as:

- `demo.tokenize`

Demonstrated in: [1](#TestBasics), [2.1](#TestEdgeCases.test_empty)

### `Token` {#Token}

```python
class Token
```

A word in the source text.

Re-exported as:

- `demo.Token`

Demonstrated in: [2.2](#TestEdgeCases.test_token)

## Demonstrations {#demonstrations}

How [`tokenize`](#tokenize) turns source text into tokens.

```python
from demo.tokens import Token, tokenize

SAMPLE_TEXT = "a bc"
```

### 1. Plain input without surprises {#TestBasics}

#### 1.1. Words become tokens {#TestBasics.test_words}

Whitespace separates tokens and does not appear in the output.

```python
assert [token.text for token in tokenize(SAMPLE_TEXT)] == ["a", "bc"]
```

### 2. Inputs that tend to break tokenizers {#TestEdgeCases}

#### 2.1. Empty input returns no tokens {#TestEdgeCases.test_empty}

```python
assert tokenize("") == []
```

#### 2.2. Token {#TestEdgeCases.test_token}

```python
assert Token("a") == Token("a")
```
````

The title of the last demonstration is autogenerated from the test name, because the test has no docstring. `--format html` prints the poster as an HTML fragment, generated from the markdown.

### Poster changes

`presmod diff` shows the changes between two revisions in terms of the module posters. A reviewer can explore a change this way to get an overview of a change without having to sift out details. The revision argument is specified as in `git diff`:

| Command | Old revision | New revision |
| --- | --- | --- |
| `presmod diff` | `HEAD` | The working tree |
| `presmod diff REV` | `REV` | The working tree |
| `presmod diff A..B` | `A` | `B` |
| `presmod diff A...B` | The merge base of `A` and `B` | `B` |

Paths after `--` limit the output to the modules whose source module or test file is below one of the paths. For example, `presmod diff main -- src/demo/tokens.py` shows only the changes in `demo.tokens`.

Suppose that `tokenize` in the example gets a separator argument, as in this diff of `src/demo/tokens.py`:

```diff
--- a/src/demo/tokens.py
+++ b/src/demo/tokens.py
@@ -14,6 +14,6 @@ class Token:
     """The characters of the word."""
 
 
-def tokenize(text: str) -> list[Token]:
-    """Split `text` at whitespace."""
-    return [Token(word) for word in text.split()]
+def tokenize(text: str, separator: str | None = None) -> list[Token]:
+    """Split `text` at `separator`, or at whitespace without a separator."""
+    return [Token(word) for word in text.split(separator)]
```

A new test `test_separator` in `TestBasics` demonstrates the argument. The poster diff for this file, printed as markdown, is then:

````markdown
$ presmod diff --print -- src/demo/tokens.py
# Poster changes since `HEAD`

1 module changed.

## `tokens`

`demo.tokens`\
`src/demo/tokens.py`

### Public interface

`tokenize`: the signature and the docstring changed.

```diff
-def tokenize(text: str) -> list[Token]
+def tokenize(text: str, separator: str | None = None) -> list[Token]
```

```diff
-Split `text` at whitespace.
+Split `text` at `separator`, or at whitespace without a separator.
```

### Demonstrations

1.2. A separator replaces the whitespace: added.

### Code changes

| Location | Lines | Demonstrations |
| --- | --- | --- |
| `tokenize` | +3 -3 | 1.1 (unchanged), 1.2 (added), 2.1 (unchanged) |
````

The "Code changes" table lists which demonstrations call each changed function, which helps notice when a change is not reflected in the test coverage. `--format json` and `--format html` print the changes as JSON or as an HTML fragment. `--check` sets the exit status to 1 when the change introduces a rule violation with the severity error.

### Coverage reports

`presmod` does not run tests. To check rule `PM015`, it can read a `coverage.py` JSON report that records for every line which test(s) execute it. With `pytest-cov`, these commands create the report and pass it to `presmod`:

```sh
pytest --cov=demo --cov-context=test
coverage json --show-contexts
presmod check --coverage coverage.json
```

Coverage is measured per-module (i.e. a module should test itself), as part of the convention.

### Coding agents

Instead of an MCP server, there is a special help command for coding agents so they can use the tool. You can (for example) add the following to your `AGENTS.md` file:

```markdown
This project follows the Presentable Modules convention. Run `presmod -h --agent` before you change code, and follow its instructions.
```

### Configuration

Settings are defined in the `[tool.presmod]` section(s) in `pyproject.toml`, and all of them are optional:

```toml
[tool.presmod]
# The top-level package. The default is the package with the project name, or the
# only package in `src/` or in the project root.
package = "demo"
# The test root for the mirrored layout. The default is the detected test root.
test-root = "tests/unit"
# The cache directory, relative to the project root.
cache-dir = ".presmod_cache"

[tool.presmod.lint]
# Which files `presmod check` checks, as glob patterns relative to the project root.
include = ["**/*.py"]
exclude = ["src/demo/_vendor/**"]

[tool.presmod.lint.rules]
PM010 = "error"
PM012 = "off"

[tool.presmod.lint.per-path-rules]
"src/demo/legacy/**" = { PM001 = "warning", PM005 = "warning" }
```

Rules can be set to 3 levels: `"error"`, `"warning"` or `"off"`. A level in `per-path-rules` replaces the project level for the files that match the pattern. This lets a project adopt the PresMod convention one part at a time, with some rules or some paths at `"warning"` or `"off"` at first.

The linter scope applies only to rule violations, so `presmod` still reads a file outside the scope for the posters. `presmod` skips files that git ignores, and hidden files and directories.

### VS Code extension

The presmod extension for VS Code provides preview functionality for the poster for the active Python file. It updates when the file is modified, and scrolls along. These commands control the preview:

- "presmod: Open Poster to the Side" (Ctrl+K V) opens the preview.
- "presmod: Toggle Poster Locking" keeps the preview on one module.
- "presmod: Toggle Poster Changes" switches the preview to the diff page for the module, with the old revision from the setting `presmod.diffBase`.
- "presmod: Show Poster Changes" opens the summary page of the changes.

The extension also shows rule violations in the Problems panel, following the configuration in `pyproject.toml`. The extension package bundles the `presmod` binary, but you can select a specific one with the `presmod.path` setting.

## The PresMod convention

This section defines the Presentable Modules convention. A project follows the convention when it meets each requirement below. A recommendation is marked as such, and a project can follow the convention without it. A requirement that `presmod check` checks is marked with the rule code(s), such as [`PM001`].

### Terminology

- A *package* is a directory with an `__init__.py` file. The *top-level package* is the package that the project distributes.
- A *source module* is a Python file in the top-level package or one of its subpackages, other than a test file or a `conftest.py` file. An `__init__.py` file is a source module.
- A *test file* is a Python file whose name starts with `test_`.
- A *defined name* is a name that a module binds at the top level with `def`, `class` or an assignment. A *re-exported name* is a name that a module imports from another module.
- The *public interface* of a module is the list of names in its `__all__`.
- A *demonstration* is a test function in a test file, and a *chapter* is a test class.
- The *poster* of a module is its module docstring, its public interface and its demonstrations, read in this order.
- The *storyline* of a package is the order in which a reader meets its parts.

### Module docstrings

1. Each source module has a module docstring. [`PM001`]
2. The first paragraph of the module docstring is the *summary* of the module. It is understandable without the rest of the docstring.
3. The module docstring states what the module provides, why it exists and why its boundaries are where they are.
4. The module docstring of an `__init__.py` file introduces the package, and states how its modules and subpackages divide the work.

### Public interface

1. Each source module assigns `__all__` at the top level. A module without public names still has to assign it, as in `__all__ = []`. [`PM002`]
2. `__all__` is assigned once, as a list or tuple of string literals. [`PM003`]
3. Each name in `__all__` is defined in the module or imported into it. [`PM004`]
4. The public interface contains only top-level names. The methods and attributes of a class are part of that class.
5. The order of `__all__` is the order of the public interface. Recommended: put the main names first and the names that support them after.
6. Each class, function and module-level attribute in `__all__` has a docstring that states what the object is, what its purpose is, and that motivates its existence.

### Test file location

1. Each source module with at least one defined name in `__all__` has a test file. A module whose `__all__` contains only re-exported names needs no test file. [`PM005`]
2. The name of the test file is `test_`, followed by the name of the source module without a leading underscore. The test file for an `__init__.py` file is `test_init.py`. Recommended: use `__init__.py` files only for re-exporting, so they don't need any tests/demonstrations.
3. The test file is in one of the two layouts below. In the *sibling* layout, the test file is in the directory of the source module. In the *mirrored* layout, the test file is below a test root, in a directory tree with the same structure as the top-level package.
4. Two source modules in one directory do not map to the same test file name, as `_tokens.py` and `tokens.py` would. [`PM007`]
5. Each test file maps to a source module. [`PM006`]

| Layout | Source module | Test file |
| --- | --- | --- |
| Sibling | `src/demo/tokens.py` | `src/demo/test_tokens.py` |
| Mirrored | `src/demo/syntax/_tokens.py` | `tests/syntax/test_tokens.py` |

### Test file content

1. Each test file has a module docstring, which introduces the demonstrations. [`PM008`]
2. Each test function is a demonstration, and each test class is a chapter. Test classes are not nested. [`PM011`]
3. Each test function and test class has a docstring. [`PM009`]
4. The first paragraph of the docstring of a test function or test class is one sentence, which is the title. A paragraph is one sentence when it ends with `.`, `?` or `!` and has no other sentence end outside code spans. [`PM010`]
5. The paragraphs after the title are the description. The description states why the behavior matters, or which case the test covers.
6. A test file reads from top to bottom. Its imports, helpers and fixtures are part of the demonstrations, at their positions in the file. With a variable for each fixture and each test parameter, the test file runs as a script in this order. Code that a reader does not need goes in a `conftest.py` file.
7. Recommended: start with the basic use, and put special cases and failures in later chapters.

### Coverage of the interface

1. Each defined name in `__all__` is used by at least one demonstration in the module's own test file. A demonstration uses a name through an import from the module, or from a package that re-exports the name. [`PM012`]
2. Together, the demonstrations in the module's own test file execute the code of each defined name in `__all__`. Line coverage with the test as context measures this requirement. [`PM015`]

### Storyline

The storyline has four levels:

| Level | Order |
| --- | --- |
| The modules and subpackages of a package | Dependencies before dependents, and alphabetical where the imports set no order |
| The names in a module | The order of `__all__` |
| The chapters in a test file | The order of the test classes in the file |
| The demonstrations in a chapter | The order of the test functions in the file |

The order of the modules follows from the imports at the top level of each module. An import inside a function does not count. When the imports form a cycle, dependencies in the cycle are removed in two steps:

1. Remove each dependency whose imported names the declarations of the public interface do not use. The declarations are the signatures, the annotations and the base classes of the names in `__all__`.
2. Remove each dependency whose imports are only in an `if TYPE_CHECKING:` block.

A cycle that remains after these steps is not allowed, because Python can fail when it imports the modules. [`PM014`]

### Docstring format

1. Docstrings are CommonMark markdown, with tables, task lists, strikethrough and heading attributes.
2. A reference link label is a dotted path, as in `[the parser][demo.parse]`. A label that starts with `.` is relative to the package that contains the module.
3. A code span that contains a name in the module's namespace or a dotted path in the project, such as `` `tokenize` `` or `` `demo.parse` ``, refers to that name.
4. Each reference link label and each dotted path in a code span resolves to a module or a name in the project. [`PM013`]
5. Math is written as `$...$` inline and as `$$...$$` for a display. A docstring with math is a raw string, as in `r"""..."""`, so that Python does not read `\f` in `\frac` as an escape sequence. [`PM016`]

## Motivation

### Semantic package structure

The main goal of the PresMod convention is to make the structure of a Python package clearer, by giving modules and packages a more defined semantic role. In many projects, the split of code into files and folders follows from a mix of design and convenience, and it is not always clear which of the two a given split came from. We think modules and packages can carry more of the design than they usually do. A module is then a unit of code with a stated purpose, a public interface and demonstrations of its behavior. A package is a group of such modules, with its own description and a storyline that orders them.

Class hierarchies in object-oriented design are one example of giving code units such a role, where each class represents a concept and inheritance expresses how the concepts relate. The PresMod convention aims for something similar, but it is not tied to a particular paradigm, so it applies in the same way to modules that contain classes, functions or both.

The convention is built from parts that Python projects already have: the module docstring, `__all__` and pytest tests. We avoided a new file format or a separate documentation tree, because anything that is kept apart from the code can get out of sync with it. The convention only asks that these parts are present, and that they are written for a reader who does not know the module yet.

### Multi-level code analysis

A framework that we find useful here is David Marr's levels of analysis[^1]. Marr described an information-processing system at three levels. The computational level is the problem that the system solves, and why. The algorithmic level is the representations and procedures that the system uses to solve it. The implementation level is the physical realization of these representations and procedures.

If the requirements of a piece of software are its computational level and its code is the implementation level, then the algorithmic level is the design that connects the two. This level often has no direct counterpart in the codebase. It is written down in design documents or diagrams that are kept separately from the code, or it is not written down at all. The PresMod convention is an attempt to bring more structure to the algorithmic level, within the codebase itself.

### Cohesive architecture

The parts of a package are not independent of each other, and we think the structure of the package should make the relations between them explicit. That is the reason for the storyline. A reader who follows it meets each module after the modules that it builds on, and in each module meets the main names before the names that support them. In the test file, the reader sees the typical use before the exceptions.

The order of the names and the tests is a choice of the author, and each choice tells the reader something. A module that lists its main class first in `__all__` shows which name matters most. A test file that groups the special cases in a later chapter shows what a typical use looks like before it shows what can go wrong.

The storyline also gives each docstring a role, which depends on its place in the order. The package docstring introduces the package, a module docstring explains what the module adds, and a test docstring explains why one behavior matters. Read in storyline order, from the package docstring to the last demonstration, the docstrings should form one connected text about the package. Each docstring can then build on the ones before it, in the same way that a chapter of a book builds on the chapters before it.

### Code accessibility

A poster is meant for a reader who is not yet familiar with the module. It should tell this reader what the module provides, which is the functional description that the overview and the public interface give. It should also tell the reader what behavior they can expect, which is the behavioral description that the demonstrations give. With both descriptions, the reader can decide whether they can use the module, and whether they need to read the code of the module at all. For a module that is presentable, we expect the answer to the second question to be no in most cases.

### Exhaustiveness

Unlike most documentation, a poster aims to be exhaustive. The demonstrations should demonstrate every name that the module exposes, and all behavior of the code in the module, in some sense of the word "all". [Coverage of the interface](#coverage-of-the-interface) states both requirements. `presmod check` reports a name that no demonstration uses as `PM012`, and with a coverage report it reports a name whose code no demonstration executes as `PM015`.

Exhaustiveness is what makes it reasonable to rely on the poster instead of the code. If the demonstrations cover every exposed name and all behavior of the module, a reader who uses the module through its public interface has little reason to read its code.

### Grounding

The use of files and folders as semantic units is meant to ground the algorithmic level in the implementation. A class diagram or an architecture document can describe a structure that is well defined and neat, while the implementation that it describes is organized differently. Because such a document is separate from the code, a change to one is not reflected in the other.

With the PresMod convention, the files are the implementation. Each module on a poster is a file in the package, and each package is a folder. It is therefore not possible to change the structure at the algorithmic level without changing the implementation to match. The reverse also holds, because moving code to another file changes the posters as well.

### LLM-assisted development

The convention is motivated by the pace of LLM-assisted development. When a large part of the code is produced with a large language model (LLM), the implementation level becomes too large and changes too often to follow by reading the code. Reviewing every change line by line does not scale to this pace, and the design of the software becomes hard to keep track of. We think this calls for a clearer design at the algorithmic level, so that the design can be followed and discussed at that level, and the implementation can be checked against it.

The module docstring, the public interface and the tests together contain this design for a module, but they are in different files, and no tool checks that all three exist. `presmod` shows the three parts on one page, and it reports the parts that are missing.

An LLM agent can use the same output. `presmod show` prints a poster as markdown when its output is not a terminal, so an agent can read the poster instead of the full source. `presmod check` lists the missing parts, so an agent can add them before a person reviews the code.

### Code written by people

The convention is not meant only for use by or with LLMs. For code that is written entirely by people, we believe it is a good standard as well, because a package with a clear algorithmic level is easier to learn, to review and to change. The pace of LLM-assisted development made the need more urgent, but the need was there before.

## License

`presmod` is available under the [Hippocratic License 3.0](https://github.com/nardi/presmod/blob/main/LICENSE.md).

[^1]: David Marr, *Vision: A Computational Investigation into the Human Representation and Processing of Visual Information*, chapter 1. W. H. Freeman, 1982. Reissued by The MIT Press in 2010, ISBN 978-0-262-51462-0.
