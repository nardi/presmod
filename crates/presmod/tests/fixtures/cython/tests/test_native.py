"""Demonstrations for `cydemo._native`."""

from cydemo._native import Native, run


def test_run():
    """One becomes two."""
    assert run(1) == 2


def test_native():
    """A native type can be created."""
    native = Native()
    assert native is not None
