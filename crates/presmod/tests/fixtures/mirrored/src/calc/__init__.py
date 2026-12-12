"""Evaluates arithmetic expressions such as `1 + 2 * 3`.

The package splits the text into tokens in [the tokenizer][calc._tokens], builds a
syntax tree in `parse.py` and computes the value in `evaluate.py`. The subpackage
[`units`][calc.units] converts lengths.
"""

from math import pi

from ._tokens import Token, tokenize
from .evaluate import evaluate
from . import units
from .parse import Node, parse

__all__ = ["evaluate", "parse", "Node", "tokenize", "Token", "pi", "units"]
