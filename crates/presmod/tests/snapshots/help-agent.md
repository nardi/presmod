# presmod instructions for agents

This project follows the presentable modules convention. `presmod` checks the convention and shows a poster for each module.

## Convention

- Each source module has module docs that say what the module contains. The first paragraph of the module docs is one sentence.
- Each source module declares its public interface in a form that `presmod` can read without running the code. Each item that the module defines in its interface has item docs.
- A module imports modules only from its own package and from the packages that contain it. It imports only the items in the public interface of a module.
- Each source module with a defined item in its interface has a test module.
- Each test has docs that start with one sentence. This sentence is the title of the demonstration on the poster.
- The order of the tests in the test module tells a storyline. Put the basic use first and the edge cases later. A group of tests is a chapter.

## Language profiles

### Python

- The module docs are the module docstring, and the item docs are the docstrings of the classes, functions and attributes.
- The public interface is the literal `__all__` of the module, in its order.
- The test module is a test file in the mirrored location under the test root, or next to the module. A test function is a demonstration, and a test class is a chapter.
- A test file imports each item that it demonstrates from the module that defines it. It defines each helper and fixture above the tests that use it.
- The settings are in `[tool.presmod]` in `pyproject.toml`.

### Rust

- The module docs are the `//!` comments at the top of the file, and the item docs are the `///` comments above an item.
- The public interface contains the items that are not private and the items that `pub use` items bind, in the order of their declarations.
- The test module is the inline `#[cfg(test)] mod tests` at the end of the file. A `#[test]` function is a demonstration, and a module in `tests` is a chapter.
- Each module is in its own file. An `impl` block is in the module of its type, or for a trait `impl`, in the package of the trait or of the type.
- The settings are in `[package.metadata.presmod]` or `[workspace.metadata.presmod]` in `Cargo.toml`.

### C/C++

- The module docs are the first comment block in the header, and the item docs are the comment blocks above a declaration.
- The public interface contains the declarations at namespace level that are not `static`, not in an anonymous namespace and not in a `detail` or `internal` namespace, in the order of their declarations.
- The test module is a test file in the mirrored location under the test root. A test case is a demonstration, and a suite is a chapter.
- A header and the implementation files with the same name are one module.
- The settings are in `[cpp]` in `presmod.toml`.

### JavaScript/TypeScript

- The module docs are the first `/** */` comment in the file, and the item docs are the `/** */` comments above a declaration.
- The public interface contains the exported items, in the order of the exports. The `index` file in a directory is the package module.
- The test module is a test file with the suffix `.test` or `.spec`, next to the module, in `__tests__` or in the mirrored location under the test root. A `test` or `it` call is a demonstration, and a `describe` call is a chapter. The string in the call is its title.
- A module path has `/` as the separator, as in `demo/tokens`.
- The settings are in `[typescript]` in `presmod.toml`.

## Workflow

1. Before you change a module, run `presmod show TARGET` and read the poster. TARGET is a module path or a file path. The poster contains the interface, the docs and the tests, so you do not need to read the full source and test module.
2. Change the code, the docs and the tests together.
3. Run `presmod check PATH ...` for the changed files, and fix each rule violation. Run `presmod explain CODE` for the details of a rule.
4. Run `presmod diff --print` and read the poster changes. Check that each changed function has a demonstration that calls it.

## Commands

- `presmod show TARGET` prints the poster for a module as markdown. Without TARGET, it prints the poster for the top-level package.
- `presmod check [PATH ...]` prints the rule violations. The exit status is 1 if it prints an error. Add `--output-format json` for a JSON list.
- `presmod diff [REVISION] [-- PATH ...]` prints the poster changes since REVISION as markdown. Without REVISION, it compares `HEAD` with the working tree. Add `--print` in a terminal.
- `presmod explain CODE` prints the full rule, its level and a fix.

## Rules

- `PMD001` A source module has no module docs. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMD002` A defined item in the public interface has no item docs. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMD003` A test module has no module docs. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMD004` A test or a chapter has no docs. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMD005` The first paragraph of the module docs of a source module is not one sentence. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMD006` The first paragraph of the docs for a test or a chapter is not one sentence. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMD007` A reference link label or code span does not resolve. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMD008` A docstring that is not a raw string contains math with a control character from an escape sequence, such as `\f` in `\frac`. Languages: Python.
- `PMI001` A source module has no `__all__`. Languages: Python.
- `PMI002` A source module assigns a value to `__all__` that is not a list or tuple with only string literals. Languages: Python.
- `PMI003` The public interface contains an item that the module does not define or import. Languages: Python, Rust, JavaScript/TypeScript.
- `PMI004` A file re-exports the items of a module with a glob, as in `pub use path::*` in Rust or `export * from "./path"` in TypeScript. Languages: Rust, JavaScript/TypeScript.
- `PMT001` A source module has a defined item in its public interface and no test module. An item that the module only re-exports does not count. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMT002` A Rust file has a `tests` module that is not an inline `#[cfg(test)] mod tests` at the end of the file. Languages: Rust.
- `PMT003` A test file has no source module. Languages: Python, C/C++, JavaScript/TypeScript.
- `PMT004` Two source modules map to the same test file name. Languages: Python.
- `PMT005` A chapter contains another chapter. Languages: Python, Rust, JavaScript/TypeScript.
- `PMT006` A test, fixture or helper in a test file uses a module-level name that the file defines further down. Languages: Python.
- `PMT007` A test module imports items with a glob, as in `use super::*` in Rust, or a C/C++ test file has a `using namespace` directive. Languages: Rust, C/C++.
- `PMC001` A defined item in the public interface has no demonstration that refers to it. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMC002` No test in the module's own test module executes a defined item in the public interface. This check needs a coverage report. Languages: Python, Rust, JavaScript/TypeScript.
- `PMS001` A module imports a module that does not belong to the package of the importing module or to an ancestor of that package. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMS002` A project import takes an item that is not part of the public interface of the module that it imports from. Languages: Python, Rust.
- `PMS003` Modules in one package form an import cycle that the removal steps do not remove. Languages: Python, Rust, C/C++, JavaScript/TypeScript.
- `PMS004` A Rust file declares a module with an inline body or a `#[path]` attribute, and the module is not the `tests` module. Languages: Rust.
- `PMS005` An inherent `impl` block is in another module than the type that it extends. Languages: Rust.
- `PMS006` A trait `impl` block is not directly in the package of its trait or of its type. Languages: Rust.

Run `presmod explain CODE` for the full text of a rule.
