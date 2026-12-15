"""A package with a Cython extension module."""

from ._native import Native, run

__all__ = ["Native", "run"]
