"""Demonstrations for the items and their prices."""

import pytest

from shop.catalog import PRICES, Item


def test_name(apple):
    """An item has a name."""
    assert apple.name == Item("apple").name


@pytest.fixture
def apple():
    """Returns an apple."""
    return Item("apple")


def test_prices():
    """Each item has a price."""
    assert PRICES["pear"] == 3
