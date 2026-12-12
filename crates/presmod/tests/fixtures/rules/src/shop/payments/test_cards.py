"""Demonstrations for card payments."""

from shop.payments.cards import charge


def test_charge():
    """A charge returns the amount."""
    assert charge(5) == 5
