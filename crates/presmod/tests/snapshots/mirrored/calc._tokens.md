# `_tokens`

`calc._tokens`\
`src/calc/_tokens.py`

Splits the text of an expression into tokens.

A token is a number or an operator. The [parser](calc.parse.md) reads the tokens from left
to right.

## Grammar

| Token | Pattern |
| --- | --- |
| number | `[0-9]+` |
| operator | `+`, `-`, `*` or `/` |

> [!NOTE]
> Whitespace separates tokens and does not appear in the output.

For $n$ characters, the tokenizer takes $O(n)$ steps:

$$
T(n) = \sum_{i=1}^{n} c_i
$$

## Public interface

### `tokenize` {#tokenize}

```python
def tokenize(text: str, *, start: int = 0) -> list[Token]
```

Splits `text` into a list of [`Token`](#Token) objects.

`Token.is_operator` tells the operators apart. See `missing_name` and
[the grammar][calc.grammar] for details.

Re-exported as:

- `calc.tokenize`

Demonstrated in: [1](#TestBasics), [3.1](#test_start_offset), [3.2](#test_empty_input)

### `Token` {#Token}

```python
class Token
```

A number or an operator, with its position in the text.

Re-exported as:

- `calc.Token`

Demonstrated in: [3.1](#test_start_offset)

### `OPERATORS` {#OPERATORS}

The characters that are operators.

Demonstrated in: [2](#TestOperators)

## Demonstrations {#demonstrations}

How [`tokenize`](#tokenize) splits an expression into tokens.

```python
import pytest

from calc._tokens import OPERATORS, Token, tokenize

SAMPLE = "12 + 3"


def _texts(tokens: list[Token]) -> list[str]:
    return [token.text for token in tokens]
```

### 1. Plain input without surprises {#TestBasics}

#### 1.1. Numbers and operators become tokens {#TestBasics.test_numbers_and_operators}

Whitespace does not appear in the output.

```python
assert _texts(tokenize(SAMPLE)) == ["12", "+", "3"]
```

#### 1.2. Each token has the offset of its first character {#TestBasics.test_positions}

```python
assert [token.position for token in tokenize(SAMPLE)] == [0, 3, 5]
```

### 2. Operators and their properties {#TestOperators}

```python
@pytest.fixture
def operator_tokens(self) -> list[Token]:
    return tokenize(OPERATORS)
```

#### 2.1. Each operator character is one token {#TestOperators.test_all_operators}

```python
assert len(operator_tokens) == len(OPERATORS)
assert all(token.is_operator for token in operator_tokens)
```

### 3.1. The `start` argument shifts each position {#test_start_offset}

```python
assert tokenize("1", start=4) == [Token("1", 4)]
```

### 3.2. Does input without tokens return an empty list? {#test_empty_input}

It does, so the parser needs no special case.

```python
assert tokenize(text) == []
```
