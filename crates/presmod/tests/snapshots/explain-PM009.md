# PM009 (missing-test-docstring)

A test function or test class has no docstring.

Default level: warning. Level in this project: warning.

## Explanation

The first docstring paragraph is the title of the demonstration or the chapter. Without a docstring, the poster shows a title that `presmod` creates from the function name, such as `Empty input` for `test_empty_input`.

## Fix

Add a docstring that starts with one sentence that says what the test shows, such as `"""Empty input returns no tokens."""`.
