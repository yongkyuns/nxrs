# Rust APIs and I/O

Much of firmware looks like ordinary applications: wait for work, move data, write a record, or open a connection. Start with Rust’s standard APIs for those operations. A target still has to supply the relevant OS resources and fit the application’s timing and memory budgets.

The recipes below run on your computer from the NXRS checkout. [Building for NuttX](firmware.md) takes the same APIs through a target build.

## Choose the interface for the operation

| Operation | Rust interface | Configuration to consider |
| --- | --- | --- |
| Worker execution | `std::thread`, `JoinHandle` | Stack allocation and NuttX scheduling |
| Message delivery | `std::sync::mpsc` | Queue capacity, backpressure, and shutdown |
| Shared state | `Mutex`, `Condvar`, atomics | Ownership and lock ordering |
| Time and deadlines | `Instant`, `Duration` | Clock resolution and timeout handling |
| Files and byte streams | `std::fs`, `std::io` | Mounted filesystem or registered device |
| IP communication | `std::net` | Network interface, addresses, and socket support |
| Owned data | `Vec`, `String`, `Box`, collections | Capacity and allocation budget |

API availability follows the selected target and NuttX configuration. The [Rust integration reference](../../docs/nuttx-std.md) lists the integration details and tests. Rust's [standard-library documentation](https://doc.rust-lang.org/std/) describes the APIs themselves. Compare their linked, live-memory and failure costs in [Rust std costs on NuttX](../../docs/rust-std-overhead.md).

## Threads and events

Use `thread::Builder` when you need a name or explicit stack allocation. Keep the returned handle and join the worker during shutdown. Use a bounded channel when queued work needs a fixed capacity.

[Services and concurrency](services.md) contains a complete, small example. The existing `std-demo` recipes also cover full and disconnected queues, ownership transfer, condition-variable waits, and deadline-based timeouts:

```sh
cargo run --locked -p nxrs-std-demo -- --case channels
cargo run --locked -p nxrs-std-demo -- --case synchronization
cargo run --locked -p nxrs-std-demo -- --case deadlines
```

Each invocation reports `STD_DEMO case=<name> status=pass` and ends with `STD_DEMO PASS cases=1`. The [recipe source](../../app/std-demo/src/concurrency.rs) shows the assertions and cleanup behind the result.

The entry-task stack configured in firmware metadata and a worker's `thread::Builder::stack_size` are separate allocations. Keep both in the memory budget. A thread name helps diagnostics; `std::thread` itself does not provide a portable priority-setting API. Target scheduling support belongs below reusable behavior, and its effect needs target measurements.

### Deadlines and waiting

Use `Instant` for elapsed time and deadlines. A timed receive waits for either work or its timeout; it does not guarantee that the thread will be scheduled at the exact expiry instant. On wakeup, compare the current time with the original deadline. Repeatedly restarting a full relative timeout can otherwise extend a request indefinitely.

Use condition variables with a predicate checked under the same mutex. Decide how poisoned locks, disconnected channels and worker panics reach the owner. The synchronization and deadline recipes demonstrate these Rust mechanisms; the [event communication reference](../../docs/concurrency-event-communication.md) discusses complete owner loops.

## Memory and collections

Use fixed arrays for fixed-size data and preallocate collections when you know the bound. Include retained buffers and payload allocations in the memory budget.

```sh
cargo run --locked -p nxrs-std-demo -- --case fixed
cargo run --locked -p nxrs-std-demo -- --case vec
cargo run --locked -p nxrs-std-demo -- --case maps
```

[Performance and memory](performance.md) describes image size, thread stacks, heap use, and communication measurements.

`Vec::with_capacity` reserves space. Check the length before inserting to enforce a limit. If you queue `Vec<u8>` values, bound both the message count and the bytes per message.

Use an owned value when work crosses a thread boundary. For a large payload, decide whether to move an existing allocation or use a bounded, reusable buffer pool. Small copied messages often need no additional abstraction. The `ownership` and `queues` recipes provide further exercises:

```sh
cargo run --locked -p nxrs-std-demo -- --case ownership
cargo run --locked -p nxrs-std-demo -- --case queues
```

## Files and networking

Use ordinary Rust file and socket operations for the data path. Peripheral configuration and radio control can require additional interfaces: opening a serial byte stream and configuring its baud rate are separate operations, as are sending an IP packet and joining a Wi-Fi network.

See [Networking and storage](standard-library.md#networking-and-storage) for application structure and [Drivers and HALs](hardware.md) for peripheral access.

`Read::read` and `Write::write` may transfer fewer bytes than requested. Select a framing and retry policy, use the appropriate complete-transfer helper when needed, and retain the underlying error. A successful socket send and a successful file write provide different guarantees; neither should be renamed as an application-level acknowledgement without implementing that protocol.

## Using third-party crates

Check the crate's target support and dependencies. Portable Rust algorithms often need little target-specific work. Crates that use native libraries, OS-specific syscalls, large thread pools, or background services require corresponding integration and resource planning.

Assess a dependency in this order:

1. Read its selected Cargo features and transitive dependencies. Enable the functionality the application needs.
2. Identify OS assumptions: processes, signals, dynamic loading, native libraries, filesystem paths, entropy sources or background threads.
3. Exercise its portable logic and failure cases on the host with the same feature set.
4. Build through the selected NXRS target profile and check required OS resources and native ABI support.
5. Run the relevant workload on the target, including memory use, timeouts and shutdown.

Keep dependencies in Cargo manifests. `std` provides a common API; the selected profile determines the OS services and resources available to the application. The [Rust std integration](../../docs/nuttx-std.md) and [upstream patchsets](../../docs/upstream-patchsets.md) references describe the maintained target work and known boundaries.

## Decide when another interface helps

Stay with a standard API when its contract matches the operation. Use a capability when acquisition, hardware control, delivery or lifecycle needs a stronger subsystem contract. Keep a pure parser, transformation or data structure independent of either.

Continue with [Choose an interface](overview.md#interfaces-and-apis), [Services and concurrency](services.md), or [Networking and storage](standard-library.md#networking-and-storage), depending on the next operation in your application. The [Rust API reference](../api.md) covers NXRS capability, messaging, service, and chip-driver APIs alongside this use of `std`.

<span id="networking-and-storage-networking-and-storage"></span>

## Networking and storage


A logger needs to keep sampling when a file write or socket call is slow. Choose the file or socket API first, then decide which part of the application may wait and how much data it may buffer. The examples below let you try both I/O paths on your computer.

Run the host commands from the NXRS checkout. On NuttX, select a profile with the required drivers and OS facilities, then configure the interface or mount the filesystem before starting application I/O.

See the [Rust API reference](../api.md) for `media_recording::recording` and the related service contracts.

For diagnostic logs and typed records that share a transport, see [Logging and telemetry](logging-telemetry.md).

<span id="networking-and-storage-networking"></span>

### Networking

Use `std::net` for supported TCP and UDP data paths. Configure the network interface, addressing, and any radio connection before starting application traffic. Wi-Fi or Bluetooth control belongs to the relevant capability implementation rather than the socket code.

A connection-handling component can own its socket, receive commands through a bounded inbox, and report state changes to the application. Define timeouts, retry limits, and shutdown behavior alongside the protocol. Bound pending messages so a disconnected peer does not accumulate unlimited work.

Protocol choice remains with the application. A destination can receive dedicated commands or records. Broadcast and remote acknowledgement are separate protocol choices, not consequences of using Rust channels or sockets.

<span id="networking-and-storage-run-the-udp-qualification"></span>

#### Run the UDP qualification

The loopback fixture uses `std::net::UdpSocket` directly. It checks datagram
contents, timeout and nonblocking behavior, and release of the bound port.

```sh
cargo run --locked -p nxrs-std-udp -- pass
```

The command succeeds when it prints `NXRS_UDP_REPORT` and exits with status 0. The report records the loopback checks. Run the [target qualification](../../tests/nuttx-std/udp/README.md) to exercise sockets inside NuttX.

<span id="networking-and-storage-decide-what-success-means"></span>

#### Decide what success means

| Boundary | What success means | What you add if the product needs more |
| --- | --- | --- |
| Command queued to a network worker | Local admission into the bounded inbox | Completion reply and request deadline |
| UDP packet submitted | Local socket acceptance | Sequence IDs, acknowledgements and retry/deduplication policy |
| Bytes written to a TCP stream | Acceptance by the stream's write operation | Message framing and application-level response |
| Peer reports an operation complete | The meaning defined by your protocol | Durable-state or exactly-once guarantees, if required and implemented |

<span id="networking-and-storage-optional-remote-shell"></span>

#### Optional remote shell

Use the ESP32-S3 Wi-Fi lab fixture to open an interactive NuttX Shell (NSH)
over SSH and run a Rust command through it. SSH is off by default. The fixture
builds a flat, single-core NuttX image. Dropbear binds to an explicit IPv4
address on port 2222 and serves one password-authenticated terminal at a time.

<span id="networking-and-storage-build-and-run-the-example"></span>

##### Build and run the example

Follow the [NuttX tool setup](firmware.md), then build the fixture from the
repository root. Replace the example IP with a DHCP reservation for your board
on the same lab network as the host.

```sh
bash tests/nuttx-std/ssh/build.sh --out target/dropbear-ssh --bind 192.168.50.42
```

Use the [board flashing and credential setup](../../tests/nuttx-std/ssh/README.md)
to flash the image and prepare a native Dropbear host key, a verified
`known_hosts` entry, and disposable SSH and WPA2 password files. The host needs
OpenSSH, `dropbearkey`, and Python with `pyserial`. Close other serial clients
before the harness opens the board's local maintenance console.

Run the terminal case from the host. Set `SSH_TEST_SECRETS` to the private
directory from credential setup and substitute your serial port, SSID, IP
address, and verified fingerprint.

```sh
python3 tests/nuttx-std/ssh/run.py \
  --serial-port /dev/ttyACM0 --ssid nxrs-lab \
  --wifi-password-file "$SSH_TEST_SECRETS/wifi-password" \
  --host 192.168.50.42 --user nxrs_test \
  --password-file "$SSH_TEST_SECRETS/ssh-password" \
  --provision-key "$SSH_TEST_SECRETS/dropbear_ecdsa_host_key" \
  --known-hosts "$SSH_TEST_SECRETS/known_hosts" \
  --expected-fingerprint 'SHA256:REPLACE_WITH_VERIFIED_FINGERPRINT' \
  --build-evidence target/dropbear-ssh/ssh-build-evidence.json \
  --tmpfs --case pty
```

The harness connects Wi-Fi, provisions the empty lab filesystem over the local
console, starts Dropbear, checks a real OpenSSH terminal, and shuts down the
server and Wi-Fi. Look for `pty_rust_stdio_threads_resize_interrupt_rekey_channel_limits: passed`
and `complete_local_shutdown: passed`. The `--tmpfs` run uses disposable
credentials and does not test persistence across reboot.

<span id="networking-and-storage-open-the-terminal-yourself"></span>

##### Open the terminal yourself

With an already provisioned server reporting `state=listening` and the local
owner still running, connect from another terminal. The automated case above
stops the server when it finishes.

```sh
ssh -tt -p 2222 -o StrictHostKeyChecking=yes \
  -o UserKnownHostsFile="$SSH_TEST_SECRETS/known_hosts" nxrs_test@192.168.50.42
```

At the remote `nsh>` prompt, enter `ssh_probe stdio 0123456789abcdef01234567`.
When it prints `NXRS_SSH_READY`, type `input:0123456789abcdef01234567`.
The program prints markers for the joined Rust worker, stdout, and stderr,
ending with `NXRS_SSH_SUCCESS` and the same token. Enter `exit` to close the session. Use the local
console's `stop` and `quit` commands if you are running the lab owner
interactively. The current port supports interactive NSH only. Remote exec,
file transfer, and forwarding are disabled.

<span id="networking-and-storage-how-it-fits-the-capability-model"></span>

##### How it fits the capability model

SSH follows the same ownership and explicit-selection rules. The profile
selects the board and Wi-Fi HAL. NuttX Kconfig enables the native maintenance
service. The Wi-Fi HAL owns radio
access, and Dropbear owns the listener, authentication, and NSH terminal. The
Rust command uses ordinary `std::io` and `std::thread`. It has no SSH dependency
or portable SSH API. The lab fixture starts and joins the native server and
keeps Wi-Fi available until shutdown completes.

See the [Dropbear integration reference](../../docs/dropbear-ssh.md) for the
supported profile, lifecycle, and remaining qualification.

<span id="networking-and-storage-files-and-storage"></span>

### Files and storage

Use `std::fs` and `std::io` when the selected target supplies the required filesystem and device. Mount and configure the storage through NuttX and the platform integration before opening application files.

Keep record formats separate from the filesystem implementation. Decide when data is buffered, flushed, rotated, or discarded, and report write failures to the owner. A recorder worker can isolate slower storage operations from other processing while keeping a fixed buffer budget.

The [media recording service](../../service/media-recording/README.md) has a frame-record contract; it is not a general replacement for Rust file APIs. It exposes two distinct operations:

| Operation | Selection | Completion and cleanup |
| --- | --- | --- |
| Queued directory recording | `recording` Cargo feature and `recording::FileRecorder::create_new` | Append admits work; successful `flush()` is a commit barrier; `finish()` drains and joins |
| Synchronous append/rollback record file | `recording::record_file` with an exclusively created file | Appends and rollback use the owned file directly |

The queued `FileRecorder` requires an existing parent directory on a trusted local filesystem with hard-link support. Its commit barrier covers publication of accepted records; remote filesystem failure semantics and directory durability after power loss are outside this adapter's contract. Check those requirements before choosing it for a board's storage medium. The [constructor contract](../../service/media-recording/src/recording/writer.rs) states these limits.

Choose the contract intentionally. Do not treat queue admission as a committed file or dropping a recorder as a successful flush. The [storage documentation](../../service/media-recording/README.md) records the exact rollback, sticky-error and buffer ownership behavior.

<span id="networking-and-storage-try-the-storage-tests"></span>

#### Try the storage tests

```sh
cargo test --locked -p nxrs-media-recording --features recording
```

These host tests check actual committed records, queue limits, flush barriers, writer failures and explicit joining. They exercise the software path without requiring a hardware profile. Physical flash behavior and power-loss recovery need separate device tests.

<span id="networking-and-storage-design-example-a-connected-data-logger"></span>

### Design example: a connected data logger

A logger can have an input component, a processing component, a recorder, and a network connection manager. Typed records pass between owners; configuration describes the input device, storage, and network resources. This is a design example, not an additional checked-in application.

When connectivity is lost, decide whether to retain records locally, reject new uploads, or publish only the latest state after reconnecting. When storage fills, apply an explicit retention policy. Define how the application learns that policy was exercised: a counter, typed fault or rejected command is more useful than silently discarding required work.

Keep storage and network budgets separate. A peer that stops reading must not hold every buffer needed to keep recording. A worker can move an owned buffer or reserve a buffer from a fixed pool; avoid copying a large payload into an unbounded retry list.

[Designing an application](services.md#designing-an-application) develops these ownership and failure decisions. The [examples index](examples.md) links runnable programs separately from design illustrations.

<span id="networking-and-storage-security-and-testing"></span>

### Security and testing

Authentication, encryption, credential storage, and update policy are part of the product design. See the [security reference](../../docs/security.md) for the existing integration and deployment requirements.

Test short reads and writes, disconnects, timeouts, full storage, and shutdown while I/O is active. During shutdown, close admission, decide what to drain or cancel, wake blocked operations and join the owners. A timeout should leave an observable failure and a valid owner, not an apparently reusable resource with work still running.

Continue with [Testing and debugging](testing.md) for the workflow or [Performance and memory](performance.md) for retained buffers, queue storage and throughput.
