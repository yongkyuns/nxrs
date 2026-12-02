<a id="tracker-relay"></a>

# Motion Tracker relay

Run the relay when a tracker needs a map, a UTC hint, or satellite assistance.
For live GNSS aiding, the relay can convert public navigation data for the
u-blox M9. The tracker connects directly over an available IP route or uses
its paired iPhone to forward the connection. In either case the tracker
authenticates the relay using the certificate fingerprint.

Run the examples from the NXRS checkout on a host with Python, Pillow, and
requests-cache. Public live aiding also needs `curl` and `gzip` on the host.
Use a private IPv4 address reachable from the tracker or phone.

## Configure assistance

### Public live aiding

You can use public live aiding without an AssistNow account. Use a PEM
certificate with a named P-256 curve. For a new bench relay, create a
short-lived certificate under `target/` and print its SHA-256 fingerprint.

```sh
umask 077
relay_dir=target/tracker-relay
mkdir -p "$relay_dir"
openssl ecparam -name prime256v1 -genkey -noout -out "$relay_dir/key.pem"
openssl req -new -x509 -sha256 -days 7 -key "$relay_dir/key.pem" \
  -subj /CN=nxrs-tracker-relay -out "$relay_dir/cert.pem"
openssl x509 -in "$relay_dir/cert.pem" -outform DER | openssl dgst -sha256 -r
```

Use the first field of the digest output for the tracker’s `--time-pin`.
Set `RELAY_IPV4` to the relay host’s reachable address and
`HOST_CLOCK_ERROR_MS` to its verified absolute UTC error bound in milliseconds.

```sh
python tools/tracker-map/relay.py \
  --cert "$relay_dir/cert.pem" --key "$relay_dir/key.pem" \
  --cache "$relay_dir/tiles.sqlite" \
  --bind "$RELAY_IPV4" --port 8444 \
  --utc-error-ms "$HOST_CLOCK_ERROR_MS" --public-aiding
```

Follow the [tracker startup and iPhone pairing steps](../../app/motion-tracker/README.md#gnss-time-aiding-through-the-relay).
Enter the relay address and port in Nxrs Home before scanning the pairing code.
The tracker requests live aiding during startup and handles the injection.
The iPhone’s live sensor status confirms the BLE data stream. The
[receiver test results](../../tests/gnss-aiding-integration/RESULTS.md#public-live-aiding-through-an-iphone)
record the separate check for M9 acknowledgments.

The relay caches the [BKG navigation snapshot](https://igs.bkg.bund.de/root_ftp/NTRIP/BRDC/)
for five minutes and the [GPS YUMA](https://celestrak.org/GPS/almanac/Yuma/almanac.yuma.txt)
and [Galileo almanacs](https://www.gsc-europa.eu/gsc-products/almanac) for six hours.
Each live request reselects fresh ephemerides for GPS, Galileo, BeiDou, GLONASS,
and QZSS and includes GPS/Galileo almanacs. For GPS, the relay selects healthy
records whose orbit fit covers the request time. It uses the nominal four-hour
fit when BKG leaves it blank and checks the transmission time when supplied.
Gaps in eligible public data return unavailable. Choose either `--public-aiding`
or `--assistnow-credentials`.

### Provisioned AssistNow

These options enable the provisioned source for one receiver:

```sh
python tools/tracker-map/relay.py \
  --cert relay-cert.pem --key relay-key.pem \
  --bind 127.0.0.1 --port 8444 \
  --utc-error-ms 25 \
  --assistnow-credentials /configured/device-assistnow.json
```

`25` is an example, not a measured clock bound. Supply the operator's actual
absolute host UTC error bound in milliseconds. Without an explicit bound,
both UTC and assistance requests return unavailable. The client authenticates
the relay with its existing certificate pin. Credentials are configured once
at startup; the relay does not register a device, obtain credentials or make
a provider request during startup.

The credential file is the provisioned JSON object with `chipcode`,
`serviceUrl` and the `allowedData` list. `serviceUrl` must equal
`https://assistnow.services.u-blox.com/GetAssistNowData.ashx`. Keep this
device-specific file outside the repository. Missing provider configuration,
unsupported formats/products, missing entitlements and failed downloads all
produce an explicit unavailable reply without credential-bearing diagnostics.

The AssistNow adapter requests live orbits (`ulorb_l1`) for GPS, Galileo,
GLONASS, BeiDou, and QZSS and includes almanac (`ualm`) when provisioned.
For predictions it requests GPS with `uporb_1`, `uporb_3`, `uporb_7`, or
`uporb_14`. See the [AssistNow API 1.0.4](https://assistnowapi.services.u-blox.com/).
Other nonzero prediction horizons remain valid on the generic wire but this
provider returns unavailable for them; it does not silently round a horizon.

The HTTPS request uses normal certificate verification, refuses redirects,
requires status 200 and `application/octet-stream`, and accepts only identity
content encoding. Only a single `chunked` transfer encoding is supported,
and it cannot appear with a content-length header. Repeated framing/encoding
headers, an advertised length
outside the caller's cap, incomplete bodies and excess bytes fail closed.
The adapter keeps a six-second socket I/O timeout and checks a 30-second
monotonic budget before and after each body `read1`, in chunks of at most
1024 bytes. A slow stream cannot hide repeated socket reads inside one large
body read. A read may overrun the budget by one socket timeout. Initial HTTP
setup uses the socket timeout; DNS and setup have no strict total deadline.
There are no automatic retries. The device independently owns its end-to-end
deadline and cancellation. No network request is made by the tests.

## Assistance wire

The same TLS listener serves map (`NXM5`), qualified UTC (`NXT1`), and GNSS
assistance (`NXA1`). Each connection carries one 13-byte request. The relay
sends replies in chunks of at most 1024 bytes to fit the firmware TLS buffer.

All integers are big-endian. The format identifier is four opaque bytes.
The common 64 KiB admission limit is a resource budget, not a provider
payload-size or orbit-coverage guarantee. The receiver may advertise a
smaller bound, and the client must use that bound.

| Request byte range | Field |
| --- | --- |
| 0–3 | `NXA1` |
| 4–7 | Receiver-compatible format identifier |
| 8 | Product: 0 live, 1 predicted |
| 9 | Horizon: 0 live, 1–255 predicted |
| 10–12 | Maximum body length, unsigned 24-bit; 1–65536 |

| Response byte range | Field |
| --- | --- |
| 0–3 | `NXA1` |
| 4 | Status: 0 success, 1 unavailable |
| 5–8 | Echoed format identifier |
| 9 | Echoed product |
| 10–17 | Signed UTC Unix milliseconds |
| 18–21 | Unsigned clock error bound in milliseconds |
| 22–25 | Unsigned body length |
| 26 onward | Exact opaque provider body |

An unavailable reply has zero time, error bound and body length. Success
has a nonempty body within the request bound. The relay samples its clock
**after** downloading the body and adds one millisecond for timestamp
quantization. The client's causal time conversion additionally includes
the whole exchange delay. This timestamp dates the relay response; it does
not establish orbit validity or promise receiver acceptance.

The receiver adapter validates the complete artifact before injection and
owns all receiver-message parsing and offline epoch selection. Predicted
data may be retained in the explicit bounded cache. Reusing it requires a
fresh time aid separately; neither the cache's integrity check nor its file
modification time establishes current orbital validity. Live data is not
stored in that cache. The cache path has one writer, which also reserves its
`.part` temporary path. Saves recover interrupted temporary files before
writing a replacement; separate handles or processes must serialize saves
to that path as well.

## Tests

Run the stdlib-only provider and protocol tests:

```sh
python -m unittest discover -s tools/tracker-map -p test_aiding.py -v
```

With the existing relay dependencies installed, run dispatch and legacy map
and UTC regressions too:

```sh
python -m unittest discover -s tools/tracker-map -p 'test_*.py' -v
```

Controlled HTTP responses include fragmented live/predicted bodies, size and
length failures, redirects/status failures, malformed headers, unsupported
capabilities and credential-safe errors. These tests prove transport and
provider behavior; a provisioned service response and actual receiver remain
qualification evidence outside these synthetic transport tests.
