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

#### 2.2. Token {#TestEdgeCases.test_token}

```python
assert Token("a") == Token("a")
```
