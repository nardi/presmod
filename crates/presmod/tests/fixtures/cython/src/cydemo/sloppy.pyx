"""A sloppy Cython module."""

from cydemo._native cimport run


cpdef int double(int x):
    return run(x) * 2
