# Testing and troubleshooting

A host test can reproduce a parser error quickly. A board test can show whether that same program wakes when a real device signals. Each tells you something different about the fault. Start with the smallest test that exercises the behavior in question, then move to the target for things the host cannot observe.

## Choose a test level

Use portable Cargo tests for algorithms, state machines and component lifecycles. For native ABI, executable image and modeled device behavior, choose the target test boundary described in [Device emulation and simulation](emulation.md). Actual wiring, interrupt timing and resource use require a physical board.

## Run the host checks

Run the Cargo commands from the NXRS checkout. Start with the package you changed, or test the workspace’s default host members together.

```sh
cargo test
```

For a smaller check, run the standard-library demo and its tests.

```sh
cargo test -p std-demo
cargo run -p std-demo
```

The small application template is tested independently:

```sh
cargo test --manifest-path examples/basic-firmware/Cargo.toml --all-targets
```

The [firmware test coverage matrix](../../docs/test-coverage.md) maps each driver, HAL, service and application to its CI fixtures and remaining physical tests. The [test index](../../tests/README.md) lists suite prerequisites.

The camera and storage cases enable optional software features. The UDP case exercises ordinary Rust sockets over host loopback.

```sh
cargo test -p camera --features replay
cargo test -p media-recording --features recording
cargo run -p nxrs-std-udp -- pass
```

They exercise camera replay, file recording, and standard-library UDP. Their [camera](../../hal/camera/README.md), [storage](../../service/media-recording/README.md), and [UDP qualification](../../tests/nuttx-std/udp/README.md) references describe the assertions and limits. A feature enabling software I/O is separate from a profile admitting hardware acquisition.

When changing architectural boundaries, run the audit and its regression suite with [Python 3.11 or newer](getting-started.md#python-and-multiline-commands).

```sh
python3 tools/check-architecture.py
python3 -m unittest discover -s tests/host -p 'test_architecture.py'
```

<aside class="doc-callout doc-callout--caution" role="note">

**<span class="task-icon" aria-hidden="true">⚠️</span>Check workspace test requirements**

Avoid replacing the default host command with `cargo test --workspace` without reading the target fixtures' requirements. The workspace also contains firmware packages with native SDK or selected-profile prerequisites.

</aside>

## Test component behavior

Keep processing logic and state transitions in code that can run without the physical device. Supply test inputs or implementations through the component's normal interface. Test valid operations, malformed input, partial initialization, queue saturation, disconnects, and shutdown.

For active components, check that stop requests wake blocked waits and that workers are joined before their resources are released. For I/O, include timeouts, short transfers, and recovery from an interrupted operation.

| Path | Useful assertion |
| --- | --- |
| Normal work | The output corresponds to the admitted input and preserves the required ordering |
| Full inbox | The documented rejection or backpressure policy occurs; rejected ownership is accounted for |
| Producer disconnect | The consumer wakes, drains or cancels according to its contract, and exits |
| Partial startup | Previously created workers and resources are retired after a later step fails |
| Stop during a blocked wait | Cancellation reaches the waiter without requiring another data event |
| Stop with pending work | Accepted work is completed or explicitly cancelled; no callback uses freed state |
| Restart | The next acquisition has no stale callbacks, handles, or terminal state from the previous lifetime |

Use synchronization or controlled injected failures to reach these states. A sleep that happens to make the test pass is weaker evidence than an explicit signal that the worker reached the intended boundary.

## Build and run firmware

Start with the [ESP32-S3 QEMU walkthrough](firmware.md) to check the firmware image and shell entry with a small program. Use the [NuttX simulator guide](../../docs/emulation.md#nuttx-sim) when you need its host-native or browser kernel fixtures. For a Nordic target, see the [Renode qualification](../../tests/nuttx-std/renode/README.md). For other emulated targets, choose the matching [QEMU qualification](../../docs/emulation.md#nuttx-qemu).

Begin with a small target test that checks startup, application output and exit status. Add device workloads once the entry path works. The [first-firmware runner](../README.md#tests) provides an automated example of that progression.

Follow the owning fixture's boot and restart procedure. A tutorial command designed to run repeatedly in one NSH boot does not establish that every Rust workload, target, or qualification image supports the same restart pattern.

## Run firmware in an emulator

From the NXRS checkout, run the fixture that matches your device in its documented host-tool environment. These Bash commands build and run the firmware. Each runner can also execute an existing firmware image for debugging.

```sh
python3 tests/nuttx-std/tracker-sim/native.py --build-dir target/nuttx-sim-tracker
python3 tests/nuttx-std/imu-qemu/run.py --build-dir target/imu-qemu --sensor bmi270 --bus spi
bash tests/nuttx-std/renode/qualify.sh drivers
bash tests/nuttx-std/renode/qualify.sh wearables
```

Choose the matching tool setup below before running. For QEMU, source
`target/qemu-tools/environment.sh` in Bash. Use the dedicated native NuttX SIM environment for the SIM runner and follow the Renode prerequisites for Nordic firmware.


- [Run Nordic firmware in Renode](../../tests/nuttx-std/renode/README.md) to exercise native RTC interrupts, PDM, BLE H4, and the wearable application tests.
- [Build firmware for QEMU](firmware.md) to boot a target image and explore the NuttX shell.
- [Native NuttX SIM qualification](../../docs/emulation.md#nuttx-sim) runs modeled devices and fault/recovery scenarios on a host.
- [Sensor playback](../../tools/sensor-playback.md) provides recorded measurements through normal capability sessions, including on physical hardware.
- [IMU bus tutorial](sensor-bus.md) runs the same application with different sensor drivers and bus fixtures.
- [Processor-in-the-loop controller test](../../tests/microduck-pil/README.md) closes the loop between a physical controller and a host dynamics model.

Use the selected target's resource checks and [performance measurement guidance](measure.md) before making hardware budget claims. Record exact profile and overlay order, source revisions, model inputs, admitted sample counts, simulated duration and observed wall time so later tests can reproduce the result.

## Record a useful failure report

Include the revision, application, profile, overlay order, host or board, toolchain versions, complete command, and relevant logs. Check the stage that failed: configuration, compilation, linking, startup, I/O, processing, or shutdown.

Reduce the failure to a small reproducible case. Preserve the original error while checking a change, and add a regression test when practical.

| Failure stage | Useful evidence |
| --- | --- |
| Profile resolution | Exact profile, overlay order, source files, and inspection output |
| Cargo or native build | First meaningful error, selected toolchain, and full build log |
| Image startup | Image identity, complete console output from reset, and boot procedure |
| Peripheral acquisition | Resolved endpoint, BSP registration, wiring, and acquisition error |
| Event processing | Offered/admitted/rejected work, sequence information, and owner state |
| Shutdown | Last completed transition, outstanding waits/callbacks, and join result |

The [build output guide](profiles.md#build-workflow-read-the-build-output) identifies the configuration and provenance files to retain. Treat a successful earlier build as a different result if the current command failed.

## Measure resources

Record stack and heap use, queue storage, image size, and execution time with the tested workload and configuration. [Performance and memory](performance.md) explains the measurements and comparison fixtures.

## Editor setup

The [editor guide](../../docs/editor-setup.md) covers Rust and clangd configuration. Use the generated headers and compiler settings from the selected target build when inspecting native bindings.

For Zed, `cargo nxrs editor host` selects the current host profile, and `cargo nxrs editor status` reports the active choice. For an in-workspace NuttX application, build first and use `cargo nxrs editor --build-dir <output-directory>` with that completed build. The command updates this checkout's Zed rust-analyzer settings; the current prepared-target editor path requires an application inside the NXRS workspace.

Keep the editor target consistent with the build you are diagnosing. A dimmed module or missing generated header can indicate the wrong editor profile rather than a missing firmware implementation.

<span id="troubleshooting-troubleshooting"></span>

## Troubleshooting

<span id="troubleshooting-find-the-failing-boundary"></span>

### Find the failing boundary

| Where it fails | First check | Continue with |
| --- | --- | --- |
| Before the frontend runs | Working directory, Cargo alias, and Rust installation | [Getting started](getting-started.md) |
| During selection | Manifest, profile name, required capabilities, and overlay order | [Profiles and overlays](profiles.md) |
| During target preparation | Pinned sources, toolchain, SDK, Kconfig tools, and Python environment | [Building for NuttX](firmware.md#prepare-ubuntu) |
| During compilation or linking | The first compiler/linker error and selected target | [Build workflow](profiles.md#build-workflow) |
| After boot | Loaded image, NSH command, and complete boot log | [Firmware tutorial](firmware.md#boot-qemu) |
| During device I/O or shutdown | Resource ownership and the capability's error/lifecycle contract | [Drivers and HALs](hardware.md) and [Services](services.md) |

Change one input at a time. Keep the failed command and original output so you can tell whether the next attempt addresses the same problem.

<span id="troubleshooting-cargo-nxrs-is-not-recognized"></span>

### `cargo nxrs` is not recognized

Install the command from the SDK checkout with `cargo install --path tools/build --locked`. Check that Cargo’s bin directory is on your `PATH`. For repository development, use the built-in Cargo alias `cargo firmware` from the checkout. For a standalone project, change to its Cargo package directory before building. See [Getting started](getting-started.md#install-the-build-command).

`cargo nxrs --help` checks whether the build frontend can run. If `cargo` is missing too, finish the Rust installation and open a shell whose `PATH` includes the installed toolchain.

<span id="troubleshooting-a-host-example-requests-a-board-or-device"></span>

### A host example requests a board or device

The introductory `hello`, `worker`, and `std-demo` examples do not need a hardware profile. Compare your command with the [example you meant to run](examples.md#choose-an-example-by-task).

Remove an old `NXRS_PLATFORM` assignment when returning to standard-library-only tests. When using a HAL, select the intended host or hardware profile explicitly.

<span id="troubleshooting-a-hal-is-unavailable"></span>

### A HAL is unavailable

Check the selected profile and its capability bindings. Without a profile, the HAL exposes its portable contract and leaves hardware implementations unbound. Confirm that the required OS implementation and resources are included in the selected configuration.

See [Profiles and overlays](profiles.md) and the HAL's module documentation.

Distinguish an unbound capability from a configured device that failed to initialize. Optional software functions such as file replay or queued recording have their own Cargo features and explicit constructors. Enabling a hardware profile does not enable every software feature, and an absent device must not silently become mock data.

<span id="troubleshooting-a-profile-or-overlay-is-rejected"></span>

### A profile or overlay is rejected

Run `cargo nxrs profile --platform <name>` with the profile from the failing build. Pass the same external `--manifest-path` if you used one, and repeat the `--overlay` arguments in order. Check for unknown keys, removed aliases, missing resources, and conflicts in device addresses or native pin claims.

Changing a device `compatible` or a resource `binding` replaces the complete record. Supply the required fields for the replacement. Changing a wake table or resource Kconfig table replaces that table as a unit. An overlay cannot change the OS, target, BSP, or composition mode; create a named profile for those changes.

<span id="troubleshooting-cargo-reports-missing-or-stale-prepared-nuttx-inputs"></span>

### Cargo reports missing or stale prepared NuttX inputs

Repeat the same `cargo nxrs build` to regenerate the headers, target configuration, and resource archives. If the error occurs only in Zed, point the editor at the completed build using [Editor setup](testing.md#editor-setup).

Do not copy a receipt from another target or edit generated files to silence the error. If you are configuring an editor, select the completed build as described in [Testing and debugging](testing.md#editor-setup).

<span id="troubleshooting-a-rust-target-compiler-or-linker-is-missing"></span>

### A Rust target, compiler, or linker is missing

Install the target's prerequisites, then check the toolchain selected by the build frontend. The host Rust compiler is separate from an MCU SDK. Use the versions recorded in the [Rust/NuttX integration guide](../../docs/nuttx-std.md).

The pinned ESP32-S3 tutorial bundle requires Linux x86-64. Its installer and the active Python environment are both part of the setup. If a host build unexpectedly invokes the Xtensa compiler, open a fresh shell: the emulator environment should be sourced only inside the tutorial's subshell.

<span id="troubleshooting-cargo-reports-a-lockfile-change"></span>

### Cargo reports a lockfile change

Cargo uses the existing lockfile automatically during development. CI and firmware builds use `--locked` to reject changes to the resolved dependencies. When updating dependencies, review and commit the lockfile changes generated by Cargo. The introductory example has its own lockfile, separate from the NXRS workspace.

<span id="troubleshooting-the-image-or-emulator-cannot-be-found"></span>

### The image or emulator cannot be found

Check that the build completed and use the output directory for the application and profile you built. When using the installed ESP32-S3 tools, source `target/qemu-tools/environment.sh` inside the QEMU subshell shown in [Building for NuttX](firmware.md#boot-qemu). This keeps target-compiler environment changes out of later host commands.

ARM MPS2 and ESP32-S3 use different emulator binaries and image formats. The first-firmware tutorial uses ESP32-S3; the [QEMU reference](../../docs/emulation.md#nuttx-qemu) describes the other target setup.

<span id="troubleshooting-nsh-runs-an-old-application-or-cannot-find-the-command"></span>

### NSH runs an old application or cannot find the command

Check `[package.metadata.nxrs.firmware]` for the shell command name. Cargo package names, Rust binary names, and NSH command names can differ. For example, the repository's `std-demo` binary registers the `std_demo` command.

Stop the old emulator, confirm the new build succeeded, and boot the exact image from that build. A running emulator keeps executing the previously loaded image. Check the NSH exit status with `echo $?` after invoking the command, and keep startup output if it fails before printing the expected result.

<span id="troubleshooting-a-peripheral-does-not-respond"></span>

### A peripheral does not respond

Check board wiring, BSP initialization, device registration, the resolved resource bindings, and the device's expected identity. Inspect the owning HAL's I/O and readiness errors before changing service behavior.

`ls /dev` in NSH checks whether an endpoint was registered. It does not establish electrical wiring, bus address, pin routing, or successful device initialization. Compare the profile with the board schematic and run the owning device's acquisition test. A configured interrupt failure should remain visible instead of being treated as an implicit request for polling.

<span id="troubleshooting-a-queue-fills-or-an-owner-stops-making-progress"></span>

### A queue fills or an owner stops making progress

Record offered, accepted, rejected, and completed work separately. Check the queue capacity, handler duration, blocking I/O, and scheduling priorities. Increasing capacity absorbs a larger burst but does not fix a producer that permanently outruns its consumer.

A blocked `send` waits for capacity. Check that the consumer can run and that no circular wait prevents it from draining. For a nonblocking policy, account for the returned rejected value and report the failure according to the application's contract. [Services and concurrency](services.md) explains the delivery choices.

<span id="troubleshooting-shutdown-hangs"></span>

### Shutdown hangs

Check which component still owns a sender, blocking I/O operation, callback, or worker. A shutdown path must wake waits and join producers before releasing the resources they use. [Services and concurrency](services.md) describes the ownership pattern.

A `Stop` command can wait behind a full data inbox. Closing one sender does not disconnect a channel while other sender clones remain. Check the capability's explicit cancellation path and retained terminal error before assuming that dropping a handle has joined its worker.

<span id="troubleshooting-performance-differs-from-a-report"></span>

### Performance differs from a report

Compare the hardware, image, compiler settings, clocks, memory placement, workload, and measurement method. Use the test commands attached to the relevant report.

Read loss and throughput together, and distinguish allocated stack from observed stack use. A smaller configured stack is not evidence that a workload fits. [Performance and memory](performance.md) gives a measurement checklist and links the relevant fixtures.

<span id="troubleshooting-report-a-problem"></span>

### Report a problem

Include a small reproducer and the setup information listed above. Use [GitHub issues](https://github.com/yongkyuns/nxrs/issues) for bugs and the repository's [security policy](../../SECURITY.md) for vulnerability reports. Remove credentials and private device data from logs before sharing them.
