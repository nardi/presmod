# presmod

`presmod` is a command line tool for the presentable modules convention in Python
projects. It checks the convention, and it creates a poster for each module. A poster
contains the module docstring, the public interface from `__all__` and the
demonstrations from the test file for the module. `presmod` is written in Rust and is
installed from PyPI. A VS Code extension shows the posters next to the editor and the
rule violations in the Problems panel.

## Purpose

### Package structure

The main goal of the presentable modules convention is to make the structure of a Python
package clearer, by giving modules and packages a more defined semantic role. In many
projects, the split of code into files and folders follows from a mix of design and
convenience, and it is not always clear which of the two a given split came from. We
think modules and packages can carry more of the design than they usually do. A module
is then a unit of code with a stated purpose, a public interface and demonstrations of
its behavior. A package is a group of such modules, with its own description and a
storyline that orders them.

Class hierarchies in object-oriented design are one example of giving code units such a
role, where each class represents a concept and inheritance expresses how the concepts
relate. The presentable modules convention aims for something similar, but it is not
tied to a particular paradigm, so it applies in the same way to modules that contain
classes, functions or both.

The convention is built from parts that Python projects already have, which are the
module docstring, `__all__` and pytest tests. We avoided a new file format or a separate
documentation tree, because anything that is kept apart from the code can get out of
sync with it. The convention only asks that these parts are present, and that they are
written for a reader who does not know the module yet.

### The algorithmic level

A framework that we find useful here is David Marr's levels of analysis [^marr]. Marr
described an information-processing system at three levels. The computational level is
the problem that the system solves, and why. The algorithmic level is the
representations and procedures that the system uses to solve it. The implementation
level is the physical realization of these representations and procedures.

If the requirements of a piece of software are its computational level and its code is
the implementation level, then the algorithmic level is the design that connects the
two. This level often has no direct counterpart in the codebase. It is written down in
design documents or diagrams that are kept separately from the code, or it is not
written down at all. The presentable modules convention is an attempt to bring more
structure to the algorithmic level, within the codebase itself.

[^marr]: David Marr, *Vision: A Computational Investigation into the Human
Representation and Processing of Visual Information*, chapter 1. W. H. Freeman, 1982.
Reissued by The MIT Press in 2010, ISBN 978-0-262-51462-0.

### Storyline

The parts of a package are not independent of each other, and we think the structure of
the package should make the relations between them explicit. The convention therefore
puts the parts of a package in a storyline, which is the order in which a reader meets
them. The storyline has four levels:

1. The modules and subpackages of a package, with dependencies before dependents, so
   that a reader meets each module after the modules that it builds on.
2. The names that a module exports, in the order of `__all__`.
3. The chapters of a test file, which group the demonstrations by test class.
4. The demonstrations in a chapter, in the order of the test file.

`presmod` derives the first level from the imports. The other three levels are choices
of the author, and each choice tells the reader something. A module that lists its main
class first in `__all__` and its helper functions after it shows which name matters
most. A test file that starts with the basic behavior and groups the special cases in a
later chapter shows what a typical use looks like before it shows the exceptions.

The storyline also determines how docstrings are used, because each docstring has a role
that depends on its place in the storyline. The docstring of a package introduces the
package and explains how its modules divide the work. The docstring of a module explains
what the module provides and why it is a separate module. The docstrings of the classes
and functions in the public interface describe what each object is. In the test file,
the module docstring introduces the demonstrations and a test class docstring introduces
a chapter. A test function docstring gives a demonstration its title, and explains why
the behavior that it shows matters.

Together, the order of the modules, the order of the names, the chapters and order of
the demonstrations and the docstrings at each level are what make a package presentable.
Read in storyline order, from the package docstring to the last demonstration, they
should form one connected text about the package. Each docstring can then build on the
ones before it, in the same way that a chapter of a book builds on the chapters before
it.

### Code accessibility

A poster is meant for a reader who is not yet familiar with the module. It should tell
this reader what the module provides, which is the functional description that the
overview and the public interface give. It should also tell the reader what behavior
they can expect, which is the behavioral description that the demonstrations give. With
both descriptions, the reader can decide whether they can use the module, and whether
they need to read the code of the module at all. For a module that is presentable, we
expect the answer to the second question to be no in most cases.

### Exhaustiveness

Unlike most documentation, a poster aims to be exhaustive. The demonstrations should
demonstrate every object that the module exposes, which is every name in `__all__`. They
should also demonstrate all behavior of the code in the module, in some sense of the
word "all". `PM012` reports a defined name in `__all__` that no demonstration refers to.
With a coverage report, `PM015` reports a defined name whose code no test in the
module's own test file executes. Line coverage is one reading of "all behavior", and
[Coverage reports](#coverage-reports) describes how to give `presmod` a report.

Exhaustiveness is what makes it reasonable to rely on the poster instead of the code. If
the demonstrations cover every exposed object and all behavior of the module, a reader
who uses the module through its public interface has little reason to read its code.

### Grounding

The use of files and folders as semantic units is meant to ground the algorithmic level
in the implementation. A class diagram or an architecture document can describe a
structure that is well defined and neat, while the implementation that it describes is
organized differently. Because such a document is separate from the code, a change to
one is not reflected in the other.

With the presentable modules convention, the files are the implementation. Each module
on a poster is a file in the package, and each package is a folder. It is therefore not
possible to change the structure at the algorithmic level without changing the
implementation to match. The reverse also holds, because moving code to another file
changes the posters as well.

### LLM-assisted development

The convention is motivated by the pace of LLM-assisted development. When a large part
of the code is produced with a large language model (LLM), the implementation level
becomes too large and changes too often to follow by reading the code. Reviewing every
change line by line does not scale to this pace, and the design of the software becomes
hard to keep track of. We think this calls for a clearer design at the algorithmic
level, so that the design can be followed and discussed at that level, and the
implementation can be checked against it.

The module docstring, the public interface and the tests together contain this design
for a module, but they are in different files, and no tool checks that all three exist.
`presmod` shows the three parts on one page, and it reports the parts that are missing.

An LLM agent can use the same output. `presmod show` prints a poster as markdown when
its output is not a terminal, so an agent can read the poster instead of the full
source. `presmod check` lists the missing parts, so an agent can add them before a
person reviews the code.

### Code written by people

The convention is not meant only for use by or with LLMs. For code that is written
entirely by people, we believe it is a good standard as well, because a package with a
clear algorithmic level is easier to learn, to review and to change. The pace of
LLM-assisted development made the need more urgent, but the need was there before.

## Installation

`presmod` is a single binary without Python code, and it does not import the code of the
project. It therefore does not need to be in the project environment. Install it as a
tool with uv or pipx, or run it once with `uvx`:

```sh
uv tool install presmod
pipx install presmod
uvx presmod check
```

PyPI has wheels for Linux (glibc and musl, x86-64 and AArch64), macOS (x86-64 and
AArch64) and Windows (x86-64). On other platforms, the installer builds the source
distribution, which requires a Rust toolchain.

The GitHub releases also contain an archive with the binary for each of these platforms,
and a file `SHA256SUMS` with the checksums.

To type `pm` in place of `presmod`, add an alias next to the installed command:

```sh
presmod --add-alias
```

The alias is a short launcher script. If `presmod` is uninstalled, the next run of `pm`
removes the launcher. `presmod --remove-alias` removes it at once. An alias needs an
installed `presmod`, so it is not available in a `uvx presmod` run.

The VS Code extension is on the Visual Studio Marketplace and on Open VSX under the name
`nardi.presmod`. [VS Code extension](#vs-code-extension) describes it.

## Convention

A project follows the presentable modules convention when each source module has these
parts:

- A module docstring in markdown. Its first paragraph is the summary, which appears in
  the table of contents for the package.
- An `__all__` that is a list or tuple of string literals. Each name in it is defined or
  imported in the module.
- A test file, if the module defines a name in `__all__`. Each test has a docstring
  whose first paragraph is one sentence, which is the title of the demonstration.

`presmod` finds the test file for a source module in one of two layouts. In the sibling
layout, the test file is in the same directory as the source module. In the mirrored
layout, the test file is below a test root, in a directory tree that has the same
structure as the package. `presmod` detects the test root, and the `test-root` setting
sets it explicitly.

| Layout | Source module | Test file |
| --- | --- | --- |
| Sibling | `src/demo/tokens.py` | `src/demo/test_tokens.py` |
| Mirrored | `src/demo/syntax/_tokens.py` | `tests/syntax/test_tokens.py` |

The test file name is `test_` followed by the source module name without a leading
underscore. The test file for an `__init__.py` file is `test_init.py`.

## Usage

The examples use a project with the package `demo` in the sibling layout. The module
`src/demo/tokens.py` contains this code:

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

The test file `src/demo/test_tokens.py` contains two chapters:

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

`src/demo/__init__.py` re-exports `tokenize` and `Token`. All commands find the project
root from the current directory, as the nearest directory with a `pyproject.toml` file.

### Rule violations

`presmod check` checks the whole project, or the files and directories on the command
line:

```console
$ presmod check
src/demo/test_tokens.py:26: warning[PM009] The test `test_token` has no docstring.
     Checked 3 files in 0ms
Found 0 errors and 1 warning.
```

The exit status is 0 when `presmod check` finds no error, 1 when it finds an error, and
2 when the command itself fails, for example for an invalid configuration. With
`--output-format json`, the result is a list of objects for other tools:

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

`presmod explain` prints a table with all 16 rules. `presmod explain PM009` prints one
rule, with an explanation and a fix.

### Posters

`presmod show` shows the poster for a module. The target is a dotted module path, a
source module, a test file or a package directory. For a test file, `presmod show` shows
the poster for its source module. Without a target, it shows the poster for the
top-level package. `presmod demo.tokens` is the same as `presmod show demo.tokens`.

In a terminal, `presmod show` starts a local server and opens the poster in the browser.
The page has a navigation column for the whole package, and it reloads when a project
file changes. In all other cases, for example in a pipe or an agent shell, it prints the
poster as markdown. `--print` and `--serve` select the mode explicitly:

````console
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

The title for the last demonstration is generated from the test name, because the test
has no docstring. `--format html` prints the poster as an HTML fragment in place of
markdown.

### Poster changes

`presmod diff` shows how the posters changed between two revisions. A reviewer can then
read a change at the algorithmic level: which entries and demonstrations changed, and
which demonstrations call each changed function. The command runs `git`, version 2.36 or
later. The revision argument has the forms of `git diff`:

| Command | Old revision | New revision |
| --- | --- | --- |
| `presmod diff` | `HEAD` | The working tree |
| `presmod diff REV` | `REV` | The working tree |
| `presmod diff A..B` | `A` | `B` |
| `presmod diff A...B` | The merge base of `A` and `B` | `B` |

Paths after `--` limit the output to the modules whose source module or test file is
below one of the paths. For example, `presmod diff main -- src/demo/tokens.py` shows
only the changes in `demo.tokens`.

In a terminal, `presmod diff` starts a local server and opens the diff pages in the
browser. The summary page lists the changed modules, and the page for a module shows its
poster with the deleted and the inserted blocks marked. When the new revision is the
working tree, the pages reload when a project file changes. In all other cases, the
command prints the changes as markdown. If `tokenize` in the example gets a separator
argument and a new demonstration, the markdown is:

````console
$ presmod diff --print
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

The table "Code changes" shows the demonstrations that call each changed function. A
changed function without a demonstration in the table is a place to ask for one. With
`--coverage`, the table also contains the demonstrations that execute an inserted line,
as in [Coverage reports](#coverage-reports). `--format json` prints the same changes as
one JSON object, and `--format html` prints the summary page, or the page for the one
module that the paths select, as an HTML fragment.

`--check` sets the exit status to 1 when the change introduces a rule violation with the
severity error. `--exit-code` sets the exit status to 1 when a poster changed. A GitHub
Actions job can add the poster changes of a pull request to the job summary, and fail
when the pull request introduces an error. The job needs the history of both branches to
find the merge base, so the checkout needs `fetch-depth: 0`:

```yaml
- uses: actions/checkout@v5
  with:
    fetch-depth: 0
- run: >
    uvx presmod diff --check origin/${{ github.base_ref }}...HEAD
    >> "$GITHUB_STEP_SUMMARY"
```

### Coverage reports

`presmod` does not run tests. For `PM015`, it reads a coverage.py JSON report that
records which test executes each line. With pytest-cov, create the report with these
commands:

```sh
pytest --cov=demo --cov-context=test
coverage json --show-contexts
presmod check --coverage coverage.json
```

Only the tests in the module's own test file count for its coverage, because the poster
shows only these tests.

### Agents

`presmod -h --agent` prints instructions for an LLM agent as markdown. They contain the
convention, a workflow, the commands and one line for each rule. A project therefore
needs only one line in its `AGENTS.md` or `CLAUDE.md` file:

```markdown
This project follows the presentable modules convention. Run `presmod -h --agent` before you change code, and follow its instructions.
```

## Configuration

The table `[tool.presmod]` in `pyproject.toml` contains the settings. All settings are
optional:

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
# The files that `presmod check` checks, as glob patterns relative to the project root.
include = ["**/*.py"]
exclude = ["src/demo/_vendor/**"]

[tool.presmod.lint.rules]
PM010 = "error"
PM012 = "off"

[tool.presmod.lint.per-path-rules]
"src/demo/legacy/**" = { PM001 = "warning", PM005 = "warning" }
```

A rule level is `"error"`, `"warning"` or `"off"`. A level in `per-path-rules` replaces
the project level for the files that match the pattern. A project can therefore adopt
the convention one part at a time, with some rules or some paths at `"warning"` or
`"off"` first.

The linter scope applies only to the rule violations. `presmod` still reads a file
outside the scope for the posters. `presmod` also skips the files that git ignores, and
hidden files and directories.

## VS Code extension

The presmod extension for VS Code shows the poster for the active Python file next to
the editor. The poster updates while you type, and it scrolls to the entry or
demonstration at the cursor. "presmod: Open Poster to the Side" (Ctrl+K V) opens the
preview, and "presmod: Toggle Poster Locking" keeps the preview on one module. "presmod:
Toggle Poster Changes" switches the preview to the diff page for the module, and
"presmod: Show Poster Changes" opens the summary page. The setting `presmod.diffBase`
selects the old revision.

The extension also shows the rule violations in the Problems panel, with the levels from
`pyproject.toml`. The extension package for each platform contains the `presmod` binary,
so the extension does not need a separate installation. The setting `presmod.path`
selects another binary.

## License

`presmod` is available under the [Hippocratic License 3.0](LICENSE.md).
