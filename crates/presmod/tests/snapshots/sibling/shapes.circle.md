# `circle`

`shapes.circle`\
`src/shapes/circle.py`

Contains [`Circle`](#Circle), a circle with a radius.

The area of a circle is $\frac{1}{2} \tau r^2$. See [the square][shapes.square].

## Public interface

### `Circle` {#Circle}

```python
class Circle
```

A circle with a radius.

Re-exported as:

- `shapes.Circle`

Demonstrated in: [all](#demonstrations)

### `unit_circle` {#unit_circle}

```python
def unit_circle() -> Circle
```

Returns a circle with radius 1.

Re-exported as:

- `shapes.unit_circle`

### `TAU` {#TAU}

The ratio of the circumference of a circle to its radius.

Demonstrated in: [1.1](#test_area)

## Demonstrations {#demonstrations}

```python
import pytest

from shapes.circle import TAU, Circle
```

### 1.1. Area {#test_area}

```python
assert Circle(2.0).area() == pytest.approx(2 * TAU)
```

### 1.2. Zero radius {#test_zero_radius}

A circle with radius 0, e.g. a point, has area 0. This is a limit case.

```python
assert Circle(0.0).area() == 0.0
```

### 2. Circles in groups {#TestOuter}

```python
class TestInner:
    """A nested group."""

    def test_inner(self):
        """Two circles with the same radius have the same area."""
        assert Circle(1.0).area() == Circle(1.0).area()
```
