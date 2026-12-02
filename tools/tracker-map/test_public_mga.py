"""Check the new RINEX time scales and selected M9 MGA wire fields."""

from datetime import datetime, timedelta, timezone
from functools import partial
import gzip
import math
import struct
import time
import unittest
from unittest.mock import patch

from public_mga import (
    BEIDOU_EPOCH, GPS_EPOCH, LEAP_SECONDS, MAX_EPHEMERIS_AGE, WEEK,
    assemble, beidou_ephemeris, glonass_ephemeris, latest_ephemerides, lnav_ephemeris,
)
import public_aiding
from tracker_aiding_packet import Query


def record(satellite, epoch, clock, rows):
    def columns(values):
        return "".join(" " * 19 if value is None else f"{value:19.12e}" for value in values)

    return [f"{satellite} {epoch:%Y %m %d %H %M %S}" + columns(clock),
            *("    " + columns(row) for row in rows)]


def gps_record(epoch, iod, *, transmitted=999_900_000, fit_hours=None):
    week, toe = divmod(epoch.timestamp() - GPS_EPOCH, WEEK)
    rows = [
        (iod, 0, 0, 0), (0, 1 / 128, 0, 5153), (toe, 0, 0, 0),
        (0, 0, 0, 0), (0, 2, week, None), (2, 0, 0, iod),
        (transmitted, fit_hours, None, None),
    ]
    return record("G01", epoch, (0, 0, 0), rows)


class PublicEphemeris(unittest.TestCase):
    def payload(self, frame, message_id, length, sv):
        self.assertEqual(frame[:6], bytes((0xb5, 0x62, 0x13, message_id, length, 0)))
        self.assertEqual(len(frame), length + 8)
        self.assertEqual(frame[6:10], bytes((1, 0, sv, 0)))
        return frame[6:-2]

    def test_gps_rollover_with_missing_bkg_timing_fields(self):
        center = datetime(2026, 12, 1, 14, tzinfo=timezone.utc)
        current = gps_record(center, 10)
        successor = gps_record(center + timedelta(hours=2), 11)
        for minute in range(90, 120):
            with self.subTest(minute=minute):
                now = center.timestamp() - GPS_EPOCH + minute * 60
                [frame] = latest_ephemerides(current, "G", now, lnav_ephemeris)
                self.assertEqual(struct.unpack_from("<H", frame, 14)[0], 10)
                [frame] = latest_ephemerides(successor + current, "G", now, lnav_ephemeris)
                self.assertEqual(struct.unpack_from("<H", frame, 14)[0], 11)

        expired = center.timestamp() - GPS_EPOCH + 7201
        self.assertEqual(latest_ephemerides(current, "G", expired, lnav_ephemeris), [])

    def test_gps_transmission_gate_across_week_boundary(self):
        center = datetime(2026, 12, 6, tzinfo=timezone.utc)
        start = center.timestamp() - GPS_EPOCH
        lines = gps_record(center, 12, transmitted=-1800, fit_hours=6)
        self.assertEqual(latest_ephemerides(lines, "G", start - 1801, lnav_ephemeris), [])
        [frame] = latest_ephemerides(lines, "G", start - 1800, lnav_ephemeris)
        self.assertEqual(struct.unpack_from("<H", frame, 14)[0], 12)
        self.assertEqual(latest_ephemerides(lines, "G", start + 7201, lnav_ephemeris), [])

    def test_gps_offset_reference_uses_nominal_fit_midpoint(self):
        center = datetime(2026, 12, 1, 14, tzinfo=timezone.utc)
        lines = gps_record(center - timedelta(seconds=16), 13)
        opens = center.timestamp() - GPS_EPOCH - 7200
        self.assertEqual(latest_ephemerides(lines, "G", opens - 1, lnav_ephemeris), [])
        [frame] = latest_ephemerides(lines, "G", opens, lnav_ephemeris)
        self.assertEqual(struct.unpack_from("<H", frame, 14)[0], 13)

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

    def test_source_timestamp_checked_even_when_inputs_are_cached(self):
        source = ["     3.05", "20261201 120000 UTC", "", "BCEP08BKG0"]
        now = datetime(2026, 12, 1, 12, 30, 1, tzinfo=timezone.utc).timestamp()
        with self.assertRaisesRegex(ValueError, "download current BKG"):
            assemble(source, "", b"", now, all_constellations=True)


class PublicAidingProvider(unittest.TestCase):
    def test_reuses_source_files_but_reselects_live_records_and_honors_budget(self):
        provider = public_aiding.PublicAiding()
        live = Query(b"MGA1", 0, 0, 10)
        xml_path = "/sites/default/files/sites/all/files/2026-12-01.xml"
        page = (f'<a href="{xml_path}"></a>'
                '<a href="/sites/default/files/sites/all/files/2626-05-29.xml"></a>').encode()
        inputs = [gzip.compress(b"RINEX\n"), b"YUMA", page, b"XML"]
        with (patch.object(provider, "_download", side_effect=inputs) as download,
              patch("public_aiding.assemble", return_value=(b"orbits", None, None)) as build,
              patch("public_aiding.time.time", side_effect=[100, 125, 130])):
            self.assertEqual(provider.fetch(live), b"orbits")
            self.assertEqual(provider.fetch(live), b"orbits")
            with self.assertRaisesRegex(ValueError, "budget"):
                provider.fetch(Query(b"MGA1", 0, 0, 4))
            with self.assertRaisesRegex(ValueError, "live MGA1"):
                provider.fetch(Query(b"MGA1", 1, 3, 10))
        self.assertEqual(download.call_count, 4)
        self.assertEqual(download.call_args.args[0], public_aiding.GALILEO + xml_path)
        self.assertEqual([call.args[3] for call in build.call_args_list], [100, 125, 130])
        self.assertTrue(all(call.kwargs["all_constellations"] for call in build.call_args_list))

    def test_decompression_enforces_output_limit(self):
        with patch("public_aiding.MAX_RINEX", 16):
            with self.assertRaisesRegex(ValueError, "oversized"):
                public_aiding._rinex(gzip.compress(b"x" * 17))

    def test_download_requires_http_200(self):
        provider = public_aiding.PublicAiding()
        with patch("public_aiding._bounded", return_value=b"<html>\n302"):
            with self.assertRaisesRegex(ValueError, "response"):
                provider._download(public_aiding.EPHEMERIS, 1024, time.monotonic() + 20)
