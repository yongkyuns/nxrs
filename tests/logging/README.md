# Cross-platform service logging

The IMU and GNSS services emit optional diagnostics through Rust `log` with its `probe` feature.
Qualification startup installs one logger before creating services. The IMU service's configuration
record is the same in the desktop, browser and NuttX tests. Tracker
measurements continue through the typed observation stream.

## Desktop

Call `logging::start_file(path, limit, level)` from host startup with a
writable path and byte limit. A worker drains up to 32 queued records to
the active file and keeps one rotated `.1` file. Call `FileLog::finish()` at
shutdown to drain pending records and obtain any writer error or the number
of dropped records. The file test calls the sensor services directly and
checks that both files contain the expected records.

```sh
cargo test --locked -p nxrs-log-qualification --test file
```

Linux and macOS CI also run the production headless tracker with one mock IMU.
The smoke test checks the same version 2 JSON telemetry as the headless NuttX
profile, including fresh samples, a single IMU, and a clean exit.

```sh
python tests/native/motion_tracker.py
```

## Browser

The browser test runs the Rust service as `wasm32-unknown-unknown` in a
dedicated worker. Open an Origin Private File System directory with
`openArchive`, then give the Wasm instance the `nxrs_logging.emit` import
shown in [worker.mjs](worker.mjs). The import copies each record into a
32-record queue. The worker writes and flushes the queue after Wasm returns.
`close()` finishes pending writes and reports drops or a storage error.
The origin owns the stored files, so clearing its site data removes them.

With Playwright and its Chromium browser installed, run the verifier below.
It reads both files from a fresh worker after a page reload.

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked --release --lib -p nxrs-log-qualification --target wasm32-unknown-unknown
node tests/logging/verify-web.mjs \
  target/wasm32-unknown-unknown/release/nxrs_log_qualification.wasm target/logging-web.json
```

## NuttX

The production CoreS3 Motion Tracker uses the native RAM syslog channel and its
existing communications owner. It does not start a separate archive task.
See the [product contract](../../app/motion-tracker/README.md#system-logs-through-telemetry),
[implementation record](../../docs/history/2026-11-29-formatting-failure-paths.md#production-ram-syslog-and-telemetry-follow-up)
and [complete-product measurements](ram-syslog-results.json).

Focused controls execute the actual HAL adapter and pinned native RAMLOG source
on the host, then exercise bounded publication and allocation through the
portable telemetry service:

```sh
python -m unittest discover -s tests/host -p test_syslog_output.py -v
python -m unittest discover -s tests/host -p test_ramlog_buffer.py -v
cargo test --locked -p nxrs-navigation-telemetry --features ble,collector-tls
```

These host controls do not establish native interrupt duration or physical
telemetry latency. The full-product build and device qualification are separate
gates recorded with the measurements.

The [settings failure follow-up](../../docs/history/2026-11-29-formatting-failure-paths.md#settings-save-and-qualification-follow-up)
checks the actual app policy and typed error with injected storage, including
first/repeated allocation windows and the original allocating expression as a
control. Its [complete-product results](startup-fault-results.json) keep native
flash operations and physical timing outside the host claim.

```sh
python -m unittest discover -s tests/host -p test_tracker_settings.py -v
```

The later [GNSS clock integration](../../docs/history/2026-11-29-formatting-failure-paths.md#integration-with-gnss-clock-control)
has a [separate product record](main-integration-results.json). It preserves the
RAM syslog route and typed clock cleanup while accounting for the added clock
configuration; its combined costs do not replace the matched settings result.

### Separate archive fixture

The headless QEMU qualification starts a separate archive task at boot. Rust
records enter NuttX `syslog` and are saved alongside native OS and driver
messages. The profile uses a volatile filesystem. [QEMU build and verifier](../nuttx-std/tracker-sim/README.md#route-system-logs-to-a-rotating-file)
