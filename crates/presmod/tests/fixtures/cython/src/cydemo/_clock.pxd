"""C declarations from `clock.h`."""

__all__ = ["read_clock", "CLOCK_RATE"]


cdef extern from "clock.h" nogil:
    double read_clock()

    enum:
        CLOCK_RATE
