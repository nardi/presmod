"""Computes the value of a syntax tree from [`parse`][calc.parse.parse]."""

from __future__ import annotations

from .parse import parse

__all__ = ["evaluate", "Value"]

Value = int | float
"""A number that [`evaluate`][calc.evaluate.evaluate] returns."""


def evaluate(text: str) -> Value:
    """Returns the value of the expression in `text`.

    The value of `7 / 2` is `3.5`, as in Python.
    """
    return parse(text).evaluate()


def apply_operator(operator: str, left: Value, right: Value) -> Value:
    if operator == "+":
        return left + right
    if operator == "-":
        return left - right
    if operator == "*":
        return left * right
    return left / right
