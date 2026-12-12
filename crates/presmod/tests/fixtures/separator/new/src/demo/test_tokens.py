"""How `tokenize` turns source text into tokens."""

from demo.tokens import Token, tokenize

SAMPLE_TEXT = "a bc"


class TestBasics:
    """Plain input without surprises."""

    def test_words(self) -> None:
        """Words become tokens.

        Whitespace separates tokens and does not appear in the output.
        """
        assert [token.text for token in tokenize(SAMPLE_TEXT)] == ["a", "bc"]

    def test_separator(self) -> None:
        """A separator replaces the whitespace."""
        assert [token.text for token in tokenize("a,bc", ",")] == ["a", "bc"]


class TestEdgeCases:
    """Inputs that tend to break tokenizers."""

    def test_empty(self) -> None:
        """Empty input returns no tokens."""
        assert tokenize("") == []

    def test_token(self):
        assert Token("a") == Token("a")
