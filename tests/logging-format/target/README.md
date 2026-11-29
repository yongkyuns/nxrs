# ESP32-S3 target logging experiment

This isolated fixture compares logging implementations inside a real NuttX
firmware link. It uses the existing `esp32s3-qemu-mock` profile plus `profile.conf`,
the repository's normal `cargo nxrs build --size-optimized` frontend, and a
separate Cargo workspace. It does not change production logging.

All cases retain the same 8192-byte NuttX SYSLOG RAMLOG, NSH entry, `std` runtime,
panic policy, 16 KiB application stack, common capture helper, and size settings.
The `none` case emits no application logs. The current frontend default sets
`trace_only_backtrace=1` and `panic_immediate_abort=1`; these settings are identical
in every case. Its `std` runtime can already retain some Rust formatting code;
deltas are incremental linked
costs for this configured firmware, not the size of an otherwise absent formatter.

| Case | Record implementation | Records |
| --- | --- | ---: |
| `none` | Empty logging control | 0 |
| `text-scalar` | Actual `nxrs-log-router`, `log::info!`, native `syslog("%.*s")` sink | 2 |
| `defmt-scalar` | Typed `defmt`, bounded complete-frame sink | 2 |
| `text-rich` | Text path plus floats, derived `Debug`, dynamic string | 5 |
| `defmt-rich` | Compact path plus the same values | 5 |
| `native-note-rich` | Pinned native `sched_note_printf`, with equivalent C formats | 5 |

The text cases retain `[INFO logging-study] ` prefixes. The compact decoder
reports messages; severity and crate identity are available from this defmt
dictionary, not repeated as those textual prefix bytes. File, line and module
recovery require suitable Rust DWARF and are not qualified by these `debug=false`
builds. The native-note case also enables
an 8192-byte NOTERAM ring while retaining the common RAMLOG; its RAM delta is not
solely an encoding cost. Its 80-byte ABI witness precedes the captured native
records and is excluded from reported note payload bytes.

## Reproduce

Use the repository's prepared ESP32-S3 tool environment: host Cargo 1.100.0,
the pinned `esp-1.100.0.0` source Rust compiler, the pinned Xtensa C compiler,
the matching QEMU distribution, and a validated patched NuttX `std` SDK.
The exact versions and base revision are retained in each `provenance.txt`.
Set `NXRS_QEMU_TOOLS_DIR`, `NXRS_SHARED_NUTTX_STD_SYSROOT`, and optionally the
verified `NXRS_ESP_HAL_3RDPARTY_CACHE` plus its pinned revision as in the normal
repository build workflow. Keep outputs and Cargo artifacts in task-owned paths.

```sh
export RUSTUP_TOOLCHAIN=1.100.0
export CARGO_TARGET_DIR=/tmp/nxrs-logging-frontend
export NXRS_SHARED_CARGO_TARGET_DIR=/tmp/nxrs-logging-cargo
export CARGO_BUILD_JOBS=2
export NXRS_NUTTX_BUILD_JOBS=2

bash tests/logging-format/target/build.sh text-scalar /tmp/nxrs-logging-build
python3 tests/logging-format/target/collect.py \
  --build /tmp/nxrs-logging-build --case text-scalar \
  --output /tmp/nxrs-logging-evidence/text-scalar
python3 tests/logging-format/target/capture.py \
  --build /tmp/nxrs-logging-build --case text-scalar \
  --output /tmp/nxrs-logging-evidence/text-scalar
```

Run cases sequentially and freeze each before reusing the build directory.
`capture.py` uses the existing fresh-boot QEMU harness, checks NuttX identity,
successful command exit and completion markers, and verifies exact text bytes.
Decode compact captures with the pinned upstream decoder built by the sibling
`defmt-host` fixture, using the frozen **final NuttX ELF**, not an intermediate
Rust object. Decode native-note captures with `nuttx-notes/decode_target.py`.

The runner deliberately invalidates only this experiment package's cached
target link, retaining the std/dependency cache. During recovery from a failed
native receipt, the shared Cargo cache otherwise considered the Rust executable
fresh after native output was reset, and the frontend correctly rejected its
missing `.nxrs-link-cache/artifact.json`. A normal fresh build does not need this
extra clean; the experiment uses it conservatively so every case has a fresh
root link. The clean uses the generated custom Xtensa target JSON and the same
pinned compiler as the frontend.

`defmt.x` comes from pinned `defmt` 1.2.0 with one layout adaptation: its
nonallocated INFO section starts at VMA zero while its inner offset remains one,
keeping every dictionary ID nonzero. Pinned esptool 4.8.1 excludes address-zero
sections but otherwise includes nonallocated PROGBITS in boot images. The
upstream VMA-one script therefore produced an invalid address-one boot block;
QEMU caught this before the fixture ran. This adaptation keeps metadata in the
original decoder ELF and out of the normally generated flash image.
The runner passes
it to NuttX's **final native link** through `MAKEFLAGS`/`EXTRALINKCMDS`; applying
it only to Rust's intermediate link would not establish final dictionary IDs.
The compact-only build script retains defmt's default timestamp/panic definitions
through NXRS's earlier `ld -r --gc-sections` pass; otherwise the final script's
timestamp alias references a definition already discarded by that partial link.
Version/encoding symbols already use linker retention in upstream defmt. The
fixture does not change the frontend or merge dictionary sections prematurely.
All cases preserve symbol tables. `.defmt` must remain nonallocated in the final
ELF; the matching ELF and protocol version are needed for later decoding.

## Measurement scope

`collect.py` freezes the final ELF and images, linker/configuration evidence,
ABI report, tool/source provenance, symbol listing and allocated sections.
Linked flash excludes ELF debug and metadata sections and native address gaps;
resident RAM includes allocated IRAM, DRAM, BSS and noinit sections without
double-counting aliases. The `nuttx.bin` file still contains image headers and
alignment/address padding. Its length is reported separately, as is the padded
merged flash image. Runtime heap use and stack high-water are not measured.
The target std mutex lazily allocates its native mutex through `OnceBox` on the
first lock. That allocation, its allocator overhead, and transient formatting
stack are excluded from the static resident-RAM deltas. The host formatter's
zero allocations per record do not establish a heap-free target backend.

The compact adapter stages a complete frame in 256 static bytes under a task
mutex, then performs one raw `syslog_write`. Local overflow drops the full frame
and increments a counter checked by this fixture. No new thread or worker is
created. This qualifies one task-context producer with sufficient ring space.
It does not qualify interrupt or recursive logging, record-atomic RAMLOG
overwrite, or mixed native text and compact logs. Native text between compact
frames still needs an explicit multiplexing/telemetry framing contract.

The profile explicitly disables text transformations and clears startup logs
before the corpus. RAMLOG byte capture and host replay demonstrate transport
feasibility; the experiment does not implement a deployed telemetry transport.
The physical CoreS3 follow-up can reuse this isolated manifest with the existing
`m5stack-cores3-gnss` board profile and the same common overlay, then capture the
physical command output. No physical CoreS3 result is implied by QEMU evidence.
