# `_length`

`calc.units._length`\
`src/calc/units/_length.py`

Converts a length in feet or inches to meters.

## Public interface

### `meters` {#meters}

```python
def meters(value: float, unit: str = "ft") -> float
```

Returns `value` in meters.

Re-exported as:

- `calc.units.meters`

Demonstrated in: [all](#demonstrations)

## Demonstrations {#demonstrations}

How [`meters`](#meters) converts a length.

```python
from calc.units._length import meters
```

### 1. Feet {#test_feet}

```python
assert meters(10) == 3.048
```
