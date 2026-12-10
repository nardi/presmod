# `calc`

`calc`\
`src/calc/__init__.py`

Evaluates arithmetic expressions such as `1 + 2 * 3`.

The package splits the text into tokens in [the tokenizer](calc._tokens.md), builds a
syntax tree in [`parse.py`](calc.parse.md) and computes the value in [`evaluate.py`](calc.evaluate.md). The subpackage
[`units`](calc.units.md) converts lengths.

## Public interface

### `evaluate` {#evaluate}

Re-exported from [`calc.evaluate.evaluate`](calc.evaluate.md#evaluate).

Returns the value of the expression in `text`.

### `parse` {#parse}

Re-exported from [`calc.parse.parse`](calc.parse.md#parse).

Parses `text` into a tree of [`Node`](#Node) objects.

### `Node` {#Node}

Re-exported from [`calc.parse.Node`](calc.parse.md#Node).

A node in the syntax tree, with an operator and two operands, or a number.

### `tokenize` {#tokenize}

Re-exported from [`calc._tokens.tokenize`](calc._tokens.md#tokenize).

Splits `text` into a list of [`Token`](#Token) objects.

### `Token` {#Token}

Re-exported from [`calc._tokens.Token`](calc._tokens.md#Token).

A number or an operator, with its position in the text.

### `pi` {#pi}

Import path: `math.pi`

### `units` {#units}

Re-exported from [`calc.units`](calc.units.md).

Converts lengths between units.

## Contents

- [`_tokens`](calc._tokens.md): Splits the text of an expression into tokens.
- [`evaluate`](calc.evaluate.md): Computes the value of a syntax tree from [`parse`](#parse).
- [`parse`](calc.parse.md): Builds a syntax tree from the [tokens](calc._tokens.md).
- [`registry`](calc.registry.md): Contains [`Registry`](calc.registry.md#Registry), which stores named operations, and the functions that use it.
- [`units`](calc.units.md): Converts lengths between units.
