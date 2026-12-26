# Media recording

The `Storage` trait owns frame-record acceptance and flush semantics. Camera
supplies the frame schema; storage owns its errors and I/O policy. Ordinary
files and I/O continue to use `std::fs` and `std::io` directly.

## Choose the operation explicitly

| Operation | Public API | Availability |
| --- | --- | --- |
| Queued directory recording | `recording::FileRecorder::create_new(path, StorageLimits)` | Additive `recording` Cargo feature; requires Rust std, independently of a hardware profile. |
| Read one committed record | `recording::read_record(path, max_frame_bytes)` | Same `recording` feature. |
| Synchronous append/rollback record file | `recording::record_file(file, max_records, max_frame_bytes)` | Same `recording` feature; caller supplies an exclusively created, empty file. |

Both recording operations use ordinary Rust files and the selected calls have fixed signatures. Scripted acceptance and failure tests use a fixture in `tests/portable`.

Contract-only builds remain `no_std`. Directory recording has no default feature
and uses no OS whitelist. A consumer declares the software it needs normally:

```toml
[dependencies]
nxrs-media-recording = { path = "../../service/media-recording", features = ["recording"] }
```

Native qualification enables this feature alongside camera replay and UDP.
Services consume only the `Storage` contract. Core-only compatibility
providers remain test-local under `tests/nuttx/support`.

## Queued recording semantics

Append means bounded queue admission. The writer preallocates exactly
`queued_records + 1` payload buffers during construction: at most
`queued_records` waiting records plus one record owned by the writer. Append
reserves a queue credit and free owned buffer before copying the borrowed frame,
so saturation returns `Busy` without copying or allocating a payload. The
worker returns the queue credit on dequeue and the payload buffer only after
I/O completion or discard following a sticky failure.

`flush()` is a FIFO commit barrier. `Busy` asks the owner to retry later; success
confirms all prior accepted records committed. A worker failure remains sticky.
`finish()` closes submission, drains and joins and may block on filesystem I/O.
`Drop` closes submission without joining. Dropping without flush or finish does
not promise completion.

## Synchronous record-file semantics

Create a new private file with `std::fs::OpenOptions` and pass it to `recording::record_file`. The caller sets the permissions (0600 for the NuttX qualification). The recorder uses `Write::write_all`, `Seek`, `File::set_len` and
`File::sync_all` directly. The shared writer rolls back failed appends. Failed
truncation or repositioning poisons the sink; later append/flush calls perform
no further I/O. This operation remains separate from queued directory recording.
No production storage C bridge is needed.

## Verification

```sh
cargo test --locked -p nxrs-media-recording --features recording
cargo run --locked -p nxrs-media-recording --features recording --example native_record -- /tmp/new-recording
```

The software tests run independently of profiles.
They retain actual committed-byte checks, exclusive creation, queue credits,
preallocated-buffer reuse, commit failure, FIFO flush barriers, explicit finish
and nonblocking Drop while a worker is deliberately stalled. Host-injected
synchronous I/O tests retain EINTR, short writes, write-zero, rollback, quota,
sync retry and sticky-poison coverage.

Host tests do not establish physical flash reliability or NuttX execution.
The older target syscall fault suite exercises `tests/nuttx/support`; its
historical evidence is not qualification of the production Rust std writer.
