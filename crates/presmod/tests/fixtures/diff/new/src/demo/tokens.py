"""Splits text into tokens."""

import re
import os.path as path

__all__ = ["tokenize", "Token", "LIMIT", "path", "new_name", "tokenize"]

LIMIT: int = 4
"""The new limit."""


class Token:
    """A token of text."""


def tokenize(text: str, limit: int = 3) -> list[str]:
    """Split `text` at whitespace."""
    return re.split(r"\s+", text)


def new_name():
    """New."""


type Alias = int
FIRST = SECOND = 1
LEFT, RIGHT = 1, 2
