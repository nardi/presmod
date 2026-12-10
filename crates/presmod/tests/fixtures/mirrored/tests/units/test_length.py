"""How `meters` converts a length."""

from calc.units import meters


def test_feet():
    assert meters(10) == 3.048
