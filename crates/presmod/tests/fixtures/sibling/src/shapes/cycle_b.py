"""Contains `Beta` and `create_alpha`."""

from shapes.cycle_a import Alpha

__all__ = ["Beta", "create_alpha"]


class Beta:
    """A base class."""


def create_alpha() -> Alpha:
    """Returns a new `Alpha`."""
    return Alpha()
