"""Builds a syntax tree from the [tokens][calc._tokens].

The parser follows the usual precedence. `*` and `/` bind tighter than `+` and `-`.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from ._tokens import Token, tokenize

if TYPE_CHECKING:
    from .evaluate import Value

__all__ = ["parse", "Node"]


class Node:
    """A node in the syntax tree, with an operator and two operands, or a number."""

    def __init__(self, token: Token, left: Node | None = None, right: Node | None = None) -> None:
        self.token = token
        self.left = left
        self.right = right

    def evaluate(self) -> Value:
        """Returns the value of the subtree."""
        from calc import evaluate as evaluation

        if self.left is None or self.right is None:
            return int(self.token.text)
        return evaluation.apply_operator(self.token.text, self.left.evaluate(), self.right.evaluate())


def parse(text: str) -> Node:
    """Parses `text` into a tree of [`Node`][calc.parse.Node] objects.

    The function calls `tokenize` first.
    """
    tokens = tokenize(text)
    node, _ = _parse_sum(tokens, 0)
    return node


def _parse_sum(tokens: list[Token], index: int) -> tuple[Node, int]:
    left, index = _parse_product(tokens, index)
    while index < len(tokens) and tokens[index].text in "+-":
        operator = tokens[index]
        right, index = _parse_product(tokens, index + 1)
        left = Node(operator, left, right)
    return left, index


def _parse_product(tokens: list[Token], index: int) -> tuple[Node, int]:
    left = Node(tokens[index])
    index += 1
    while index < len(tokens) and tokens[index].text in "*/":
        operator = tokens[index]
        left = Node(operator, left, Node(tokens[index + 1]))
        index += 2
    return left, index
