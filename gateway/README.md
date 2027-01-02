# Monitoring gateway (development reference)

Tracks #20 / draft PR #21. This is **not yet a complete home-camera product**.
The independent host workspace has no MCU dependencies and does not alter camera
acquisition, HALs, drivers or the root Cargo workspace.

For an integrated opt-in Linux deployment with durable denial and fail-stop
supervision, use [strict HTTPS/WireGuard services](deploy/strict-services.md).
For multiple cameras, use the [camera manifest deployment](deploy/ingest-services.md#deploy-multiple-cameras).
It reuses the [base network/proxy profile](deploy/README.md) and explicitly enables
[revocation mode](deploy/revocation.md). The original `vpn.py` generator remains
the legacy development profile; the new `strict_vpn.py` renders strict units and
provides a separate first-enrollment-only state initializer. Neither generator
installs services or changes a personal machine/router automatically.

## Build and initialize

```sh
cd gateway
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
python3 tools/init_reference.py /tmp/nxrs-monitor-reference --media-origin https://localhost:8889
./target/debug/nxrs-gateway-control /tmp/nxrs-monitor-reference/config.json
```

Rust 1.100.0 and the separate Cargo.lock pin the host build. Initialization refuses
an existing destination, creates a 0700 directory and 0600 files, and generates
separate 256-bit viewer/publisher tokens. Configuration stores their SHA-256
hashes, not plaintext. Tokens must be generated, not human passwords. Never
print, commit or reuse test credentials for production.

The control listener defaults to `127.0.0.1:18080`; private MediaMTX authorization
and administrative revocation use `127.0.0.1:18081`. Startup refuses non-loopback
listeners, ambiguous identities/paths/credentials, cross-site scope, insecure or
untrusted media endpoints and invalid bounds. Proxy only public control routes
through trusted HTTPS; never proxy the internal listener. Local host processes
are trusted in this profile, which is not intended for untrusted shared hosts.

## Gateway observability

The optional [Prometheus and Grafana deployment](deploy/observability.md) provides host, Home Cam and Motion Tracker dashboards using existing media and telemetry observations.

## Production tracker uploads

The existing HTTPS control service accepts a bounded authenticated tracker
upload at `POST /v1/trackers/{tracker_id}/telemetry`. Enroll a tracker when
rendering a new [strict gateway bundle](deploy/README.md), for example by adding
`--tracker car-01 --observability`. The generator writes a private
`tracker-car-01.token` file, its SHA-256 hash in the control configuration,
and a per-tracker archive directory under `/var/lib/nxrs-control/trackers/`.
On an existing deployment, preserve the existing camera credentials and
revocation state; add a tracker entry to the trusted control configuration
with `tracker_id`, `token_sha256`, `archive_directory` and
`max_archive_bytes`. The token is a separate generated 256-bit hex
credential, scoped to the configured tracker. Never put it in the URL.
Restart the control service to apply enrollment and update its proxy route.
The same local control metrics listener exposes the enrolled device to
[Grafana](deploy/observability.md#production-tracker-monitoring).

A request carries a bearer token, the `X-NXRS-Journal` lower-case 32-hex
journal identifier, and exactly one NXP1 batch. Bodies are limited to 4,096
bytes before and after decoding. An optional `X-NXRS-Compression: deflate`
selects raw RFC 1951 DEFLATE. Only the navigation `PositionBatch` and logging
`LogChunk` Protobuf records are admitted. The control service synchronizes an
immutable NXL1 batch file and its directory, then returns the existing
12-byte NXA1 receipt. An identical retry using the same journal and last
sequence returns the same receipt, including across a gateway restart.
Conflicting or overlapping uploads are rejected.

Per-device retention is bounded by the configured byte allowance, 65,536
batch files and 64 journals. The strict renderer defaults to a 1 GiB
allowance. When full, the gateway refuses new work so the phone can retain it.
Archive files contain location and diagnostic data; keep their dedicated
storage directory private and manage retention according to the deployment.
No location or log content is used as a Prometheus label.

## Structured telemetry archives

`nxrs-gateway-telemetry` validates and saves the common NXL1 stream from an
already admitted device connection. It accepts both capability-owned Protobuf
payloads and raw syslog chunks without requiring sensor-specific libraries.
The caller supplies the authenticated stream, archive path and byte budget.

```sh
cargo run --locked -p nxrs-gateway-telemetry -- capture.nxl 10485760 < admitted-stream.nxl
```

For the persistent telemetry protocol, use `--acknowledged` with an admitted
duplex stream. The receiver validates one bounded `NXP1` batch, synchronizes the
archive, then sends its `NXA1` receipt on standard output. The library operation
`ingest_acknowledged` can append to an existing per-device archive. A lost
receipt or reboot can replay records; keep the device and journal identity with
the stream sequence when consuming the archive.

The live-mode archive is created exclusively and synchronized on successful completion.
Truncated or oversized records and exhausted storage return errors. The receiver
reports stream sequence discontinuities, including replayed frames. Device
identity, connection admission and archive naming belong to the gateway's
transport owner. This entry point consumes an admitted stream on standard input;
the production tracker HTTPS route above provides bounded enrollment and batch admission for processed telemetry.

## Application and media authorization

The [OpenAPI contract](../docs/monitoring-api.json) is unchanged: authenticated
camera list and per-camera playback grants, plus minimal process `/healthz`.
Catalogs are viewer/site/camera scoped; hidden cameras return 404. Availability
remains `unknown` until real source observations exist. Synthetic sources stay
explicitly labeled, regardless of whether the decoder is receiving frames.

Grants carry random opaque media tokens; only token hashes and bounded metadata
are retained. A grant permits WebRTC read for exactly one camera path, with a
maximum 300-second admission lifetime checked against wall and monotonic time.
The store has a configured total cap and 16 outstanding grants per viewer. Full
stores return 429 and expired entries are reclaimed. A control restart invalidates
all grants. Grant expiry is not a maximum established viewing-session duration.

Publisher credentials authorize only RTSP publication to their exact path.
Account, publisher and playback credentials are not interchangeable. MediaMTX
must use HTTP authorization with `authHTTPExclude: []`, not anonymous default
permissions. Administrative actions remain denied in the legacy profile; strict
revocation mode adds a **separate privileged management token** for a private
loopback API. That token must never appear in viewer enrollment or media grants.

A service enrollment with `"scope": "camera_source"` admits authenticated
loopback RTSP reads of its configured camera paths in strict mode. Use the
viewer ID as the RTSP username and a separate generated token as its password.
Ordinary viewer and publisher enrollments retain their existing permissions.
The gateway reconciles WebRTC and RTSP sessions independently. Revoking a
camera-source account retires its readers while other accounts and the
publisher can continue. [Matter reader and outage handling](matter/README.md).

The Matter bridge resolves its selected source on the loopback control
listener at `GET /service/v1/sites/{site}/cameras/{camera}/source`. The strict
gateway returns the current RTSP path and username only for a matching
`camera_source` credential. RTSP requests from a configured bridge carry
the site and camera ID so authorization can verify the mapping again.
Detection streams include the authenticated site in `X-Nxrs-Site-Id`.

Responses use `no-store`; bodies are limited to 16 KiB, handlers to 64 per
listener, request/body time to five seconds, configuration to 64 KiB and catalogs
to 64 cameras. Proxy/socket/header limits remain a deployment responsibility.
Errors do not echo credentials or request bodies.

## Two explicit revocation modes

Without `--security`, the original private revoke operation returns 204 and
invalidates admission/grants **in memory only**. It does not stop existing video.
Remove the credential from static enrollment and restart both control and
MediaMTX for a manual hard revocation in that legacy profile.

With `--security SECURITY.json`, denials are saved using a private, exclusively
owned snapshot with synchronized atomic replacement. Missing/corrupt state fails
startup rather than becoming an empty deny list. The gateway tracks authenticated
WebRTC session ownership and uses the private MediaMTX API to terminate a revoked
viewer's streams without stopping unrelated viewers or the RTSP publisher.
The private revoke returns **202 after persistence**, while a separate private
status endpoint reports pending sessions and management readiness. A storage
failure is 503, not successful durable revocation. Persistence-worker admission
remains bounded even after HTTP cancellation. See [exact semantics](deploy/revocation.md).

Strict mode requires a healthy management path for new viewing, reserves at most
four sessions per viewer and 256 overall, and retires orphan viewing on controller
restart. A management outage leaves termination pending until recovery; it cannot
kill media through an unreachable API. The strict service group additionally
stops media/proxy when the controller process dies and requires explicit recovery.
It does not detect a live-but-hung controller. Static account enrollment, state
backup/rollback protection and end-user account administration remain work.
VPN peer removal is a separate network operation, not application identity.

## Reference and regression tests

The opt-in [Matter camera fixture](tests/matter/README.md) qualifies commissioning,
both WebRTC offer directions, trickled ICE and decoded generated video for
[#388](https://github.com/yongkyuns/nxrs/issues/388). It does not enable a
production Matter endpoint or change existing gateway dependencies.

The dedicated workflows separate different kinds of evidence:

| Workflow | What it exercises |
| --- | --- |
| `monitoring-gateway.yml` | Locked Rust build/lint, role-separated authorization, HTTPS/WHEP and synthetic H.264 decoding with real MediaMTX/FFmpeg processes |
| `monitoring-revocation.yml` | Strict persistence/ownership/cancellation regressions; two live viewers, selective termination, outage/recovery, restart denial, orphan cleanup and corrupt-state refusal |
| `monitoring-vpn.yml` | Generated nginx/firewall policy, kernel WireGuard in isolated Linux namespaces, actual decoded video and access isolation |
| `monitoring-systemd.yml` | Strict deployment generation and one-time state; real service-manager permissions, active video, selective revocation, controller-crash fail-stop and persistent recovery |
| `monitoring-ios.yml` | Native Swift/WebRTC application playback/build qualification, with its separately scoped test transport |

MediaMTX 1.21.4 archives are checksum-pinned in `deploy/dependencies.json`.
Run the non-privileged Linux references with an already verified binary:

```sh
python3 -m venv .venv
.venv/bin/pip install -r tests/requirements.txt -r tests/media-requirements.txt
.venv/bin/python -m unittest discover -s tests -v
.venv/bin/python tests/reference_integration.py \
  --gateway target/debug/nxrs-gateway-control --mediamtx /path/to/verified/mediamtx
.venv/bin/python tests/revocation_reference.py \
  --gateway target/debug/nxrs-gateway-control --mediamtx /path/to/verified/mediamtx
```

The original TLS proxy and the revocation outage proxy are fixtures, not deployed
proxy software. Control/admin revocation-test traffic is loopback HTTP; media
negotiation verifies an ephemeral trusted TLS certificate without changing global
trust. The VPN and service-manager harnesses use generated real nginx policy.
The service-manager test substitutes loopback/network dependencies, so it is
not an integrated strict-mode-over-VPN or whole-machine boot test. Its privileged
fixture refuses non-hosted machines. Check #21 for actual commit-specific results.

RTSP ingest is plaintext on loopback only. FFmpeg's ephemeral publisher token
appears in its arguments; run these harnesses on trusted test hosts. Raw logs,
keys and credentials are private and removed, not uploaded as artifacts. Runner
FFmpeg versions are recorded, not represented as pinned distributable encoder
images. Python transitive test packages are not yet a fully hash-locked deployment.

## Camera coordination and remaining qualification

The parallel camera work landed on main at `c81f017` and was followed by HAL error
isolation in #23 (`e5cdb1d`). Its current `app/home-cam` / `service/media-stream`
implementation and `tests/nuttx-std/stream/README.md` provide the device-side MJPEG
handoff. The gateway should be its single device-side viewer and fan out after
encoding/MediaMTX, rather than introduce a second capture owner or firmware
streaming API. Those physical results belong to the camera qualification effort;
no hardware was used by this gateway slice. Plain-HTTP ingest remains trusted-LAN
only, and owner-observation timestamps are not sensor exposure timestamps.

Still required: actual iPhone UI/Keychain/local-network/background behavior and
cellular transitions; coordinated MJPEG ingest and capture freshness; intended-host
installation/cold boot and watchdog policy; long-running resource/recovery checks;
full account provisioning; dependency/encoder/SDK licensing and security review;
secure physical ingest and future hosted/CGNAT deployment. See the
[architecture and handoff](../docs/design-history.md#remote-monitoring). Stable identities and
client contracts remain independent of WireGuard.
