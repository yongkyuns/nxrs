"""Independent wire and source-contract checks for the GNSS time relay."""

from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools" / "tracker-map"))
import tracker_time_packet as time_packet


class TimeRelayTests(unittest.TestCase):
    def test_fresh_sample_has_independent_wire_fixture_and_outward_rounding(self):
        samples = []

        def clock():
            samples.append(True)
            return 1_700_000_000_123_999_999

        packet = time_packet.reply(b"NXT1" + b"\x00" * 9, 25, clock)
        self.assertEqual(packet, bytes.fromhex("4e585431000000018bcfe5687b0000001a"))
        self.assertEqual(samples, [True])

    def test_unknown_quality_does_not_sample_or_assert_host_time(self):
        def clock():
            self.fail("unknown clock quality must not produce a timestamp")

        self.assertEqual(
            time_packet.reply(time_packet.REQUEST, clock=clock),
            b"NXT1\x01" + bytes(12),
        )

    def test_malformed_queries_never_sample_the_clock(self):
        def clock():
            self.fail("sampled before validating the query")

        for query in (
            b"NXT2" + bytes(9),
            b"NXT1" + bytes(8),
            time_packet.REQUEST + b"\x00",
            b"NXT1" + bytes(8) + b"\x01",
            b"NXM5" + bytes(9),
        ):
            with self.subTest(query=query), self.assertRaises(ValueError):
                time_packet.reply(query, 25, clock)

    def test_error_bounds_include_wire_quantization_without_wrapping(self):
        for error in (0, 0xFFFFFFFE):
            packet = time_packet.reply(time_packet.REQUEST, error, lambda: 0)
            self.assertEqual(packet[13:], (error + 1).to_bytes(4, "big"))
        for error in (-1, 0xFFFFFFFF, "unknown"):
            with self.subTest(error=error), self.assertRaises(ValueError):
                time_packet.reply(time_packet.REQUEST, error, lambda: self.fail("invalid bound"))


if __name__ == "__main__":
    unittest.main()
