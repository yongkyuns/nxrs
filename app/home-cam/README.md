# Home camera

`home-cam` owns streaming, commissioning, TLS enrollment, detection, trial
confirmation and OTA policy. Its entry and lifecycle use portable service and HAL APIs.
console access, scheduling and device admission stay below the HAL boundary.
Target configuration and generic entry wiring belong to `platform/`.

The M5Stack Unit CamS3-5MP uses the `m5stack-cams3-5mp` profile and
the [PY260 sensor driver](../../driver/py260/README.md). The application
uses the same camera HAL and services on both ESP32-S3 camera boards.

Build through `cargo nxrs build home_cam-freenove_wroom`; supply
operator signing inputs as described in [signed updates](../../docs/firmware-updates.md).
Saved records are loaded before network bring-up. USB opens only for missing
first-time commissioning records; enrollment, trusted time and OTA then use
Wi-Fi. The product supplies its saved station credentials to the shared
[connectivity service](../../service/connectivity/README.md), which owns the
managed IP session. The current Home Cam profiles require Wi-Fi for
commissioning and update maintenance. Qualification controls remain in the
[stream fixture](../../tests/nuttx-std/stream/README.md).

Wi-Fi provisioning stores a versioned network record only after a successful
association and joined radio stop. The current record identifies the requested
authentication mode. It accepts existing protected records without a boot write
and refuses legacy empty passwords whose intent is ambiguous. For USB
commissioning, a protected password has a length of 8–63 bytes. A length byte
of 255 explicitly selects an open network, followed only by the SSID.
The commissioning tool emits this form for an intentionally empty password.
Wi-Fi and bootstrap records use `settings::open_credentials()`. The default
custody requirement is protected storage; current WROOM and CoreS3 development
profiles explicitly allow existing unencrypted NVS records. A failed or
inaccessible store prevents commissioning and network startup. Exact readback
and logical deletion do not establish physical erasure. See
[credential custody](../../docs/security.md).

Capture, the TLS writer and PICO use the existing workers. The TLS writer and
inference use the profile's normal scheduling priority. Detection accepts only
newly published images, keeps its sampling cadence through capture jitter, and
may skip samples under load without queuing work. If the Wi-Fi link is
replaced between two polls, the existing TLS worker receives an offline epoch
and retires its affected connections while camera acquisition continues.

## Remote diagnostics and maintenance

Once commissioned, CamS3 can report native syslog and resource diagnostics,
change Rust log verbosity, report its confirmed firmware version and reboot over
its enrolled Wi-Fi TLS connection. See the [gateway commands](../../gateway/README.md#remote-camera-maintenance).

The existing TLS owner admits one bounded maintenance exchange after mutual
authentication. The firmware retains the 4 KiB native RAM log and a single
nonblocking reader. Each retrieval sends at most 48 records through the common
NXL1 telemetry framing, using a 128-byte frame and the existing partial-write
state. The resource snapshot runs on demand, outside frame encoding. The
application coordinates joined retirement of capture, detection, TLS and Wi-Fi
before a confirmed reboot. Trial firmware retains the inherited watchdog and
requires normal capture, detection and authenticated media progress to confirm.

The camera's sole TLS connection temporarily serves maintenance instead of
media. Ordinary capture and detection continue during diagnostic reads.
The firmware owns no additional maintenance thread, message queue or network
listener.

CamS3 qualification used two independently enrolled physical devices, both with
normal two-core firmware. Both accepted a Wi-Fi update, rejected an unauthorized
operator and reverted an unconfirmed signed trial through the inherited watchdog.
The recovered firmware reported the watchdog reset reason through the native log.
Matched firmware builds added 2,193 signed-image bytes and 4,160 bytes of static
internal RAM (principally RAMLOG). The largest observed TLS stack watermark
during repeated maintenance left 5,792 bytes of its 32,544-byte reservation free.

## SSH maintenance

The normal WROOM image has SSH disabled. For a maintenance image, reserve an
IPv4 address for the camera in DHCP and build with the same signing inputs:

```sh
cargo nxrs build home_cam-esp32s3_camera_stream_ssh \
  --kconfig-set 'NETUTILS_DROPBEAR_BIND_ADDRESS="192.168.1.42"'
```

Install it locally with a [matching MCUboot loader and confirmed factory
image](../../docs/firmware-updates.md). Its image class differs from the regular
camera's, so the regular loader and updater will reject it. The maintenance
image runs on both cores and shares the regular camera profile's fixed TCP
write pool.

Provision a unique native Dropbear ECDSA host key and NuttX password database
on the 64 KiB LittleFS volume at `0xf00000` using the
[local provisioning procedure](../../tests/nuttx-std/ssh/README.md#verify-persistence-on-esp32-s3).
Use the same test board and keep a verified full flash backup. When switching
from the provisioner to the camera, preserve the verified credential volume;
the camera mounts it read-only and will not format it. No credential files
are built into the image. SSH starts only on a confirmed boot with Wi-Fi
addressed and the provisioned files present. Pin the provisioned public key
and connect using the account created during provisioning:

```sh
ssh -tt -p 2222 -o StrictHostKeyChecking=yes -o UserKnownHostsFile="$SSH_KNOWN_HOSTS" maint@192.168.1.42
```

This account has administrative access through one interactive NuttX shell.
See [the Dropbear scope](../../docs/dropbear-ssh.md#ownership-and-supported-scope)
for what the shell supports.

## Person detection

Home Cam sets the person-detection service’s minimum published box score
to 0.766 for localized detection. This favors fewer nuisance detections, with lower recall for
some people. See the [detector operating-point comparison](../../docs/camera-performance.md#comparison-at-a-common-false-positive-budget).
The detector HAL retains its caller-selected threshold.

## Streaming API

`LiveCamera::new` retains the caller-polled plaintext development path.
`LiveCamera::new_tls` uses the same HTTP/MJPEG implementation over Mbed TLS,
without a plaintext fallback. Its output type is selected statically.

TLS adds one worker and one injected frame handoff buffer to the three existing
camera/output buffers. The TLS worker owns its default stack reservation and
polling interval. On 32-bit release builds, the worker reserves 32 KiB for
either TLS record capacity. Capture only tries the mailbox lock, copies outside
it, and skips busy handoffs; TLS never borrows camera storage. HTTP/header storage is reused across
connections. Detection metadata crosses the same bounded owned handoff.

The CoreS3 full-record PIL measurement observed 21,776 of 32,536 usable TLS
stack bytes (33.1% free) and 36,112 of 69,408 usable PICO worker bytes (48.0%
free). Matched 32 and 64 KiB TLS runs each sustained the 75-second authenticated
stream at 5.55 decoded FPS with approximately 1.03 fresh detections/s. The
dense recording still falls below the 10 FPS media acceptance threshold.
The final build delivered 9.42 FPS on the 60-second entry recording with 1.01
fresh detections/s, stable user heap, and 32.7% free TLS stack. Both recordings
remain below the media rate threshold.

The live gateway clock connection uses the existing cooperative TCP dialer
under the five-second authenticated request deadline. Wi-Fi connection
establishment exceeded the former 20 ms connect timeout in the qualification,
including a successful 170 ms dial after the correction. A failed clock
connection can close an incoming media socket before its TLS handshake. Pending connection
attempts continue servicing media using the existing wait callback.

The initializer runs before capture on the TLS thread, where it must create the
non-Send identity and supply approved DER certificates/CRL. Its certificate policy
supplies the independently approved issuer pin and expected own/peer URI names.
Startup validates the enrollment, key binding and trusted-time lease before
reporting ready; each connection still revalidates them with fresh time.
The worker retains these two bounded strings once, with no extra frame buffer.
Its bounded time callback supplies an authenticated UTC lease at startup, on
admission and once per second while connected. Before admitting live video, the
camera opens an exact-pin TLS connection to the gateway clock. It reuses that
connection for time renewal every 15 seconds and services video between I/O
steps on the same owner. Each exchange is limited to five seconds, and the
short-lived lease still accounts for the original observation's age and fails
closed on expiry.

After 45 minutes, the same TLS worker requests new one-hour credentials for
the existing camera and gateway keys. The camera and gateway validate the
renewal before using its deadlines. The active media transport, camera, PICO,
and SSH keep their owners.

Offline transitions retire the connection, including a complete offline/online
cycle during a native call. Stop and Drop join TLS before releasing camera
storage. Explicit shutdown can wait for an in-progress cryptographic/time call;
it is not a capture-loop operation. A stopped TLS output cannot restart.

The `esp32s3-camera-microphone` qualification profile authorizes its enrolled
gateway to request `/stream?av=2`. Each connection starts with capture muted.
An unmute command starts one microphone worker with a 16 KiB stack and receives
an acknowledgement once the first PCM block is available. Mute stops capture
and drops pending blocks before acknowledging. JPEG-only requests leave the
microphone idle.
The application selects `device::audio::primary_audio()`, sharing the existing
capture owner and retained-cleanup behavior with the default audio functions.
The worker waits for DMA completions independently of TLS and keeps one latest
block. Sample offsets identify blocks skipped by a slow writer. Disconnect
cancels the native wait and joins the worker before accepting another session.
PCM timestamps estimate the sample start from the completion observation on the
camera's monotonic clock. Hardware timing and the capture-side mute control are
tracked in the [Matter microphone plan](../../gateway/tests/matter/conformance.md#microphone-delivery).

Camera I/O errors, capture stalls, a busy read or buffer recycle, and temporary
TLS startup failures trigger recovery within the existing Wi-Fi session and
SSH lifetime. A busy acquisition can indicate a retained camera owner and
remains a terminal error. The app retires
the stream, capture and detector before reopening them on the same listener.
The first retry is immediate. Repeated failures back off to at most 30 seconds,
and 32 captured frames reset the delay. A retirement failure prevents reopening.
Capture and detection stay active while there is no viewer. The stream service
disconnects a stalled viewer and returns the listener to accepting connections.

`tests/tls/qualify.py` exercises the product composition with synthetic JPEGs,
actual SDK peers, rejected clients, reconnect, time failure, blocked-worker
capture progress and teardown. Its debug/sanitizer host worker uses 256 KiB;
the target compile fixture requests 64 KiB. Neither is a device peak measurement.

The [recorded-video PIL test](../../tests/nuttx-std/camera-pil/README.md) runs the
signed production application runtime on CoreS3 with a borrowed raw camera source
beneath the production JPEG encoder. It measures decoded video, fresh detection, per-core CPU and heap
usage using the normal authenticated network and gateway delivery path.

The application obtains its dimensions and JPEG capacity from the camera
profile (`width`, `height`, `jpeg-buffer-bytes`). The raw detector input
budget is independent of the compressed JPEG buffers. The TLS worker stack
reservation is defined in the application code. Boot-update and inherited
watchdog capabilities are admitted together when provided. Settings writes
follow the selected native flash quiescence policy after network retirement.
See the PIL guide for the compact Pico 2 W qualification profile and remaining
physical checks.
