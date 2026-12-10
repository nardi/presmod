r"""Splits the text of an expression into tokens.

A token is a number or an operator. The [parser][calc.parse] reads the tokens from left
to right.

# Grammar

| Token | Pattern |
| --- | --- |
| number | `[0-9]+` |
| operator | `+`, `-`, `*` or `/` |

> [!NOTE]
> Whitespace separates tokens and does not appear in the output.

For $n$ characters, the tokenizer takes $O(n)$ steps:

$$
T(n) = \sum_{i=1}^{n} c_i
$$
"""

from __future__ import annotations

import re
from dataclasses import dataclass

__all__ = ["tokenize", "Token", "OPERATORS"]

OPERATORS = "+-*/"
"""The characters that are operators."""


@dataclass(frozen=True)
class Token:
    """A number or an operator, with its position in the text."""

    text: str
    """The text of the token."""
    position: int = 0
    """The offset of the first character."""

    @property
    def is_operator(self) -> bool:
        """Whether the token is an operator."""
        return self.text in OPERATORS


def tokenize(text: str, *, start: int = 0) -> list[Token]:
    """Splits `text` into a list of [`Token`][.Token] objects.

    `Token.is_operator` tells the operators apart. See `missing_name` and
    [the grammar][calc.grammar] for details.
    """
    return [
        Token(match.group(), start + match.start())
        for match in re.finditer(r"[0-9]+|[-+*/]", text)
    ]
