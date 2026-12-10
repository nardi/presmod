# `registry`

`calc.registry`\
`src/calc/registry.py`

Contains [`Registry`](#Registry), which stores named operations, and the functions that use it.

## Lookup rules

[`lookup`](#lookup) finds an operation by name, and [calc.registry.register](#register) adds one. The
[evaluator](calc.evaluate) reads the [table](https://example.com/table "The table") at run time, and
[the parser](calc.parse.md) does not use it.

![A diagram](diagram.png)

The weight of an operation is $\frac{a}{b}$, and a [`Registry`](#Registry)
can contain any number of operations. A name like [draft] is plain text.

## Public interface

### `Registry` {#Registry}

```python
class Registry[K]
```

A store for operations, with names of type `K`.

Demonstrated in: [1](#test_names)

### `register` {#register}

```python
def register(name: str, *, replace: bool = False) -> Callable[[Operation], Operation]
```

Returns a decorator that adds an operation under `name`.

Demonstrated in: [3](#test_register)

### `lookup` {#lookup}

```python
@overload
def lookup(name: str) -> Operation
@overload
def lookup(name: str, default: T) -> Operation | T
```

Returns the operation with the name `name`, or `default`.

Demonstrated in: [2](#test_lookup_default)

### `wait` {#wait}

```python
async def wait[V](
    value: V,
    /,
    *values: V,
    scale: int = 1,
    token: Token | None = None,
    **options: str,
) -> list[V]
```

Returns the values after a pause.

Demonstrated in: [4](#test_wait)

### `Operation` {#Operation}

```python
type Operation = Callable[[float, float], float]
```

A function that combines two numbers.

### `Number` {#Number}

### `LIMIT` {#LIMIT}

```python
LIMIT: int
```

The largest number of operations.

Demonstrated in: [5](#test_constants)

### `FIRST` {#FIRST}

Demonstrated in: [5](#test_constants)

### `SECOND` {#SECOND}

Demonstrated in: [5](#test_constants)

### `SUPPRESSED` {#SUPPRESSED}

Demonstrated in: [5](#test_constants)

### `serialization` {#serialization}

Import path: `json`

### `join` {#join}

Import path: `os.path.join`

## Demonstrations {#demonstrations}

How a [`Registry`](#Registry) stores operations and how [`lookup`](#lookup) finds them.

```python
import asyncio

from calc.registry import FIRST, LIMIT, SECOND, SUPPRESSED, Registry, lookup, register, wait
```

### 1. A registry lists the names of its operations {#test_names}

```python
registry = Registry({"add": lambda a, b: a + b})
assert registry.names == ["add"]
assert registry.size == 0
```

### 2. `lookup` returns the default for a name without an operation {#test_lookup_default}

```python
assert lookup("missing", 1) == 1
```

### 3. `register` returns a decorator that keeps the operation {#test_register}

```python
@register("add")
def add(a: float, b: float) -> float:
    return a + b

assert add(1, 2) == 3
```

### 4. `wait` returns all values {#test_wait}

```python
assert asyncio.run(wait(1, 2)) == [1, 2]
```

### 5. The constants have their values {#test_constants}

```python
assert (FIRST, SECOND, LIMIT, SUPPRESSED) == (1, 2, 10, True)
```
