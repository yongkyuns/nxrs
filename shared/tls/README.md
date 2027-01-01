# Device TLS

This capability supplies the credential foundation for authenticated camera
ingestion (#33/#35): a volatile, non-exportable P-256 signing key, public PEM
enrollment requests and TLS1.2/1.3 server connections. Rust owns peer/time
admission, socket budgets, callback lifetime, error policy and teardown; private
C supplies actual SDK layouts, field access and enum translation.
The hash-pinned, unmodified Mbed TLS 4.3.0 / TF-PSA-Crypto 1.3.0 source builds
offline after `python3 upstream/mbedtls/fetch.py`.
The SDK uses CMake's size-optimized `MinSizeRel` build to match the embedded
product's code-size priority; device execution and memory peaks still need qualification.
The [ESP32-S3 resource breakdown](../../docs/camera-performance.md#esp32s3-tls-resources) separates
kernel, radio, TLS, Rust and image alignment costs and describes the device probe.

Select `linux-tls` or `macos-tls` for host qualification, or `pico2-tls` and
`esp32s3-camera-tls` for NuttX qualification. Public socket/time types use
Rust `std` and remain available without a selected backend; `open()` then returns `Unsupported`,
acquiring no SDK or entropy. Services need no platform conditionals.
The NuttX factory opens `/dev/random` nonblocking. Hardware builds admit the
configured RP2350 source or the guarded ESP32-S3 RF source. An ESP32-S3 QEMU
image can also use host-backed randomness after the emulator signature is
verified at runtime. Polling and interrupted reads are bounded. Contention,
partial output and source failures close the identity.

Nordic TLS entropy admission remains closed. The pinned nRF52840 RNG driver
rejects `O_NONBLOCK` and waits without a deadline; an interrupted read can
release its caller buffer while the interrupt handler still owns it. A
bounded, cancel-safe driver and hardware qualification are required before
admitting this source through `/dev/random`. The application-core nRF5340
BSP still needs a CryptoCell entropy driver. Track both under
[#675](https://github.com/yongkyuns/nxrs/issues/675).

Only one SDK owner may exist. It cannot move between threads; native callbacks
borrow it only during synchronous calls. Fresh reseeding is explicit and source
failure is sticky, including automatic reseeding. Dropping retires the borrowed
key context, PSA key, DRBG and source before another owner can start.

`Identity::configure` prepares immutable native trust state once. Supply one
approved DER issuer, own leaf, exact peer leaf, signed CRL and `CertificatePolicy`.
The policy pins the issuer's DER SHA-256 and expected own/peer URI names from
authorized enrollment. Each leaf needs exactly one matching URI among at most
eight SAN entries; names/values are bounded to 256 bytes. Subject CNs and other
SAN types do not supply URI identity. The adapter checks the key pair,
signatures, revocation, matching issuers and validity; the
own leaf must declare only serverAuth and the peer only clientAuth. Missing,
wrong or additional extended key usages are refused before handshake I/O. The
application must approve the identity mapping/generation and reject enrollment
or CRL rollback before supplying that material. Dropping a connection preserves the key.
`Identity::accept` then borrows that owner for one nonblocking `TcpStream` with
fresh time. Each handshake authenticates the actual peer and exact leaf pin;
each admission and time refresh checks certificate/CRL deadlines. Failed
reconfiguration clears the previous enrollment. Configuration retires before
its borrowed key, and the camera worker releases input DER copies after setup.

`Identity::connect_pinned` provides a separate TLS1.3 bootstrap client for an
independently commissioned exact certificate DER SHA-256. Its trust comes from
the pin and TLS proof of key possession; it does not require or assert trusted
UTC, a CA chain or certificate validity dates. No application bytes are admitted
until the complete handshake and pin comparison pass. A fixed monotonic lifetime
of at most one hour bounds the connection, with a separate short handshake
deadline. The caller bounds each application exchange independently. Tickets, PSK and early data
remain disabled. Pin rotation requires an independently authorized commissioning
path. Normal enrolled server connections retain their complete PKI/time checks.
Both connection types share the existing bounded I/O and teardown code; one
single-threaded identity can serve a short bootstrap exchange while its media
connection exists. Sixteen fixed PSA key slots admit both contexts; the previous
eight-slot budget fails the real interleaving witness. The caller owns the
two-context resource/latency budget.

Use `TcpDial` when the caller needs to advance an IPv4 connection from its
existing event loop. It takes an absolute deadline and yields a nonblocking
`TcpStream` after connect completes. Dropping the attempt closes its socket.
The caller chooses when to poll and retry and can pass the stream to
`Identity::connect_pinned`.
Converting a TLS `Error` to `std::io::Error` preserves distinct capacity,
authentication, deadline and connection-reset results without allocating.

Supply `TimeLease::from_trusted` with an authenticated UTC observation and a
maximum age of at most 60 seconds. The adapter advances it monotonically, rounds
uncertainty outward and refuses I/O at the earliest lease/certificate/CRL deadline.
It never reads ambient UTC. Refresh before expiry; closed connections stay closed.
TLS uses P-256/ECDHE, SHA-256 and AES-128-GCM; tickets, early data and renegotiation
are disabled. A write retry must present the same pending bytes. Each SDK call
admits at most eight socket callbacks and twice the configured record size.
Event-loop callers can use `Connection::read_step` to distinguish a socket
read that would block from pending internal work. `ReadStep::AwaitInput` provides the TLS lease deadline.
Callers still wake for socket faults, their own deadlines and cancellation.
An enrolled TCP server accepts up to the configured record size per application
`Write`. Product profiles select `[tls] record-bytes`. The default is 4 KiB and
the CoreS3 and CamS3 cameras select 8 KiB. A pinned client, pairing connection or constrained
stream retains the 1 KiB limit.
The connection reserves its retry buffer on admission and retains the prefix
unchanged across `WouldBlock`. Callers advance by the returned byte count.
`Identity::reserve_connection_buffers` reserves the SDK input and output
records, handshake context, negotiated session, and transform per admitted
connection. The pinned ESP32-S3 SDK needs 8,288 aligned bytes for the two
4 KiB record slots and 1,152 aligned bytes for the three setup objects. The
8 KiB profile adds 8,192 bytes to the two record slots per connection. SDK release
returns each slot for reuse. A connection beyond the reserved capacity returns
`Error::Capacity`. Established record I/O reuses a separate 8,384-byte scratch
workspace per identity at 4 KiB (16,576 bytes at 8 KiB). BLE's TLS 1.2 PSK
handshake also borrows that workspace for record-sized PSA staging within a
single SDK step. Each step checks that scratch slots were released before another operation can reuse
them. Owners that need allocation-free reconnects call
`Identity::reserve_reconnect_memory` during initialization instead of
`reserve_connection_buffers`. This reserves the same record slots and a
private SDK buffer arena for native handshake calculations, peer certificate
state, Rust connection contexts, BIO and write-retry storage. A pinned client
admits 12 KiB for handshake work plus 2 KiB per simultaneous connection. A
PSK-only owner admits 4 KiB plus 2 KiB per connection. Allocations inside this
bounded arena can be reused across handshakes without touching the OS heap.
If capacity is exhausted, the operation returns `Error::Capacity` and the
connection retires. The identity releases the arena after native SDK teardown.
Owners using only the record-slot reservation retain ordinary heap allocation
for handshake and connection setup. Certificate enrollment and renewal have
separate resource requirements.
The handshake has a five-second admission deadline. Native cryptography
and entropy reads are synchronous: qualify their execution latency or isolate
them from capture before product admission. Drop aborts without waiting on peers.

The 1 KiB retry buffer saves 3,072 requested heap bytes per small-record
connection with the default profile. An enrolled TCP server uses larger
records to amortize processing and socket writes. The 8 KiB profile costs
20,480 additional reserved bytes across one identity and one large-record
connection, plus 4 KiB of temporary stream worker stack. The pinned crypto
configuration also omits the inverse AES block operation and computes rotated
table values from one forward table. AES-GCM
uses forward AES for encryption and decryption; the admitted cipher suites are
unchanged. The previous linked ESP32-S3 symbols attribute 7,424 bytes of static
RAM to the tables these SDK options omit. The remaining lookup table stays in RAM.
With three small-record connections these savings total 16,640 bytes before
allocator bookkeeping and link layout effects. A product can select
`[tls] large-gcm-table = true` to accelerate GCM multiplication at a cost of
3,840 bytes per active GCM context. CamS3 selects this option; the compact table
remains the default. Short writes and table rotations can change
throughput and latency; host interoperability checks do not qualify physical
performance, maximum concurrent heap use or recovery on the target.

`Identity::renew` validates fresh certificates and revocation data for the same
issuer, identity names and public keys. Verification runs in bounded SDK steps
so the caller can service a live connection between them. An established
connection retains its original native TLS context and applies the new
authorization at its next trusted-time refresh. New handshakes use the fresh
certificates.

`python3 tests/tls/qualify.py --platform linux` (or `macos`) runs actual SDK
failure/lifetime tests, native sanitizer controls, independent CSR verification
and OpenSSL TLS peers with revocation, deadline and real backpressure controls.
The existing Pico job links the endpoint and loopback stack into an ordinary-main
NuttX image; it does not run hardware. Fixture-generated PKI and host UTC are test
inputs, not device enrollment or clock qualification.

The key is protected by software usage policy, not persistent or hardware-backed
custody. CSR subjects are advisory; the issuer must independently assign the
approved identity. The camera composition offers an opt-in TLS worker via
`LiveCamera::new_tls`. Enrollment/persistence, a trusted device-time source,
physical entropy/execution/resource measurements and
reset/decommission behavior remain required before product admission. Shipping
profiles do not enable this capability.

The ESP32-S3 compile profile inherits the video-only camera's Wi-Fi, PSRAM and
cache configuration. Build the existing endpoint fixture with the normal pinned
ESP32-S3 tools (no hardware is accessed):

```sh
python3 upstream/mbedtls/fetch.py
bash tools/build-nuttx-std-app.sh \
  --app-manifest tests/nuttx-std/tls-identity/Cargo.toml \
  --app-package nxrs-std-tls-identity --bin tls-endpoint \
  --command tls_endpoint --priority 100 --stack-size 65536 \
  --target esp32s3_camera_tls --out target/esp32s3-camera-tls \
  --abi-profile minimal --size-optimized --trace-only-backtrace \
  --panic-immediate-abort
```

This endpoint fixture uses synthetic capture and test PKI/time. For the physical
camera path, use [stream qualification](../../tests/nuttx-std/stream/README.md)
with `build.sh --tls`. It uses the same shared worker, device-generated CSR and
trusted USB enrollment/time. The RNG requires an active RF or exclusive
SAR-ADC entropy source.
The pinned PHY power flags are per radio, not per caller, so TLS cannot borrow
Wi-Fi's flag as an entropy lease. NuttX patch 0093 instead holds the existing
PHY mutex through `/dev/random` sampling. SDK patch 0003 moves the adapter's
Wi-Fi hardware-bit operations inside that lock, closing the first shutdown step.
Cold/busy/inactive Wi-Fi returns
`EAGAIN`; PM, auto-sleep, SMP and radio-free builds are unsupported. The factory
admits S3 only with the flat build, ESP32-S3 RNG, `/dev/random` and Wi-Fi
configuration enabled. Both random devices copy at most 32 bytes per read, and
the raw device honors `O_NONBLOCK`.
`/dev/urandom` retains its legacy raw output, without a cryptographic guarantee
at boot. The vendor's synchronous, cycle-paced sampling is unchanged. Native
fault controls and target builds do not qualify physical source health or
execution latency bounds. Physical pre-radio refusal, associated reads and
stopped-radio refusal have been observed. Controlled physical TLS, playback and
recording measurements are in [resource qualification](../../docs/camera-performance.md#esp32s3-tls-resources).
This does not establish an autonomous shipping device. See
[Espressif's RNG requirements](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/random.html).
## Physically commissioned pairing

The additive `pairing` feature supplies a TLS 1.2 PSK server with the single
`TLS_PSK_WITH_AES_128_GCM_SHA256` cipher. Applications obtain a fresh 256-bit
key from the guarded SDK source and convey it via a physically trusted path.
This isolated mode has a one-hour connection limit and no forward secrecy.
Enrolled and pinned connections keep their own peer authorization policy.
`Stream` adapts reliable, nonblocking transports without exposing native BIO
callbacks. TLS releases its owned transport on close or failure. On NuttX,
TCP closes the socket directly so the kernel can reclaim queued writes when
the link goes down. Other platforms keep the standard socket shutdown path.
The PSK witness exercises matching and wrong keys over bounded 20-byte fragments.

On the ESP32-S3, a Bluetooth-only profile can use the guarded random device
with the Bluetooth PHY active. A Wi-Fi-enabled profile retains Wi-Fi-specific
admission. Both reject inactive or busy PHY state and exclude unsupported power
management configurations. Host and link checks establish software behavior.
Physical entropy and BLE radio qualification are separate.
[Espressif RNG requirements](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/random.html)
