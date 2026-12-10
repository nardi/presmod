"""Demonstrations for `parse`."""

from demo.parse import parse


def test_empty():
    assert parse("") == [""]


class TestParse:
    """Parsing.

    New introduction.
    """

    def test_words(self):
        assert parse("a b") == ["a", "b"]
