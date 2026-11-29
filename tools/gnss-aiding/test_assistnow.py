"""Host-only behavior checks; no service or receiver requests.

The only orbit evidence is the pinned historical binary in fixtures/. Mutated
frames below exercise protocol rejection, never fresh or synthetic orbit claims.
Run: python -m unittest discover -s tools/gnss-aiding -p 'test_*.py' -v
"""

from collections import Counter
from contextlib import redirect_stderr, redirect_stdout
from email.message import Message
import hashlib
from http.client import IncompleteRead
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock
from urllib.error import HTTPError, URLError
from urllib.parse import parse_qs, urlsplit
from urllib.request import HTTPRedirectHandler

import assistnow


FIXTURE = Path(__file__).parent / "fixtures" / "pyubx2-assistnow-20210201.ubx"
ORIGINAL = FIXTURE.read_bytes()
# Original time frame, then the ten contiguous GPS EPH frames (skip position).
GPS = ORIGINAL[:32] + ORIGINAL[60:820]
EPH = ORIGINAL[60:136]
SECRET = "fixture-chipcode+/="
CREDENTIALS = {
    "chipcode": SECRET,
    "serviceUrl": assistnow.ENDPOINT,
    "allowedData": ["ulorb_l1"],
}
ORIGINAL_SHA256 = "870a01f62b82f33b1202988e9479c0256ee07a641b44b3b768850fc3f815a1e2"
GPS_SHA256 = "ed18c9c3986acb67fdfa87e71ed5ae6c67bb34367c09da0dd3340047cdf6d629"


def frame(payload, cls=0x13, ident=0):
    """Reframe test data with an independently expressed UBX checksum."""
    body = bytes((cls, ident)) + len(payload).to_bytes(2, "little") + bytes(payload)
    checks = sum(body) & 255, sum((len(body) - i) * v for i, v in enumerate(body)) & 255
    return b"\xb5\x62" + body + bytes(checks)


class Response(io.BytesIO):
    def __init__(self, body, headers=None, status=200, chunk_size=None):
        super().__init__(body)
        self.status = status
        self.headers = Message()
        pairs = headers if headers is not None else [
            ("Content-Type", "application/octet-stream"), ("Content-Length", str(len(body)))
        ]
        for key, value in pairs:
            self.headers.add_header(key, value)
        self.chunk_size = chunk_size
        self.read_sizes = []
        self.delivered = 0

    def read(self, size=-1):
        self.read_sizes.append(size)
        if self.chunk_size is not None:
            size = min(size, self.chunk_size)
        value = super().read(size)
        self.delivered += len(value)
        return value


class Opener:
    def __init__(self, response=None, error=None):
        self.response, self.error = response, error
        self.calls = []

    def open(self, request, *, timeout):
        self.calls.append((request, timeout))
        if self.error is not None:
            raise self.error
        return self.response


class InspectionTests(unittest.TestCase):
    def test_historical_blob_identity_and_inventory(self):
        self.assertEqual(len(ORIGINAL), 8072)
        self.assertEqual(hashlib.sha256(ORIGINAL).hexdigest(), ORIGINAL_SHA256)
        self.assertEqual(
            hashlib.sha1(b"blob 8072\0" + ORIGINAL).hexdigest(),
            "1bf5c519bf590e73b62ea1ebcb85b4f6efd58e92",
        )
        report = assistnow.inspect(ORIGINAL)
        self.assertEqual((report["size_bytes"], report["frame_count"]), (8072, 153))
        self.assertEqual(report["sha256"], ORIGINAL_SHA256)
        inventory = Counter(
            (f["class"], f["id"], f["payload_prefix_hex"][:2], f["payload_length"])
            for f in report["frames"]
        )
        self.assertEqual(inventory, Counter({
            (19, 64, "10", 24): 1, (19, 64, "01", 20): 1,
            (19, 0, "01", 68): 10, (19, 6, "01", 48): 10,
            (19, 3, "01", 88): 11, (19, 2, "01", 76): 10,
            (19, 0, "02", 36): 31, (19, 6, "02", 36): 22,
            (19, 3, "02", 40): 25, (19, 2, "02", 32): 22,
            (19, 0, "04", 40): 1, (19, 0, "06", 16): 1,
            (19, 0, "05", 20): 1, (19, 6, "03", 20): 1,
            (19, 3, "04", 68): 1, (19, 3, "06", 16): 1,
            (19, 3, "05", 20): 1, (19, 2, "03", 12): 1,
            (19, 2, "05", 20): 1, (19, 64, "30", 72): 1,
        }))
        self.assertFalse(report["gps_live_profile"]["matches"])
        self.assertEqual(report["orbit_validity"], "unknown")

    def test_exact_byte_subset_and_raw_fields(self):
        report = assistnow.inspect(GPS)
        self.assertEqual((len(GPS), report["frame_count"]), (792, 11))
        self.assertEqual(report["sha256"], GPS_SHA256)
        self.assertTrue(report["gps_live_profile"]["matches"])
        self.assertEqual(report["gps_live_profile"]["issues"], [])
        self.assertEqual(report["gps_coverage"], {
            "record_count": 10, "unique_sv_ids": [2, 4, 5, 9, 16, 18, 25, 26, 29, 31],
            "duplicate_sv_ids": [],
        })
        self.assertEqual([f["offset"] for f in report["frames"]],
                         [0] + list(range(32, 792, 76)))
        utc = report["frames"][0]["decoded"]
        self.assertEqual(
            [utc[key] for key in ("year", "month", "day", "hour", "minute", "second",
                                 "nanoseconds", "leap_seconds")],
            [2021, 1, 31, 18, 34, 26, 551000000, 18],
        )
        eph = report["frames"][1]["decoded"]
        self.assertEqual((eph["sv_id"], eph["iodc"], eph["toc_s"], eph["toe_s"]),
                         (2, 39, 72000, 72000))
        self.assertEqual(report["orbit_validity"], "unknown")

    def test_strict_framing_has_no_resynchronization(self):
        wrong_length = bytearray(GPS)
        wrong_length[4:6] = (0xFFFF).to_bytes(2, "little")
        corrupt = bytearray(GPS)
        corrupt[50] ^= 1
        cases = [b"", b"\xb5\x62", GPS[:7], GPS[:-1], bytes(wrong_length),
                 bytes(corrupt), b"x" + GPS, GPS + b"x",
                 GPS[:32] + b"garbage!" + GPS[32:]]
        for data in cases:
            with self.subTest(size=len(data), prefix=data[:8]), self.assertRaises(ValueError):
                assistnow.inspect(data)
        complete_boundaries = {32 + 76 * n for n in range(11)}
        for cut in range(1, len(GPS)):
            if cut not in complete_boundaries:
                with self.subTest(cut=cut), self.assertRaises(ValueError):
                    assistnow.inspect(GPS[:cut])

    def test_unknown_record_type_version_and_length_remain_inventory(self):
        payload = EPH[6:-2]
        variants = [
            frame(payload, cls=0xFF), frame(b"\x02" + payload[1:]),
            frame(payload[:1] + b"\x01" + payload[2:]), frame(payload[:-1]),
            frame(b""),
        ]
        for unknown in variants:
            with self.subTest(record=unknown[:10]):
                report = assistnow.inspect(GPS + unknown)
                self.assertEqual(report["frames"][-1]["kind"], "unknown")
                self.assertNotIn("decoded", report["frames"][-1])
                self.assertFalse(report["gps_live_profile"]["matches"])
                self.assertEqual(report["orbit_validity"], "unknown")

    def test_profile_rejects_duplicates_bad_sv_and_time_order(self):
        duplicate = assistnow.inspect(GPS + EPH)
        self.assertEqual(duplicate["gps_coverage"]["duplicate_sv_ids"], [2])
        self.assertFalse(duplicate["gps_live_profile"]["matches"])
        cases = [GPS[:32], GPS[32:], GPS[32:] + GPS[:32], GPS + GPS[:32]]
        for sv in (0, 33):
            payload = bytearray(EPH[6:-2])
            payload[2] = sv
            cases.append(GPS[:32] + frame(payload))
        for data in cases:
            with self.subTest(size=len(data), prefix=data[:10]):
                self.assertFalse(assistnow.inspect(data)["gps_live_profile"]["matches"])

    def test_utc_fields_are_raw_not_absolute_validity(self):
        payload = bytearray(GPS[6:30])
        payload[3] = 0x80
        payload[11] = 0xA5
        payload[12:16] = (0xFFFFFFFF).to_bytes(4, "little")
        report = assistnow.inspect(frame(payload, ident=0x40) + GPS[32:])
        utc = report["frames"][0]["decoded"]
        self.assertEqual((utc["leap_seconds"], utc["bitfield0"], utc["nanoseconds"]),
                         (-128, 0xA5, 0xFFFFFFFF))
        self.assertEqual(report["orbit_validity"], "unknown")


class CaptureTests(unittest.TestCase):
    def setUp(self):
        # Any forgotten injected opener fails locally instead of contacting a service.
        guard = mock.patch.object(assistnow, "build_opener",
                                  side_effect=AssertionError("unexpected network opener"))
        guard.start()
        self.addCleanup(guard.stop)

    def test_request_encoding_short_reads_and_safe_metadata(self):
        response = Response(GPS, [
            ("cOnTeNt-TyPe", "Application/Octet-Stream; charset=binary"),
            ("Content-Length", str(len(GPS))), ("Content-Encoding", "identity"),
            ("Date", "Sun, 31 Jan 2021 18:34:26 GMT"),
        ], chunk_size=7)
        opener = Opener(response)
        body, meta = assistnow.capture(CREDENTIALS, len(GPS), 4.5, opener=opener)
        self.assertEqual(body, GPS)
        self.assertEqual(len(opener.calls), 1)
        request, timeout = opener.calls[0]
        url = urlsplit(request.full_url)
        self.assertEqual(url.scheme + "://" + url.netloc + url.path, assistnow.ENDPOINT)
        self.assertEqual(parse_qs(url.query), {
            "chipcode": [SECRET], "gnss": ["gps"], "data": ["ulorb_l1"],
        })
        self.assertEqual(timeout, 4.5)
        self.assertEqual(request.get_header("Accept"), "application/octet-stream")
        self.assertEqual(request.get_header("Accept-encoding"), "identity")
        self.assertTrue(response.closed)
        self.assertEqual(meta["request"], {
            "endpoint": assistnow.ENDPOINT, "parameters": {"gnss": "gps", "data": "ulorb_l1"},
        })
        self.assertEqual(meta["payload"], {"size_bytes": 792, "sha256": GPS_SHA256})
        self.assertEqual(meta["http"], {
            "status": 200, "content_type": "application/octet-stream",
            "content_encoding": "identity", "content_length": 792,
            "date_utc": "2021-01-31T18:34:26+00:00",
        })
        self.assertEqual(meta["capture"]["max_bytes"], 792)
        self.assertEqual(meta["capture"]["timeout_seconds"], 4.5)
        self.assertEqual(meta["capture"]["timeout_kind"], "socket_io")
        self.assertEqual(meta["capture"]["clock_accuracy"], "unknown")
        self.assertGreaterEqual(meta["capture"]["elapsed_seconds"], 0)
        self.assertEqual(meta["inspection"], assistnow.inspect(GPS))
        self.assertIsNone(meta["inspection_error"])
        self.assertNotIn(SECRET, json.dumps(meta))
        self.assertNotIn("chipcode", json.dumps(meta))

    def test_absent_length_and_unparseable_date_are_unknown(self):
        body, meta = assistnow.capture(CREDENTIALS, len(GPS), 1, opener=Opener(Response(
            GPS, [("Content-Type", "application/octet-stream"), ("Date", "unknown")]
        )))
        self.assertEqual(body, GPS)
        self.assertIsNone(meta["http"]["content_length"])
        self.assertIsNone(meta["http"]["date_utc"])
        self.assertEqual(meta["inspection"]["orbit_validity"], "unknown")

    def test_declared_length_detects_frame_boundary_truncation_and_excess(self):
        # GPS[:-76] is itself valid UBX: only the HTTP length reveals truncation.
        self.assertTrue(assistnow.inspect(GPS[:-76])["gps_live_profile"]["matches"])
        for body in (GPS[:-76], GPS + EPH):
            response = Response(body, [("Content-Type", "application/octet-stream"),
                                       ("Content-Length", str(len(GPS)))])
            with self.subTest(size=len(body)), self.assertRaises(ValueError):
                assistnow.capture(CREDENTIALS, len(GPS) + 76, 1, opener=Opener(response))

    def test_byte_cap_applies_with_and_without_content_length(self):
        declared = Response(GPS)
        with self.assertRaises(ValueError):
            assistnow.capture(CREDENTIALS, len(GPS) - 1, 1, opener=Opener(declared))
        self.assertEqual(declared.read_sizes, [])
        streamed = Response(GPS, [("Content-Type", "application/octet-stream")], chunk_size=7)
        with self.assertRaises(ValueError):
            assistnow.capture(CREDENTIALS, 32, 1, opener=Opener(streamed))
        self.assertLessEqual(streamed.delivered, 33)
        self.assertTrue(all(0 < size <= 33 for size in streamed.read_sizes))

    def test_rejects_http_status_type_encoding_and_ambiguous_lengths(self):
        base = [("Content-Type", "application/octet-stream")]
        cases = [(status, base) for status in (204, 301, 302, 307, 401, 500)]
        cases += [(200, []), (200, [("Content-Type", "text/html " + SECRET)]),
                  (200, base + [("Content-Encoding", "gzip")])]
        cases += [(200, base + [("Content-Length", value)])
                  for value in ("", "-1", "1.0", "1, 1", "１２３")]
        cases += [(200, base + [("Content-Length", "792"), ("Content-Length", "792")]),
                  (200, base + [("Content-Type", "application/octet-stream")]),
                  (200, base + [("Content-Encoding", "identity"), ("Content-Encoding", "gzip")])]
        for status, headers in cases:
            opener = Opener(Response(GPS, headers, status))
            with self.subTest(status=status, headers=headers):
                with self.assertRaises(ValueError) as err:
                    assistnow.capture(CREDENTIALS, 9000, 1, opener=opener)
                self.assertEqual(len(opener.calls), 1)
                self.assertNotIn(SECRET, str(err.exception))

    def test_network_errors_do_not_leak_request_credentials(self):
        url = assistnow.ENDPOINT + "?chipcode=" + SECRET
        for error in (URLError(url), OSError(url), IncompleteRead(b"partial", 10),
                      HTTPError(url, 302, url, Message(), io.BytesIO(b"redirect")),
                      HTTPError(url, 503, url, Message(), io.BytesIO(b"unavailable"))):
            with self.subTest(error=type(error).__name__):
                with self.assertRaises(ValueError) as err:
                    assistnow.capture(CREDENTIALS, 9000, 1, opener=Opener(error=error))
                self.assertNotIn(SECRET, str(err.exception))
                self.assertNotIn("chipcode=", str(err.exception))

    def test_default_factory_disables_redirects(self):
        opener = Opener(Response(GPS))
        with mock.patch.object(assistnow, "build_opener", return_value=opener) as build:
            assistnow.capture(CREDENTIALS, 9000, 1)
        redirects = [h for h in build.call_args.args if isinstance(h, HTTPRedirectHandler)]
        self.assertEqual(len(redirects), 1)
        self.assertIsNone(redirects[0].redirect_request(
            opener.calls[0][0], None, 302, "Found", Message(), "https://example.invalid/"
        ))

    def test_invalid_inputs_never_open_a_request(self):
        credentials = [None, {}, {**CREDENTIALS, "chipcode": ""},
                       {**CREDENTIALS, "serviceUrl": "https://example.invalid/" + SECRET},
                       {**CREDENTIALS, "allowedData": ["uporb_1"]},
                       {**CREDENTIALS, "allowedData": "ulorb_l1"}]
        cases = [(c, 9000, 1) for c in credentials]
        cases += [(CREDENTIALS, cap, 1) for cap in (0, -1, True, 2.5)]
        cases += [(CREDENTIALS, 9000, timeout) for timeout in (0, -1, True, float("nan"), float("inf"))]
        for creds, cap, timeout in cases:
            opener = Opener()
            with self.subTest(cap=cap, timeout=timeout):
                with self.assertRaises(ValueError) as err:
                    assistnow.capture(creds, cap, timeout, opener=opener)
                self.assertEqual(opener.calls, [])
                self.assertNotIn(SECRET, str(err.exception))

    def test_complete_malformed_body_is_retained_as_evidence(self):
        for invalid in (b"", GPS[:-1], b"<html>not UBX</html>"):
            with self.subTest(size=len(invalid)):
                body, meta = assistnow.capture(CREDENTIALS, 9000, 1,
                                              opener=Opener(Response(invalid)))
                self.assertEqual(body, invalid)
                self.assertEqual(meta["payload"], {
                    "size_bytes": len(invalid), "sha256": hashlib.sha256(invalid).hexdigest(),
                })
                self.assertIsNone(meta["inspection"])
                self.assertIsInstance(meta["inspection_error"], str)


class CommandTests(unittest.TestCase):
    def test_capture_saves_exact_evidence_before_profile_exit(self):
        for payload, expected_status in ((GPS, 0), (ORIGINAL, 2), (GPS[:-1], 2)):
            with self.subTest(size=len(payload)), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                credentials = root / "credentials.json"
                credentials.write_text(json.dumps(CREDENTIALS), encoding="utf-8")
                destination = root / "capture"
                result = assistnow.capture(CREDENTIALS, 9000, 3, opener=Opener(Response(payload)))
                stdout, stderr = io.StringIO(), io.StringIO()
                with mock.patch.object(assistnow, "capture", return_value=result) as capture, \
                        redirect_stdout(stdout), redirect_stderr(stderr):
                    status = assistnow.main([
                        "capture", "--credentials", str(credentials), "--output", str(destination),
                        "--max-bytes", "9000", "--timeout", "3",
                    ])
                self.assertEqual(status, expected_status)
                capture.assert_called_once_with(CREDENTIALS, 9000, 3.0)
                self.assertEqual((destination / "response.ubx").read_bytes(), payload)
                saved = json.loads((destination / "capture.json").read_text(encoding="utf-8"))
                self.assertEqual(saved, result[1])
                self.assertEqual(json.loads(stdout.getvalue()), saved)
                self.assertNotIn(SECRET, stdout.getvalue() + stderr.getvalue())

    def test_capture_failure_removes_new_output_directory(self):
        for error in (ValueError("HTTP body length mismatch"), OSError("transport unavailable")):
            with self.subTest(error=type(error).__name__), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                credentials = root / "credentials.json"
                credentials.write_text(json.dumps(CREDENTIALS), encoding="utf-8")
                destination = root / "capture"
                stdout, stderr = io.StringIO(), io.StringIO()
                with mock.patch.object(assistnow, "capture", side_effect=error) as capture, \
                        redirect_stdout(stdout), redirect_stderr(stderr):
                    status = assistnow.main([
                        "capture", "--credentials", str(credentials), "--output", str(destination),
                        "--max-bytes", "9000",
                    ])
                self.assertEqual(status, 2)
                capture.assert_called_once_with(CREDENTIALS, 9000, 30.0)
                self.assertFalse(destination.exists())
                self.assertEqual(list(root.iterdir()), [credentials])
                self.assertEqual(stdout.getvalue(), "")
                self.assertTrue(stderr.getvalue().startswith("error:"))

    def test_existing_output_is_never_overwritten_or_requested(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "capture"
            output.mkdir()
            sentinel = output / "response.ubx"
            sentinel.write_bytes(b"keep")
            with mock.patch.object(assistnow, "capture") as capture, \
                    redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                status = assistnow.main([
                    "capture", "--credentials", str(Path(temp) / "missing.json"),
                    "--output", str(output), "--max-bytes", "9000",
                ])
            self.assertEqual(status, 2)
            capture.assert_not_called()
            self.assertEqual(sentinel.read_bytes(), b"keep")

    def test_inspect_profile_is_an_explicit_requirement(self):
        for flags, expected_status in (([], 0), (["--require-gps-live"], 2)):
            stdout = io.StringIO()
            with self.subTest(flags=flags), redirect_stdout(stdout):
                status = assistnow.main(["inspect", str(FIXTURE), "--max-bytes", "8072"] + flags)
            self.assertEqual(status, expected_status)
            self.assertEqual(json.loads(stdout.getvalue())["sha256"], ORIGINAL_SHA256)


if __name__ == "__main__":
    unittest.main()
