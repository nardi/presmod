"""Contains `Registry`, which stores named operations, and the functions that use it.

Lookup rules
============

[`lookup`] finds an operation by name, and [calc.registry.register] adds one. The
[evaluator][evaluator] reads the [table][table-link] at run time, and
[the parser][calc.parse] does not use it.

![A diagram](diagram.png)

The weight of an operation is $\\frac{a}{b}$, and a [`Registry`][calc.registry.Registry]
can contain any number of operations. A name like [draft] is plain text.

[table-link]: https://example.com/table "The table"
[evaluator]: calc.evaluate
"""

from __future__ import annotations

import contextlib
import functools
import json as serialization
from collections.abc import Callable
from os.path import *
from typing import TYPE_CHECKING, TypeVar, overload

if TYPE_CHECKING:
    from calc._tokens import Token

__all__: list[str] = ["Registry", "register", "lookup", "wait"]
__all__ += ["Operation", "Number", "LIMIT", "FIRST", "SECOND", "SUPPRESSED"]
__all__ += ["serialization", "join"]

T = TypeVar("T")

type Operation = Callable[[float, float], float]
"""A function that combines two numbers."""

if TYPE_CHECKING:
    Number = float
else:
    Number = float

try:
    LIMIT: int = 10
    """The largest number of operations."""
except ValueError:
    LIMIT = 0
else:
    pass
finally:
    pass

FIRST, [SECOND, *_] = 1, [2, 3]

with contextlib.suppress(ImportError):
    SUPPRESSED = True


@functools.total_ordering
class Registry[K]:
    """A store for operations, with names of type `K`."""

    size: int = 0
    """The number of operations."""

    class Entry(tuple, metaclass=type):
        """One stored operation."""

    def __init__(self, operations: dict[K, "Operation"] | None = None) -> None:
        self.operations = dict(operations or {})

    def __eq__(self, other: object) -> bool:
        return isinstance(other, Registry) and other.operations == self.operations

    def __lt__(self, other: Registry[K]) -> bool:
        return len(self.operations) < len(other.operations)

    @property
    def names(self) -> list[K]:
        """The names of the stored operations."""
        return list(self.operations)

    def _check(self) -> None:
        pass


def register(name: str, *, replace: bool = False) -> Callable[[Operation], Operation]:
    """Returns a decorator that adds an operation under `name`."""

    def decorator(operation: Operation) -> Operation:
        return operation

    return decorator


@overload
def lookup(name: str) -> Operation: ...
@overload
def lookup(name: str, default: T) -> Operation | T: ...
def lookup(name, default=None):
    """Returns the operation with the name `name`, or `default`."""
    return default


async def wait[V](
    value: V, /, *values: V, scale: int = 1, token: Token | None = None, **options: str
) -> list[V]:
    """Returns the values after a pause."""
    return [value, *values]
