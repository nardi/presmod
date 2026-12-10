"""Demonstrations for `parse`."""

from demo.parse import parse


class TestParse:
    """Parsing.

    Old introduction.
    """

    def test_words(self):
        assert parse("a b") == ["a", "b"]
