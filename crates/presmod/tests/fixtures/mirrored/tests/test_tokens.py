"""How `tokenize` splits an expression into tokens."""

import pytest

from calc._tokens import OPERATORS, Token, tokenize

SAMPLE = "12 + 3"


def _texts(tokens: list[Token]) -> list[str]:
    return [token.text for token in tokens]


class TestBasics:
    """Plain input without surprises."""

    def test_numbers_and_operators(self) -> None:
        """Numbers and operators become tokens.

        Whitespace does not appear in the output.
        """
        assert _texts(tokenize(SAMPLE)) == ["12", "+", "3"]

    # A comment directly above a test is not on the poster.
    def test_positions(self) -> None:
        """Each token has the offset of its first character."""
        assert [token.position for token in tokenize(SAMPLE)] == [0, 3, 5]


class TestOperators:
    """Operators and their properties."""

    @pytest.fixture
    def operator_tokens(self) -> list[Token]:
        return tokenize(OPERATORS)

    def test_all_operators(self, operator_tokens: list[Token]) -> None:
        """Each operator character is one token."""
        assert len(operator_tokens) == len(OPERATORS)
        assert all(token.is_operator for token in operator_tokens)


def test_start_offset() -> None:
    """The `start` argument shifts each position."""
    assert tokenize("1", start=4) == [Token("1", 4)]


@pytest.mark.parametrize("text", ["", "   "])
def test_empty_input(text: str) -> None:
    """Does input without tokens return an empty list?

    It does, so the parser needs no special case.
    """
    assert tokenize(text) == []
