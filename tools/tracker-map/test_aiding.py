"""Stdlib-only assistance protocol/provider tests; no service requests."""

from email.message import Message
from http.client import HTTPResponse, IncompleteRead
from io import BytesIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError, URLError
from urllib.parse import parse_qs, urlsplit

import tracker_aiding_packet as aiding


def request(product=0, horizon=0, maximum=4096, format=b"MGA1"):
    return b"NXA1" + format + bytes((product, horizon)) + maximum.to_bytes(3, "big")


def credentials():
    return {
        "chipcode": "test-only-not-a-credential/+==",
        "serviceUrl": aiding.ENDPOINT,
        "allowedData": ["ulorb_l1", "ualm", "uporb_1", "uporb_3", "uporb_7", "uporb_14"],
    }


class Response:
    def __init__(self, body=b"opaque", headers=None, status=200, chunk=7):
        self.body = BytesIO(body)
        self.headers = Message()
        for name, value in headers if headers is not None else [
            ("Content-Type", "application/octet-stream"), ("Content-Length", str(len(body))),
        ]:
            self.headers[name] = value
        self.status = status
        self.chunk = chunk
        self.read_sizes = []
        self.closed = False

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.closed = True

    def read1(self, size):
        self.read_sizes.append(size)
        return self.body.read(min(size, self.chunk))


class Opener:
    def __init__(self, response=None, error=None):
        self.response = response
        self.error = error
        self.calls = []

    def open(self, request, *, timeout):
        self.calls.append((request, timeout))
        if self.error:
            raise self.error
        return self.response


class AidingPacketTests(unittest.TestCase):
    def test_wire_has_independent_fixture_and_opaque_formats(self):
        events = []

        class Provider:
            def fetch(self, query):
                events.append(query)
                return b"abc"

        def clock():
            self.assertEqual(len(events), 1)
            events.append("clock after fetch")
            return 1_700_000_000_123_999_999

        query = request(1, 255, 4096, b"ALT1")
        self.assertEqual(query, bytes.fromhex("4e584131414c543101ff001000"))
        packet = aiding.reply(query, Provider(), 25, clock)
        self.assertEqual(packet, bytes.fromhex(
            "4e58413100414c5431010000018bcfe5687b0000001a00000003" "616263"
        ))
        self.assertEqual(events[0], aiding.Query(b"ALT1", 1, 255, 4096))

    def test_invalid_queries_never_fetch_or_sample(self):
        def clock():
            self.fail("invalid query sampled a clock")

        for query in (
            b"", request()[:-1], request() + b"x", b"BAD!" + request()[4:],
            request(2), request(0, 1), request(1, 0), request(maximum=0),
            request(maximum=aiding.MAX_BYTES + 1),
        ):
            with self.subTest(query=query), self.assertRaises(ValueError):
                aiding.reply(query, object(), 25, clock)
        self.assertEqual(aiding.parse(request(1, 255)).horizon_days, 255)

    def test_unavailable_has_echo_and_never_asserts_time(self):
        class Provider:
            def fetch(self, _):
                self.fail("unqualified clock requested provider data")

        def clock():
            self.fail("unavailable reply sampled a clock")

        query = request(1, 3)
        unavailable = b"NXA1\x01MGA1\x01" + bytes(16)
        self.assertEqual(aiding.reply(query, None, 25, clock), unavailable)
        self.assertEqual(aiding.reply(query, Provider(), None, clock), unavailable)
        for body in (b"", b"x" * 4097, "not bytes"):
            provider = type("Provider", (), {"fetch": lambda _, query: body})()
            self.assertEqual(aiding.reply(query, provider, 25, clock), unavailable)
        for error in (ValueError("provider failed"), OSError("network failed")):
            class Failed:
                def fetch(self, _):
                    raise error
            self.assertEqual(aiding.reply(query, Failed(), 25, clock), unavailable)


class AssistNowTests(unittest.TestCase):
    def test_live_and_each_predicted_product_preserve_fragmented_opaque_body(self):
        body = bytes(range(256)) * 9  # Transport bytes, not orbital data.
        for product, horizon, name in [(0, 0, "ulorb_l1")] + [
            (1, days, f"uporb_{days}") for days in (1, 3, 7, 14)
        ]:
            with self.subTest(name=name):
                response = Response(body, chunk=7)
                opener = Opener(response)
                provider = aiding.AssistNow(credentials(), 2.5, opener=opener)
                packet = aiding.reply(request(product, horizon), provider, 25, lambda: 123_000_000)
                self.assertEqual(packet[26:], body)
                self.assertEqual(aiding.RESPONSE.unpack(packet[:26]),
                                 (b"NXA1", 0, b"MGA1", product, 123, 26, len(body)))
                outgoing, timeout = opener.calls[0]
                parsed = urlsplit(outgoing.full_url)
                self.assertEqual(parsed.scheme + "://" + parsed.netloc + parsed.path, aiding.ENDPOINT)
                self.assertEqual(parse_qs(parsed.query), {
                    "chipcode": [credentials()["chipcode"]],
                    "gnss": ["gps,gal,glo,bds,qzss" if product == 0 else "gps"],
                    "data": ["ulorb_l1,ualm" if product == 0 else name],
                })
                self.assertEqual(outgoing.get_header("Accept-encoding"), "identity")
                self.assertEqual(timeout, 2.5)
                self.assertTrue(response.closed)
                self.assertLessEqual(max(response.read_sizes), 1024)

    def test_live_orbits_still_work_without_almanac_entitlement(self):
        provisioned = {**credentials(), "allowedData": ["ulorb_l1"]}
        opener = Opener(Response(b"live"))
        provider = aiding.AssistNow(provisioned, opener=opener)
        self.assertEqual(aiding.reply(request(), provider, 25)[26:], b"live")
        outgoing, _ = opener.calls[0]
        self.assertEqual(parse_qs(urlsplit(outgoing.full_url).query)["data"], ["ulorb_l1"])

    def test_unsupported_format_horizon_and_entitlement_do_not_make_requests(self):
        opener = Opener(error=AssertionError("network must not be attempted"))
        provider = aiding.AssistNow(credentials(), opener=opener)
        for query in (request(format=b"ALT1"), request(1, 2), request(1, 255)):
            self.assertEqual(aiding.reply(query, provider, 25)[4], 1)
        limited = credentials()
        limited["allowedData"] = ["ulorb_l1"]
        provider = aiding.AssistNow(limited, opener=opener)
        self.assertEqual(aiding.reply(request(1, 3), provider, 25)[4], 1)
        self.assertEqual(opener.calls, [])

    def test_byte_cap_and_advertised_length_fail_closed(self):
        headers = [("Content-Type", "application/octet-stream")]
        cases = [
            (b"123456789", headers),  # Unknown-length body crosses the cap.
            (b"", headers),
            (b"1234", headers + [("Content-Length", "8")]),  # Complete-prefix truncation.
            (b"12345678", headers + [("Content-Length", "4")]),
            (b"123456789", headers + [("Content-Length", "9")]),
        ]
        for body, values in cases:
            with self.subTest(body=body, headers=values):
                response = Response(body, values, chunk=2)
                provider = aiding.AssistNow(credentials(), opener=Opener(response))
                with self.assertRaises(ValueError):
                    provider.fetch(aiding.parse(request(maximum=8)))
                self.assertTrue(response.closed)
                self.assertLessEqual(response.body.tell(), 9)
        response = Response(b"12345678", headers)
        provider = aiding.AssistNow(credentials(), opener=Opener(response))
        self.assertEqual(provider.fetch(aiding.parse(request(maximum=8))), b"12345678")

    def test_http_status_encoding_type_and_ambiguous_lengths_fail_closed(self):
        base = [("Content-Type", "application/octet-stream")]
        headers = [[], [("Content-Type", "text/plain")],
                   base + [("Content-Encoding", "gzip")],
                   base + [("Content-Type", "application/octet-stream")],
                   base + [("Content-Encoding", "identity"), ("Content-Encoding", "identity")],
                   base + [("Transfer-Encoding", "gzip")],
                   base + [("Transfer-Encoding", "identity")],
                   base + [("Transfer-Encoding", "gzip, chunked")],
                   base + [("Transfer-Encoding", "chunked"), ("Content-Length", "6")],
                   base + [("Transfer-Encoding", "chunked"), ("Transfer-Encoding", "chunked")],
                   base + [("Content-Length", "6"), ("Content-Length", "6")]]
        headers.extend(base + [("Content-Length", value)] for value in ("-1", "0", "6.0", "６", "6,6"))
        for values in headers:
            with self.subTest(headers=values), self.assertRaises(ValueError):
                aiding.AssistNow(credentials(), opener=Opener(Response(headers=values))).fetch(aiding.parse(request()))
        for status in (204, 301, 302, 307, 401, 403, 500):
            with self.subTest(status=status), self.assertRaises(ValueError):
                aiding.AssistNow(credentials(), opener=Opener(Response(status=status))).fetch(aiding.parse(request()))
        accepted = [("Content-Type", "Application/Octet-Stream; binary=true"), ("Content-Encoding", "identity")]
        self.assertEqual(aiding.AssistNow(credentials(), opener=Opener(Response(headers=accepted)))
                         .fetch(aiding.parse(request())), b"opaque")

    def test_real_http_parser_dechunks_and_rejects_conflicting_or_incomplete_framing(self):
        class Socket:
            def __init__(self, wire):
                self.wire = BytesIO(wire)

            def makefile(self, mode):
                if mode != "rb":
                    raise AssertionError("unexpected HTTP parser mode")
                return self.wire

        # Parse actual HTTP bytes with the same stdlib response implementation
        # used by HTTPS. No socket, service request or scripted header parser.
        chunked = b"3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n"
        cases = [
            (b"Content-Length: 6\r\n", b"abcdef", True),
            (b"Transfer-Encoding: chunked\r\n", chunked, True),
            (b"Transfer-Encoding: chunked\r\nContent-Length: 6\r\n", chunked, False),
            (b"Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n", chunked, False),
            (b"Transfer-Encoding: gzip, chunked\r\n", chunked, False),
            (b"Content-Length: 6\r\nContent-Length: 6\r\n", b"abcdef", False),
            (b"Content-Length: 12\r\n", b"abcdef", False),
            (b"Transfer-Encoding: chunked\r\n", chunked[:-5], False),
        ]
        for headers, body, valid in cases:
            with self.subTest(headers=headers, valid=valid):
                wire = b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n" + headers + b"\r\n" + body
                response = HTTPResponse(Socket(wire))
                response.begin()
                provider = aiding.AssistNow(credentials(), opener=Opener(response))
                if valid:
                    self.assertEqual(provider.fetch(aiding.parse(request())), b"abcdef")
                else:
                    with self.assertRaises(ValueError):
                        provider.fetch(aiding.parse(request()))
                self.assertTrue(response.closed)

    def test_transport_errors_never_expose_secret_bearing_urls(self):
        secret = credentials()["chipcode"]
        for error in (URLError(secret), OSError(secret), ValueError(secret), IncompleteRead(secret.encode()),
                      HTTPError(aiding.ENDPOINT + "?chipcode=" + secret, 302, secret, {}, None)):
            with self.subTest(error=type(error).__name__):
                provider = aiding.AssistNow(credentials(), opener=Opener(error=error))
                with self.assertRaises(ValueError) as caught:
                    provider.fetch(aiding.parse(request()))
                self.assertNotIn(secret, str(caught.exception))
                self.assertNotIn("chipcode", str(caught.exception))
                self.assertTrue(caught.exception.__suppress_context__)

    def test_body_budget_is_checked_before_and_after_each_single_read(self):
        for times, bytes_read in (([0, 31], 0), ([0, 1, 31], 1)):
            with self.subTest(times=times):
                response = Response(b"opaque", chunk=1)
                provider = aiding.AssistNow(credentials(), opener=Opener(response))
                with patch.object(aiding.time, "monotonic", side_effect=times):
                    with self.assertRaises(ValueError):
                        provider.fetch(aiding.parse(request()))
                self.assertEqual(response.body.tell(), bytes_read)
                self.assertTrue(response.closed)

    def test_canonical_endpoint_credentials_and_timeout_checked_before_network(self):
        for value in (None, {}, {**credentials(), "serviceUrl": "http://example.invalid/"},
                      {**credentials(), "chipcode": ""}, {**credentials(), "allowedData": "ulorb_l1"}):
            with self.subTest(credentials=value), self.assertRaises(ValueError):
                aiding.AssistNow(value, opener=Opener())
        for timeout in (0, -1, True, float("inf"), float("nan")):
            with self.subTest(timeout=timeout), self.assertRaises(ValueError):
                aiding.AssistNow(credentials(), timeout, opener=Opener())
        sentinel = object()
        with patch.object(aiding, "build_opener", return_value=sentinel) as build:
            provider = aiding.AssistNow(credentials())
        self.assertIs(provider._opener, sentinel)
        redirect, https = build.call_args.args
        self.assertIsInstance(redirect, aiding._NoRedirect)
        self.assertIsNone(redirect.redirect_request(None, None, 302, None, None, "https://elsewhere.invalid"))
        self.assertIsInstance(https, aiding.HTTPSHandler)

    def test_explicit_credential_file_does_not_fetch_and_malformed_file_is_sanitized(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "configured.json"
            path.write_text(json.dumps(credentials()), encoding="utf-8")
            opener = Opener(error=AssertionError("startup must not fetch"))
            with patch.object(aiding, "build_opener", return_value=opener):
                aiding.AssistNow.from_file(path)
            self.assertEqual(opener.calls, [])
            path.write_text(credentials()["chipcode"], encoding="utf-8")
            with self.assertRaises(ValueError) as caught:
                aiding.AssistNow.from_file(path)
            self.assertNotIn(credentials()["chipcode"], str(caught.exception))
            self.assertNotIn(str(path), str(caught.exception))


if __name__ == "__main__":
    unittest.main()
