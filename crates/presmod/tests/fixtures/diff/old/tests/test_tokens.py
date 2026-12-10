"""Demonstrations for `tokenize`."""

from demo.tokens import tokenize

ONE = 1
TWO = 2
THREE = 3
FOUR = 4
FIVE = 5
SIX = 6
SEVEN = 7
EIGHT = 8
NINE = 9


def test_words():
    """Words become tokens."""
    assert tokenize("a b") == ["a", "b"]


def test_old_name():
    """Spaces split.

    More text.
    """
    assert tokenize("a  b") == ["a", "b"]


def test_gone():
    """Gone."""
    assert True


def test_last():
    assert tokenize("") == [""]


def test_only_docstring():
    """Only a docstring."""


def test_unnamed():
    assert tokenize("x") == ["x"]


class TestEdges:
    """Edge cases.

    Some edges.
    """

    CASE = ""

    def test_empty(self):
        """Empty text."""
        assert tokenize("") == [""]


class TestRemoved:
    """Removed cases."""

    def test_any(self):
        assert True
