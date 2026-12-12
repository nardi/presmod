| Code | Name | Rule violation | Default level |
| --- | --- | --- | --- |
| `PM001` | `missing-module-docstring` | A source module has no module docstring. | error |
| `PM002` | `missing-all` | A source module has no `__all__`. | error |
| `PM003` | `non-literal-all` | A source module assigns a value to `__all__` that is not a list or tuple with only string literals. | error |
| `PM004` | `unresolved-all-name` | `__all__` contains a name that the module does not define or import. | error |
| `PM005` | `missing-test-file` | A source module has a defined name in `__all__` and no test file. A name that the module only re-exports does not count. | error |
| `PM006` | `orphan-test-file` | A test file has no source module. | error |
| `PM007` | `shared-test-file` | Two source modules map to the same test file name. | error |
| `PM008` | `missing-test-file-docstring` | A test file has no module docstring. | warning |
| `PM009` | `missing-test-docstring` | A test function or test class has no docstring. | warning |
| `PM010` | `generated-title` | The first docstring paragraph for a test function or test class is not one sentence. | warning |
| `PM011` | `nested-test-class` | A test file contains a nested test class. | error |
| `PM012` | `undemonstrated-name` | A defined name in `__all__` has no demonstration that refers to it. | warning |
| `PM013` | `unresolved-reference` | A reference link label or code span does not resolve. | warning |
| `PM014` | `import-cycle` | Modules in one package form an import cycle that the removal steps do not remove. | error |
| `PM015` | `uncovered-name` | No test in the module's own test file executes a defined name in `__all__`. This check needs a coverage report. | warning |
| `PM016` | `escaped-math` | A docstring that is not a raw string contains math with a control character from an escape sequence, such as `\f` in `\frac`. | error |
| `PM017` | `multi-sentence-summary` | The first paragraph of the module docstring of a source module is not one sentence. | warning |
| `PM018` | `missing-entry-docstring` | A defined name in `__all__` has no docstring. | warning |
| `PM019` | `late-test-definition` | A test, fixture or helper in a test file uses a module-level name that the file defines further down. | warning |
| `PM020` | `downward-import` | A module imports a module whose parent package is not its own package or one of its ancestors. | error |
| `PM021` | `hidden-name-import` | A project import takes a name that is not in the `__all__` of the module that it imports from. | error |
