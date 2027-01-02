# Signed firmware updates

A signed update must be authenticated, staged without damaging the active image, tried under a startup deadline, and confirmed only after health checks pass. MCUboot owns authentication and recovery; the Rust boot HAL owns staging/lifecycle access; the application decides when it is healthy enough to confirm.

This reference covers the common update contract, the Home Cam network integration and the Motion Tracker BLE integration. Hardware qualification is recorded separately for each profile.

| Task | Read |
| --- | --- |
| Build a signed image and matching bootloader | [Image preparation](#prepare-the-image) and [bootloader](#build-the-bootloader) |
| Understand staging and confirmation ownership | [Boot HAL and startup health](#boot-hal-and-startup-health) |
| Inspect exercised fault cases and remaining limits | [Physical update trials](#physical-update-trials) |
| Deliver an update over the network | [OTA delivery](#ota-delivery) |
| Understand credentials and renewal | [Network enrollment and time](#network-enrollment-and-time) |

## Prepare the image

Select `home-cam` with platform `esp32s3-camera-stream-startup` for a signed MCUboot camera/TLS/PICO image with
TLS autostart and trial confirmation. Unsigned qualification builds require an
explicit `--platform`; missing signing inputs fail before building.
Its two 2 MiB slots and 256 KiB scratch region fit the 16 MiB camera flash.
It inherits the existing camera
configuration without copying its HAL implementations or resource budgets.
The pinned Espressif port reserves swap status for 512 sectors; signing includes
that trailer budget and rejects an image that no longer fits.

WROOM streaming profiles read the ESP32-S3 hardware counter for Rust's
monotonic capture timestamps and keep the periodic scheduler. Delayed timer
interrupts do not slow down the clock. The gateway retires streams when
capture-to-arrival delay grows by more than one second above the connection's
best observed offset.

WROOM streaming profiles share the regular camera's fixed TCP write pool,
including the SSH maintenance image. Buffered sends let the TLS worker keep
polling while TCP waits for acknowledgements.

Install the NuttX-pinned upstream tool with `pip install -r tools/mcuboot-requirements.txt`.
The PyPI 2.2.0 release lacks the pinned source's EC public-key verification fix. Supply
`NXRS_FIRMWARE_SIGNING_KEY`, `NXRS_FIRMWARE_VERIFY_KEY` (the expected public root),
`NXRS_FIRMWARE_VERSION` and `NXRS_FIRMWARE_SECURITY_COUNTER`, then run:

```sh
cargo nxrs build home_cam-freenove_wroom --out /private/tmp/camera-mcuboot
```

The resulting `nuttx/nuttx.signed.bin` is signed and independently verified
before publication. NuttX's intermediate `nuttx.bin` has no signature and is
not the release artifact. Signing keys remain operator-owned inputs; no key is
generated, embedded in source or included in the firmware. Update images contain
only the signed container, without slot padding or boot-state trailers. The
updater must bound writes before the trailer and request a trial through MCUboot
after staging completes. The shared `firmware_update::receive_staged` path
feeds a bounded reader to the boot HAL's existing `stage_update` operation.
After the slot writes are verified, the boot HAL probes the reader for EOF.
The reader completes the receipt and commit handshake at that point, so an
interrupted upload fails staging before trial admission. Both products use this streaming path on their existing communications owners.
The boot HAL clears the old trailer, erases a payload sector only when needed,
and verifies each bounded write before accepting the next data. A staged boot
owner is handed back after reception; the application joins its workers and
quiesces the radio before admitting the trial. The selected target must qualify
simultaneous flash and authenticated transport progress. The standalone `tools/mcuboot_image.py` supports
`--confirm` to pad an initial factory image and initialize its confirmed trailer.
Product profiles supply a stable `image-class` UUID, independent of release
version. Signing places it in MCUboot's protected class-ID TLV; the loader uses
upstream parsing/authentication and a fixed product-ID callback. Missing or
different classes are refused, even with a valid signature from the same root.
Protected and unprotected builds have distinct classes because their flash
formats differ. Factory preparation also requires a matching class. Older,
classless images need a newly signed matching factory/candidate set before using
this loader. Keep signing authorities separate where products have different
trust requirements.


### Motion Tracker on CoreS3

Build the signed tracker with the same signing inputs and toolchain:

```sh
cargo nxrs build motion_tracker-m5stack_cores3_tracker_fota
```

The signed profile uses the normal two-core tracker composition, separate 2 MiB
image slots, a 256 KiB swap region and its own authenticated image class.
The loader and initial confirmed slot must be installed together over USB once.
The existing unsigned tracker profile remains available for development. A
migration from its different flash layout requires backing up the existing
settings and pairing again; subsequent FOTA preserves the signed layout's
settings partition. Use development signing keys and the explicitly unprotected
credential store only on qualification devices. Production key custody and
hardware protection require their own provisioning and qualification.

MCUboot compares the candidate's signed security counter with the active image's
counter before a trial swap. With a readable active counter, missing or lower
candidate counters are refused; equal counters allow an older recovery release
within the same security epoch. Factory preparation requires one protected
32-bit counter, avoiding upstream's counterless-primary migration behavior.
An unconfirmed trial may still revert. Confirmation retains the newer image and
its counter for subsequent admissions. This uses authenticated image state, not
an eFuse counter; it does not prevent replay of an entire external-flash snapshot.

In the single-core, unencrypted WROOM campaign, four pending images were
rejected for a wrong signing key, a corrupted payload, a wrong signed image
class, and a signed
security counter of 6 against the confirmed image's 7. In each case the
confirmed camera reached commissioning, its signed primary bytes and
confirmation flag verified, and the secondary header and trailer were erased.
The same candidate payload with the trusted key, matching class and counter 8
booted as an unconfirmed trial. The test seeded pending images over USB to
exercise MCUboot admission. The original 16 MiB flash was restored and verified.

## Boot HAL and startup health

MCUboot owns image authentication, swapping and recovery. `hal/boot` exposes
`state`, `stage_update`, `request_trial` and `confirm`. Shared Rust admits staging
only from a stable image, stable-to-pending trial requests, and trial-to-confirmed
transitions. Failures remain sticky for that owner, including a staging reader
unwind. The NuttX
provider holds one exclusive lease while calling synchronous upstream SDK
operations. Application control links MCUboot's flash/trailer helpers, without
another verifier or crypto library. Its NuttX flash descriptors use direct,
synchronous NOR writes so setting a trailer flag does not erase neighboring
recovery state through the default MTD translation layer. The host regression
compiles NuttX's actual direct-write function against a NOR/power-cut model;
whole-device interrupted-update qualification is still required.
The SDK erase helper uses the native partition erase ioctl, with aligned,
bounded ranges and cached-read invalidation even after failure. Writing `0xff`
through a direct descriptor is not a physical erase.
Native flash partitions follow the product
layout; filesystem auto-mounting stays disabled.
Encrypted OTA selects NuttX's encryption-capable flash driver independently of
PSRAM and partition-table use. Ordinary unencrypted builds keep their existing
driver selection; no extra memory or flash operation is introduced.

The shared boot controller calls its provider to stage an exact `Read` stream.
The signed NuttX profiles bind the flash capability for their firmware slots.
MCUboot's native map identifies the slot path, capacity and metadata alignment.
The boot provider closes that SDK map handle and supplies the selected path and
capacity to `flash::construction::open_mapped`. The flash HAL uses the same
exclusive `std::fs::File` provider for firmware and configured data partitions.
It uses `Read`, `Write` and `Seek` for data, direct synchronous open flags, and
native ioctls for geometry, erase and cache invalidation. The slot capacity must match
the native map. Boot reserves the trailer using MCUboot's alignment, even when
the flash driver's payload program block is larger. It owns the payload limit,
verified staging and trial admission. MCUboot retains its own metadata operations
and boot-time authentication and recovery. Encrypted runtime control remains
excluded until its interrupted-write qualification passes.

A provider using regular files or block storage can stage with `std::fs::File`,
`Read`, `Write`, `Seek` and `sync_all`, then use its own boot-selection and
confirmation mechanism. Raw NOR on Linux likewise needs native MTD geometry
and erase controls. A host file-backed test exercises the common boot admission
and staging contract without a NOR partition. Linux boot installation is a
future provider qualification. See [Rust File](https://doc.rust-lang.org/std/fs/struct.File.html)
and the [Linux MTD ABI](https://github.com/torvalds/linux/blob/master/include/uapi/mtd/mtd-abi.h).

`stage_update` clears the inactive slot's boot metadata and streams an exact
length into the needed payload sectors, using two 256-byte transfer buffers.
The staging memory is independent of firmware size and does not require PSRAM.
The shared upload mailbox is initialized during setup, including any lazy
mutex storage. An isolated `streaming-memory` test transfers a generated
1,800,000-byte image after an interrupted attempt with zero Rust allocator
calls after setup. Run it with
`cargo test --locked -p firmware-update --test streaming-memory`. Existing TLS, radio and native flash workspace have their
own budgets. Unused payload sectors need no erase; only the declared signed
image is admitted. It reserves the upstream-calculated trailer,
pads the last write to the provider's program unit, and verifies each write. Short,
extra or failed input cannot complete staging or activate an image through that
owner. Staging leaves the running image stable. Only that owner can request a
trial after successful staging. Reopening the controller discards admission,
so an interrupted update cannot activate an earlier inactive image without
staging again. The source owns I/O deadlines; MCUboot enforces the signed
target class before execution. Both apps currently request installation
immediately after a committed transfer. A future deferred installation can
retain the staged owner during the current uptime and request the trial later.
A restart discards that admission. No extra copy of the image is required.
Startup health remains caller policy. Confirm only after startup health passes.
The stream snapshot records the latest fully written image's sequence, capture
time and completion time, so startup policy can reject stale delivery. It
proves transport write completion, not receipt or decoding on the phone.
The separate `hal/watchdog` resource can adopt an already-running native reset
watchdog without feeding or restarting its deadline. Drop and startup failure
leave it running; explicit cancellation verifies stopped state and retains
uncertain failures. The unencrypted `esp32s3-camera-stream-startup`
profile adopts the inherited deadline; other profiles retain
their existing handoff. Protected runtime control remains closed pending joined
startup/recovery and physical quiescence qualification.

The native `boot-control` fixture exercises SDK state, trial and confirmation,
exclusive acquisition and repeated-query descriptor cleanup. A bare `trial`
command checks rejection of unstaged activation; `trial <image-path>` stages
and requests an update through the same owner. Product wiring owns layout. The host staging tests
exercise interrupted input, readback mismatch and stale activation. The pinned
MCUboot simulator with ECDSA and scratch swap also exercises interrupted forward
swaps, reversion, random resets and invalid images. A representative 4 KiB
sector, four-byte programming alignment case tests trial and permanent images
separately. These software tests complement board-specific reset qualification.
The packager uses upstream signing/verification and explicit geometry, independent
of the ESP32-S3 boot ROM.

## Build the bootloader

Build the matching signature-enforcing second stage with:

```sh
python3 tools/build-mcuboot.py --platform esp32s3-camera-stream-startup \
  --mcuboot-repo /path/to/mcuboot --hal-repo /path/to/esp-hal-3rdparty \
  --root /path/to/public-root.pem --out /private/tmp/camera-bootloader
```

The source repositories must contain the NuttX-pinned commits declared in
`tools/build/nuttx/mcuboot.py`. The builder exports those exact Git objects into
a fresh output directory and builds upstream's EC P-256 verifier with TinyCrypt.
Only a public key is accepted; the signing key is unnecessary on the boot build
host. `bootloader.json` records the pins, geometry, public-root and binary hashes.
The bootloader and startup camera diagnostics use UART0; explicit legacy USB
qualification profiles retain their USB console.
The bootloader arms the SDK's startup watchdog with a nine-second default.
A product can set `boot-watchdog-ms` from 1 through 300000; the builder records
that fixed budget and the SDK honors it. This changes bootloader arming, not the application's
ability to feed or extend the timer. NuttX normally disables and relocks it
before kernel initialization. Opt-in `ESP32S3_RWDT_INHERIT` keeps
the deadline and its slow-clock source unchanged through the SDK's clock
initialization, calibrates that source for SDK time/radio consumers without
feeding, and relocks it. The SDK's user-owned cancellation setting also
leaves the timer running. The startup profile selects a fixed 180-second budget
and direct `home_cam` application entry through its typed `[init]`
table. Board late initialization registers devices; the entry adopts first, then
invokes synchronous network initialization. Stable boots cancel before USB
credential/enrollment input; trial boots retain the deadline while waiting.
The register model checks both modes, locked/unlocked entry,
preserved bits and repeated handoff; it does not qualify reset timing.

## Physical update trials

A trial confirms only after capture, authenticated full-image write completion and any configured real-frame inference within five seconds. Join TLS, camera, detection and Wi-Fi before quiet flash operations. A failed check leaves the watchdog armed. Once Stable is verified, reboot into the confirmed image and start with fresh acquisition and enrollment.

Reversible single-core WROOM tests verified successful trial confirmation, rollback on failed startup, interrupted staging and reset during forward and reverse swaps. Flash readback and resumed TLS/video/inference checked the original and candidate images. Power removal during erase/program and encrypted-write timing require separate hardware qualification. The USB staging tool is a qualification fixture; ordinary OTA uses the network path below.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/firmware-updates.md#physical-update-trials).

## OTA delivery

The signed startup camera accepts one bounded firmware upload from its approved
mutual-TLS gateway peer on port 8443. The receiver accepts at most the
boot HAL's metadata-excluding slot capacity, streaming verified blocks directly
into the inactive slot without retaining the image in RAM. After the sender
commits, the camera joins capture, TLS, detection and Wi-Fi, quiesces the radio,
then requests a trial through the retained boot owner and checks Pending.
MCUboot authenticates the image after reset. A failed transfer
does not request a trial; an unauthentic image is rejected by MCUboot.

Physical tests on the unencrypted single-core WROOM verified signed image installation, confirmation and persistent changes after reboot. Disconnects before commit preserved the confirmed primary and the running video pipeline; subsequent upload succeeded. [Recorded OTA trials](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/firmware-updates.md#ota-delivery).

The default startup profile uses network enrollment below. Stop and join the
normal ingest owner, then run `nxrs-camera-ingest INGEST_JSON --require-camera-tls
--update SIGNED_IMAGE` with the same bootstrap configuration. This replacement
process owns the bootstrap listener before uploading, supplies trusted time
during transfer, and continues enrollment/media after the camera resets.
An admitted upload keeps its fixed 120-second budget across media reconnects.
The network mode needs no USB reboot acknowledgement. Explicit `tls`/`boot-tls`
qualification modes retain the existing USB supervisor and `NXRB` handoff.

The Rust operation is `nxrs-camera-ingest INGEST_JSON --require-camera-tls
--update SIGNED_IMAGE`. Use it with the current enrollment and no active video
connection; the supervised command above coordinates those lifetimes. Its success
means verified inactive-slot delivery, with trial admission and confirmation
still pending. Use a regular
local image file: the network deadline does not bound stalled filesystem I/O.
The versioned wire contract lives in `shared/firmware-update`. After `NXU1`,
the receiver sends `NXRD` and its maximum length. The sender sends the image
length, bytes and `DONE`. The receiver acknowledges with `NXOK`, then the
sender sends `CMIT`.
No hardware protection setting or eFuse is changed.

### CoreS3 Wi-Fi qualification

The signed CoreS3 camera uses both cores and PSRAM. Eight dynamic Wi-Fi RX
buffers, as in the tracker, save 41,136 bytes of static RAM and resolve the
camera's internal SRAM link failure. The camera transmit pool is unchanged.

CoreS3 camera startup owns the three dedicated AXP2101 supplies, ALDO3 at
3.3 V, BLDO1 at 2.8 V and BLDO2 at 1.5 V. The sensor stays in reset until the
supplies and oscillator settle. The physical probe returned `-EIO` with these
rails disabled and the expected GC0308 ID `0x9b` with all three enabled.
The [CoreS3 schematic](https://m5stack-doc.oss-cn-shenzhen.aliyuncs.com/1322/K128-V1B-sche.pdf)
identifies the camera supply and reset wiring. Other PMIC outputs are preserved.

On the physical two-core CoreS3, the production Wi-Fi receiver streamed a
1,841,915-byte signed image directly to the inactive slot. A disconnected
upload at 16 KiB preserved `1.0.0`; a complete upload confirmed `1.0.1` and
resumed video. A second complete transfer was reset before confirmation;
MCUboot reversed the swap and restored `1.0.1` with live video. The decoded
frame counts were 68 before the first update, 62 after confirmation and 68
after rollback, each over five seconds. The final build repeated the interrupted
transfer and confirmed an update from `1.0.3` to `1.0.4`, with 65 and 54 decoded
frames per five seconds. During the change from tracker to camera firmware,
one initial boot returned `-EIO` while configuring the camera reset expander.
Rebooting the same image recovered capture; the ensuing trial and confirmed
boots succeeded. The underlying transient I2C failure remains unisolated.
Keep USB diagnostics connected during qualification to capture reset causes
and trial outcomes.

The recorded-camera fixture exposed a separate failure when a USB diagnostic
reader was closed during a forward swap. A read-only drain resumed its stalled
startup without a chip reset, and the trial confirmed. Synchronous fixture
console writes could exhaust the trial deadline before camera initialization.
The [camera PIL fixture](../tests/nuttx-std/camera-pil/README.md) now reports its
startup result from task context and bounds each console diagnostic write.
The corrected fixture confirmed a signed trial with every USB reader closed
through the forward swap, and resumed gateway video.

### Motion Tracker BLE delivery

The iPhone opens a new authenticated notification-capable BLE stream and
selects the exclusive firmware operation with `NXRS` followed by byte `9`.
The following `NXU1` exchange is the same bounded transfer used by Home Cam.
The existing communications worker serves the upload before subscribing to
sensor export. The phone chooses a local signed image using **Firmware update**,
shows progress, and can cancel until commit. An interrupted request releases its exclusive staging owner and cannot activate
the incomplete slot; later uploads start at offset zero. The
ordinary live acquisition and dashboard remain available while receiving.
Other work on the communications owner waits during this explicit maintenance
exchange. No additional worker or retained multi-megabyte buffer is created
in ordinary operation. The transfer has a 900-second deadline and a 15-second
no-progress limit. The BLE pairing lifetime also bounds admission.

Both apps share `firmware_update::Upload` for exclusive admission, bounded
stream reception and joined handoff of `boot::Staged`. The boot HAL verifies the
inactive-slot writes before the receipt and commit handshake completes. After
commit, the tracker joins acquisition, display input, logging, navigation and
its communications owner, verifies native BLE retirement, quiesces Wi-Fi, and
requests a trial through the retained owner before rebooting. A failed or
interrupted upload before commit
leaves the confirmed slot unchanged. An uncertain maintenance failure retains
or expires the watchdog so the device restarts; the bootloader governs recovery.

The signed tracker adopts the startup watchdog and allows an unconfirmed trial
only after five seconds of healthy live IMU input, GNSS receiver progress,
zero acquisition drops and an active BLE listener. A remembered pairing key
can advertise with an idle presentation state, and no phone needs to reconnect
for trial confirmation. The HAL detects silent GNSS input. No-fix operation is
allowed with fresh satellite reports. The owner joins
resources before confirming and reboots into the stable image. On stable boot,
the inherited watchdog is disarmed and its device is reused by the ordinary
runtime watchdog policy. A failed trial leaves the inherited watchdog armed.

`NXI1` queries the active confirmed version over an authenticated update
session. Home Cam accepts that operation over its gateway TLS connection;
Motion Tracker starts its BLE selector first. `NXVS` returns the eight-byte
MCUboot version from the confirmed image header. The phone reconnects after
commit, compares this version with the selected image, and reports whether the
requested version is running. Give each release a distinct image version.
Receipt, bootloader validation and confirmation remain separate milestones.

The independent Mac BLE peer qualified direct staging on the two-core CoreS3
using the signed tracker product. It interrupted an upload after 32,768 bytes
and verified that `1.0.0` remained confirmed. The complete 1,643,355-byte
transfer acknowledged verified writes in 120.14 seconds and confirmed `1.0.1`.
A second complete upload was deliberately reset before trial confirmation;
MCUboot selected reverse swap and the peer independently queried the restored
version `1.0.1`. After rollback, a 20-second version-5 Protobuf export delivered
2,038 onboard IMU, 2,019 module IMU and 40 GNSS samples with consecutive
sequences at 101.5, 100.5 and 2 Hz. The iPhone and independent peer use the same
versioned wire protocol. This campaign used the existing product profiles with
PSRAM enabled for their other capabilities. The update path itself reserves no
image-sized RAM, and the unencrypted layout is a development qualification.
Hardware secure boot, encrypted interrupted writes and physical power removal
during flash programming require separate qualification.

## Network enrollment and time

One-time commissioning stores the gateway's last-known private IPv4 endpoint, exact
certificate SHA-256 pin, per-camera token and approved camera/site/gateway names
through `settings::open_credentials()`, beside the saved Wi-Fi profile. The
current development profiles explicitly allow unencrypted named records; protected
custody is required by default and unavailable on unqualified NuttX profiles.
Device signing keys stay volatile
and non-exportable. No USB certificate or clock service runs after commissioning.
The existing Rust ingest process owns one TLS1.3 bootstrap listener, signs a
verified P-256 CSR with server-assigned names/usages, and joins old ingest workers
before publishing a replacement grant. No second daemon or device worker is added.

Replace the ingest JSON's `camera_tls` block with, for example:

```json
"bootstrap": {
  "listen": "0.0.0.0:8444",
  "directory": "/var/lib/nxrs/camera-authority",
  "site_id": "home", "camera_id": "camera", "gateway_id": "gateway"
}
```

Keep `allow_insecure_camera_http: false` and the other media settings. The parent
directory must already exist. Run `nxrs-camera-ingest INGEST_JSON --init-bootstrap`
once as the gateway user; it creates a private authority directory, stable keys,
token and `commission.bin`, refusing a nonempty directory. The token-authenticated
bootstrap peer supplies the camera IPv4 address, allowing DHCP changes; the
configured camera port and approved names stay fixed. Back up this directory
privately. Start the gateway normally with `--require-camera-tls`. Stop and join
any prior USB supervisor; the commissioning tool must be the sole serial owner.
Before the camera's first network-enabled boot run:

```sh
python3 tests/nuttx-std/stream/commission.py --port SERIAL_PORT \
  --commission /var/lib/nxrs/camera-authority/commission.bin --wifi-file WIFI_JSON
```

A wildcard bootstrap listener also answers bounded LAN UDP discovery on the same
port. Cameras send only the public certificate pin, then authenticate the returned
address with exact-pin TLS before sending any token/CSR or accepting time. Lookup
and bounded candidate handshakes share the original five-second request deadline;
the saved endpoint remains a fallback. Discovery adds no application thread or
dependency. It supports private IPv4 peers on the same LAN, not routed discovery.
Authenticated addresses are cached in RAM for time renewals; failed cached
connections trigger discovery again.
Static listener addresses retain their existing binding scope.

Existing `NXC1` commissioning records remain valid; no Wi-Fi or trust reset is
needed when upgrading. A newly created wildcard commission uses `0.0.0.0` as a
discovery-only hint. To upgrade an existing gateway, change only `bootstrap.listen`
to `0.0.0.0:PORT` and restart with the same authority directory. Preserve its keys,
token and commissioning record; do not rerun `--init-bootstrap`.

This bounded USB step supplies commissioning and Wi-Fi only once. Subsequent
boots use saved records and renew through the gateway. The startup profile routes
normal diagnostics/syslog to UART0, with flow control disabled; USB transmit can
otherwise block without a reader. Rust opens `/dev/ttyACM0` only for missing
commissioning/Wi-Fi input, restores its termios and closes it before networking.
The tool also resumes Wi-Fi-only input after an interrupted first setup.
Firmware erasure of the
reserved settings partition resets both records. Keep ROM recovery available.
With hardware flash encryption off, stored Wi-Fi/token data is readable from
flash. This change performs no eFuse or protection provisioning.

Pinned TLS proves the commissioned endpoint without requiring UTC. Its bounded
exchange returns a 30-second trusted-time lease; the existing TLS worker refreshes
it after 15 seconds while serving media/OTA. Media refresh runs between complete
multipart frames, then returns the queued handoff so capture can supply a fresh
image. This keeps crypto/network delay out of a partially sent JPEG without
relaxing the gateway's freshness limit. Requests have a 5-second total budget
and measured delivery uncertainty. Cloning a lease preserves its original expiry;
backward disjoint observations fail closed. Exact-peer mutual TLS still guards
media and updates. The gateway host's UTC must be trustworthy. The camera
requests fresh certificates and revocation data after 45 minutes, before the
one-hour grant expires. Renewal proves possession of the existing camera key
over the pinned bootstrap channel and retains the gateway key. Both sides
validate the refreshed grant and apply it to the active TLS transport. The
camera, detector, and gateway publisher keep running. Initial enrollment or
replacement of a camera key still retires the prior grant and its publisher.
Losing trusted time or reaching the grant deadline closes the authenticated
stream. Seamless renewal requires the updated camera and gateway together.

`gateway/tests/network_enrollment.py` tests the actual SDK camera and Rust gateway
with synthetic media: enrollment, large JPEGs with a bounded clock-refresh stall,
time beyond the first lease, restart, paced OTA
and joined cleanup. Host results do not qualify ESP32-S3 heap/stack, physical flash,
phone playback or power-loss recovery. Generated static systemd ingest units do
not yet configure this writable authority directory; use the explicit Rust
process until its deployment policy is supplied.

These builds do **not** enable hardware secure boot or flash encryption,
install the bootloader or advance a hardware monotonic counter.
Remaining physical flash-operation quiescence
and encrypted interruption qualification keep protected runtime admission closed
in [#34](https://github.com/yongkyuns/nxrs/issues/34).
No eFuse or debug/download setting is changed by these build commands.

The opt-in `esp32s3-camera-stream-protected-build` profile is **build-only
factory qualification**, not a production provisioning procedure. Its chain is
ESP32-S3 ROM → RSA-3072-signed MCUboot → EC P-256-signed application. The builder
requires separate `--rom-key` and `--rom-root` inputs, uses `espsecure` from
`esptool==4.8.1`, verifies against the expected public root and checks the padded
ROM signature fits the reserved boot region. `bootloader.signed.bin` is the ROM
artifact; `bootloader.json` describes build configuration, never device state.
Application packaging uses 32-byte trailer alignment and encrypted native OTA
partitions. Factory images require `mcuboot_image.py --confirm`.

Protected builds require both protections to exist before SDK initialization;
unprovisioned hardware halts instead of entering automatic provisioning. A pinned
SDK patch rejects eFuse programming and clears staged writes. The builder records
the patch hashes and rejects an ELF that retains the physical programmer.
Factory preparation refuses older builds without this guard. These are software
safeguards, not physical qualification or permission to flash the working camera.
Build commands never flash or provision a device. Production keys, encrypted factory flashing,
ROM rejection tests and recovery/debug policy need qualification before hardware
activation. Keep disposable CI roots off devices.

Protected builds preserve MCUboot's NOR contract: explicit sector erases,
aligned writes only to erased ciphertext, and read-back verification. They remove
the upstream sector rewrite on each encrypted metadata write. Both SDK adapters
read physically erased 16-byte AES blocks as logical `0xff`; programmed blocks
use hardware decryption. Writes verify actual decrypted bytes, including `0xff`,
so a dropped program cannot pass through erased-value normalization. NuttX keeps
its existing flash mutex and internal-stack worker context.
The NuttX application helper uses the same 32-byte trailer layout and reports
32-byte writes. Its MTD proxy block size is also 32 bytes, so writing one flag
cannot reprogram neighboring ciphertext; incompatible block sizes fail the SDK
build. This does not enable protected runtime boot control.

Offline integration also compiles the camera/TLS/detector/Wi-Fi startup path and
inherited watchdog with encrypted OTA and 32-byte MTD writes. Independently
verified 32-byte factory artifacts match the guarded loader's roots, fixture
class and 180-second budget. This is build/package evidence; encrypted camera
runtime remains unqualified.

The pre-activation software and bounded qualification milestone is complete.
Protected runtime admission and a shipping startup cohort remain deferred pending
separate configuration review and physical qualification. ROM enforcement,
encrypted torn-write/power-loss recovery, cache/AES timing, a comprehensive
DMA/MSPI fence and watchdog attribution on protected hardware remain unproved.
Hardware protections remain OFF; no permanent device setting has been changed.

Prepare those files offline from the protected boot build and a confirmed
factory application:

```sh
python3 tools/prepare-protected-factory.py \
  --platform esp32s3-camera-stream-protected-build --boot-build /path/to/boot-build \
  --application /path/to/factory.signed.bin --rom-root /path/to/rom-public.pem \
  --app-root /path/to/app-public.pem --flash-key /path/to/device-xts-key.bin \
  --output /path/to/new-factory-bundle
```

The operator supplies a 32-byte `XTS_AES_128_KEY` input that must match the
device's factory-provisioned key. The tool requires the matching guarded
write-once boot build, both public signature roots and a fresh confirmed trailer.
Espressif's SDK encrypts image bytes at their flash addresses, including padding
needed for direct execution. Unwritten trailer blocks and empty secondary/scratch
remain physically erased. The tool verifies the exact logical read-back before
publishing the complete bundle.
Only ciphertext and an offset/size/hash manifest are published. This neither
provisions keys/eFuses nor qualifies hardware protection or runtime recovery;
the encrypted-update gate remains closed.
