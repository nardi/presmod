"""How `parse` builds a tree with the usual precedence."""

from calc.parse import Node, parse


def test_number() -> None:
    """A number becomes a leaf node."""
    node = parse("7")
    assert node.left is None
    assert node.token.text == "7"


def test_precedence() -> None:
    """Multiplication binds tighter than addition!

    The root of `1 + 2 * 3` is the `+` node.
    """
    node = parse("1 + 2 * 3")
    assert isinstance(node, Node)
    assert node.token.text == "+"
