# Optional Dropbear access to NSH

NXRS can select the native NuttX Apps Dropbear utility as an optional maintenance
service. SSH is default off. The [home-cam maintenance image](../app/home-cam/README.md#ssh-maintenance)
owns the optional native task through a small Rust lifecycle API. Dropbear
still owns the protocol, authentication and shell. The implementation and qualification plan is
[issue #327](https://github.com/yongkyuns/nxrs/issues/327).

The ESP32-S3 lab verified that a provisioned host key and password database
survive reboot on LittleFS, including login from a read-only mount. Broader
device acceptance remains open. The [qualification procedure](../tests/nuttx-std/ssh/README.md)
separates host, cross-build and device results.

## Ownership and supported scope

The SSH protocol, authentication and NSH/PTY adapter remain in the pinned
`external/nuttx-apps` dependency. NXRS owns optional configuration selection,
versioned preparation patches, fixture integration, provenance and qualification.
The authoritative patch list is
[`upstream/build-patches.json`](../upstream/build-patches.json); do not patch a
generated build tree by hand and present it as a reproducible integration.

The initial contract is a single IPv4 listener on an explicit address, TCP port
2222, one active transport and one session channel, and a password-authenticated
interactive NSH PTY. The listener is withdrawn while the active transport owns
the service and reopens only after cleanup. Readiness means `listening`, not
merely that task creation returned a PID.

The pinned kernel patches share terminal dimensions across the PTY master and
slave and honor `SO_REUSEADDR` when reopening the listener after a server-side
close. A competing listener still blocks the bind.

| Included | Deferred or disabled |
| --- | --- |
| Interactive NSH with `ssh -tt` | SSH `exec` requests and scripts using `ssh host command` |
| Native NuttX password database | Public-key authentication and authorized-key policy |
| Unique ECDSA P-256 native Dropbear host key | Automatic replacement of an existing identity |
| PTY input/output and explicit foreground-command SIGINT | Generic forced cleanup of arbitrary uncooperative Rust commands |
| Explicit local start/status/stop, or ownership by the camera maintenance image | NSH autostart and multiple administrative sessions |
| Bounded authentication, idle/retry and stop settings | SCP, SFTP, compression, forwarding, agent forwarding and NSH command pipelines |

The profile is a flat administrative environment. A password-protected NSH shell
does not establish user isolation, privilege separation or a filesystem sandbox.
Only trusted maintenance users should receive access. The current port does not
drop privileges. Product authorization, network exposure and physical maintenance
policy remain product decisions.

## Lifecycle

The native utility accepts:

```text
dropbear start
dropbear status
dropbear stop
```

No arguments alias foreground `start`. The foreground native invocation owns the
service until teardown. Status reports:

```text
dropbear: state=listening pid=123 result=0
```

The observable states are `stopped`, `starting`, `listening`, `session`, `stopping`
and `failed`. Stop reports success only after the daemon's session resources have
been reclaimed; its parent must still reap the native task. A stop requested by
the active SSH session/its builtin is rejected to avoid joining its own owner.
Use a separate local maintenance task or console.

The managed Rust SSH session starts the native task asynchronously. Call
`wait_ready` to wait up to ten seconds for positive listener readiness (or an
already active session). Explicit stop waits up to ten seconds for child exit.
Cancellation records the managed PID even before the child registers. Only
`waitpid` completion releases the Rust admission and clears that cancellation.
Timeout or a reap error retains the child for another stop attempt. Drop
requests cancellation and retains the PID for later reaping without waiting.

Home Cam starts the camera while SSH initializes on its native task. Before
releasing Wi-Fi or performing update maintenance, it requires confirmed child
retirement. A reaped child failure is reported as an optional SSH fault. If the
retirement deadline or reap fails, the app reports the failure and quarantines
its Wi-Fi owner for reset. There is no extra worker, queue or per-session heap buffer. The host
lifecycle test exercises delayed registration, cancellation, failed reap and
reopen. A matched ESP32-S3 Home Cam build with SSH and microphone bound
linked 1,988,965 bytes of flash (+1,984 bytes) and 185,684 bytes of static RAM
(+16 bytes). The signed image was 2,083,431 bytes. The builds used identical
effective native configuration and toolchain, with disposable signing keys.
Physical shell, radio and microphone timing remain separate qualification.

With this single-session policy, a client CHANNEL_CLOSE ends the entire transport,
including cancellation of a still-live NSH session. Orderly server-initiated
session closure reports the actual shell exit status. A transport is not reused
for a second shell after its first channel closes.

`NSH_DISABLEBG=y` stays enabled, and `NSH_DROPBEAR` stays off. Do not use shell
background syntax to start a Rust-managed service. For qualification,
`ssh_probe lab` retains the existing Wi-Fi station owner and uses a thin,
test-only `exec_builtin()`/`waitpid()` translation to create/reap the foreground
native utility in a separate task. Its local input remains available for status,
snapshots and stop. Production code does not depend on this fixture.

The fixture's maintenance input/output use separately owned, unbuffered
`std::fs::File` handles. They bypass Rust's global stdin buffer and standard-I/O
locks, preserving local control while a remote Rust command blocks on its PTY.
Wi-Fi setup completes before the native child starts, and Wi-Fi teardown begins
only after all native/control children are reaped. The fixture copies its initial
arguments before launching children and permits one remote Rust command at a
time, with fully consumed bounded input and complete newline output. Its build
requires the flat image's global pthread-key/destructor support and the prepared
Rust main-thread initialization fix. This bounds qualification to the specific serialized fixture;
arbitrary concurrent/restarted Rust applications using process-wide argument or
standard-I/O state remain outside that guarantee.

PTY cancellation sends the configured interrupt character to the foreground
command. The Rust interrupt witness explicitly handles SIGINT and returns from
normal task context; global `SIG_DEFAULT` is still disabled. NSH retains its
foreground child through interrupted waits. A command that ignores cancellation
can keep ownership live beyond the stop deadline. In that case stop fails,
resources remain owned, and local recovery is required. Timeout is never proof
that tasks, descriptors, buffers or stack storage are safe to free.

## Configuration and image accounting

The fixture reuses the existing `tests/profiles/esp32s3-wifi.toml` profile and normal build frontend.
It adds only normal `--kconfig-enable`, `--kconfig-disable` and
`--kconfig-set NAME=VALUE` selections. Scalar configuration is verified against
the effective NuttX configuration; a requested value that Kconfig changes or
cannot select is a build error.

The closure includes TCP, NSH/builtins, pthreads, child/parent and wait support,
PTYs and pipes, serial termios/interrupt support, NuttX password and base64 codecs,
hardware RNG devices, and software cryptodev with its software-AES prerequisite.
`ARCH_SETJMP_H=y` selects NuttX's matching Xtensa jump-buffer header and
`setjmp`/`longjmp` implementation for native session cleanup.
A backport of [ESP HAL PR #13](https://github.com/espressif/esp-hal-3rdparty/pull/13)
prefixes the Wi-Fi AES helpers on NuttX so they can coexist with software
cryptodev's AES implementation. The pinned dependency revision is retained.
The native service requires a flat build. ESP32-S3 also supports SMP using the
board's serialized RF entropy and PSRAM-safe libc atomics. Other targets
retain their single-core requirement. Kernel pipes remain enabled for PTYs and
session signaling, while `NSH_PIPELINE=n` disables shell pipeline syntax alongside
`NSH_DISABLEBG=y`.
SCP, compression, host-key generation and NSH Dropbear autostart are excluded.
The exact prepared algorithm header and effective configuration are retained
beside the image. Negotiated algorithm names are recorded only by real OpenSSH
device trials; source configuration is not negotiation evidence.

The enabled build verifier also checks the configured upstream revision, all
eight nested patch files, their declared order in Make and CMake, and all 16 affected
prepared source/header bytes against
[`dropbear-source-receipt.json`](../upstream/nuttx-apps/dropbear-source-receipt.json).
The host controls apply the complete sequence to checksum-verified upstream
sources. A historical zero-context patch that placed a cancellation hook inside
a comment is a negative control: the prepared-source check must reject it even
though the hook text exists and the image can link. The build retains
`ssh-dropbear-source-receipt.json`, whose hash is included in the image evidence.
These source checks establish which reviewed patch output is present; runtime
behavior still requires the stated device trials. The cross-build evidence also
records artifact byte sizes beside their hashes, so image costs stay associated
with the exact measured revision.

The SSH qualification verifier requires `FDCHECK=n` and checks
`NFILE_DESCRIPTORS_PER_BLOCK <= max(LIBC_OPEN_MAX, 16)` in the effective
configuration. At the retained NuttX revision,
[`limits.h`](https://github.com/apache/nuttx/blob/2b5c0de5e933281c209f954a63b99cf10c132346/include/limits.h)
defines that maximum as `OPEN_MAX`, and
[`select.h`](https://github.com/apache/nuttx/blob/2b5c0de5e933281c209f954a63b99cf10c132346/include/sys/select.h)
uses it as `FD_SETSIZE`.
The [descriptor allocator](https://github.com/apache/nuttx/blob/2b5c0de5e933281c209f954a63b99cf10c132346/fs/inode/fs_files.c)
bounds later table extensions by `OPEN_MAX`; this additional check bounds the
initial row as well. Encoded descriptors under `FDCHECK=y` require separate SSH
qualification. The verified values are retained in the image evidence.

The qualification recipe selects these explicit limits:

| Setting | Value |
| --- | --- |
| Listener | Explicit IPv4, port 2222; build-only default bind is loopback |
| Authentication deadline | 30 seconds |
| Authentication failures | 3 maximum attempts |
| Session idle deadline | 60 seconds |
| Deferred replies during rekey | 2 entries; the third is refused before allocation |
| Listen setup | 2 retries, maximum retry interval 2 seconds |
| Stop deadline | 10 seconds |
| Native server stack | 65,536 bytes |
| NSH session stack | 8,192 bytes |
| Qualification Rust command stack | 65,536 bytes, present in both matched images |

These are configured values, not measured minima or a total RAM estimate. Include
the native waiter, Rust/NSH child stacks, C/kernel heaps, allocator metadata, TCP
and packet buffers, PTYs, file descriptors and crypto allocations in accounting.
The Rust `GlobalAlloc` view alone is insufficient.

`build.sh --without-ssh` builds the same fixture and shared instrumentation without
the exclusive SSH/password/cryptodev selection. `check-build.py` rejects enabled
exclusive dependencies and retained server/password implementation symbols in
that image. This proves the scope of the effective-configuration/final-symbol
check. A clean build/cache audit must additionally demonstrate that an SSH-off
build did not fetch or compile the nested Dropbear dependency; a warm workspace
containing another build's source cannot establish that by directory existence.

## Upstream corrections at the retained pins

The integration retains Apps `3c772ea35b9245972e18999828f7b533e6fc57cc` and
Dropbear `54ef47adf8c99b422be6a8f694f2866e62f88b9e`. The complete nested series
includes three subsequent upstream corrections:

| Backport | Behavior and validation scope |
| --- | --- |
| [Deferred reply bound](https://github.com/mkj/dropbear/commit/d35cf53782040ab11ea38369244cdbe92fc85b9a) | Bounds replies queued during server-initiated rekey. The native threshold is one, retaining upstream's strict `>` check, so at most two entries are admitted. Initialization and draining reset the counter. |
| [ECDSA identifier comparison](https://github.com/mkj/dropbear/commit/cfedf9889222e44b2a31ecc14a289b7d0d86c563) | Replaces a fixed-length comparison with a terminated-string comparison. A direct helper witness reproduces the historical short-identifier over-read; the review did not establish that the ordinary native key-loader dispatcher admits that input. |
| [Channel packet bounds](https://github.com/mkj/dropbear/commit/59870ad43153fe8d4f1c96f5d5752116c94f31ff) | Clamps channel-open and confirmation packet limits to `[1, TRANS_MAX_PAYLOAD_LEN]`, preventing a peer's zero limit from stalling progress. |

The one-channel admission limit does not itself bound rejection replies during
rekey. Native sanitizer controls compile the actual prepared functions and
demonstrate the historical queue, parser and packet-limit failures when each
corresponding backport is omitted. Server-initiated rekey with repeated rejected
requests still needs a device trial; the harness's client-triggered rekey case
does not exercise that condition.

The effective-config verifier also requires `SIG_DEFAULT=n`, which excludes the
default SIGPIPE termination condition addressed by the later
[Apps SIGPIPE change](https://github.com/apache/nuttx-apps/commit/b75aab77d18e2eb5fc371351df844f6c0d3306a2).
The qualified build path uses Make. Both recipes apply the same reviewed patch
sequence with fatal failures, but CMake build qualification remains pending,
including review of the later [Apps CMake corrections](https://github.com/apache/nuttx-apps/commit/7691b5a6ae40d3e084b542a54ad813cb78155058).

## Entropy, crypto and provisioning

The native SSH admission path requires an admitted hardware entropy source and
successful nonblocking `/dev/random` reads. It must refuse unavailable/unsupported
entropy instead of substituting a clock seed or a weak PRNG. Reuse the existing
board entropy qualification in [issue #35](https://github.com/yongkyuns/nxrs/issues/35).
The ESP32-S3 lab procedure starts the Wi-Fi station before provisioning and SSH
startup, preserving the required radio lifetime. Hardware source/fault behavior
still needs device evidence.

The port uses `/dev/crypto` for configured operations, including HMAC-SHA256 and
ChaCha20/Poly1305. A selected software-crypto Kconfig symbol is not sufficient
proof that the device exists, initializes and supports the required requests.
Exercise startup and handshake with the real target device, plus unavailable
entropy/crypto controls, before admitting the product configuration.

Host keys use native Dropbear ECDSA P-256 format. Generate a unique key for each
device through a trusted process and record its public fingerprint independently.
`NETUTILS_DROPBEAR_GENERATE_HOSTKEY=n` selects provisioned identity. Missing,
unreadable or invalid identity must fail startup; an existing read-only key must
not cause generation or replacement.

The credential-safe lab procedure transfers the key and account secret through
a length-bounded, no-echo local-console frame. It creates configured parent
directories and calls native `passwd_adduser()`; password records use the pinned
NuttX PBKDF2-HMAC-SHA256 modular format. Merely initializing password support does
not create an account. The fixture refuses to provision over an existing key or
password database. It is for trusted, isolated bench use with the daemon stopped,
and is not a manufacturing transaction or a power-loss recovery design.

Use an actual mounted persistent filesystem for deployed identity and database
paths. Check permissions, storage errors, read-only operation and stability across
reboot. The optional TMPFS bring-up path is explicitly disposable: a successful
write or fingerprint match there does not prove persistence. If future products
enable on-device key generation, separately qualify entropy, writable persistent
storage, incomplete writes and restart behavior.

Do not pass SSH/Wi-Fi passwords in shell arguments or environment variables, bake
keys/accounts into firmware, or save raw secret-bearing console transcripts.
The harness reads private owned mode-0600 files outside the repository or uses a
terminal prompt. Its OpenSSH child gets the password only through a verified
no-echo controlling terminal. Public fingerprints and host-key records may be
retained as evidence.

## Persistent identity on ESP32-S3

A Freenove ESP32-S3 N16R8 lab build from `e5b0ab4a` used NuttX's native SPI
flash MTD and LittleFS on a 64 KiB partition. The fixture provisioned the
ECDSA host key and password database once, verified a pinned OpenSSH login
and Rust terminal I/O, then stopped and joined the server and Wi-Fi and
unmounted the volume. After a hardware reset, it mounted the same volume
read-only. A directory creation attempt failed, and OpenSSH accepted the
original pinned host key and password again without reprovisioning. The
second terminal and joined shutdown checks passed.

The [LittleFS procedure](../tests/nuttx-std/ssh/README.md#verify-persistence-on-esp32-s3)
records the configuration and commands. This run covers clean reboot and
read-only use on the stated board. Interrupted provisioning and the remaining
device cases are tracked in [issue #327](https://github.com/yongkyuns/nxrs/issues/327).

## Invalid credentials on ESP32-S3

With provisioned credentials on LittleFS, the Freenove ESP32-S3 refused
startup when the host key was missing, malformed, or a directory. It also
refused startup when the password database was missing, empty, or a
directory. Each rejected start exited, reported a native failure, and left
the SSH port unreachable. Missing paths stayed absent.

A nonempty malformed password record allowed the listener to start. NuttX
rejected login with the original password when it read that record. An
unknown username was also rejected with a valid database. Restoring both
original files restored login with the same pinned host key and password.

To reproduce on the disposable lab volume, stop the fixture before each
change, move the original file aside, and introduce one bad input at a time.
A short text file is a malformed host key. For the password database, use
an empty file or a line containing the test username followed by
`:invalid`. Check the local daemon status and whether the SSH port is open.
Restore the original file before starting the next case. Permission and
storage I/O errors still need separate device checks.

## Recovering after Wi-Fi loss

The SSH lab uses the Wi-Fi connectivity service to rejoin. When the station
loses its address, the local owner stops and reaps Dropbear. Once DHCP
restores the address, the owner starts a new listener with the existing
LittleFS host key and password database. Clients open a new SSH session
using the pinned host key. The fixture uses a reserved IPv4 address.

The [focused reconnect case](../tests/nuttx-std/ssh/README.md) exercises a
controlled station disconnect and rejoin. The earlier Freenove ESP32-S3
`ifdown wlan0` test verified same-boot recovery with a manual restart.
The harness also offers `--case wifi-outage` for a dedicated access point
that can be turned off independently. Physical access-point recovery
remains unqualified.

## Session deadlines on ESP32-S3

On the Freenove ESP32-S3, the listener returned about 29 seconds after the
local console confirmed a session waiting at the password prompt. The
authentication deadline was configured for 30 seconds. The
authenticated client exited about 61 seconds after its last terminal command
with a 60-second idle setting. Terminal input halfway through the first idle
interval extended the session. A fresh pinned login succeeded on the same
Dropbear process after the idle disconnect. The
[focused deadline cases](../tests/nuttx-std/ssh/README.md) reproduce these checks.

With the wrong-password limit set to three, the earlier image let OpenSSH
submit a fourth password. The corrected NuttX port closed the connection
after the third wrong password, before the 30-second authentication
deadline. A fresh pinned login succeeded on the same Dropbear process.
Use `--case auth-attempts` to repeat the check.

## Repeated SSH sessions on ESP32-S3

After five warm-up sessions, the Freenove ESP32-S3 served 100 pinned OpenSSH
sessions with a terminal command and clean logout. It rejected ten wrong
passwords interleaved across the run. All sessions used the same Dropbear
process in one boot. The listening snapshots both showed 10 tasks and 43
file descriptor rows. After active stop, restart and joined shutdown, the
stopped snapshot matched its baseline of 9 tasks and 39 descriptor rows.

Earlier runs with a listener status check before every login timed out on
the serial console after 65, 86 and 89 authenticated sessions. A run that
sampled status every tenth session passed. After the fixture began formatting
each serial response before writing and the host accepted extra carriage
returns on control replies, a fresh run passed all 100 sessions and ten
password rejections with a status check before every login. The task and
descriptor counts matched again. The source of the earlier timeouts remains
unconfirmed.

## Two-core WROOM maintenance image

The signed `esp32s3-camera-stream-ssh` image was tested on the WROOM with
video and PICO running. OpenSSH verified the existing host key, authenticated
with a password, ran shell commands during playback, and completed two rekeys.
Both orderly logout and an abrupt client disconnect let a new client log in.

With the same 750 ms PICO sampling setting and unbuffered TCP, one 20-second
viewer sample per case measured:

| SSH activity | Single-core FPS | Two-core FPS | Single-core p95 gap | Two-core p95 gap |
| --- | ---: | ---: | ---: | ---: |
| Listener idle | 13.93 | 14.67 | 209 ms | 156 ms |
| Active shell | 12.33 | 12.86 | 196 ms | 183 ms |

The longest two-core gap with an active shell was 844 ms. These short samples
measure decoded video through the gateway.

A follow-up on the physical WROOM used the shared buffered TCP settings.
The signed lab image passed three host-key-pinned interactive sessions and nine
rekeys, with fresh logins after both a clean logout and a forced disconnect.
During the ten-second SSH sample, the gateway received 153 timestamped frames
with zero source retirements or freshness rejections. Firmware `0.0.6` was
restored and the full flash matched its pre-test backup. The disposable
credentials were erased and the camera resumed streaming.
[Shared TCP profile change](https://github.com/yongkyuns/nxrs/pull/401)

The WROOM maintenance profile schedules the SSH transport and shell below
the camera TLS worker to prioritize video delivery during bulk terminal output.

## Qualification still required on hardware

The automated fixture is a starting point for this matrix. Preserve failures and
raw **public measurement** data, and record image/config/source/compiler hashes,
hardware identity, test commands and acceptance budgets before declaring a pass.

| Area | Required device evidence |
| --- | --- |
| Authentication storage | Permission and storage I/O errors while opening or reading the password database |
| Identity | Permission and storage I/O errors while opening or reading the host key |
| Terminal/application behavior | NSH, partial input, resize, Ctrl-C, Rust stdin/stdout/stderr, ordinary threads, success/failure return, return to the owning shell and continuing local workload |
| Admission | One transport and one channel, bounded incomplete handshakes and second requests, unavailable address/address-in-use, bounded listen retries |
| Recovery | Abrupt client death, sustained output/backpressure, rekey, physical access-point loss/recovery, idle and active stop, restart without reboot |
| Negative controls | Deliberately failed login, missing output, changed identity, injected task/FD leak and incomplete shutdown must be detected; host controls do not replace device injection |
| Resource cost | Matched baseline, dependencies selected but not running, listening, authenticated shell, handshake/rekey/failure peaks, post-disconnect and post-stop |
| Coexistence | Independent firmware progress during authentication/output/rekey plus product-workload latency, missed deadlines, buffer pressure and recovery |

Use `/proc/meminfo`, task status/stack coloration, descriptor/TCP/PTY observations
and linker maps. Separate flash, IRAM, DRAM and PSRAM placement. Record configured
and observed stack usage, total C/kernel heap behavior and peak allocations.
Set board/product-specific budgets before interpreting measurements; no general
“SSH uses X KiB” claim follows from the configured server stack.

The harness saves a new trial directory with machine-readable results, verified
public identity, negotiated algorithms and explicit procfs measurements. Its
task/FD stability check compares the same state after warm-up; shared-group FD
rows are not a deduplicated system count. Missing observations fail their check.
The overall result retains pending gates even when the scripted cases pass.
This distinction keeps software readiness separate from completing issue #327.
