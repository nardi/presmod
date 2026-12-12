"""Adds up the prices of the items in a basket."""

from shop.catalog import PRICES, Item, _discount
from shop.payments.cards import charge

__all__ = ["total"]


def total(items: list[Item]) -> int:
    """Returns the total price of `items`, and charges it."""
    return charge(sum(PRICES[item.name] for item in items) - _discount())
