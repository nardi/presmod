"""How a `Registry` stores operations and how `lookup` finds them."""

import asyncio

from calc.registry import FIRST, LIMIT, SECOND, SUPPRESSED, Registry, lookup, register, wait


def test_names():
    """A registry lists the names of its operations."""
    registry = Registry({"add": lambda a, b: a + b})
    assert registry.names == ["add"]
    assert registry.size == 0


def test_lookup_default():
    """`lookup` returns the default for a name without an operation."""
    assert lookup("missing", 1) == 1


def test_register():
    """`register` returns a decorator that keeps the operation."""

    @register("add")
    def add(a: float, b: float) -> float:
        return a + b

    assert add(1, 2) == 3


def test_wait():
    """`wait` returns all values."""
    assert asyncio.run(wait(1, 2)) == [1, 2]


def test_constants():
    """The constants have their values."""
    assert (FIRST, SECOND, LIMIT, SUPPRESSED) == (1, 2, 10, True)
