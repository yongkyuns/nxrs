"""Bounded NXA1 assistance replies and the configured AssistNow provider.

The wire carries opaque receiver formats. Only AssistNow knows the MGA1
mapping. Its HTTP body passes unchanged to the receiver adapter for validation.
The qualified relay clock is sampled after acquisition, not used to date orbits.
"""

from dataclasses import dataclass
from http.client import HTTPException
import json
import math
import ssl
import struct
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import HTTPRedirectHandler, HTTPSHandler, Request, build_opener

from tracker_time_packet import clock_error_ms

MAGIC = b"NXA1"
REQUEST_BYTES = 13
RESPONSE = struct.Struct(">4sB4sBqII")
MAX_BYTES = 64 * 1024
FETCH_BUDGET_SECONDS = 30
ENDPOINT = "https://assistnow.services.u-blox.com/GetAssistNowData.ashx"


@dataclass(frozen=True)
class Query:
    format: bytes
    product: int
    horizon_days: int
    max_bytes: int


def parse(request):
    if len(request) != REQUEST_BYTES or request[:4] != MAGIC:
        raise ValueError("invalid assistance request")
    query = Query(request[4:8], request[8], request[9], int.from_bytes(request[10:13], "big"))
    if (not 0 < query.max_bytes <= MAX_BYTES
            or not (query.product == 0 and query.horizon_days == 0
                    or query.product == 1 and query.horizon_days != 0)):
        raise ValueError("invalid assistance request")
    return query


def reply(request, provider=None, error_ms=None, clock=time.time_ns):
    query = parse(request)
    unavailable = RESPONSE.pack(MAGIC, 1, query.format, query.product, 0, 0, 0)
    if provider is None or error_ms is None:
        return unavailable
    error_ms = clock_error_ms(error_ms)
    try:
        body = provider.fetch(query)
    except (OSError, ValueError):
        return unavailable
    if not isinstance(body, bytes) or not 0 < len(body) <= query.max_bytes:
        return unavailable
    # Acquisition may block. Sampling afterwards preserves the causal time
    # contract; the caller includes the whole exchange delay in its uncertainty.
    utc_ms = clock() // 1_000_000
    return RESPONSE.pack(MAGIC, 0, query.format, query.product, utc_ms, error_ms + 1, len(body)) + body


class _NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def _header(headers, name):
    if hasattr(headers, "get_all"):
        values = headers.get_all(name, [])
    else:
        values = [value for key, value in headers.items() if key.lower() == name.lower()]
    if len(values) > 1:
        raise ValueError("ambiguous assistance HTTP headers")
    return values[0].strip() if values else None


class AssistNow:
    """One provisioned device's live/predicted source; no registration/retry.

    The operator explicitly supplies ZTP JSON with chipcode, serviceUrl and
    allowedData. Only the documented HTTPS endpoint is accepted. Socket timeout
    and a separate body-progress budget bound work after HTTP setup; DNS/setup
    do not have a strict total deadline. The device owns its retirement deadline.
    """

    def __init__(self, credentials, timeout=6.0, *, opener=None):
        if (not isinstance(timeout, (int, float)) or isinstance(timeout, bool)
                or not math.isfinite(timeout) or timeout <= 0):
            raise ValueError("assistance timeout must be finite and positive")
        if not isinstance(credentials, dict):
            raise ValueError("assistance credentials must be a JSON object")
        chipcode = credentials.get("chipcode")
        allowed = credentials.get("allowedData")
        if (not isinstance(chipcode, str) or not chipcode.strip()
                or credentials.get("serviceUrl") != ENDPOINT
                or not isinstance(allowed, list)
                or not all(isinstance(item, str) for item in allowed)):
            raise ValueError("invalid assistance credentials or service endpoint")
        self._chipcode = chipcode
        self._allowed = frozenset(allowed)
        self._timeout = timeout
        self._opener = opener if opener is not None else build_opener(
            _NoRedirect(), HTTPSHandler(context=ssl.create_default_context())
        )

    @classmethod
    def from_file(cls, path, timeout=6.0):
        # Do not propagate JSON text, a secret-bearing exception or the path.
        try:
            with open(path, "r", encoding="utf-8") as file:
                credentials = json.load(file)
            return cls(credentials, timeout)
        except (OSError, ValueError, UnicodeError):
            raise ValueError("cannot load assistance credentials") from None

    def fetch(self, query):
        if (query.format != b"MGA1" or not 0 < query.max_bytes <= MAX_BYTES):
            raise ValueError("unsupported assistance request")
        if query.product == 0 and query.horizon_days == 0:
            product = "ulorb_l1"
            gnss = "gps,gal,glo,bds,qzss"
        elif query.product == 1 and query.horizon_days in (1, 3, 7, 14):
            product = f"uporb_{query.horizon_days}"
            gnss = "gps"
        else:
            raise ValueError("unsupported assistance product or horizon")
        if product not in self._allowed:
            raise ValueError("assistance product not provisioned")
        data = f"{product},ualm" if query.product == 0 and "ualm" in self._allowed else product
        request = Request(
            ENDPOINT + "?" + urlencode({"chipcode": self._chipcode, "gnss": gnss, "data": data}),
            headers={"Accept": "application/octet-stream", "Accept-Encoding": "identity"},
        )
        deadline = time.monotonic() + FETCH_BUDGET_SECONDS
        try:
            with self._opener.open(request, timeout=self._timeout) as response:
                if response.status != 200:
                    raise ValueError("assistance HTTP status unavailable")
                kind = (_header(response.headers, "Content-Type") or "").split(";")[0].strip().lower()
                if kind != "application/octet-stream":
                    raise ValueError("unexpected assistance HTTP content type")
                encoding = _header(response.headers, "Content-Encoding")
                if encoding is not None and encoding.lower() != "identity":
                    raise ValueError("unexpected assistance HTTP encoding")
                transfer = _header(response.headers, "Transfer-Encoding")
                length_text = _header(response.headers, "Content-Length")
                if transfer is not None and (transfer.lower() != "chunked" or length_text is not None):
                    raise ValueError("ambiguous or unsupported assistance HTTP framing")
                length = None
                if length_text is not None:
                    if not length_text.isascii() or not length_text.isdecimal():
                        raise ValueError("invalid assistance HTTP length")
                    length = int(length_text)
                    if not 0 < length <= query.max_bytes:
                        raise ValueError("assistance HTTP length exceeds bounds")
                body = bytearray()
                while True:
                    if time.monotonic() >= deadline:
                        raise ValueError("assistance acquisition deadline expired")
                    # read(n) can accumulate many socket reads under a drip feed.
                    # read1 returns after one buffered/raw read so the budget is
                    # observed between progress steps, with one socket timeout
                    # of possible overrun. HTTP setup uses that timeout too.
                    chunk = response.read1(min(1024, query.max_bytes - len(body) + 1))
                    if time.monotonic() >= deadline:
                        raise ValueError("assistance acquisition deadline expired")
                    if not chunk:
                        break
                    if len(body) + len(chunk) > query.max_bytes:
                        raise ValueError("assistance body exceeds bounds")
                    body.extend(chunk)
                if not body or length is not None and len(body) != length:
                    raise ValueError("incomplete assistance HTTP body")
                return bytes(body)
        except HTTPError as error:
            error.close()
            raise ValueError("assistance HTTP request failed") from None
        except (URLError, OSError, HTTPException, ValueError):
            # urllib exceptions may embed the chipcode-bearing request URL.
            raise ValueError("assistance HTTPS exchange failed") from None
