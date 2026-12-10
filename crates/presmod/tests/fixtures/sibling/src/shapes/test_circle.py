import pytest

from shapes.circle import TAU, Circle


def test_area():
    assert Circle(2.0).area() == pytest.approx(2 * TAU)


def test_zero_radius():
    """A circle with radius 0, e.g. a point, has area 0. This is a limit case."""
    assert Circle(0.0).area() == 0.0


class TestOuter:
    """Circles in groups."""

    class TestInner:
        """A nested group."""

        def test_inner(self):
            """Two circles with the same radius have the same area."""
            assert Circle(1.0).area() == Circle(1.0).area()
