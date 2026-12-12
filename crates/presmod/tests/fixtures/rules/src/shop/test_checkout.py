"""Demonstrations for the total price."""

from shop.catalog import Item
from shop.checkout import total


def test_total():
    """The total is the sum of the prices, less the discount."""
    assert total([Item("apple"), Item("pear")]) == 4
