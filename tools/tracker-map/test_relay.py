"""Run with the relay's documented Pillow/requests-cache dependencies installed."""

import unittest
from unittest.mock import patch

import relay
import tracker_aiding_packet
import tracker_time_packet
from tracker_tile_packet import BODY_BYTES, REQUEST


class RelayDispatchTests(unittest.TestCase):
    def test_live_and_predicted_queries_use_provider_without_map_fetch(self):
        def fetch(*_):
            self.fail("assistance query must not fetch a map")

        calls = []

        class Provider:
            def fetch(self, query):
                calls.append(query)
                return b"opaque provider body"

        for product, horizon in ((0, 0), (1, 3)):
            query = b"NXA1MGA1" + bytes((product, horizon)) + b"\x00\x10\x00"
            with patch.object(relay, "aiding_reply", side_effect=lambda query, source, error:
                              tracker_aiding_packet.reply(query, source, error, lambda: 123_000_000)):
                packet = relay.reply(query, fetch, 25, Provider())
            self.assertEqual(packet[4], 0)
            self.assertEqual(packet[26:], b"opaque provider body")
            self.assertEqual(calls[-1].product, product)
            self.assertEqual(calls[-1].horizon_days, horizon)

    def test_unconfigured_assistance_is_explicitly_unavailable(self):
        query = b"NXA1MGA1\x01\x03\x00\x10\x00"
        self.assertEqual(relay.reply(query, lambda *_: self.fail("map fetch"), 25),
                         b"NXA1\x01MGA1\x01" + bytes(16))

    def test_time_query_samples_after_dispatch_without_fetching_a_map(self):
        def fetch(*_):
            self.fail("time query must not perform a tile fetch")

        sample = lambda: 1_700_000_000_123_999_999
        with patch.object(
            relay, "time_reply",
            side_effect=lambda query, error: tracker_time_packet.reply(query, error, sample),
        ):
            response = relay.reply(tracker_time_packet.REQUEST, fetch, 25)
        self.assertEqual(response, bytes.fromhex("4e585431000000018bcfe5687b0000001a"))

    def test_default_is_unavailable_and_invalid_time_request_is_not_a_map(self):
        def fetch(*_):
            self.fail("time query reached map fetching")

        self.assertEqual(
            relay.reply(tracker_time_packet.REQUEST, fetch),
            b"NXT1\x01" + bytes(12),
        )
        with self.assertRaises(ValueError):
            relay.reply(b"NXT1" + bytes(8) + b"\x01", fetch, 25)

    def test_legacy_map_request_and_unavailable_response_are_preserved(self):
        request = REQUEST.pack(b"NXM5", 15, 123, 456)
        calls = []

        def fetch(*key):
            calls.append(key)
            return bytes(BODY_BYTES)

        response = relay.reply(request, fetch, 25)
        self.assertEqual(calls, [(15, 123, 456)])
        self.assertEqual(response[:14], request + b"\x00")
        # An all-zero tile has a 32-byte palette, 170 row lengths and
        # eleven run bytes per 170-pixel row (ten runs of16, one of10).
        self.assertEqual(len(response), 14 + 32 + 170 + 170 * 11)

        def unavailable(*_):
            raise OSError("tile source unavailable")

        self.assertEqual(relay.reply(request, unavailable, 25), request + b"\x01")


if __name__ == "__main__":
    unittest.main()
