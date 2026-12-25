<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-for-dark-theme.svg">
  <img src="assets/logo-for-light-theme.svg" alt="" width="64" align="right">
</picture>

# presmod

[![Documentation](https://img.shields.io/badge/docs-rustdoc-blue)](https://nardi.github.io/presmod/)

The *Presentable Modules* convention, or *PresMod* for short, is a way to structure a package so that its module layout reflects the architecture and behavior of the code in a systematic manner, which makes the code more accessible and easier to review. The basic principles of the convention regarding modularization, documentation and test coverage are defined in a language-agnostic way, and they are used to define concrete rules for multiple languages. Currently there are rulesets for Python packages, Rust crates, C/C++ projects and JavaScript/TypeScript projects.

The convention sets guidelines around how a module should be documented, how it should be tested, and how it should relate to other modules. If these are followed, a module (or package) can be effectively summarized into a document called a *poster*, which introduces the module, presents its public interface, and demonstrates its behavior. The hoped-for side effect is that the compilation of this poster as one document encourages developers to tie description, interface and tests together into a *storyline* that provides a better way for an unfamiliar reader to familiarize themselves with the code.

The `presmod` command line tool in this repository supports application of the convention by supplying a *linter* that checks whether it is followed, and a *viewer* that renders the poster for complying modules. It also provides a mode for viewing diffs, and a VS Code extension with linting and preview functionality.

This README introduces the tool and the convention, along with some examples. It also contains a [detailed definition of the convention](#the-presmod-convention) with a [profile for each language](#language-profiles), and a [section that motivates its design](#motivation) and expands on the principles behind it.

## Installation

`presmod` is written in Rust and is distributed as one binary. It processes all code statically and does not run it, so it has no dependency on the execution environment for the project at hand. Install it from PyPI with `uv` or `pipx`, or from crates.io with `cargo binstall` or `cargo install`:

```sh
uv tool install presmod
pipx install presmod
cargo binstall presmod
cargo install presmod
```

`cargo binstall` downloads the binary from the GitHub release, and `cargo install` compiles it from source. The GitHub releases also contain an archive with the binary for each platform. To run `presmod` once without an installation, use `uvx presmod check`.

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

The examples in this section use a project with the package `demo`. The directory [`examples`](https://github.com/nardi/presmod/tree/main/examples) contains this project in Python, in Rust and in TypeScript. In each language, the module `demo.tokens` defines `tokenize` and `Token`, and the package `demo` re-exports both names. The tests for `demo.tokens` are divided over two chapters, one for the basic use and one for edge cases.

<details>
<summary>Python project</summary>

The test file is next to the source module:

```text
pyproject.toml
src/
└── demo/
    ├── __init__.py
    ├── tokens.py
    └── test_tokens.py
```

`src/demo/tokens.py`:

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

`src/demo/test_tokens.py`:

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

</details>

<details>
<summary>Rust project</summary>

The tests are in the inline `tests` module at the end of the source module:

```text
Cargo.toml
src/
├── lib.rs
└── tokens.rs
```

`src/tokens.rs`:

```rust ignore
//! Splits source text into tokens for the parser.

/// A word in the source text.
#[derive(Debug, PartialEq)]
pub struct Token {
    /// The characters of the word.
    pub text: String,
}

/// Splits `text` at whitespace.
pub fn tokenize(text: &str) -> Vec<Token> {
    text.split_whitespace()
        .map(|word| Token {
            text: word.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! How `tokenize` turns source text into tokens.

    const SAMPLE_TEXT: &str = "a bc";

    /// Plain input without surprises.
    mod basics {
        use super::SAMPLE_TEXT;
        use crate::tokens;

        /// Words become tokens.
        ///
        /// Whitespace separates tokens and does not appear in the output.
        #[test]
        fn words() {
            let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT)
                .into_iter()
                .map(|token| token.text)
                .collect();
            assert_eq!(texts, ["a", "bc"]);
        }
    }

    /// Inputs that tend to break tokenizers.
    mod edge_cases {
        use crate::tokens;

        /// Empty input returns no tokens.
        #[test]
        fn empty() {
            assert_eq!(tokens::tokenize(""), []);
        }

        #[test]
        fn token() {
            let token = tokens::Token {
                text: "a".to_string(),
            };
            assert_eq!(token.text, "a");
        }
    }
}
```

</details>

<details>
<summary>TypeScript project</summary>

The tests are in a file next to the source module:

```text
package.json
src/
├── index.ts
├── tokens.test.ts
└── tokens.ts
```

`src/tokens.ts`:

```typescript
/** Splits source text into tokens for the parser. */

/** A word in the source text. */
export interface Token {
  /** The characters of the word. */
  text: string;
}

/** Splits `text` at whitespace. */
export function tokenize(text: string): Token[] {
  return text
    .split(/\s+/)
    .filter((word) => word !== "")
    .map((word) => ({ text: word }));
}
```

`src/tokens.test.ts`:

```typescript
/** How `tokenize` turns source text into tokens. */

import { describe, expect, test } from "vitest";
import { Token, tokenize } from "./tokens";

const SAMPLE_TEXT = "a bc";

/** Plain input without surprises. */
describe("basics", () => {
  /**
   * Words become tokens.
   *
   * Whitespace separates tokens and does not appear in the output.
   */
  test("words", () => {
    const texts = tokenize(SAMPLE_TEXT).map((token) => token.text);
    expect(texts).toEqual(["a", "bc"]);
  });
});

/** Inputs that tend to break tokenizers. */
describe("edge cases", () => {
  /** Empty input returns no tokens. */
  test("empty", () => {
    expect(tokenize("")).toEqual([]);
  });

  test("token", () => {
    const token: Token = { text: "a" };
    expect(token.text).toBe("a");
  });
});
```

</details>

`presmod` finds the project root from the current directory. The project root is the nearest directory with a `pyproject.toml`, a `Cargo.toml` or a `package.json` file.

### Linting

`presmod check [path ...]` checks the files and directories that you give on the command line, or the whole project by default, against the PresMod convention rules. In the example, the last test has no docs:

```console
$ cd examples/python
$ presmod check
src/demo/test_tokens.py:26: warning[PMD004] The test `test_token` has no docstring.
     Checked 3 files in 0ms
Found 0 errors and 1 warning.
$ cd ../rust
$ presmod check
src/tokens.rs:54: warning[PMD004] The test `token` has no `///` comments.
     Checked 4 files in 0ms
Found 0 errors and 1 warning.
```

The exit status is 0 when `presmod check` finds no error, and 1 when it finds an error. It is 2 when the command itself fails, for example because the configuration is invalid. With `--output-format json`, the result is a list of objects that can be processed by other tools. These objects have the same structure for every language:

```console
$ presmod check --output-format json --quiet
[
  {
    "code": "PMD004",
    "severity": "warning",
    "path": "src/demo/test_tokens.py",
    "line": 26,
    "message": "The test `test_token` has no docstring."
  }
]
```

`presmod explain [rule]` can be used to get information on a rule and how to fix it, giving language-specific advice depending on the context.

### Posters

`presmod show [module path or file path]` shows the poster for a module. A module path on the command line uses the path syntax of the project language, as in `demo.tokens` in Python and `demo::tokens` in Rust. If you give the file of a test module, `presmod show` shows the poster for its source module. Without a target, it shows the poster for the top-level package. `presmod demo.tokens` is short for `presmod show demo.tokens`.

In an interactive terminal, `presmod show` starts a local server and opens the poster in the browser, otherwise it prints the poster as markdown. `--print` and `--serve` select the mode explicitly:

<details>
<summary>Python poster</summary>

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

</details>

<details>
<summary>Rust poster</summary>

````markdown
$ presmod show --print demo::tokens
# `tokens`

`demo::tokens`\
`src/tokens.rs`

Splits source text into tokens for the parser.

## Public interface

### `Token` {#Token}

```rust
pub struct Token {
    /// The characters of the word.
    pub text: String,
}
```

A word in the source text.

Re-exported as:

- `demo::Token`

Demonstrated in: [2.2](#edge_cases.token)

### `tokenize` {#tokenize}

```rust
pub fn tokenize(text: &str) -> Vec<Token>
```

Splits `text` at whitespace.

Re-exported as:

- `demo::tokenize`

Demonstrated in: [1](#basics), [2.1](#edge_cases.empty)

## Demonstrations {#demonstrations}

How `tokenize` turns source text into tokens.

```rust
const SAMPLE_TEXT: &str = "a bc";
```

### 1. Plain input without surprises {#basics}

```rust
use super::SAMPLE_TEXT;
use crate::tokens;
```

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

```rust
let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT)
    .into_iter()
    .map(|token| token.text)
    .collect();
assert_eq!(texts, ["a", "bc"]);
```

### 2. Inputs that tend to break tokenizers {#edge_cases}

```rust
use crate::tokens;
```

#### 2.1. Empty input returns no tokens {#edge_cases.empty}

```rust
assert_eq!(tokens::tokenize(""), []);
```

#### 2.2. Token {#edge_cases.token}

```rust
let token = tokens::Token {
    text: "a".to_string(),
};
assert_eq!(token.text, "a");
```
````

</details>

<details>
<summary>TypeScript poster</summary>

````markdown
# `tokens`

`demo/tokens`\
`src/tokens.ts`

Splits source text into tokens for the parser.

## Public interface

### `Token` {#Token}

```typescript
interface Token {
  /** The characters of the word. */
  text: string;
}
```

A word in the source text.

Re-exported as:

- `demo/Token`

Demonstrated in: [2.2](#edge-cases.token)

### `tokenize` {#tokenize}

```typescript
function tokenize(text: string): Token[]
```

Splits `text` at whitespace.

Re-exported as:

- `demo/tokenize`

Demonstrated in: [1](#basics), [2.1](#edge-cases.empty)

## Demonstrations {#demonstrations}

How [`tokenize`](#tokenize) turns source text into tokens.

```typescript
const SAMPLE_TEXT = "a bc";
```

### 1. Plain input without surprises {#basics}

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

```typescript
const texts = tokenize(SAMPLE_TEXT).map((token) => token.text);
expect(texts).toEqual(["a", "bc"]);
```

### 2. Inputs that tend to break tokenizers {#edge-cases}

#### 2.1. Empty input returns no tokens {#edge-cases.empty}

```typescript
expect(tokenize("")).toEqual([]);
```

#### 2.2. token {#edge-cases.token}

```typescript
const token: Token = { text: "a" };
expect(token.text).toBe("a");
```
````

</details>

The title of the last demonstration is created from the name of the test, because the test has no docs. `--format html` prints the poster as an HTML fragment, generated from the markdown.

### Poster changes

`presmod diff` shows the changes between two revisions in terms of the module posters. A reviewer can explore a change this way and get an overview without sifting out details. The revision argument works as in `git diff`:

| Command | Old revision | New revision |
| --- | --- | --- |
| `presmod diff` | `HEAD` | The working tree |
| `presmod diff REV` | `REV` | The working tree |
| `presmod diff A..B` | `A` | `B` |
| `presmod diff A...B` | The merge base of `A` and `B` | `B` |

In an interactive terminal, `presmod diff` opens the diff pages in the browser, starting at the poster of the top-level package, as `presmod show` does. The navigation marks each changed module with a letter. A module whose code changed but whose poster did not has a gray name. With `--print`, `presmod diff` writes all changed posters at once, in the order of the storyline. Paths after `--` limit the output to the modules whose source module or test module is below one of the paths.

Each poster is written as it is, with its changes marked. A run of changed blocks is a blockquote, in which removed text is struck through and added text is underlined. A changed code block is a line diff. `--context N` folds the unchanged blocks further than N blocks from a change, with 3 as the default, and `--context all` writes whole posters.

Suppose that `tokenize` in the example gets a separator argument, and that a new test in the first chapter demonstrates the argument. These patches contain the change:

<details>
<summary>Python patch</summary>

```diff
diff --git a/src/demo/test_tokens.py b/src/demo/test_tokens.py
--- a/src/demo/test_tokens.py
+++ b/src/demo/test_tokens.py
@@ -15,6 +15,10 @@ class TestBasics:
         """
         assert [token.text for token in tokenize(SAMPLE_TEXT)] == ["a", "bc"]
 
+    def test_separator(self) -> None:
+        """A separator replaces the whitespace."""
+        assert [token.text for token in tokenize("a,bc", ",")] == ["a", "bc"]
+
 
 class TestEdgeCases:
     """Inputs that tend to break tokenizers."""
diff --git a/src/demo/tokens.py b/src/demo/tokens.py
--- a/src/demo/tokens.py
+++ b/src/demo/tokens.py
@@ -13,6 +13,6 @@ class Token:
     """The characters of the word."""
 
 
-def tokenize(text: str) -> list[Token]:
-    """Split `text` at whitespace."""
-    return [Token(word) for word in text.split()]
+def tokenize(text: str, separator: str | None = None) -> list[Token]:
+    """Split `text` at `separator`, or at whitespace without a separator."""
+    return [Token(word) for word in text.split(separator)]
```

</details>

<details>
<summary>Rust patch</summary>

```diff
diff --git a/src/tokens.rs b/src/tokens.rs
--- a/src/tokens.rs
+++ b/src/tokens.rs
@@ -7,9 +7,14 @@ pub struct Token {
     pub text: String,
 }
 
-/// Splits `text` at whitespace.
-pub fn tokenize(text: &str) -> Vec<Token> {
-    text.split_whitespace()
+/// Splits `text` at `separator`, or at whitespace without a separator.
+pub fn tokenize(text: &str, separator: Option<&str>) -> Vec<Token> {
+    let words: Vec<&str> = match separator {
+        Some(separator) => text.split(separator).collect(),
+        None => text.split_whitespace().collect(),
+    };
+    words
+        .into_iter()
         .map(|word| Token {
             text: word.to_string(),
         })
@@ -32,7 +37,17 @@ mod tests {
         /// Whitespace separates tokens and does not appear in the output.
         #[test]
         fn words() {
-            let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT)
+            let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT, None)
+                .into_iter()
+                .map(|token| token.text)
+                .collect();
+            assert_eq!(texts, ["a", "bc"]);
+        }
+
+        /// A separator replaces the whitespace.
+        #[test]
+        fn separator() {
+            let texts: Vec<String> = tokens::tokenize("a,bc", Some(","))
                 .into_iter()
                 .map(|token| token.text)
                 .collect();
@@ -47,7 +62,7 @@ mod tests {
         /// Empty input returns no tokens.
         #[test]
         fn empty() {
-            assert_eq!(tokens::tokenize(""), []);
+            assert_eq!(tokens::tokenize("", None), []);
         }
 
         #[test]
```

</details>

<details>
<summary>TypeScript patch</summary>

```diff
diff --git a/src/tokens.test.ts b/src/tokens.test.ts
index 6a525a9..c712ae0 100644
--- a/src/tokens.test.ts
+++ b/src/tokens.test.ts
@@ -16,6 +16,12 @@ describe("basics", () => {
     const texts = tokenize(SAMPLE_TEXT).map((token) => token.text);
     expect(texts).toEqual(["a", "bc"]);
   });
+
+  /** A separator replaces the whitespace. */
+  test("separator", () => {
+    const texts = tokenize("a,bc", ",").map((token) => token.text);
+    expect(texts).toEqual(["a", "bc"]);
+  });
 });
 
 /** Inputs that tend to break tokenizers. */
diff --git a/src/tokens.ts b/src/tokens.ts
index 44e9fed..ed4d446 100644
--- a/src/tokens.ts
+++ b/src/tokens.ts
@@ -6,10 +6,10 @@ export interface Token {
   text: string;
 }
 
-/** Splits `text` at whitespace. */
-export function tokenize(text: string): Token[] {
+/** Splits `text` at `separator`, or at whitespace without a separator. */
+export function tokenize(text: string, separator?: string): Token[] {
   return text
-    .split(/\s+/)
+    .split(separator ?? /\s+/)
     .filter((word) => word !== "")
     .map((word) => ({ text: word }));
 }
```

</details>

The poster diff for `demo.tokens` is then:

<details>
<summary>Python poster changes</summary>

`````markdown
$ presmod diff --print -- src/demo/tokens.py
Poster changes since `HEAD`.

# `tokens`

`demo.tokens`\
`src/demo/tokens.py`

Splits source text into tokens for the parser.

## Public interface

### `tokenize` {#tokenize}

> ```diff
> -def tokenize(text: str) -> list[Token]
> +def tokenize(text: str, separator: str | None = None) -> list[Token]
> ```
>
> Split `text` at <ins>`separator`, or at</ins> whitespace <ins>without a separator</ins>.

Re-exported as:

- `demo.tokenize`

Demonstrated in: [1](#TestBasics), [2.1](#TestEdgeCases.test_empty)

*6 unchanged blocks*

## Demonstrations {#demonstrations}

*2 unchanged blocks*

### 1. Plain input without surprises {#TestBasics}

#### 1.1. Words become tokens {#TestBasics.test_words}

Whitespace separates tokens and does not appear in the output.

```python
assert [token.text for token in tokenize(SAMPLE_TEXT)] == ["a", "bc"]
```

> #### <ins>1.2. A separator replaces the whitespace</ins> {#TestBasics.test_separator}
>
> ```diff
> +assert [token.text for token in tokenize("a,bc", ",")] == ["a", "bc"]
> ```

### 2. Inputs that tend to break tokenizers {#TestEdgeCases}

#### 2.1. Empty input returns no tokens {#TestEdgeCases.test_empty}

```python
assert tokenize("") == []
```

*2 unchanged blocks*
`````

</details>

<details>
<summary>Rust poster changes</summary>

`````markdown
$ presmod diff --print -- src/tokens.rs
Poster changes since `HEAD`.

# `tokens`

`demo::tokens`\
`src/tokens.rs`

Splits source text into tokens for the parser.

## Public interface

*4 unchanged blocks*

- `demo::Token`

Demonstrated in: [2.2](#edge_cases.token)

### `tokenize` {#tokenize}

> ```diff
> -pub fn tokenize(text: &str) -> Vec<Token>
> +pub fn tokenize(text: &str, separator: Option<&str>) -> Vec<Token>
> ```
>
> Splits `text` at <ins>`separator`, or at</ins> whitespace <ins>without a separator</ins>.

Re-exported as:

- `demo::tokenize`

Demonstrated in: [1](#basics), [2.1](#edge_cases.empty)

## Demonstrations {#demonstrations}

*2 unchanged blocks*

### 1. Plain input without surprises {#basics}

```rust
use super::SAMPLE_TEXT;
use crate::tokens;
```

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

> ```diff
> -let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT)
> +let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT, None)
>      .into_iter()
>      .map(|token| token.text)
>      .collect();
>  assert_eq!(texts, ["a", "bc"]);
> ```
>
> #### <ins>1.2. A separator replaces the whitespace</ins> {#basics.separator}
>
> ```diff
> +let texts: Vec<String> = tokens::tokenize("a,bc", Some(","))
> +    .into_iter()
> +    .map(|token| token.text)
> +    .collect();
> +assert_eq!(texts, ["a", "bc"]);
> ```

### 2. Inputs that tend to break tokenizers {#edge_cases}

```rust
use crate::tokens;
```

#### 2.1. Empty input returns no tokens {#edge_cases.empty}

> ```diff
> -assert_eq!(tokens::tokenize(""), []);
> +assert_eq!(tokens::tokenize("", None), []);
> ```

#### 2.2. Token {#edge_cases.token}

```rust
let token = tokens::Token {
    text: "a".to_string(),
};
assert_eq!(token.text, "a");
```
`````

</details>

<details>
<summary>TypeScript poster changes</summary>

`````markdown
Poster changes since `HEAD`.

# `tokens`

`demo/tokens`\
`src/tokens.ts`

Splits source text into tokens for the parser.

## Public interface

*4 unchanged blocks*

- `demo/Token`

Demonstrated in: [2.2](#edge-cases.token)

### `tokenize` {#tokenize}

> ```diff
> -function tokenize(text: string): Token[]
> +function tokenize(text: string, separator?: string): Token[]
> ```
>
> Splits `text` at <ins>`separator`, or at</ins> whitespace <ins>without a separator</ins>.

Re-exported as:

- `demo/tokenize`

Demonstrated in: [1](#basics), [2.1](#edge-cases.empty)

## Demonstrations {#demonstrations}

*2 unchanged blocks*

### 1. Plain input without surprises {#basics}

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

```typescript
const texts = tokenize(SAMPLE_TEXT).map((token) => token.text);
expect(texts).toEqual(["a", "bc"]);
```

> #### <ins>1.2. A separator replaces the whitespace</ins> {#basics.separator}
>
> ```diff
> +const texts = tokenize("a,bc", ",").map((token) => token.text);
> +expect(texts).toEqual(["a", "bc"]);
> ```

### 2. Inputs that tend to break tokenizers {#edge-cases}

#### 2.1. Empty input returns no tokens {#edge-cases.empty}

```typescript
expect(tokenize("")).toEqual([]);
```

*2 unchanged blocks*
`````

</details>

`--format json` and `--format html` print the changes as JSON or as HTML fragments. `--check` sets the exit status to 1 when the change introduces a rule violation with the severity error.

### Mixed projects

A project root can have a `presmod` table in more than one configuration file. For example, a Python package with a Rust extension has a `pyproject.toml` and a `Cargo.toml` in the same directory. In that case, `presmod check` will check the files for each language and print all rule violations in one list. The exit status is 1 when the check finds an error in any language.

Each table has its own `package` setting, which selects the top-level package or the crate to check. To limit the check to one language, use `--language python`, `--language rust`, `--language cpp` or `--language typescript`. This also works when the project file of the language has no `presmod` table. Each language has its own cache in a subdirectory of its cache directory, such as `.presmod_cache/rust`. There are no rules that compare the files of different languages.

All other commands are single-language. They'll raise an error if no language is selected and the project root has a `presmod` table for more than one language.

### Coverage reports

The analysis that `presmod` performs is entirely static, and so it does not actually run any test code. However, it is a goal of the PresMod convention to use a systematic structure to ensure good test coverage, as in rule [`PMC002`](#pmc002). To check this rule, `presmod` can read a coverage report with `presmod check --coverage`. The format of the report depends on the language. For a [mixed project](#mixed-projects), repeat the `--coverage` argument with one report file for each language. Coverage is measured per module (i.e. a module should test itself), as part of the convention.

#### Python

`presmod` can parse a `coverage.py` JSON report, which records for every line which test(s) execute it. With `pytest-cov`, these commands create the report and pass it to `presmod`:

```sh
pytest --cov=demo --cov-context=test
coverage json --show-contexts
presmod check --coverage coverage.json
```

#### Rust

`presmod` can parse a JSON report generated by `cargo llvm-cov --json`. This report has no information about which test executes a line. A line counts as executed when any test in the run executes it, so a test in another module can satisfy [`PMC002`](#pmc002) for a module. To limit this, run the tests of one module with `cargo llvm-cov --json -- module::tests` and check the report for that module. The `diff` command cannot relate demonstrations to changed lines with a Rust report.

To check per-module coverage for a whole project you can for example use a small shell script:

```sh
for file in $(find src -name '*.rs' ! -name lib.rs ! -name main.rs); do
  # Turn a path such as `src/a/b.rs` or `src/a/b/mod.rs` into the module path `a::b`.
  module=$(echo "$file" | sed 's|^src/||; s|\.rs$||; s|/mod$||; s|/|::|g')
  cargo llvm-cov --json --output-path coverage.json -- "$module::tests"
  presmod check --coverage coverage.json "$file"
done
```

#### JavaScript and TypeScript

`presmod` can parse an Istanbul JSON report, which Vitest and Jest can write with their `json` coverage reporter. A line counts as executed when a statement that starts on it has run. As with Rust, the report has no information about which test executes a line, and the `diff` command cannot relate demonstrations to changed lines.

```sh
vitest run --coverage --coverage.reporter=json
presmod check --coverage coverage/coverage-final.json
```

### Coding agents

Instead of an MCP server, there is a special help command for coding agents so they can use the tool effectively. When used in a project, it describes the convention using the profile and the rules for the language of the project. You can (for example) add the following to your `AGENTS.md` file:

```markdown
This project follows the Presentable Modules convention. Run `presmod -h --agent` before you change code, and follow its instructions.
```

### Configuration

Settings are defined in a `presmod` table in a TOML configuration file. There is a complete set of default settings, so you can also run `presmod` without any configuration. Which configuration file is used and the name of the settings table depend on the language:

| Language | Project file | Table |
| --- | --- | --- |
| Python | `pyproject.toml` | `[tool.presmod]` |
| Rust | `Cargo.toml` | `[package.metadata.presmod]` or `[workspace.metadata.presmod]` |
| C/C++ | `presmod.toml` | `[cpp]` |
| JavaScript/TypeScript | `presmod.toml` | `[typescript]` |

Instead of the project file, a `presmod.toml` file in the project root can contain the settings for any language. In this file, the table is named after the language: `[python]`, `[rust]`, `[cpp]` or `[typescript]`. The content of the table is the same as in the project file, and the example below applies to it as well. If both the project file and `presmod.toml` contain the settings for one language, `presmod` reports an error and does not merge them.

`presmod` detects the languages of a project from the project files in the project root. If one project file with a `presmod` table or a table in `presmod.toml` is found, that language profile will be used. If the project root contains more than one project file and none of them has the table, `presmod` reports an error. [Mixed projects](#mixed-projects) can have the table in multiple project files. A C/C++ project has no project file, so `presmod` also selects C/C++ when the project root contains a build file and no other language is selected. The [C/C++ profile](#cc) lists the build files. A `package.json` file selects JavaScript/TypeScript only when no directory above it has a project in another language.

The example below uses the table names for Python. In `Cargo.toml`, `[tool.presmod.lint]` is `[package.metadata.presmod.lint]`, and the same holds for the other tables:

```toml
[tool.presmod]
# The top-level package. The default is the package with the project name, or the
# only package in `src/` or in the project root.
package = "demo"
# The test root for the mirrored layout, only for Python. The default is the
# detected test root.
test-root = "tests/unit"
# The cache directory, relative to the project root.
cache-dir = ".presmod_cache"

[tool.presmod.lint]
# Which files `presmod check` checks, as glob patterns relative to the project root.
# The default for Python includes the Cython files: `**/*.{py,pyx,pxd,pyi}`.
include = ["**/*.py"]
exclude = ["src/demo/_vendor/**"]

[tool.presmod.lint.rules]
PMD006 = "error"
PMC001 = "off"

[tool.presmod.lint.per-path-rules]
"src/demo/legacy/**" = { PMD001 = "warning", PMT001 = "warning" }
```

Rules can be set to 3 levels: `"error"`, `"warning"` or `"off"`. A level in `per-path-rules` replaces the project level for the files that match the pattern. This lets a project adopt the PresMod convention one part at a time, with some rules or some paths at `"warning"` or `"off"` at first.

The linter scope applies only to rule violations, so `presmod` still reads a file outside the scope for the posters. `presmod` skips files that git ignores, and hidden files and directories.

### VS Code extension

The presmod extension for VS Code shows the poster for the active source file in a poster editor. The poster updates when the file is modified, scrolls along with the cursor, and uses the token colors from the color theme. Links between posters are recorded in the editor history, so Back and Forward move between posters. These commands control the poster editor:

- "presmod: Open Poster" (Ctrl+Shift+V) opens the poster editor in a new tab, and "presmod: Open Poster to the Side" (Ctrl+K V) opens it beside the editor.
- "presmod: Open Project Poster" opens the poster for the top-level package of the project.
- "presmod: Toggle Poster Locking" keeps the poster editor on one module.
- "presmod: Toggle Poster Changes" switches the poster editor to the diff page for the module. The old revision is in the setting `presmod.diffBase`, and is `HEAD` when the setting is empty.
- "presmod: Show Poster Changes" opens the diff page for the active source file, or for the top-level package without such a file. The Source Control view also has this command in the context menu for a file.
- "presmod: Show Poster Changes with Revision..." opens the diff page against an old revision that you select or type.

A double-click on a word in the poster selects that word in the source file.

The extension also shows rule violations in the Problems panel, following the configuration in the project file. The extension package bundles the `presmod` binary, but you can select a specific one with the `presmod.path` setting.

## The PresMod convention

This section defines the Presentable Modules convention. The convention is stated in terms that apply to each supported language. A [*language profile*](#language-profiles) maps these terms to one language, and adds the requirements that apply only to that language.

A project follows the convention when it meets each numbered *requirement* below and in the profile for its language. Each requirement specifies the code of the linter rule that checks it, such as [`PMD001`](#pmd001). When the rule differs per language, the requirement specifies the rule for each language. Some parts are only *recommendations* instead of requirements, generally because they have a measure of subjectivity and/or cannot be checked by the linter. We say a project conforms to the PresMod convention if all requirements are followed, recommendations are optional.

### Terminology

- The *current project* is the code that `presmod` checks. A *module* is a unit of code with its own docs, such as a `.py` file or a `.rs` file.
- A *source module* is a module in the current project that contains code of the project. A *test module* is a module that tests one source module. Like a source module, a test module has module docs, but it has demonstrations (i.e. tests) instead of a public interface.
- A *package* is a group of source modules and nested packages, which are its *subpackages*. The *top-level package* is the root package that the current project distributes. A *package module* is the source module that defines the docs and public interface for the package.
- A module *belongs to* the package that contains it. A package module belongs to the package that it defines. A test module belongs to the package of its source module.
- A *module path* is the name of a module in the syntax of the language, as in `demo.tokens` in Python and `demo::tokens` in Rust.
- *Module docs* are the documentation for a module as a whole. *Item docs* are the documentation for one defined item. The docs for a demonstration or a chapter are also item docs.
- A *defined item* is an object that a module defines at the top level, such as a function, class, type or constant. A *re-exported item* is an item that a module imports from another module.
- The *public interface* of a module is a list of the items that it exposes, in a fixed order. It contains only the top-level items themselves, so even if a class is part of the interface, its attributes and methods are not.
- A *demonstration* is a test in a test module, and demonstrations can be divided into groups called *chapters*.
- The *poster* of a source module is a document that combines its module docs, its public interface, and the demonstrations in its test module.
- The *storyline* of a package is the path a reader takes through the subpackages, modules and code.
- A paragraph is *one sentence* when it ends with `.`, `?` or `!` and has no other sentence end outside code spans.

### Module docs

1. Each source module has module docs. [`PMD001`](#pmd001)
2. The first paragraph of the module docs is one sentence, which is the *summary* of the module. [`PMD005`](#pmd005)

Recommendations:

- Write the summary so that it is understandable without the rest of the module docs.
- Let the rest of the module docs state what the module provides, why it exists and why its boundaries are where they are.
- In the package module, introduce the package and state how its modules and subpackages divide the work.

### Public interface

1. Each source module lists each item in its public interface explicitly, so that `presmod` can read the list from the module itself. [Python: [`PMI001`](#pmi001), [`PMI002`](#pmi002). Rust: [`PMI004`](#pmi004)]
2. Each item in the public interface is defined in the module or imported into it. [`PMI003`](#pmi003)
3. Each defined item in the public interface has item docs. [`PMD002`](#pmd002)

Recommendations:

- Put the main items (i.e. those most important for a user) first in the public interface, and the items that support them after.
- Let the item docs for each item state what the object is and what its purpose is, and motivate its existence.

### Imports

A *project import* is an import of a source module in the current project. A test module belongs to the package of its source module, so a test module can import what its source module can import.

1. A module imports only modules that belong to the package of the importing module or to an ancestor of that package. In other words, an import goes up or sideways in the package tree, never down. [`PMS001`](#pms001)
2. An item imported from a source module in the current project, as in `from demo.tokens import tokenize` or `use crate::tokens::tokenize`, is part of the public interface of that module. An import of a module, as in `from demo import tokens` or `use crate::tokens`, has no such limit. [`PMS002`](#pms002)

Recommendations:

- When code in another package uses an item, the package module of the package that contains the defining module re-exports the item.

### Test module location

1. Each source module with at least one defined item in its public interface has a test module. A module whose public interface contains only re-exported items needs no test module. [`PMT001`](#pmt001)
2. Each test module has the location that the language profile requires. [Python: [`PMT003`](#pmt003), [`PMT004`](#pmt004). Rust: [`PMT002`](#pmt002)]

Recommendations:

- Use the package modules only for re-exports, so that they need no test module.

### Test module content

The paragraphs after the title in the docs for a demonstration are the *description*. A test module reads from top to bottom. Its imports, helpers and other definitions are part of the demonstrations, at their positions in the file.

1. Each test module has module docs, which introduce the demonstrations. [`PMD003`](#pmd003)
2. Chapters are not nested. [`PMT005`](#pmt005)
3. Each demonstration and each chapter has item docs. [`PMD004`](#pmd004)
4. The first paragraph of the item docs for a demonstration or a chapter is one sentence, which is the *title*. [`PMD006`](#pmd006)

Recommendations:

- Let the description state why the behavior matters, or which case the test covers.
- Order the demonstrations so that the test module tells one story, and group related demonstrations in chapters.
- Start with the basic use, and put special cases and failures in later chapters.

### Coverage of the interface

1. Each defined item in the public interface is used by at least one demonstration in the module's own test module. A use in the code between the demonstrations, such as a helper in the same test module, also counts. A use in another file does not count, because the poster does not show that file. [`PMC001`](#pmc001)
2. Together, the demonstrations in the module's own test module execute the code of each defined item in the public interface. This can be validated by running the tests in the module's own test module while measuring line coverage of only the source module. [`PMC002`](#pmc002)

### Storyline

The storyline has four levels:

| Level | Order |
| --- | --- |
| The modules and subpackages of a package | Dependencies before dependents, and alphabetical where the imports set no order |
| The items in a module | The order of the public interface |
| The chapters in a test module | The order of the chapters in the file |
| The demonstrations in a chapter | The order of the demonstrations in the file |

The order of the modules follows from the imports at the top level of each module. An import inside a function does not count. When the imports form a cycle, each dependency in the cycle whose imported items the declarations of the public interface do not use is removed. The language profile defines the declarations, and it can add more removal steps.

1. No import cycle remains after the removal steps, so that the storyline has an order for every module. [`PMS003`](#pms003)

### Documentation format

Module docs and item docs are CommonMark markdown, with tables, task lists, strikethrough and heading attributes. A reference link label is a path in the syntax of the project language, as in `[the parser][demo.parse]` in Python and `[the parser][crate::parse]` in Rust. A code span refers to a name when it contains a name in the module's namespace or a path in the project, such as `` `tokenize` ``, `` `demo.parse` `` or `` `crate::parse` ``. Math is written as `$...$` inline and as `$$...$$` for a display.

1. Each reference link label and each path in a code span resolves to a module or an item in the project. [`PMD007`](#pmd007)

### Language profiles

A language profile maps the terms of the convention to one language. It also adds the requirements that only apply to that language. This table has a row for each term above that depends on the language. The poster, the storyline and a sentence are the same for each language:

| Term | Python | Rust | C/C++ | JavaScript/TypeScript |
| --- | --- | --- | --- | --- |
| Current project | The directory with the `pyproject.toml` file | The directory with the `Cargo.toml` file | The directory with a build file, such as `CMakeLists.txt` | The directory with a `package.json` file |
| Module | `.py` or `.pyx` file | `.rs` file, and the inline `tests` module | Header with its implementation files, or a source file without a header | `.ts` or `.js` file, or a file with a related extension |
| Source module | `.py` or `.pyx` file that is not a test file | `.rs` file | Module that is not a test file | Module that is not a test file |
| Test module | Test file | Inline `#[cfg(test)] mod tests` | Test file | Test file |
| Package | Directory with an `__init__.py` file | Package module together with the directory of its submodules | Directory that contains modules | Directory that contains modules |
| Top-level package | The package that the `package` setting selects | The crate | The package that the `package` setting selects | The package that the `package` setting selects |
| Package module | `__init__.py` file | `lib.rs`, `x/mod.rs`, or `x.rs` together with the directory `x/` | Header `x.h` next to the directory `x/`, or a virtual module without a file | `index` file, or a virtual module without a file |
| Module path | `demo.tokens` | `demo::tokens` | `demo::tokens` | `demo/tokens` |
| Module docs | Module docstring | `//!` comments | First comment block in the header | First `/** */` comment in the file |
| Item docs | Docstring | `///` comments | Comment block above the declaration | `/** */` comment above the declaration |
| Defined item | Function, class or attribute at the top level | Function, struct, enum, trait, constant or other named item at the top level | Function, class, struct, enum, variable or other declaration at namespace level | Function, class, interface, type, enum, namespace or variable at the top level |
| Re-exported item | Item that an import binds | Item that a `pub use` item binds | None, because `presmod` does not read `using` declarations as re-exports | Item that an `export ... from` statement or an export of an import names |
| Public interface | The items in `__all__`, in that order | The items that are not private and the items that `pub use` items bind, in declaration order | The declarations in the header at namespace level that have external linkage, in declaration order | The exports, in the order of the file |
| Demonstration | Test function | `#[test]` function | Test case | `test` or `it` call |
| Chapter | Test class | Module in the `tests` module | Test case with sections, or a test suite | `describe` call |

#### Python

A *test file* is a Python file whose name starts with `test_`. The test file of a source module is named `test_`, followed by the name of the source module without a leading underscore. The test file of an `__init__.py` file is `test_init.py`. In the *sibling* layout, the test file is in the directory of the source module. In the *mirrored* layout, it is below a test root, in a directory tree with the same structure as the top-level package.

| Layout | Source module | Test file |
| --- | --- | --- |
| Sibling | `src/demo/tokens.py` | `src/demo/test_tokens.py` |
| Mirrored | `src/demo/syntax/_tokens.py` | `tests/syntax/test_tokens.py` |

A test file and a `conftest.py` file are not source modules. An `__init__.py` file is the package module of its directory. A class or function has its docstring in its body, and a module-level attribute has it as a string on the line below its assignment.

A Cython project adds `.pyx`, `.pxd` and `.pyi` files next to the `.py` files, and `presmod` reads them as part of the Python project. A `.pyx` file is a source module, and its test file is `test_<name>.py`, as for a `.py` module. A `.pxd` declaration file or `.pyi` stub file with the same name as a module is a companion of that module: the module file, its `.pyx` file, its `.pxd` file and its `.pyi` file form one logical module, and the companion files have no test files of their own. The declarations in a `.pxd` file, such as `cdef class` and `cpdef` items, count as the public interface of the module when the module file has no `__all__`. A coverage.py report that measures `.pyx` or `.pxd` lines counts for `PMC002` of the logical module.

An item in a `cdef extern` block counts as a re-exported item, because the C header defines it. `presmod` records the header in each `cdef extern from "header.h"` statement. [`PMS001`](#pms001) checks that header as an import when its path is in a package directory in the project. A header in angle brackets or outside such a directory is ignored.

`cimport` statements and `from cython.cimports.pkg.mod import name` in pure Python mode count as imports for the import rules. [`PMS002`](#pms002) checks a `cimport` against the C interface in the `.pxd` file for the target module, while `import` checks the Python `__all__`. The C interface contains the names that the `.pxd` file declares or cimports. When the `.pxd` file assigns `__all__`, `__all__` limits the C interface to the names in that list. A module without a `.pxd` file has an empty C interface.

A `.pxd` or `.pyi` file that has no module file with the same name is a module of its own. The default `include` pattern for Python is `**/*.{py,pyx,pxd,pyi}`. Set `include = ["**/*.py"]` to read only the `.py` files.

A project import can be anywhere in the file, `if TYPE_CHECKING:` blocks included. A demonstration uses an item when the test file imports the item from the module itself, as in `from demo.tokens import tokenize`. For the storyline, the declarations are the signatures, the type annotations and the base classes of the items in `__all__`. After the generic removal step, each dependency whose imports are only in an `if TYPE_CHECKING:` block is removed as well.

1. Each source module assigns `__all__` at the top level. A module without public items still has to assign it, as in `__all__ = []`. [`PMI001`](#pmi001)
2. `__all__` is assigned once, as a list or tuple of string literals. [`PMI002`](#pmi002)
3. Each test file is the test file of a source module. [`PMT003`](#pmt003)
4. Two source modules in one directory do not have the same test file name, as `_tokens.py` and `tokens.py` would. [`PMT004`](#pmt004)
5. A test file defines each module-level item above the first test, fixture or helper that uses it. [`PMT006`](#pmt006)
6. A docstring with math is a raw string, as in `r"""..."""`, so that Python does not read `\f` in `\frac` as an escape sequence. [`PMD008`](#pmd008)

Recommendations:

- Put code that a reader does not need in a `conftest.py` file.
- Use an `__init__.py` file only to re-export items. A package module that defines no items needs no test file, so it needs no demonstrations.
- Put test files that map to no source module, such as integration tests, below a deeper directory such as `tests/integration`, and set `test-root` to the root of the unit tests, such as `tests/unit`. This way [`PMT003`](#pmt003) reports only test files that a source module is missing, instead of every auxiliary test file.

#### Rust

A Rust module is a source file. The module path follows from the file path, as in `src/tokens.rs` for the module `demo::tokens` in the crate `demo`, and not from the `mod` declarations. The files `main.rs` and `build.rs` and the directory `bin/` are not modules.

A Rust path on the command line and in the docs uses `::` as the separator. It can start with `crate` for the top-level module. In the docs, it can also start with `self` or `super`, which are relative to the module of the docs. In the docs in the `tests` module, `super` is the source module. A path with `.` as the separator, such as `demo.tokens`, is also accepted.

The test module is the inline `#[cfg(test)] mod tests` at the end of the source module, so both modules are in one file. A module in the `tests` module is a chapter. The docs for a chapter are its `///` comments or the `//!` comments in its body.

A project import is a top-level `use` item. For the storyline, the declaration of a function is its signature. The declaration of another item, such as a struct or a trait, is the whole item.

1. A module is one file. Only the test module can have an inline body or a `#[path]` attribute. [`PMS004`](#pms004)
2. The test module is an inline `#[cfg(test)] mod tests` at the end of the file. [`PMT002`](#pmt002)
3. No `pub use` item re-exports with a glob. [`PMI004`](#pmi004)
4. An inherent `impl` block is in the module that defines its type. [`PMS005`](#pms005)
5. A trait `impl` block is in the package of the trait or in the package of the type. [`PMS006`](#pms006)
6. The `tests` module and the chapters in it import no names with a glob, as in `use super::*`. A chapter imports the module under test, as in `use crate::tokens;`, or each item that it uses. [`PMT007`](#pmt007)

The Rust profile has these limits:

- `presmod` does not expand macros. An item that a macro defines is not in the public interface, and [`PMS002`](#pms002) skips an import from a module that contains an item-level macro.
- `presmod` collects only the top-level `use` items as imports. A path in a function body is not an import for [`PMS003`](#pms003), [`PMS001`](#pms001) and [`PMS002`](#pms002).
- A demonstration uses a defined item when the body of the test contains the item name as an identifier, including identifiers in macro arguments. The same holds for the items in the `tests` module that are not tests, such as helper functions and constants. A `use` item does not count. A local variable with the same name also counts, because `presmod` does not analyze scopes.
- Module paths in posters and messages use `::` as separator. Module paths on the command line, links and file names such as `demo.tokens.md` use `.`.
- [`PMC002`](#pmc002) reads a `cargo llvm-cov` report, which has no test contexts. See [Coverage reports](#coverage-reports).

#### C/C++

A C/C++ module is a header and the implementation files that have the same name in the same directory, such as `parser.h`, `parser.cc` and `parser.cpp`. The header is the primary file of the module. The implementation files are companions, and they have no test file of their own. A source file without a header is a module on its own. The module path follows from the file path, as in `src/parser/lexer.h` for the module `demo::parser::lexer` in the project `demo`. A leading `include/` or `src/` directory is not part of the path.

A directory that contains modules is a package, and the header `parser.h` next to the directory `parser/` is the package module of `parser/`. A package without a package module gets a virtual module, so that each module has a parent. A virtual module has no source file and no test file.

A project is a C/C++ project when no other language is selected and the project root contains one of these build files: `CMakeLists.txt`, `meson.build`, `compile_commands.json`, `Makefile` or `configure.ac`. The project name is the first argument of `project(` in `CMakeLists.txt` or `meson.build`, or else the name of the project root directory. The default `include` pattern is `**/*.{h,hh,hpp,hxx,c,cc,cpp,cxx}`. The default `exclude` patterns are `build*/**`, `cmake-build-*/**`, `third_party/**`, `vendor/**`, `external/**`, `extern/**`, `subprojects/**` and `**/_deps/**`. These directories are in the layout of the project, so a project with vendored sources has modules for them.

The test root is the `test-root` setting, or else the first of the directories `tests`, `test` and `unittests`. The test layout is mirrored, as for Python. A test file is a file below the test root. Its name is `test_<name>`, `<name>_test`, `<name>_tests` or `<name>.test` with an extension, or the name of a module. A test file next to its source file, such as `src/parser_test.cc`, is not a test file for `presmod`.

The module docs are the first comment block of the header, before its first declaration. A license header does not count. The item docs are the comment block above a declaration. A comment block can use `//`, `///` or `/* */` comments. The public interface contains the declarations at namespace level, also in `extern "C"` blocks. A declaration with internal linkage is private. This means a `static` declaration, or a declaration in an anonymous namespace or in a namespace named `detail` or `internal`. A class is one entry, and its members are not entries. A name with several declarations, such as the overloads of a function, is one entry.

A test case is a demonstration. `presmod` reads the test macros of Catch2, doctest, GoogleTest and Boost.Test. A `TEST_CASE` or `SCENARIO` with `SECTION`, `SUBCASE`, `GIVEN`, `WHEN` or `THEN` blocks at its top level is a chapter, and each block is a demonstration. The tests of one GoogleTest suite are one chapter, and a Boost.Test suite is a chapter. The docs of a demonstration are the comment above its macro.

A project import is an `#include` directive that names a header of the project. A quoted name without `/` is relative to the directory of the file that contains the directive. Any other name is relative to the project root, with a leading `include/` or `src/` directory removed. A header of the standard library or of another project is not an import. For the storyline, the declaration of a function is its signature. The declaration of another item is the text up to its first `;` or `{`.

1. Each test file is the test file of a source module. [`PMT003`](#pmt003)
2. A test file has no `using namespace` directive. A `using` declaration of one name is allowed. [`PMT007`](#pmt007)

The C/C++ profile has these limits:

- `presmod` does not preprocess. A declaration that a macro defines is not in the public interface, and a macro that opens a scope can cause a misread.
- `presmod` does not read the include paths of the build system. A quoted name without `/`, such as `"parser.h"`, is always relative to the directory of the file that contains it.
- `PMI003`, `PMC002` and `PMS002` have no C/C++ profile. A coverage report for C/C++ is not supported.

#### JavaScript/TypeScript

A module is a file with the extension `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs` or `.cjs`. The module path follows from the file path, as in `src/syntax/lexer.ts` for the module `demo/syntax/lexer` in the project `demo`. A `.` in a file or directory name becomes `_`. When two files have the same module path, such as `lexer.ts` and `lexer.js`, the second one gets the extension as a suffix, as in `demo/lexer_js`.

The `index` file of a directory is its package module. A directory without an `index` file gets a virtual module, so that each module has a parent. The modules are the files in `src/` if it contains a source file, and the files in the project root otherwise.

A project is a JavaScript/TypeScript project when the project root contains a `package.json` file or a `presmod.toml` file with a `[typescript]` table. A directory with only a `package.json` file does not select the language when a directory above it has a project in another language. The project name is the `name` in `package.json` without its scope, or else the name of the project root directory. The directories `node_modules`, `dist`, `build`, `out` and `coverage`, the declaration files and the files named `*.config.*` are not modules.

A test file has the suffix `.test` or `.spec`, as in `lexer.test.ts`, or is in a `__tests__` directory or below the test root. The test root is the `test-root` setting, or else the directory `test` or `tests`. The test file of a module is next to the module, in `__tests__`, or at the same relative path below the test root.

The module docs are the first `/** */` comment of the file, when it is not the documentation of a declaration. The item docs are the `/** */` comment directly above a declaration. The public interface contains the exports. The overloads of a function are one entry.

A `test` or `it` call is a demonstration, and a `describe` call is a chapter. The title of a test is the comment above the call, or else the string in the call.

A project import is an `import` statement, an `export ... from` statement or an `import()` call with a relative path. For the storyline, an `import type` statement counts as an import for type checking.

1. Each test file is the test file of a source module. [`PMT003`](#pmt003)
2. No statement re-exports with `export *`. [`PMI004`](#pmi004)
3. A chapter does not contain another chapter. [`PMT005`](#pmt005)

The JavaScript/TypeScript profile has these limits:

- `presmod` does not read CommonJS exports, such as `module.exports`.
- `presmod` does not read `tsconfig.json`, so an import with a path alias or with a package name of the same repository is not a project import.
- Components in other file formats, such as `.vue` and `.svelte` files, are not modules.
- `presmod` does not type check or analyze scopes. A demonstration uses an item when the test contains the item name as an identifier.
- `PMS002` has no JavaScript/TypeScript profile, because the compiler or the runtime already rejects an import of a name that a module does not export.

### Rule index

A rule code has the prefix `PM`, a letter for the section and a number. The sections are `D` for docs, `I` for interfaces, `T` for tests, `C` for coverage and `S` for structure.

`presmod explain` prints this table, and `presmod explain CODE` prints the explanation for one rule:

| Code | Name | Rule violation | Languages | Default level |
| --- | --- | --- | --- | --- |
| <a id="pmd001"></a>`PMD001` | `missing-module-docs` | A source module has no module docs. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| <a id="pmd002"></a>`PMD002` | `missing-item-docs` | A defined item in the public interface has no item docs. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| <a id="pmd003"></a>`PMD003` | `missing-test-module-docs` | A test module has no module docs. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| <a id="pmd004"></a>`PMD004` | `missing-test-docs` | A test or a chapter has no docs. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| <a id="pmd005"></a>`PMD005` | `multi-sentence-summary` | The first paragraph of the module docs of a source module is not one sentence. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| <a id="pmd006"></a>`PMD006` | `generated-title` | The first paragraph of the docs for a test or a chapter is not one sentence. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| <a id="pmd007"></a>`PMD007` | `unresolved-reference` | A reference link label or code span does not resolve. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| <a id="pmd008"></a>`PMD008` | `escaped-math` | A docstring that is not a raw string contains math with a control character from an escape sequence, such as `\f` in `\frac`. | Python | error |
| <a id="pmi001"></a>`PMI001` | `missing-all` | A source module has no `__all__`. | Python | error |
| <a id="pmi002"></a>`PMI002` | `non-literal-all` | A source module assigns a value to `__all__` that is not a list or tuple with only string literals. | Python | error |
| <a id="pmi003"></a>`PMI003` | `unresolved-interface-item` | The public interface contains an item that the module does not define or import. | Python, Rust, JavaScript/TypeScript | error |
| <a id="pmi004"></a>`PMI004` | `glob-reexport` | A file re-exports the items of a module with a glob, as in `pub use path::*` in Rust or `export * from "./path"` in TypeScript. | Rust, JavaScript/TypeScript | error |
| <a id="pmt001"></a>`PMT001` | `missing-test-module` | A source module has a defined item in its public interface and no test module. An item that the module only re-exports does not count. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| <a id="pmt002"></a>`PMT002` | `misplaced-test-module` | A Rust file has a `tests` module that is not an inline `#[cfg(test)] mod tests` at the end of the file. | Rust | error |
| <a id="pmt003"></a>`PMT003` | `orphan-test-file` | A test file has no source module. | Python, C/C++, JavaScript/TypeScript | error |
| <a id="pmt004"></a>`PMT004` | `shared-test-file` | Two source modules map to the same test file name. | Python | error |
| <a id="pmt005"></a>`PMT005` | `nested-chapter` | A chapter contains another chapter. | Python, Rust, JavaScript/TypeScript | error |
| <a id="pmt006"></a>`PMT006` | `late-test-definition` | A test, fixture or helper in a test file uses a module-level name that the file defines further down. | Python | warning |
| <a id="pmt007"></a>`PMT007` | `glob-test-import` | A test module imports items with a glob, as in `use super::*` in Rust, or a C/C++ test file has a `using namespace` directive. | Rust, C/C++ | warning |
| <a id="pmc001"></a>`PMC001` | `undemonstrated-item` | A defined item in the public interface has no demonstration that refers to it. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| <a id="pmc002"></a>`PMC002` | `uncovered-item` | No test in the module's own test module executes a defined item in the public interface. This check needs a coverage report. | Python, Rust, JavaScript/TypeScript | warning |
| <a id="pms001"></a>`PMS001` | `downward-import` | A module imports a module that does not belong to the package of the importing module or to an ancestor of that package. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| <a id="pms002"></a>`PMS002` | `hidden-item-import` | A project import takes an item that is not part of the public interface of the module that it imports from. | Python, Rust | error |
| <a id="pms003"></a>`PMS003` | `import-cycle` | Modules in one package form an import cycle that the removal steps do not remove. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| <a id="pms004"></a>`PMS004` | `inline-module` | A Rust file declares a module with an inline body or a `#[path]` attribute, and the module is not the `tests` module. | Rust | error |
| <a id="pms005"></a>`PMS005` | `displaced-inherent-impl` | An inherent `impl` block is in another module than the type that it extends. | Rust | error |
| <a id="pms006"></a>`PMS006` | `displaced-trait-impl` | A trait `impl` block is not directly in the package of its trait or of its type. | Rust | error |

## Motivation

### Semantic package structure

The main goal of the PresMod convention is to make the structure of a package clearer, by giving modules and packages a more defined semantic role. In many projects, the split of code into files and folders follows from a mix of design and convenience, and it is not always clear which of the two a given split came from. We think modules and packages can carry more of the design than they usually do. A module is then a unit of code with a stated purpose, a public interface and demonstrations of its behavior. A package is a group of such modules, with its own description and a storyline that orders them.

Class hierarchies in object-oriented design are one example of giving code units such a role, where each class represents a concept and inheritance expresses how the concepts relate. The PresMod convention aims for something similar, but it is not tied to a particular paradigm, so it applies in the same way to modules that contain classes, functions or both.

The convention is built from parts that projects already have: module docs, a public interface and tests. In Python, these are the module docstring, `__all__` and pytest tests, and in Rust, they are `//!` comments, `pub` items and `#[test]` functions. We avoided a new file format or a separate documentation tree, because anything that is kept apart from the code can get out of sync with it. The convention only asks that these parts are present, and that they are written for a reader who does not know the module yet.

### Multi-level code analysis

A framework that we find useful here is David Marr's levels of analysis[^1]. Marr described an information-processing system at three levels. The computational level is the problem that the system solves, and why. The algorithmic level is the representations and procedures that the system uses to solve it. The implementation level is the physical realization of these representations and procedures.

If the requirements of a piece of software are its computational level and its code is the implementation level, then the algorithmic level is the design that connects the two. This level often has no direct counterpart in the codebase. It is written down in design documents or diagrams that are kept separately from the code, or it is not written down at all. The PresMod convention is an attempt to bring more structure to the algorithmic level, within the codebase itself.

### Cohesive architecture

The parts of a package are not independent of each other, and we think the structure of the package should make the relations between them explicit. That is the reason for the storyline. A reader who follows it meets each module after the modules that it builds on, and in each module meets the main items before the items that support them. In the test module, the reader sees the typical use before the exceptions.

The order of the items and the tests is a choice of the author, and each choice tells the reader something. A module that lists its main class first in its public interface shows which item matters most. A test module that groups the special cases in a later chapter shows what a typical use looks like before it shows what can go wrong.

The storyline also gives the docs for each module and test a role, which depends on their position in the storyline. The docs for the package introduce the package, the module docs explain what the module adds, and the docs for a test explain why the tested behavior matters. Read in storyline order, from the docs for the package to the last demonstration, the docs should form one connected text about the package. The docs for each package, module and test can then build on the docs that precede them in the storyline, in the same way that a chapter of a book builds on the chapters before it.

### Code accessibility

A poster is meant for a reader who is not yet familiar with the module. It should tell this reader what the module provides, which is the functional description that the overview and the public interface give. It should also tell the reader what behavior they can expect, which is the behavioral description that the demonstrations give. With both descriptions, the reader can decide whether they can use the module, and whether they need to read the code of the module at all. For a module that is presentable, we expect the answer to the second question to be no in most cases.

### Exhaustiveness

Unlike most documentation, a poster aims to be exhaustive. The demonstrations should demonstrate every item that the module exposes, and all behavior of the code in the module, in some sense of the word "all". [Coverage of the interface](#coverage-of-the-interface) states both requirements. `presmod check` reports an item that no demonstration uses as [`PMC001`](#pmc001), and with a coverage report it reports an item whose code no demonstration executes as [`PMC002`](#pmc002).

Exhaustiveness is what makes it reasonable to rely on the poster instead of the code. If the demonstrations cover every exposed item and all behavior of the module, a reader who uses the module through its public interface has little reason to read its code.

### Grounding

The use of files and folders as semantic units is meant to ground the algorithmic level in the implementation. A class diagram or an architecture document can describe a structure that is well defined and neat, while the implementation that it describes is organized differently. Because such a document is separate from the code, a change to one is not reflected in the other.

With the PresMod convention, the files are the implementation. Each module on a poster is a file in the package, and each package is a folder. It is therefore not possible to change the structure at the algorithmic level without changing the implementation to match. The reverse also holds, because moving code to another file changes the posters as well.

### LLM-assisted development

The convention is motivated by the pace of LLM-assisted development. When a large part of the code is produced with a large language model (LLM), the implementation level becomes too large and changes too often to follow by reading the code. Reviewing every change line by line does not scale to this pace, and the design of the software becomes hard to keep track of. We think this calls for a clearer design at the algorithmic level, so that the design can be followed and discussed at that level, and the implementation can be checked against it.

The module docs, the public interface and the tests together concretely express this design for a module, but they are often scattered, and can be inconsistent or incomplete. The convention ensures that some consistency is maintained, which then allows the `presmod` viewer to bundle them into a single overview.

An LLM agent can use the same output. `presmod show` prints a poster as markdown when its output is not a terminal, so an agent can read the poster instead of the full source. `presmod check` lists the missing parts, so an agent can add them before a person reviews the code.

### Code written by people

The convention is not meant only for use by or with LLMs. For code that is written entirely by people, we believe it is a good standard as well, because a package with a clear algorithmic level is easier to learn, to review and to change. The pace of LLM-assisted development made the need more urgent, but the need was there before.

## License

`presmod` is available under the [Hippocratic License 3.0](https://github.com/nardi/presmod/blob/main/LICENSE.md).

[^1]: David Marr, *Vision: A Computational Investigation into the Human Representation and Processing of Visual Information*, chapter 1. W. H. Freeman, 1982. Reissued by The MIT Press in 2010, ISBN 978-0-262-51462-0.
