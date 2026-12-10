"""Parses tokens."""

from .tokens import tokenize

__all__ = ["parse", "missing"]


def parse(text: str) -> list[str]:
    """Parse the tokens from `tokenize`."""
    return tokenize(text)
