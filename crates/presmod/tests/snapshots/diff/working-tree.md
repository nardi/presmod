# Poster changes since `HEAD`

5 modules changed, 1 module moved, 1 module added, 1 module removed and 2 storylines changed. 6 rule violations introduced and 3 resolved. The `[tool.presmod.lint]` table changed. Both revisions are checked with the new table.

## Storyline of `demo`

1. `added` (added)
2. `moved` (moved)
3. `sub`
4. `tokens`
5. `parse`

- `removed` (removed)

## Storyline of `demo.sub`

1. `second`
2. `first`

## `demo`

`demo`\
`src/demo/__init__.py`

### Overview

```diff
 Turns text into a syntax tree.
+
+Now with more modules.
```

### Public interface

`moved`: added.

`renamed`: removed.

The order in `__all__` changed. The new order is `parse`, `tokenize`, `run_parse` and `moved`.

### Code changes

| Location | Lines | Demonstrations |
| --- | --- | --- |
| Module level | +5 -3 | none |

## `removed`

`demo.removed`\
`src/demo/removed.py`

The module was removed.

## `added`

`demo.added`\
`src/demo/added.py`

The module was added. Its full poster follows.

A new module.

### Not a heading

```python
# A comment
x = 1
```

### Public interface

#### `VALUE` {#VALUE}

```python
VALUE: int
```

A value.

### Demonstrations {#demonstrations}

> [!NOTE]
> **PM005** This module has no test file, so the poster has no demonstrations. The expected path is `tests/test_added.py`.

## `moved`

`demo.moved`\
`src/demo/moved.py`

The module was moved from `demo.renamed` in `src/demo/renamed.py`.

## `second`

`demo.sub.second`\
`src/demo/sub/second.py`

### Code changes

| Location | Lines | Demonstrations |
| --- | --- | --- |
| Module level | +1 -1 | none |

## `first`

`demo.sub.first`\
`src/demo/sub/first.py`

### Code changes

| Location | Lines | Demonstrations |
| --- | --- | --- |
| Module level | +1 -1 | none |

## `tokens`

`demo.tokens`\
`src/demo/tokens.py`

### Public interface

`tokenize`: the signature changed.

```diff
-def tokenize(text: str) -> list[str]
+def tokenize(text: str, limit: int = 3) -> list[str]
```

`Token`: the docstring changed.

```diff
-A token.
+A token of text.
```

`LIMIT`: the declaration and the docstring changed.

```diff
+LIMIT: int
```

```diff
-The limit.
+The new limit.
```

`path`: the import changed.

```diff
-from os import path
+import os.path
```

`new_name`: added.

`tokenize`: the signature changed.

```diff
-def tokenize(text: str) -> list[str]
+def tokenize(text: str, limit: int = 3) -> list[str]
```

`re`: removed.

`old_name`: removed.

### Test file introduction

````diff
-Demonstrations for `tokenize`.
+Demonstrations for `tokenize` with a limit.
+
+```python
+tokenize("a b", limit=1)
+```
````

### Chapters

2. Edge cases of `tokenize`: the title changed.

```diff
-Edge cases
+Edge cases of `tokenize`
```

3. Added: added.

was 3. Removed cases: removed.

### Demonstrations

1.1. Last: the body changed.

```diff
-assert tokenize("") == [""]
+assert tokenize(" ") == ["", ""]
```

1.2. Words become tokens: the description changed.

```diff
+Each word is one token.
```

1.3. Spaces split: renamed from `test_old_name`.

1.4. Added: added.

1.6. Renamed: renamed from `test_unnamed` and the title changed.

```diff
-Unnamed
+Renamed
```

3.1. Any: renamed from `TestRemoved.test_any`.

was 1.3. Gone: removed.

The order of the demonstrations changed. The new order is `test_last`, `test_words`, `test_new_name`, `test_added`, `test_only_docstring`, `test_renamed`, `TestEdges.test_empty` and `TestAdded.test_any`.

The code between the demonstrations changed.

```diff
 from demo.tokens import tokenize
 
-ONE = 1
+ONE = 1.0
 TWO = 2
 THREE = 3
 FOUR = 4
@@
 SEVEN = 7
 EIGHT = 8
 NINE = 9
+TEN = 10
 CASE = ""
```

### Code changes

| Location | Lines | Demonstrations |
| --- | --- | --- |
| `LIMIT` | +2 -2 | none |
| `Token` | +1 -1 | none |
| `tokenize` | +1 -1 | 1.1 (changed), 1.2 (changed), 1.3 (changed), 1.4 (added), 1.6 (changed), 2.1 (unchanged) |
| `old_name` | +0 -2 | none |
| `new_name` | +2 -0 | none |
| Module level | +5 -2 | none |

## `parse`

`demo.parse`\
`src/demo/parse.py`

### Chapters

1. The tests outside a class: added.

2. Parsing: the introduction changed.

```diff
-Old introduction.
+New introduction.
```

### Demonstrations

1.1. Empty: added.

## Rule violations

| Change | Code | Severity | Module | Subject |
| --- | --- | --- | --- | --- |
| Introduced | `PM005` | error | `demo.added` | none |
| Introduced | `PM012` | warning | `demo.tokens` | `new_name` |
| Introduced | `PM006` | error | `tests/test_orphan.py` | none |
| Introduced | `PM009` | warning | `demo.parse` | `test_empty` |
| Introduced | `PM009` | warning | `demo.tokens` | `test_renamed` |
| Introduced | `PM009` | warning | `demo.tokens` | `TestAdded` |
| Resolved | `PM002` | error | `demo.removed` | none |
| Resolved | `PM012` | warning | `demo.tokens` | `old_name` |
| Resolved | `PM009` | warning | `demo.tokens` | `test_unnamed` |
