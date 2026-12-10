"""Turns text into a syntax tree.

Now with more modules.
"""

from . import sub, added, moved
from .parse import parse
from .parse import parse as run_parse
from .tokens import tokenize

__all__ = ["parse", "tokenize", "run_parse", "moved"]
