"""Serve current public M9 orbit and almanac data through the tracker relay."""

import re
import struct
import subprocess
from tempfile import TemporaryFile
import time
from xml.etree.ElementTree import ParseError

from public_mga import assemble
from tracker_aiding_packet import MAX_BYTES

EPHEMERIS = "https://igs.bkg.bund.de/root_ftp/NTRIP/BRDC/brdc_last.rnx.Z"
GPS_ALMANAC = "https://celestrak.org/GPS/almanac/Yuma/almanac.yuma.txt"
GALILEO = "https://www.gsc-europa.eu"
GALILEO_INDEX = GALILEO + "/gsc-products/almanac"
GALILEO_XML = rb'href="(/sites/default/files/sites/all/files/\d{4}-\d\d-\d\d\.xml)"'
MAX_RINEX = 16 * 1024 * 1024


def _bounded(command, limit, *, archive=None):
    with subprocess.Popen(
        command, stdin=archive if archive is not None else subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    ) as child:
        try:
            data = child.stdout.read(limit + 1)
            if len(data) > limit or child.wait(timeout=2) != 0 or not data:
                raise ValueError(f"invalid, empty, or oversized {command[0]} output")
            return data
        finally:
            if child.poll() is None:
                child.kill()


def _rinex(compressed):
    # BKG publishes Unix compress (.Z), which Python's gzip cannot decode.
    with TemporaryFile() as archive:
        archive.write(compressed)
        archive.seek(0)
        data = _bounded(["gzip", "-dc"], MAX_RINEX, archive=archive)
    return data.decode("ascii").splitlines()


class PublicAiding:
    """One bounded, on-demand cache of public source files."""

    def __init__(self):
        self._sources = {}

    def _download(self, url, limit, deadline):
        remaining = deadline - time.monotonic()
        if remaining < .01:
            raise ValueError("public assistance download timed out")
        data = _bounded([
            "curl", "-q", "--fail", "--silent", "--proto", "=https",
            "--connect-timeout", "5", "--max-time", f"{remaining:.2f}",
            "--max-filesize", str(limit), "--user-agent", "NxrsTrackerRelay/1",
            "--write-out", "\n%{http_code}", url,
        ], limit + 4)
        if len(data) <= 4 or data[-4:] != b"\n200":
            raise ValueError("unexpected public assistance response")
        return data[:-4]

    def _cached(self, name, interval, load):
        entry = self._sources.get(name)
        if entry is not None and time.monotonic() < entry[0]:
            return entry[1]
        data = load()
        self._sources[name] = (time.monotonic() + interval, data)
        return data

    def _galileo(self, deadline):
        page = self._download(GALILEO_INDEX, 1024 * 1024, deadline)
        # The GSC lists the current product ahead of the historical table.
        link = re.search(GALILEO_XML, page)
        if link is None:
            raise ValueError("current Galileo almanac link missing")
        return self._download(GALILEO + link[1].decode("ascii"), 128 * 1024, deadline)

    def fetch(self, query):
        if (query.format != b"MGA1" or (query.product, query.horizon_days) != (0, 0)
                or not 0 < query.max_bytes <= MAX_BYTES):
            raise ValueError("public source supplies live MGA1 assistance")
        deadline = time.monotonic() + 20
        try:
            lines = self._cached("ephemeris", 300, lambda: _rinex(
                self._download(EPHEMERIS, 4 * 1024 * 1024, deadline),
            ))
            yuma = self._cached("gps", 6 * 3600, lambda: self._download(
                GPS_ALMANAC, 128 * 1024, deadline,
            ).decode("ascii"))
            galileo = self._cached("galileo", 6 * 3600, lambda: self._galileo(deadline))
            payload, _, _ = assemble(lines, yuma, galileo, time.time(), all_constellations=True)
        except (AttributeError, IndexError, TypeError, OverflowError, struct.error,
                ParseError, subprocess.SubprocessError) as error:
            raise ValueError("invalid public assistance input") from error
        if len(payload) > query.max_bytes:
            raise ValueError("public assistance exceeds the client budget")
        return payload
