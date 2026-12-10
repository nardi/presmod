# `parse`

`calc.parse`\
`src/calc/parse.py`

Builds a syntax tree from the [tokens](calc._tokens.md).

The parser follows the usual precedence. `*` and `/` bind tighter than `+` and `-`.

## Public interface

### `parse` {#parse}

```python
def parse(text: str) -> Node
```

Parses `text` into a tree of [`Node`](#Node) objects.

The function calls [`tokenize`](calc._tokens.md#tokenize) first.

Re-exported as:

- `calc.parse`

Demonstrated in: [all](#demonstrations)

### `Node` {#Node}

```python
class Node
```

A node in the syntax tree, with an operator and two operands, or a number.

Re-exported as:

- `calc.Node`

Demonstrated in: [2](#test_precedence)

## Demonstrations {#demonstrations}

How [`parse`](#parse) builds a tree with the usual precedence.

```python
from calc.parse import Node, parse
```

### 1. A number becomes a leaf node {#test_number}

```python
node = parse("7")
assert node.left is None
assert node.token.text == "7"
```

### 2. Multiplication binds tighter than addition! {#test_precedence}

The root of `1 + 2 * 3` is the `+` node.

```python
node = parse("1 + 2 * 3")
assert isinstance(node, Node)
assert node.token.text == "+"
```
