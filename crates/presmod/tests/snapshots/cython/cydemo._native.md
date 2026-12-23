# `_native`

`cydemo._native`\
`src/cydemo/_native.pyx`

Native helpers compiled with Cython.

## Public interface

### `Native` {#Native}

```python
class Native
```

A native type with one value.

Re-exported as:

- `cydemo.Native`

Demonstrated in: [2](#test_native)

### `run` {#run}

```python
cpdef int run(int x):
```

Re-exported as:

- `cydemo.run`

Demonstrated in: [1](#test_run)

## Demonstrations {#demonstrations}

Demonstrations for [`cydemo._native`](cydemo._native.md).

```python
from cydemo._native import Native, run
```

### 1. One becomes two {#test_run}

```python
assert run(1) == 2
```

### 2. A native type can be created {#test_native}

```python
native = Native()
assert native is not None
```
