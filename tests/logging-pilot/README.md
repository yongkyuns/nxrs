# Motion Tracker compact logging pilot

This is an opt-in product pilot following the feasibility study in
[PR #508](https://github.com/yongkyuns/nxrs/pull/508). It uses the full Motion
Tracker image, its existing diagnostics and communications owner, a bounded
whole-record store, and an explicit collector log envelope.

The measured product retains float formatting for navigation JSON and display
text. A small synthetic logging fixture's flash savings therefore do not predict
this image's savings. The pilot measures the complete tradeoff, including the
encoder, queue, synchronization, framing and delivery state.

## Implementation

- `service/logging`: typed facade selection, 1,024-byte record store, 256-byte
  staging and bounded destructive drain. Ordinary tasks serialize on a std
  mutex; the existing consumer uses `try_lock`.
- `service/telemetry`: optional `logs` envelope and additive collector methods.
  Summary and log frames share the existing publication state. A due summary
  takes the next idle turn; logs spend at most one allowance per summary interval.
- `app/motion-tracker`: additive `compact-logs` format selection and a small
  output-selection module. The communications owner drains the store. There is
  no additional worker or producer-side transport I/O.
- Owning HAL types: optional typed `defmt::Format` implementations. Opaque
  standard-library errors use explicit display adapters, preserving their
  diagnostics and formatting cost.
- `tools/log-decode`: host-only final-ELF identity verification and decoding of
  the actual JSONL collector envelopes.

The ordinary text path remains the default. Native C syslog has its own channel;
this pilot carries migrated Rust diagnostics through a portable, task-context
syslog-style store. It does not mix arbitrary native text with defmt bytes or
claim that RAMLOG's byte ring preserves complete records.

The service contracts and resource ownership are documented in
[logging](../../service/logging/README.md),
[telemetry](../../service/telemetry/README.md), and
[the architecture reference](../../docs/architecture.md).

## Reproduce the product pair

Use the repository's supported pinned Xtensa/NuttX tool environment and normal
source/SDK preparation. Keep the same profile, compiler, std patch receipt,
features other than the logging format, Kconfig and optimization settings for
the comparison. The actual CoreS3 profile preserves the tracker package's
`opt-level=2`, the workspace size policy, trace-only backtraces and the profile's
existing panic behavior.

```sh
bash tests/logging-pilot/build.sh text m5stack-cores3-stamp-catm /tmp/tracker-text
bash tests/logging-pilot/build.sh compact m5stack-cores3-stamp-catm /tmp/tracker-compact
```

The helper explicitly sets `DEFMT_LOG=info`, matching the text installation's
INFO-through-ERROR policy. It selects the actual application, not a substitute
logging workload. Its two compact passes use the same normal frontend and
validated SDK. The first pass establishes final dictionary IDs; the second embeds
their canonical digest. Verification must succeed before `log-dictionary.sha256`
is written. A failed build removes the previous marker. Extra dry-run/output/app/
profile overrides are rejected so a stale ELF cannot qualify a different request.

Freeze a completed build before another frontend invocation, then verify its
packaged payload using the same pinned `esptool` and Xtensa binary tools:

```sh
python3 tests/logging-pilot/collect.py --build /tmp/tracker-compact \
  --output /tmp/tracker-evidence --case full-product-compact
python3 tests/logging-pilot/verify_image.py --elf /tmp/tracker-compact/nuttx/nuttx \
  --image /tmp/tracker-compact/nuttx/nuttx.bin \
  --output /tmp/tracker-evidence/image-verification.json
```

The final native link includes `defmt.x`; applying it only to the intermediate
Rust object would not establish final IDs. The generic frontend retains defmt's
upstream timestamp/panic defaults through the earlier relocatable link. The
dictionary and identity sections use VMA zero and INFO flags. The inner defmt
offset remains one, preserving nonzero IDs while excluding metadata from the
pinned ESP image packager. The linker script derives from defmt 1.2 under the
[retained MIT license](LICENSE-defmt-MIT).

## Host decoder

```sh
cargo build --locked -p nxrs-log-decode
cargo run --locked -p nxrs-log-decode -- verify /tmp/tracker-compact/nuttx/nuttx
cargo run --locked -p nxrs-log-decode -- /tmp/tracker-compact/nuttx/nuttx collector.jsonl
```

The `identity ELF` subcommand computes a provisional dictionary digest.
`verify ELF` additionally requires the embedded digest to match. Decoding first
verifies the ELF, then checks each envelope's identity before interpreting any
record. Summary lines pass through, while log batches print severity, messages
and cumulative loss counts. Record lengths must cover the bounded payload.

The decoder uses upstream `rzcobs` and `defmt-decoder` implementations. It checks
the defmt payload's consumed length through canonical re-encoding: the upstream
stream decoder alone ignores trailing decoded bytes. This preserves legitimate
rzCOBS zero padding while rejecting hidden trailing payload, multiple packets
inside a claimed record, malformed frames and truncated input.

The identity hashes the canonical dictionary sections and symbols, including
addresses/IDs, bitflags data, timestamp formats, encoding and wire version.
It excludes the embedded digest and unrelated executable addresses. Two builds
with identical dictionaries can share decoding identity; retain the full ELF
and image SHA-256 hashes to distinguish complete firmware builds. The identity
is not a boot/session identifier or an acknowledgment protocol.

## Host behavior and failure controls

```sh
cargo test --locked -p nxrs-log-router --no-default-features
cargo test --locked -p nxrs-telemetry-service
cargo test --locked -p nxrs-log-decode
python3 tests/logging-pilot/host.py --out /tmp/logging-host-evidence
cargo check --locked -p nxrs-motion-tracker -p nxrs-logging-pilot-producer
DEFMT_LOG=info \
RUSTFLAGS="-C relocation-model=static -C link-arg=-no-pie -C link-arg=-T$(pwd)/tests/logging-pilot/host-defmt.x" \
cargo test --locked --target x86_64-unknown-linux-gnu \
  -p nxrs-log-router --features compact
DEFMT_LOG=info \
RUSTFLAGS="-C relocation-model=static -C link-arg=-no-pie -C link-arg=-T$(pwd)/tests/logging-pilot/host-defmt.x" \
cargo test --locked --target x86_64-unknown-linux-gnu \
  -p nxrs-telemetry-service --features logs
python3 tools/check-architecture.py
python3 -m unittest discover -s tests/host -p test_architecture.py
```

Use an explicit host target: otherwise global `-no-pie` flags can reach Cargo's
proc-macro shared-library links. Host defmt metadata uses fixed IDs, so PIE/ASLR
must not shift the runtime addresses. These flags belong to the host witness,
not the Xtensa firmware build.

The producer binary and its compact dependencies require the fixture's explicit
`compact` feature, which `host.py` selects. Merely selecting the fixture beside
a default app therefore does not switch the shared logging backend. The narrow
two-package default check above covers that composition; it failed before the
fixture gate and passes afterward. No production or lockfile change was needed.

The envelope runner builds two distinct dictionaries with their embedded identities,
checks the exact seven-message output from each, and rejects either capture with
the other valid ELF. Its 40-command qualification also covers missing/provisional
identity, malformed/truncated envelopes, payload bounds, bad rzCOBS, merged
records, trailing decoded data, excess padding and loss-only frames. A rejected
batch produces no partially decoded messages.

The backend witness uses the real global logger and upstream decoder. It checks
the typed corpus, explicit opaque-error adapters, INFO filtering, no-reader
overflow, oversize rejection, queue wraparound, saturation, nonblocking consumer
contention, reentrant-acquire rejection and four concurrent producers. Every
attempt is either decoded as a complete unique record or counted as a drop.
Allocation windows exclude initialization, decoding and thread creation.

The collector witness uses real batches and controlled nonblocking streams. It
checks a single write/flush per turn, partial writes, WouldBlock/Interrupted,
flush retention, timeout, write-zero, idempotent stream retirement, producer and
transport loss accounting, loss-only frames and due-summary priority. Existing
summary-only public contract tests still run unchanged.

## Completed checks and remaining gate

| Check | Result |
| --- | --- |
| Full CoreS3 product pair | Both normal builds pass all 135 listed ABI checks; exact payload preservation and windowed-stack guard pass |
| Actual Motion Tracker library tests | 20 default and 20 compact pass |
| Compact backend | Seven unit tests plus real decoder/overflow/concurrency/allocation witness pass; default two unit tests pass |
| Collector contracts | 28 default and 32 compact tests pass; earlier terminal results retained, raw logs not archived |
| Exact-ELF host envelope runner | All 40 command expectations, including 21 rejection controls, pass |
| Decoder regression tests | Four pass |
| Default app plus producer package | Mixed package check passes with the fixture inactive; the full 40-command host runner passes again with it explicitly enabled |
| Architecture | 95 production packages and 41 audit tests pass |
| QEMU upload product build | Two normal passes, exact dictionary, 135 ABI checks, payload preservation and stack guard pass |
| Target TLS/PPP runtime | **Not run: blocked before QEMU launch by the execution sandbox** |

The runtime fixture tried to create its ordinary local Unix-domain listener and
received `EPERM`. The supported permission request was automatically rejected
because the execution policy sets `sandbox_approval: false`. No escalated
command ran. The failure and approval reason are retained in the raw evidence;
neither is represented as firmware execution or a passing telemetry test.

The remaining gate is the following actual-product run in an environment that
permits its local sockets. Successful TLS reconnect, PPP recovery, on-target
sensor progress and capture replay remain unqualified until that run completes.
The feature stays opt-in and the change remains a draft.

## Target telemetry witness

Build the repository's patched tracker QEMU, then build the actual product with
the established UART device fixture:

```sh
bash tests/logging-pilot/build.sh compact esp32s3-qemu-tracker-upload /tmp/tracker-log-upload \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c
python3 tests/logging-pilot/upload.py /tmp/tracker-log-upload/nuttx/nuttx.merged.bin \
  --elf /tmp/tracker-log-upload/nuttx/nuttx --decoder target/debug/nxrs-log-decode \
  --qemu target/tracker-qemu/qemu-system-xtensa --qemu-data target/tracker-qemu \
  --network-qemu target/tracker-qemu/qemu-system-xtensa --wall-clock \
  --capture /tmp/tracker-log-upload/collector.jsonl --log /tmp/tracker-log-upload/console.log
```

The explicit compact collector validates both message kinds over authenticated
TLS 1.3. It closes the first connection after logs and a usable summary, then
forces a PPP disconnect after recovery. It checks actual modem termination and
redial, nonempty log batches on all three connections, advancing USB sensor
reports through the recovery interval, and summary cadence. That interval runs
from the host terminate request to a later TLS summary; PPP acknowledgment and
redial are checked separately, so it is not an isolated measurement of the
acknowledged-down interval. It decodes the captured records with
the final image's exact dictionary. The host failure controls provide the finer
partial-write, no-consumer and malformed-frame cases.

## Matched product result

The baseline is clean `main` at `f29e535794dc5f33520c63208b56f2c2e064a133`.
The candidate is the production source recorded in the final evidence manifest.
Both builds use `m5stack-cores3-stamp-catm`, the pinned toolchain and the same
native configuration and std patch receipt. INFO, WARN and ERROR remain enabled;
no diagnostics were removed to improve the measurement.

| Quantity | Default text | Compact pilot | Change |
| --- | ---: | ---: | ---: |
| Loaded code and initialized data | 893,964 B | 894,231 B | +267 B |
| Static resident RAM | 160,140 B | 161,468 B | +1,328 B |
| Packaged `nuttx.bin` | 1,006,600 B | 1,005,520 B | −1,080 B |
| Target `Reports` object | 560 B | 1,240 B | +680 B |
| Linked `communications::serve` entry reservation | 7,040 B | 10,192 B | +3,152 B |
| Communications task stack reservation | 23 KiB | 23 KiB | unchanged |

Loaded flash is nearly neutral: this full product does **not** demonstrate a
flash saving. The smaller image file reflects packaging and alignment. All 44
identified floating-point formatter/helper symbols remain with identical sizes
because other product paths still format numbers. The gain is typed diagnostic
records retained locally and delivered through the existing telemetry owner.

The static RAM increase is exactly the 1,320-byte logger state and eight-byte TLS
key state. Runtime initialization also requests 48 heap bytes once for the mutex
and 12 bytes per initialized logging task for OS-backed TLS, before allocator
rounding. The `Reports` and entry-reservation rows describe additional use inside
an existing task stack; they must not be added to static RAM or treated as peak
call-chain stack measurements. No physical stack watermark was measured.

The final dictionary identity is
`f659af3c24ef87307841c6efbe5b6a897c8c884ad7d04ef1a45be85e638829e1`.
The full ELF SHA-256 values are:

- Default: `62b11f87cb0dabf05f871032240ba4dd8e8c9d51ee23e67f30ce419611496d79`.
- Compact: `1bdf860d4f24c6a9cfaa7c8407aea609062814070e06f87a0e5d333bb8abfb27`.

All allocated ELF payload bytes are preserved exactly in each packaged image,
including the ESP flash records after the ROM checksum. The final dictionary
and identity sections are nonallocated and outside every load segment; all 23
application event templates are absent from the loaded image. Both final
CoreS3 images pass the existing Xtensa windowed-stack guard.

## Evidence boundaries

Whole-product measurements, exact artifact/configuration hashes and completed
test results are recorded in [results.json](results.json). Raw ELF/image/maps,
normal build receipts, captures and test logs accompany the evidence archive.
Loaded flash, packaged image bytes, static RAM, runtime allocation requests and
stack reservation are separate quantities. A smaller padded image is not proof
of fewer loaded code/data bytes.

The measured base is explicit. While the pilot was being qualified, `main`
advanced to `d8d81574ef25584b7a0ca385744e0f7dabdab49d` with the NuttX clock
adjustment in PR #498. That change edits no pilot file, but changes native build
inputs. A clean merge is not qualification of that combined runtime; repeat the
target checks on the integrated revision before adoption.

The CoreS3 product build does not establish physical
CoreS3 timing, interrupt safety, probe-rs/RTT behavior, radio airtime, allocator
rounding or a measured worst-case stack/heap watermark. Even a successful future
QEMU run would not substitute for those physical measurements. No physical board or
debug probe was attached for this pilot. The format remains opt-in while those
adoption decisions are evaluated against the measured product tradeoff.
