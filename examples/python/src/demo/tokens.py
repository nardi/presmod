"""Splits source text into tokens for the parser."""

from dataclasses import dataclass

__all__ = ["tokenize", "Token"]


@dataclass
class Token:
    """A word in the source text."""

    text: str
    """The characters of the word."""


def tokenize(text: str) -> list[Token]:
    """Split `text` at whitespace."""
    return [Token(word) for word in text.split()]
