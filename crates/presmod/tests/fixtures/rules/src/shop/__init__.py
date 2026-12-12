"""Sells the items in a catalog.

[`catalog`][shop.catalog] lists the items, and [`checkout`][shop.checkout] adds up their
prices.
"""

from shop.catalog import Item
from shop.checkout import total

__all__ = ["Item", "total"]
