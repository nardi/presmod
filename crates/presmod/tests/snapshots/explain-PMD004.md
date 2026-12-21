# PMD004 (missing-test-docs)

A test or a chapter has no docs.

Default level: warning. Level in this project: warning.

## Explanation

The first paragraph of the docs is the title of the demonstration or the chapter. Without docs, the poster shows a title that `presmod` creates from the name, such as `Empty input` for `test_empty_input`.

A test function is a demonstration, and a test class is a chapter. Their docs are their docstrings.

## Fix

Add a docstring that starts with one sentence that says what the test shows, such as `"""Empty input returns no tokens."""`.
