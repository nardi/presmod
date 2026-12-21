# `shapes`

`shapes`\
`src/shapes/__init__.py`

Calculates properties of plane shapes.

[`circle`](shapes.circle.md) contains the circle, and [`cycle_a`](shapes.cycle_a.md) and
[`cycle_b`](shapes.cycle_b.md) depend on each other.

## Public interface

### `Circle` {#Circle}

Re-exported from [`shapes.circle.Circle`](shapes.circle.md#Circle).

A circle with a radius.

### `unit_circle` {#unit_circle}

Re-exported from [`shapes.circle.unit_circle`](shapes.circle.md#unit_circle).

Returns a circle with radius 1.

### `missing` {#missing}

> [!NOTE]
> **PMI003** This module does not define or import `missing`.

## Contents

- [`_shared`](shapes._shared.md): One of two modules that map to `test_shared.py`.
- [`circle`](shapes.circle.md): Contains [`Circle`](#Circle), a circle with a radius.
- [`cycle_a`](shapes.cycle_a.md) (import cycle 1): Contains [`Alpha`](shapes.cycle_a.md#Alpha), a subclass of [`Beta`](shapes.cycle_b.md#Beta).
- [`cycle_b`](shapes.cycle_b.md) (import cycle 1): Contains [`Beta`](shapes.cycle_b.md#Beta) and [`create_alpha`](shapes.cycle_b.md#create_alpha).
- [`dynamic`](shapes.dynamic.md): A module whose `__all__` is not a literal.
- [`lonely`](shapes.lonely.md): Contains [`lonely`](shapes.lonely.md#lonely), a function without a test file.
- [`noall`](shapes.noall.md): A module without `__all__`.
- [`shared`](shapes.shared.md): The other module that maps to `test_shared.py`.
- [`undocumented`](shapes.undocumented.md)
