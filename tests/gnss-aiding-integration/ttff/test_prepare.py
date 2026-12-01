"""Check the new RINEX time scales and selected M9 MGA wire fields."""

from datetime import datetime, timezone
from functools import partial
import math
import struct
import unittest

from prepare import (
    BEIDOU_EPOCH, GPS_EPOCH, LEAP_SECONDS, MAX_EPHEMERIS_AGE, WEEK,
    beidou_ephemeris, glonass_ephemeris, latest_ephemerides, lnav_ephemeris,
)


def record(satellite, epoch, clock, rows):
    def columns(values):
        return "".join(" " * 19 if value is None else f"{value:19.12e}" for value in values)

    return [f"{satellite} {epoch:%Y %m %d %H %M %S}" + columns(clock),
            *("    " + columns(row) for row in rows)]


class PublicEphemeris(unittest.TestCase):
    def payload(self, frame, message_id, length, sv):
        self.assertEqual(frame[:6], bytes((0xb5, 0x62, 0x13, message_id, length, 0)))
        self.assertEqual(len(frame), length + 8)
        self.assertEqual(frame[6:10], bytes((1, 0, sv, 0)))
        return frame[6:-2]

    def test_beidou_uses_bdt_age_and_bds_layout(self):
        epoch = datetime(2026, 12, 1, 12, tzinfo=timezone.utc)
        week, toe = divmod(epoch.timestamp() - BEIDOU_EPOCH, WEEK)
        rows = [
            (6, 5 / 64, math.pi / 2**43, 0), (3 / 2**31, 1 / 128, 0, 6493),
            (toe, 0, 0, 0), (math.pi / 4, 7 / 64, 0, 0),
            (0, None, week, None), (2.8, 0, -1.7e-9, None), (None, 9, None, None),
        ]
        lines = record("C37", epoch, (2**-33, -2**-50, 2**-66), rows)
        now = epoch.timestamp() - GPS_EPOCH + 14 + MAX_EPHEMERIS_AGE
        [frame] = latest_ephemerides(lines, "C", now, beidou_ephemeris)
        p = self.payload(frame, 3, 88, 37)
        self.assertEqual(struct.unpack_from("<BhiiIhBBI", p, 5),
                         (9, 1, -1, 1, int(toe / 8), -17, 1, 6, int(toe / 8)))
        self.assertEqual(struct.unpack_from("<iiiii", p, 60), (3, 0, 7, 5, 0))
        self.assertEqual(latest_ephemerides(lines, "C", now + 1, beidou_ephemeris), [])
        lines[0] = "C38" + lines[0][3:]
        self.assertEqual(latest_ephemerides(lines, "C", now, beidou_ephemeris), [])

    def test_glonass_utc_freshness_and_midnight_slot(self):
        epoch = datetime(2026, 12, 1, 21, 15, tzinfo=timezone.utc)
        rows = [
            (-20000, 1 / 2**20, 2 / 2**30, 0),
            (14000, -2 / 2**20, -3 / 2**30, -7),
            (7100, 3 / 2**20, 4 / 2**30, 5),
            (128, 6 / 2**30, 2, 3),
        ]
        clock = (-7 / 2**30, 8 / 2**40, 0)
        lines = record("R16", epoch, clock, rows)
        now = epoch.timestamp() - GPS_EPOCH + LEAP_SECONDS + 1800
        [frame] = latest_ephemerides(lines, "R", now, glonass_ephemeris)
        p = self.payload(frame, 6, 48, 16)
        self.assertEqual(struct.unpack_from("<BBBb6i3bBhBbi", p, 4),
                         (2, 0, 1, -7, -20000 * 2048, 14000 * 2048, 7100 * 2048,
                          1, -2, 3, 2, -3, 4, 1, 8, 5, 6, 7))
        self.assertEqual(latest_ephemerides(lines, "R", now + 1, glonass_ephemeris), [])
        rows[3] = (128, 6 / 2**30, 2, 7)
        self.assertEqual(latest_ephemerides(record("R16", epoch, clock, rows), "R",
                                          now, glonass_ephemeris), [])

    def test_qzss_l1ca_health_satellite_range_and_lnav_layout(self):
        epoch = datetime(2026, 12, 1, 12, tzinfo=timezone.utc)
        week, toe = divmod(epoch.timestamp() - GPS_EPOCH, WEEK)
        rows = [
            (17, 0, 0, 0), (0, 1 / 128, 0, 6493), (toe, 0, 0, 0),
            (0, 0, 0, 0), (0, 2, week, None), (5.7, 1, -2**-31, 785),
        ]
        clock = (2**-31, 0, 0)
        now = epoch.timestamp() - GPS_EPOCH + 60
        encode = partial(lnav_ephemeris, qzss=True)
        lines = record("J03", epoch, clock, rows) + record("J07", epoch, clock, rows)
        [frame] = latest_ephemerides(lines, "J", now, encode)
        p = self.payload(frame, 5, 68, 3)
        self.assertEqual(struct.unpack_from("<BBbHH", p, 5), (3, 1, -1, 785, int(toe / 16)))
        self.assertEqual(struct.unpack_from("<IH", p, 36), (6493 * 2**19, int(toe / 16)))
        rows[5] = (5.7, 16, -2**-31, 785)
        self.assertEqual(latest_ephemerides(record("J03", epoch, clock, rows), "J", now, encode), [])
