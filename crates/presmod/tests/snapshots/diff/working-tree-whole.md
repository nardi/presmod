Poster changes since `HEAD`.

# `demo`

`demo`\
`src/demo/__init__.py`

Turns text into a syntax tree.

> <ins>Now with more modules.</ins>

## Public interface

> ### ~~`tokenize`~~ {#tokenize}
>
> ~~Re-exported from [`demo.tokens.tokenize`](demo.tokens.md#tokenize).~~
>
> ~~Split `text` at whitespace.~~

### `parse` {#parse}

Re-exported from [`demo.parse.parse`](demo.parse.md#parse).

Parse the tokens from [`tokenize`](#tokenize).

> ### <ins>`tokenize`</ins> {#tokenize}
>
> <ins>Re-exported from [`demo.tokens.tokenize`](demo.tokens.md#tokenize).</ins>
>
> <ins>Split `text` at whitespace.</ins>

### `run_parse` {#run_parse}

Re-exported from [`demo.parse.parse`](demo.parse.md#parse).

Parse the tokens from [`tokenize`](#tokenize).

> ### ~~`renamed`~~ <ins>`moved`</ins> {#moved}
>
> Re-exported from ~~[`demo.renamed`](demo.renamed.md)~~ <ins>[`demo.moved`](demo.moved.md)</ins>.

A module that moves.

## Contents

> - ~~[`removed`](demo.removed.md): A module that goes away.~~
> - ~~[`renamed`](demo.renamed.md): A module that moves.~~
> - ~~[`sub`](demo.sub.md): A subpackage.~~
> - ~~[`tokens`](demo.tokens.md): Splits text into tokens.~~
> - ~~[`parse`](demo.parse.md): Parses tokens.~~
>
> - <ins>[`added`](demo.added.md): A new module.</ins>
> - <ins>[`moved`](demo.moved.md): A module that moves.</ins>
> - <ins>[`sub`](demo.sub.md): A subpackage.</ins>
> - <ins>[`tokens`](demo.tokens.md): Splits text into tokens.</ins>
> - <ins>[`parse`](demo.parse.md): Parses tokens.</ins>

# `removed`

`demo.removed`\
`src/demo/removed.py`

The module was removed.

A module that goes away.

## Public interface

> [!NOTE]
> **PMI001** This module has no `__all__`, so the poster has no public interface.

# `added`

`demo.added`\
`src/demo/added.py`

The module was added.

A new module.

## Not a heading

```python
# A comment
x = 1
```

## Public interface

### `VALUE` {#VALUE}

```python
VALUE: int
```

A value.

## Demonstrations {#demonstrations}

> [!NOTE]
> **PMT001** This module has no test file, so the poster has no demonstrations. The expected path is `tests/test_added.py`.

# `moved`

`demo.moved`\
`src/demo/moved.py`

The module was moved from `demo.renamed`.

A module that moves.

## Public interface

> [!NOTE]
> **PMI001** This module has no `__all__`, so the poster has no public interface.

# `tokens`

`demo.tokens`\
`src/demo/tokens.py`

Splits text into tokens.

## Public interface

### `tokenize` {#tokenize}

> ```diff
> -def tokenize(text: str) -> list[str]
> +def tokenize(text: str, limit: int = 3) -> list[str]
> ```

Split `text` at whitespace.

Re-exported as:

- `demo.tokenize`

> Demonstrated in: ~~[1.1](#test_words)~~ <ins>[1.1](#test_last)</ins>, ~~[1.2](#test_old_name)~~ <ins>[1.2](#test_words)</ins>, ~~[1.4](#test_last)~~ <ins>[1.3](#test_new_name)</ins>, ~~[1.6](#test_unnamed)~~ <ins>[1.4](#test_added), [1.6](#test_renamed)</ins>, [2](#TestEdges)

### `Token` {#Token}

```python
class Token
```

> A token <ins>of text</ins>.

### `LIMIT` {#LIMIT}

> ~~The limit.~~
>
> ```diff
> +LIMIT: int
> ```
>
> <ins>The new limit.</ins>

### `path` {#path}

Import path: `os.path`

> ~~Import path: `re`~~
>
> ### ~~`old_name`~~ {#old_name}
>
> ```diff
> -def old_name()
> ```
>
> ~~Old.~~
>
> ### ~~`re`~~ <ins>`new_name`</ins> {#new_name}
>
> ```diff
> +def new_name()
> ```
>
> <ins>New.</ins>

### `tokenize` {#tokenize}

> ```diff
> -def tokenize(text: str) -> list[str]
> +def tokenize(text: str, limit: int = 3) -> list[str]
> ```

Split `text` at whitespace.

Re-exported as:

- `demo.tokenize`

> Demonstrated in: ~~[1.1](#test_words)~~ <ins>[1.1](#test_last)</ins>, ~~[1.2](#test_old_name)~~ <ins>[1.2](#test_words)</ins>, ~~[1.4](#test_last)~~ <ins>[1.3](#test_new_name)</ins>, ~~[1.6](#test_unnamed)~~ <ins>[1.4](#test_added), [1.6](#test_renamed)</ins>, [2](#TestEdges)

## Demonstrations {#demonstrations}

> ```diff
> -from demo.tokens import tokenize
> -
> -ONE = 1
> -TWO = 2
> -THREE = 3
> -FOUR = 4
> -FIVE = 5
> -SIX = 6
> -SEVEN = 7
> -EIGHT = 8
> -NINE = 9
> ```
>
> Demonstrations for [`tokenize`](#tokenize) <ins>with a limit</ins>.
>
> ```diff
> +tokenize("a b", limit=1)
> ```
>
> ```diff
> +from demo.tokens import tokenize
> +
> +ONE = 1.0
> +TWO = 2
> +THREE = 3
> +FOUR = 4
> +FIVE = 5
> +SIX = 6
> +SEVEN = 7
> +EIGHT = 8
> +NINE = 9
> +TEN = 10
> ```
>
> ### <ins>1.1. Last</ins> {#test_last}
>
> ```diff
> +assert tokenize(" ") == ["", ""]
> ```

### 1.2. Words become tokens {#test_words}

> <ins>Each word is one token.</ins>

```python
assert tokenize("a b") == ["a", "b"]
```

> ### 1.3. Spaces split {#test_new_name}

More text.

```python
assert tokenize("a  b") == ["a", "b"]
```

> ```diff
> -assert True
> ```
>
> ### ~~1.4. Last~~ {#test_last}
>
> ```diff
> -assert tokenize("") == [""]
> ```
>
> ### 1.4. ~~Gone~~ <ins>Added</ins> {#test_added}
>
> ```diff
> +assert tokenize("c") == ["c"]
> ```

### 1.5. Only a docstring {#test_only_docstring}

> ### 1.6. ~~Unnamed~~ <ins>Renamed</ins> {#test_renamed}

```python
assert tokenize("x") == ["x"]
```

> ### 2. Edge cases <ins>of `tokenize`</ins> {#TestEdges}

Some edges.

```python
CASE = ""
```

#### 2.1. Empty text {#TestEdges.test_empty}

```python
assert tokenize("") == [""]
```

> ### 3. ~~Removed cases~~ <ins>Added</ins> {#TestAdded}
>
> #### 3.1. Any {#TestAdded.test_any}

```python
assert True
```

# `parse`

`demo.parse`\
`src/demo/parse.py`

Parses tokens.

## Public interface

### `parse` {#parse}

```python
def parse(text: str) -> list[str]
```

Parse the tokens from [`tokenize`](demo.tokens.md#tokenize).

Re-exported as:

- `demo.parse`
- `demo.run_parse`

Demonstrated in: [all](#demonstrations)

### `missing` {#missing}

> [!NOTE]
> **PMI003** This module does not define or import `missing`.

## Demonstrations {#demonstrations}

Demonstrations for [`parse`](#parse).

```python
from demo.parse import parse
```

> ### <ins>1.1. Empty</ins> {#test_empty}
>
> ```diff
> +assert parse("") == [""]
> ```

### 2. Parsing {#TestParse}

> ~~Old~~ <ins>New</ins> introduction.

#### 2.1. Words {#TestParse.test_words}

```python
assert parse("a b") == ["a", "b"]
```
