"""Lists the items. Each item has a price."""

__all__ = ["Item", "PRICES"]


class Item:
    """An item with a name."""

    def __init__(self, name: str) -> None:
        self.name = name


PRICES = {"apple": 2, "pear": 3}


def _discount() -> int:
    return 1
