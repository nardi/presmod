"""Converts a length in feet or inches to meters."""

__all__ = ["meters"]


def meters(value: float, unit: str = "ft") -> float:
    """Returns `value` in meters."""
    return value * {"ft": 0.3048, "in": 0.0254}[unit]
