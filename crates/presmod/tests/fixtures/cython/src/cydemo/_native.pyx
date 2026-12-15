"""Native helpers compiled with Cython."""

cimport cython


cdef class Native:
    """A native type with one value."""

    cdef int value


cpdef int run(int x):
    """Returns `x` plus one."""
    return x + 1
