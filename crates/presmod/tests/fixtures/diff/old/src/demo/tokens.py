"""Splits text into tokens."""

import re
from os import path

__all__ = ["tokenize", "Token", "LIMIT", "path", "re", "old_name", "tokenize"]

LIMIT = 3
"""The limit."""


class Token:
    """A token."""


def tokenize(text: str) -> list[str]:
    """Split `text` at whitespace."""
    return re.split(r"\s+", text)


def old_name():
    """Old."""
