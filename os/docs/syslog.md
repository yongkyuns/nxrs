# System diagnostic byte stream

`nxrs-os` exposes the portable `os::syslog` interface. It publishes bounded
task-context diagnostic bytes and acquires one nonblocking reader of the native
system log. The NuttX provider uses the existing RAMLOG ring. It adds no Rust
queue, worker, polling loop, producer mutex or native logging implementation.
Normal logging format and level selection remain in the logging service.

## API and ownership

`sink() -> io::Result<Sink>` validates the selected native configuration and
writes `syslog: RAM log online\n` through the normal syslog dispatcher before
returning. The startup line deliberately initializes RAMLOG: its first real
write can clear all 4104 native bytes under a critical section. A zero-length
dispatcher call would skip the channel and would not initialize it. Earlier
native C diagnostics may have already initialized the ring. Each call to
`sink()` emits the startup line; copying the returned stateless `Sink` does not.

`Sink::write(&self, bytes)` accepts at most `MAX_WRITE_LEN` (256) bytes and calls
native `syslog_write` once. Oversized input returns `InvalidInput` before the
native call. Negative native errors retain their errno; a short write returns
`WriteZero`. Neither failure retries. The input is a byte span, not a C format
string, and embedded NUL or non-UTF-8 bytes are preserved. Raw publication does
not apply native printf formatting or severity filtering; the caller supplies
already formatted text and its level policy.

`open() -> io::Result<Reader>` opens the path supplied by the native
`CONFIG_SYSLOG_DEVPATH`. There is no duplicate Rust device-path profile field.
One atomic lease admits a single reader through this library; another open returns
`AlreadyExists`. Failed acquisition releases the lease. The owned `File` closes
before the lease becomes available again. Open during owner setup and retain
the reader across network disconnects and reconnects.

`Reader` implements `Read`. Each call performs at most one native read and
copies at most `MAX_READ_LEN` (96) bytes. An empty destination returns zero;
native empty-stream zero becomes `WouldBlock`, because it is temporary absence
of data rather than a terminal EOF. Other native errors, including `Interrupted`,
are returned without retries. The caller controls service cadence and may not
assume that repeatedly reading until empty has a bounded cost.

An unbound provider returns `Unsupported` from both factories. A bound NuttX
provider whose configuration violates its contract returns `InvalidInput`.
Callers must keep those outcomes distinct; invalid native routing is not a
reason to silently use another output path.

## Native configuration and framing

The admitted implementation is flat NuttX (single-core or SMP) with `RAMLOG`,
`RAMLOG_SYSLOG` and `RAMLOG_NONBLOCKING`, one static syslog channel, and exactly
4104 allocated RAMLOG bytes. The pinned driver header contains two `uint32_t`
fields, leaving a 4096-byte payload. Its uint32 head/tail counters use modulo
the payload size: a power-of-two payload preserves the mapping across counter
wrap. Configuring 4096 total bytes instead leaves 4088 payload bytes and does
not preserve that mapping. The native-driver fixture exercises both cases.

Admission rejects dynamic channel registration, channel control, an interrupt
buffer, and alternate console, file, stream, RPMSG, RTT, CDCACM, architecture
or scheduler-note destinations. Normal `/dev/console` remains independent.
Simply retaining the console channel with one channel slot would replace the
initial RAMLOG channel during native initialization. The profile and native
configuration checks enforce the routing, rather than adding runtime provider
inspection to applications or services.

The verified effective Kconfig determines admission and the RAMLOG device path during the build. Rust submits the bounded byte span directly through `libc::syslog_write` and converts native negative errno values into Rust I/O errors. Standard `File` and `Read` own the reader.

Each native `ramlog_addbuf` call copies its span under a native critical
section. After task initialization, NuttX's SMP critical section excludes
writers and readers on both cores; before that point only the boot CPU runs.
The host native-driver witness exercises concurrent readers and writers, and
the physical dual-core tracker replay exercised the bounded RAMLOG path under
BLE and WPA2 load. The RAM channel
disables syslog CRLF translation, so one accepted Rust span is one native ring
write. Native C `syslog()` can flush a long message in multiple pieces;
concurrent calls may interleave between pieces. Reads can begin or end inside
a message or UTF-8 sequence. This API exposes an opaque byte stream, not
complete records or lines.

RAMLOG overwrites unread bytes. The pinned reader silently advances a lagging
cursor and provides no exact dropped-byte count or discontinuity indication.
`FIONREAD` is clamped to retained capacity and cannot recover that information.
Successful writes mean channel acceptance, not durable delivery. Other native
clients can also clear the ring or change its rate limit. Consumers must report
native loss as unknown; they may separately count bytes they discard after
reading them. Do not fabricate zero loss or infer native record boundaries.
After a uint32 wrap, a newly opened native reader cannot reconstruct all prior
retained history from the wrapped head alone. Keeping one reader for its owner
lifetime avoids claiming that reopening is a recovery mechanism.

## Costs and qualification

The new Rust retained state is one atomic reader lease and one owned file
handle. `Sink` is a zero-sized copyable handle. Native RAMLOG owns its 4104-byte
static buffer and control structures. Opening allocates a native reader object
and may allocate descriptor/VFS state; closing removes and frees that object.
Those are setup and teardown costs, separate from steady reads and writes.

The native producer also traverses the list of open native readers when
notifying poll waiters. The adapter bounds its own reader count to one, but it
cannot prevent independent NSH/native clients from opening readers. Such
clients add native work. The read/write caps bound this library's copies; they do
not establish interrupt latency, whole-system lock freedom, formatter bounds,
or the costs of arbitrary other native producers. This is a normal task API,
not a panic, OOM, early-boot or ISR reporting contract.

The [provider test](../../tests/host/test_syslog_output.py) executes the
actual Rust provider with only `libc::syslog_write` replaced. The build-support
configuration tests exercise the native ring admission rules. The provider test
covers startup publication, exact binary bytes, length limits, short writes,
native errors, one-reader lifetime, failed open rollback, bounded reads and
temporary empty reads. It uses the existing
allocation probe around first/repeated Rust calls and error cases, with an
allocating positive control. Temporary ordinary files establish Rust adapter
behavior, not NuttX device semantics; native heap activity is not a Rust
allocator measurement.

The separate [native RAMLOG witness](../../tests/host/test_ramlog_buffer.py)
executes the pinned driver with fake OS edges to qualify wrap, overwrite,
allocation phases and mutual exclusion. Host critical-section emulation is
not target interrupt or scheduling evidence. The normal product build, native
ABI, full-image/static-memory comparison, target stack reservation and physical
latency remain separate qualification gates. The ESP32-S3 QEMU RAMLOG test
verified native and Rust logs over TLS, recovery after PPP loss, and rejection
of uploads with an incorrect collector pin using the direct libc call.
