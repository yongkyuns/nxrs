"""A single fresh UTC sample for a receiver-independent GNSS time query.

The operator supplies the host clock's absolute error bound. This module does
not establish clock quality. Each authenticated connection carries one query;
the clock is read only after that query has been validated.
"""

import struct
import time

REQUEST = b"NXT1" + bytes(9)
RESPONSE = struct.Struct(">4sBqI")


def clock_error_ms(value):
    """Parse an explicit clock bound, reserving 1 ms for wire rounding."""
    value = int(value)
    if not 0 <= value < 0xFFFFFFFF:
        raise ValueError("UTC clock error must be 0..4294967294 milliseconds")
    return value


def reply(request, error_ms=None, clock=time.time_ns):
    if request != REQUEST:
        raise ValueError("invalid time query")
    if error_ms is None:
        return RESPONSE.pack(b"NXT1", 1, 0, 0)
    error_ms = clock_error_ms(error_ms)
    # Integer milliseconds round down. Include that loss in the advertised
    # bound; the device separately accounts for the complete exchange delay.
    utc_ms = clock() // 1_000_000
    return RESPONSE.pack(b"NXT1", 0, utc_ms, error_ms + 1)
