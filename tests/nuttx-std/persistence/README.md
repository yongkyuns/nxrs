# Qualify settings recovery in NuttX

Can a failed flash write cause an existing setting to disappear or return
corrupted data? This test runs the production `settings::Store` API over the
native NuttX NVS driver. A two-sector NOR fixture injects failures at the MTD
boundary. Remounting recreates the NVS driver and retains the flash contents.

```sh
source target/qemu-tools/environment.sh
cargo nxrs build --manifest-path tests/nuttx-std/persistence/Cargo.toml \
  --target esp32s3_qemu_persistence \
  --target-c-source tests/nuttx-std/persistence/flash.c \
  --out target/persistence-qualification
python3 tests/nuttx-std/persistence/run.py target/persistence-qualification \
  --output target/persistence-qualification/results
```

The default profile exercises the byte-write MTD interface used by ESP32-S3
flash. Repeat the build with `--overlay tests/nuttx-std/persistence/block-write.overlay.toml`
to exercise the block-only interface. The three cases check interrupted writes
and short transfers during normal append and garbage collection, damaged
payload checksums (including `0xff`), and full storage followed by deletion
and reuse. The fixture tests all
observed mutating operations in the selected workloads, reopens after faults,
and checks that committed data is retained or can be explicitly repaired.

The 16-byte program, 4 KiB erase model passed 42 interrupted mutations per
interface, six block and four byte short reads, corrupt-payload repair after
collection and exhaustion/reuse of six 512-byte records. The matched block
fixture added eight linked flash bytes for the native NVS changes and used
the same static RAM. The matched two-core CoreS3 Motion Tracker product build
used 64 fewer linked flash bytes, the same static RAM, and 16 additional bytes
in the packaged binary.

The emulated NOR program operation clears bits and can stop partway through a
request. No physical flash, credentials, or real firmware slots are used.
Physical power-cut, retention and wear characteristics require board-specific
qualification.
