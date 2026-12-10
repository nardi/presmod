"""Contains `Circle`, a circle with a radius.

The area of a circle is $\frac{1}{2} \tau r^2$. See [the square][shapes.square].
"""

import math

__all__ = ["Circle", "unit_circle", "TAU"]

TAU = 2 * math.pi
"""The ratio of the circumference of a circle to its radius."""


class Circle:
    """A circle with a radius."""

    def __init__(self, radius: float) -> None:
        self.radius = radius

    def area(self) -> float:
        """Returns the area."""
        return TAU * self.radius**2 / 2


def unit_circle() -> Circle:
    """Returns a circle with radius 1."""
    circle = Circle(1.0)
    return circle
