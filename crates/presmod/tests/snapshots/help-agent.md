# presmod instructions for agents

This project follows the presentable modules convention. `presmod` checks the convention and shows a poster for each module.

## Convention

- Each source module has a module docstring that says what the module contains. The first paragraph of the docstring is one sentence.
- Each source module has a literal `__all__`, which is its public interface. Each name that the module defines in `__all__` has a docstring.
- A module imports modules only from its own package and from the packages that contain it. It imports only the names in the `__all__` of a module.
- Each source module with a defined name in `__all__` has a test file. The test file is in the mirrored location under the test root, or next to the module.
- Each test has a docstring that starts with one sentence. This sentence is the title of the demonstration on the poster.
- The order of the tests in the test file tells a storyline. Put the basic use first and the edge cases later. A test class is a chapter.
- A test file imports each name that it demonstrates from the module that defines it. It defines each helper and fixture above the tests that use it.

## Workflow

1. Before you change a module, run `presmod show TARGET` and read the poster. TARGET is a dotted module path or a file path. The poster contains the interface, the docstrings and the tests, so you do not need to read the full source and test file.
2. Change the code, the docstrings and the tests together.
3. Run `presmod check PATH ...` for the changed files, and fix each rule violation. Run `presmod explain CODE` for the details of a rule.
4. Run `presmod diff --print` and read the poster changes. Check that each changed function has a demonstration that calls it.

## Commands

- `presmod show TARGET` prints the poster for a module as markdown. Without TARGET, it prints the poster for the top-level package.
- `presmod check [PATH ...]` prints the rule violations. The exit status is 1 if it prints an error. Add `--output-format json` for a JSON list.
- `presmod diff [REVISION] [-- PATH ...]` prints the poster changes since REVISION as markdown. Without REVISION, it compares `HEAD` with the working tree. Add `--print` in a terminal.
- `presmod explain CODE` prints the full rule, its level and a fix.

## Rules

- `PM001` A source module has no module docstring. Fix: Add a docstring at the top of the module. Start with one sentence that says what the module contains, such as `"""Contains `tokenize`, which splits text into tokens."""`.
- `PM002` A source module has no `__all__`. Fix: Add `__all__ = ["name", ...]` after the imports, with the names that other modules use.
- `PM003` A source module assigns a value to `__all__` that is not a list or tuple with only string literals. Fix: Write the names as string literals in one list, such as `__all__ = ["parse", "tokenize"]`.
- `PM004` `__all__` contains a name that the module does not define or import. Fix: Remove the name from `__all__`, or define or import it in the module. Check the spelling of the name.
- `PM005` A source module has a defined name in `__all__` and no test file. A name that the module only re-exports does not count. Fix: Create the test file at the expected path. Add a module docstring and one test for each behavior that a reader must know.
- `PM006` A test file has no source module. Fix: Rename or move the test file so that it matches its source module, as in `src/demo/tokens.py` and `tests/demo/test_tokens.py`. Exclude the file in `[tool.presmod.lint]` if it is not a test file for one module, such as an integration test.
- `PM007` Two source modules map to the same test file name. Fix: Rename one of the modules.
- `PM008` A test file has no module docstring. Fix: Add a docstring that says what the demonstrations show, such as `"""Demonstrations for `tokenize`."""`.
- `PM009` A test function or test class has no docstring. Fix: Add a docstring that starts with one sentence that says what the test shows, such as `"""Empty input returns no tokens."""`.
- `PM010` The first docstring paragraph for a test function or test class is not one sentence. Fix: Start the docstring with one sentence, and put the details in the next paragraphs.
- `PM011` A test file contains a nested test class. Fix: Move the nested test class to the module level of the test file.
- `PM012` A defined name in `__all__` has no demonstration that refers to it. Fix: Add a test that uses the name, or use the name in an existing test. Import the name from the module itself.
- `PM013` A reference link label or code span does not resolve. Fix: Correct the name, or write the path from the top-level package.
- `PM014` Modules in one package form an import cycle that the removal steps do not remove. Fix: Move the shared code into a new module that both modules import, or move one import into the function that uses it.
- `PM015` No test in the module's own test file executes a defined name in `__all__`. This check needs a coverage report. Fix: Add a test to the module's own test file that calls the name.
- `PM016` A docstring that is not a raw string contains math with a control character from an escape sequence, such as `\f` in `\frac`. Fix: Add the prefix `r` to the docstring, as in `r"""..."""`.
- `PM017` The first paragraph of the module docstring of a source module is not one sentence. Fix: Start the module docstring with one sentence that says what the module contains, and put the details in the next paragraphs.
- `PM018` A defined name in `__all__` has no docstring. Fix: Add a docstring that says what the object is and what its purpose is. For an attribute, add a string on the line below the assignment.
- `PM019` A test, fixture or helper in a test file uses a module-level name that the file defines further down. Fix: Move the definition above the first test, fixture or helper that uses it.
- `PM020` A module imports a module whose parent package is not its own package or one of its ancestors. Fix: Import the name from the package that contains the module, and re-export the name in the `__init__.py` file of that package.
- `PM021` A project import takes a name that is not in the `__all__` of the module that it imports from. Fix: Import a name that is in `__all__`, or add the name to the `__all__` of the module that defines it.

Run `presmod explain CODE` for the full text of a rule.
