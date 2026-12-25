| Code | Name | Rule violation | Languages | Default level |
| --- | --- | --- | --- | --- |
| `PMD001` | `missing-module-docs` | A source module has no module docs. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| `PMD002` | `missing-item-docs` | A defined item in the public interface has no item docs. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| `PMD003` | `missing-test-module-docs` | A test module has no module docs. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| `PMD004` | `missing-test-docs` | A test or a chapter has no docs. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| `PMD005` | `multi-sentence-summary` | The first paragraph of the module docs of a source module is not one sentence. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| `PMD006` | `generated-title` | The first paragraph of the docs for a test or a chapter is not one sentence. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| `PMD007` | `unresolved-reference` | A reference link label or code span does not resolve. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| `PMD008` | `escaped-math` | A docstring that is not a raw string contains math with a control character from an escape sequence, such as `\f` in `\frac`. | Python | error |
| `PMI001` | `missing-all` | A source module has no `__all__`. | Python | error |
| `PMI002` | `non-literal-all` | A source module assigns a value to `__all__` that is not a list or tuple with only string literals. | Python | error |
| `PMI003` | `unresolved-interface-item` | The public interface contains an item that the module does not define or import. | Python, Rust, JavaScript/TypeScript | error |
| `PMI004` | `glob-reexport` | A file re-exports the items of a module with a glob, as in `pub use path::*` in Rust or `export * from "./path"` in TypeScript. | Rust, JavaScript/TypeScript | error |
| `PMT001` | `missing-test-module` | A source module has a defined item in its public interface and no test module. An item that the module only re-exports does not count. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| `PMT002` | `misplaced-test-module` | A Rust file has a `tests` module that is not an inline `#[cfg(test)] mod tests` at the end of the file. | Rust | error |
| `PMT003` | `orphan-test-file` | A test file has no source module. | Python, C/C++, JavaScript/TypeScript | error |
| `PMT004` | `shared-test-file` | Two source modules map to the same test file name. | Python | error |
| `PMT005` | `nested-chapter` | A chapter contains another chapter. | Python, Rust, JavaScript/TypeScript | error |
| `PMT006` | `late-test-definition` | A test, fixture or helper in a test file uses a module-level name that the file defines further down. | Python | warning |
| `PMT007` | `glob-test-import` | A test module imports items with a glob, as in `use super::*` in Rust, or a C/C++ test file has a `using namespace` directive. | Rust, C/C++ | warning |
| `PMC001` | `undemonstrated-item` | A defined item in the public interface has no demonstration that refers to it. | Python, Rust, C/C++, JavaScript/TypeScript | warning |
| `PMC002` | `uncovered-item` | No test in the module's own test module executes a defined item in the public interface. This check needs a coverage report. | Python, Rust, JavaScript/TypeScript | warning |
| `PMS001` | `downward-import` | A module imports a module that does not belong to the package of the importing module or to an ancestor of that package. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| `PMS002` | `hidden-item-import` | A project import takes an item that is not part of the public interface of the module that it imports from. | Python, Rust | error |
| `PMS003` | `import-cycle` | Modules in one package form an import cycle that the removal steps do not remove. | Python, Rust, C/C++, JavaScript/TypeScript | error |
| `PMS004` | `inline-module` | A Rust file declares a module with an inline body or a `#[path]` attribute, and the module is not the `tests` module. | Rust | error |
| `PMS005` | `displaced-inherent-impl` | An inherent `impl` block is in another module than the type that it extends. | Rust | error |
| `PMS006` | `displaced-trait-impl` | A trait `impl` block is not directly in the package of its trait or of its type. | Rust | error |
