"""How `evaluate` computes the value of an expression."""

from calc.evaluate import Value, evaluate


class TestValues:
    """Values of small expressions."""

    def test_sum(self) -> None:
        """A sum adds the operands."""
        assert evaluate("1 + 2") == 3

    def test_quotient(self) -> None:
        """A quotient is a float."""
        assert isinstance(evaluate("7 / 2"), Value)
