#!/usr/bin/env python3
"""Inspect UBX evidence or capture one provisioned GPS Live Orbits response.

Python 3.10+. Host-only; no receiver I/O, provisioning, retries, or validity inference.
Record layouts: u-blox M9 SPG 4.04, UBX-21022436 R02, sections 3.13.8.1
and 3.13.9.3. The gps-live-v0 profile checks structure, not service qualification.
"""

import argparse
from collections import Counter
from datetime import datetime, timezone
from email.utils import parsedate_to_datetime
import hashlib
from http.client import HTTPException
import json
import math
from pathlib import Path
import ssl
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import HTTPRedirectHandler, HTTPSHandler, Request, build_opener


ENDPOINT = "https://assistnow.services.u-blox.com/GetAssistNowData.ashx"
PARAMETERS = {"gnss": "gps", "data": "ulorb_l1"}


def inspect(data: bytes) -> dict:
    """Inventory every frame; raise ValueError on any framing/checksum failure."""
    if not isinstance(data, bytes) or not data:
        raise ValueError("expected nonempty UBX bytes")
    frames = []
    offset = 0
    satellites = []
    while offset < len(data):
        if len(data) - offset < 8:
            raise ValueError(f"truncated UBX frame at offset {offset}")
        if data[offset:offset + 2] != b"\xb5\x62":
            raise ValueError(f"invalid UBX sync or trailing data at offset {offset}")
        size = int.from_bytes(data[offset + 4:offset + 6], "little")
        end = offset + size + 8
        if end > len(data):
            raise ValueError(f"truncated UBX payload at offset {offset}")
        a = b = 0
        for value in memoryview(data)[offset + 2:end - 2]:
            a = (a + value) & 255
            b = (b + a) & 255
        if data[end - 2:end] != bytes((a, b)):
            raise ValueError(f"invalid UBX checksum at offset {offset}")
        payload = data[offset + 6:end - 2]
        frame = {
            "offset": offset,
            "length": end - offset,
            "class": data[offset + 2],
            "id": data[offset + 3],
            "payload_length": size,
            "payload_prefix_hex": payload[:4].hex(),
            "kind": "unknown",
        }
        if (frame["class"], frame["id"], size) == (0x13, 0x00, 68):
            if payload[:2] == b"\x01\x00":
                frame["kind"] = "gps_ephemeris_v0"
                frame["decoded"] = {
                    "sv_id": payload[2],
                    "fit_interval": payload[4],
                    "ura_index": payload[5],
                    "sv_health": payload[6],
                    "iodc": int.from_bytes(payload[8:10], "little"),
                    "toc_s": int.from_bytes(payload[10:12], "little") * 16,
                    "toe_s": int.from_bytes(payload[40:42], "little") * 16,
                }
                satellites.append(payload[2])
        elif (frame["class"], frame["id"], size) == (0x13, 0x40, 24):
            if payload[:2] == b"\x10\x00":
                frame["kind"] = "initial_utc_v0"
                frame["decoded"] = {
                    "ref": payload[2],
                    "leap_seconds": int.from_bytes(payload[3:4], "little", signed=True),
                    "year": int.from_bytes(payload[4:6], "little"),
                    "month": payload[6],
                    "day": payload[7],
                    "hour": payload[8],
                    "minute": payload[9],
                    "second": payload[10],
                    "bitfield0": payload[11],
                    "nanoseconds": int.from_bytes(payload[12:16], "little"),
                    "accuracy_seconds": int.from_bytes(payload[16:18], "little"),
                    "accuracy_nanoseconds": int.from_bytes(payload[20:24], "little"),
                }
        frames.append(frame)
        offset = end

    counts = Counter(satellites)
    duplicates = sorted(sv for sv, count in counts.items() if count > 1)
    issues = []
    times = [frame for frame in frames if frame["kind"] == "initial_utc_v0"]
    if len(times) != 1 or frames[0]["kind"] != "initial_utc_v0":
        issues.append("expected exactly one initial_utc_v0 record first")
    if not satellites:
        issues.append("expected at least one gps_ephemeris_v0 record")
    issues.extend(
        f"unsupported record at offset {frame['offset']}"
        for frame in frames if frame["kind"] == "unknown"
    )
    if duplicates:
        issues.append("duplicate GPS satellite IDs")
    if any(not 1 <= sv <= 32 for sv in satellites):
        issues.append("GPS satellite IDs outside 1..32")
    return {
        "schema_version": 1,
        "size_bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
        "frame_count": len(frames),
        "frames": frames,
        "gps_coverage": {
            "record_count": len(satellites),
            "unique_sv_ids": sorted(counts),
            "duplicate_sv_ids": duplicates,
        },
        "gps_live_profile": {
            "name": "gps-live-v0",
            "matches": not issues,
            "issues": issues,
        },
        "orbit_validity": "unknown",
    }


class _NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def _header(headers, name):
    # Reject ambiguous repeated framing/encoding headers. Dicts support test I/O.
    if hasattr(headers, "get_all"):
        values = headers.get_all(name, [])
    else:
        values = [value for key, value in headers.items() if key.lower() == name.lower()]
    if len(values) > 1:
        raise ValueError(f"repeated HTTP {name} header")
    return values[0].strip() if values else None


def _date_utc(value):
    if not value:
        return None
    try:
        parsed = parsedate_to_datetime(value)
        if parsed.tzinfo is not None:
            return parsed.astimezone(timezone.utc).isoformat()
    except (ValueError, TypeError, OverflowError):
        pass
    return None


def _read_bounded(stream, max_bytes):
    body = bytearray()
    while True:
        chunk = stream.read(min(65536, max_bytes - len(body) + 1))
        if not chunk:
            return bytes(body)
        body.extend(chunk)
        if len(body) > max_bytes:
            raise ValueError("input exceeds max_bytes")


def capture(credentials: dict, max_bytes: int, timeout: float, *, opener=None) -> tuple:
    """Fetch once; timeout is a socket-I/O timeout, not an end-to-end deadline.

    Return complete HTTP bytes and safe evidence metadata even if UBX inspection
    fails. Transport/HTTP/size failures raise sanitized ValueError. An injected
    opener must implement urllib's open(request, timeout=...) interface.
    """
    if not isinstance(max_bytes, int) or isinstance(max_bytes, bool) or max_bytes <= 0:
        raise ValueError("max_bytes must be a positive integer")
    if (not isinstance(timeout, (int, float)) or isinstance(timeout, bool)
            or not math.isfinite(timeout) or timeout <= 0):
        raise ValueError("timeout must be finite and positive")
    if not isinstance(credentials, dict):
        raise ValueError("credentials must be a ZTP JSON object")
    chipcode = credentials.get("chipcode")
    if not isinstance(chipcode, str) or not chipcode.strip():
        raise ValueError("credentials need a nonempty chipcode")
    if credentials.get("serviceUrl") != ENDPOINT:
        raise ValueError("credentials serviceUrl must be the documented HTTPS endpoint")
    allowed = credentials.get("allowedData")
    if (not isinstance(allowed, list) or not all(isinstance(item, str) for item in allowed)
            or "ulorb_l1" not in allowed):
        raise ValueError("credentials do not grant ulorb_l1")
    request = Request(
        ENDPOINT + "?" + urlencode({"chipcode": chipcode, **PARAMETERS}),
        headers={"Accept": "application/octet-stream", "Accept-Encoding": "identity"},
    )
    if opener is None:
        opener = build_opener(
            _NoRedirect(), HTTPSHandler(context=ssl.create_default_context())
        )
    started_utc = datetime.now(timezone.utc).isoformat()
    started = time.monotonic()
    try:
        with opener.open(request, timeout=timeout) as response:
            status = response.status
            if status != 200:
                raise ValueError(f"HTTP request failed (status {int(status)})")
            content_type = (_header(response.headers, "Content-Type") or "").split(";")[0].lower()
            if content_type.strip() != "application/octet-stream":
                raise ValueError("expected HTTP application/octet-stream content")
            encoding = _header(response.headers, "Content-Encoding")
            if encoding is not None and encoding.lower() != "identity":
                raise ValueError("expected identity HTTP content encoding")
            length_text = _header(response.headers, "Content-Length")
            length = None
            if length_text is not None:
                if not length_text.isascii() or not length_text.isdecimal():
                    raise ValueError("invalid HTTP Content-Length")
                length = int(length_text)
                if length > max_bytes:
                    raise ValueError("HTTP Content-Length exceeds max_bytes")
            server_date = _date_utc(_header(response.headers, "Date"))
            data = _read_bounded(response, max_bytes)
            if length is not None and len(data) != length:
                raise ValueError("HTTP body length does not match Content-Length")
    except HTTPError as error:
        code = error.code
        error.close()
        raise ValueError(f"HTTP request failed (status {code})") from None
    except (URLError, OSError, HTTPException):
        # urllib exceptions can include the secret-bearing request URL.
        raise ValueError("HTTPS exchange failed (network, TLS, timeout, or truncated body)") from None
    elapsed = time.monotonic() - started
    finished_utc = datetime.now(timezone.utc).isoformat()
    report = None
    inspection_error = None
    try:
        report = inspect(data)
    except ValueError as error:
        inspection_error = str(error)
    return data, {
        "schema_version": 1,
        "request": {"endpoint": ENDPOINT, "parameters": dict(PARAMETERS)},
        "capture": {
            "started_utc": started_utc,
            "finished_utc": finished_utc,
            "elapsed_seconds": elapsed,
            "clock_accuracy": "unknown",
            "timeout_seconds": timeout,
            "timeout_kind": "socket_io",
            "max_bytes": max_bytes,
        },
        "http": {
            "status": 200,
            "content_type": "application/octet-stream",
            "content_encoding": "identity",
            "content_length": length,
            "date_utc": server_date,
        },
        "payload": {"size_bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()},
        "inspection": report,
        "inspection_error": inspection_error,
    }


def _positive_int(value):
    parsed = int(value)
    if parsed <= 0:
        raise argparse.ArgumentTypeError("must be positive")
    return parsed


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    inventory = commands.add_parser("inspect", help="strictly inventory a captured UBX file")
    inventory.add_argument("file", type=Path)
    inventory.add_argument("--max-bytes", type=_positive_int, required=True)
    inventory.add_argument("--require-gps-live", action="store_true")
    fetch = commands.add_parser("capture", help="make one provisioned GPS Live Orbits request")
    fetch.add_argument("--credentials", type=Path, required=True)
    fetch.add_argument("--output", type=Path, required=True, help="new directory; never overwritten")
    fetch.add_argument("--max-bytes", type=_positive_int, required=True)
    fetch.add_argument("--timeout", type=float, default=30.0, help="socket-I/O timeout in seconds (default: 30)")
    args = parser.parse_args(argv)
    try:
        if args.command == "inspect":
            with args.file.open("rb") as source:
                data = _read_bounded(source, args.max_bytes)
            report = inspect(data)
            print(json.dumps(report, indent=2, sort_keys=True))
            return 2 if args.require_gps_live and not report["gps_live_profile"]["matches"] else 0

        if args.output.exists():
            raise ValueError("output directory already exists")
        try:
            credentials = json.loads(args.credentials.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            raise ValueError("could not read ZTP credentials JSON") from None
        # Atomic directory admission precedes the request, including path races.
        args.output.mkdir(mode=0o700)
        try:
            data, metadata = capture(credentials, args.max_bytes, args.timeout)
        except BaseException:
            args.output.rmdir()
            raise
        with (args.output / "response.ubx").open("xb") as body:
            body.write(data)
        with (args.output / "capture.json").open("x", encoding="utf-8") as manifest:
            json.dump(metadata, manifest, indent=2, sort_keys=True)
            manifest.write("\n")
        print(json.dumps(metadata, indent=2, sort_keys=True))
        report = metadata["inspection"]
        return 0 if report is not None and report["gps_live_profile"]["matches"] else 2
    except (OSError, ValueError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
