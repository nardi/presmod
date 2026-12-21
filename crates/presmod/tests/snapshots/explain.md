| Code | Name | Rule violation | Languages | Default level |
| --- | --- | --- | --- | --- |
| `PM001` | `missing-module-docs` | A source module has no module docs. | Python, Rust | error |
| `PM002` | `missing-all` | A source module has no `__all__`. | Python | error |
| `PM003` | `non-literal-all` | A source module assigns a value to `__all__` that is not a list or tuple with only string literals. | Python | error |
| `PM004` | `unresolved-interface-item` | The public interface contains an item that the module does not define or import. | Python, Rust | error |
| `PM005` | `missing-test-module` | A source module has a defined item in its public interface and no test module. An item that the module only re-exports does not count. | Python, Rust | error |
| `PM006` | `orphan-test-file` | A test file has no source module. | Python | error |
| `PM007` | `shared-test-file` | Two source modules map to the same test file name. | Python | error |
| `PM008` | `missing-test-module-docs` | A test module has no module docs. | Python, Rust | warning |
| `PM009` | `missing-test-docs` | A test or a chapter has no docs. | Python, Rust | warning |
| `PM010` | `generated-title` | The first paragraph of the docs for a test or a chapter is not one sentence. | Python, Rust | warning |
| `PM011` | `nested-chapter` | A chapter contains another chapter. | Python, Rust | error |
| `PM012` | `undemonstrated-item` | A defined item in the public interface has no demonstration that refers to it. | Python, Rust | warning |
| `PM013` | `unresolved-reference` | A reference link label or code span does not resolve. | Python, Rust | warning |
| `PM014` | `import-cycle` | Modules in one package form an import cycle that the removal steps do not remove. | Python, Rust | error |
| `PM015` | `uncovered-item` | No test in the module's own test module executes a defined item in the public interface. This check needs a coverage report. | Python, Rust | warning |
| `PM016` | `escaped-math` | A docstring that is not a raw string contains math with a control character from an escape sequence, such as `\f` in `\frac`. | Python | error |
| `PM017` | `multi-sentence-summary` | The first paragraph of the module docs of a source module is not one sentence. | Python, Rust | warning |
| `PM018` | `missing-item-docs` | A defined item in the public interface has no item docs. | Python, Rust | warning |
| `PM019` | `late-test-definition` | A test, fixture or helper in a test file uses a module-level name that the file defines further down. | Python | warning |
| `PM020` | `downward-import` | A module imports a module that does not belong to the package of the importing module or to an ancestor of that package. | Python, Rust | error |
| `PM021` | `hidden-item-import` | A project import takes an item that is not part of the public interface of the module that it imports from. | Python, Rust | error |
| `PM022` | `inline-module` | A Rust file declares a module with an inline body or a `#[path]` attribute, and the module is not the `tests` module. | Rust | error |
| `PM023` | `misplaced-test-module` | A Rust file has a `tests` module that is not an inline `#[cfg(test)] mod tests` at the end of the file. | Rust | error |
| `PM024` | `glob-reexport` | A Rust file re-exports the items of a module with a glob, as in `pub use path::*`. | Rust | error |
| `PM025` | `displaced-inherent-impl` | An inherent `impl` block is in another module than the type that it extends. | Rust | error |
| `PM026` | `displaced-trait-impl` | A trait `impl` block is not directly in the package of its trait or of its type. | Rust | error |
| `PM027` | `glob-test-import` | The `tests` module of a Rust file, or a module in it, imports items with a glob, as in `use super::*`. | Rust | warning |
