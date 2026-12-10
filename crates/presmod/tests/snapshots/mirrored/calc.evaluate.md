# `evaluate`

`calc.evaluate`\
`src/calc/evaluate.py`

Computes the value of a syntax tree from [`parse`](calc.parse.md#parse).

## Public interface

### `evaluate` {#evaluate}

```python
def evaluate(text: str) -> Value
```

Returns the value of the expression in `text`.

The value of `7 / 2` is `3.5`, as in Python.

Re-exported as:

- `calc.evaluate`

Demonstrated in: [all](#demonstrations)

### `Value` {#Value}

A number that [`evaluate`](#evaluate) returns.

Demonstrated in: [2](#TestValues.test_quotient)

## Demonstrations {#demonstrations}

How [`evaluate`](#evaluate) computes the value of an expression.

```python
from calc.evaluate import Value, evaluate
```

### Values of small expressions {#TestValues}

#### 1. A sum adds the operands {#TestValues.test_sum}

```python
assert evaluate("1 + 2") == 3
```

#### 2. A quotient is a float {#TestValues.test_quotient}

```python
assert isinstance(evaluate("7 / 2"), Value)
```
