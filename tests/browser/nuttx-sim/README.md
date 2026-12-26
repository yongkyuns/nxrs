# WebAssembly NuttX SIM fixtures

A browser can execute the NuttX kernel as a WebAssembly program with NXRS's Rust
standard library. The SIM port runs tasks, timers and POSIX operations in a browser
worker. Device models can attach below the same HAL and native driver interfaces
used by the target firmware. This is an experimental test target for application
and protocol qualification. It runs one simulated CPU, advances the virtual
clock at idle and reserves browser-only fiber stacks. Board-specific timing,
interrupt routing, CPU instructions and multicore behavior need corresponding
target tests. See the [device emulation guide](../../../website/guide/emulation.md).

## Build an application fixture

Use Emscripten SDK 7.0.1, Rust 1.100.0 with `rust-src`, GNU Make, Python 3.12+,
and NuttX Kconfig tools (`kconfig-tweak`, `olddefconfig`) on PATH. Activate
Emscripten before building. The script makes private copies of the pinned
sources and applies the production NuttX patches, using the SIM browser host
entropy adapter.

The generic fixture build takes a fixture directory, a fresh output directory,
the NXRS profile and optional fixture preparation arguments.

```sh
tests/browser/nuttx-sim/build.sh FIXTURE OUTPUT PROFILE [PREPARATION_ARGS...]
```

The fixture defines:

| Input | Responsibility |
| --- | --- |
| `defconfig` and `native.sh` | NuttX configuration and native fixture sources, including entry, modeled devices, host adapters and compiler flags |
| `prepare/Cargo.toml.in` and `prepare/src/` | Resolve the selected profile and prepare its catalogue and native resources through NXRS build support |
| `app/Cargo.toml.in` and `app/src/` | Select the application's Rust entry and produce the `nxrs_sim_firmware` static library |
| Browser fixture | Attach the host device peer and load the built module |

The build outputs `nuttx/nuttx.mjs` and `nuttx/nuttx.wasm` together with the
resolved profile and native build inputs. The [Motion Tracker recorded-drive fixture](../tracker-demo/README.md#build-the-recorded-drive)
provides a complete example, including the wrapper script, site packager and
browser verification.

## Shared execution and device boundaries

- `nuttx.patch` implements the WebAssembly SIM execution environment. Emscripten
  fibers preserve each task's C stack and continuation. SIM advances its virtual
  clock toward the next kernel event and invokes its host callback at idle.
  The partial-link symbol separation follows native SIM. A departing fiber
  retains its stack until another non-idle fiber starts or resumes, since the
  idle task cannot take the NuttX heap mutex. At most one retired context waits
  for this collection.
- `prepare.py`, `rename.py` and the private Rust target prepare the pinned Rust
  sources and handle WebAssembly relocatable objects. The fixture supplies its
  own profile and native compilation context.
- `ram-uart.mjs` carries bytes between a browser peer and a modeled RAM UART,
  independent of the protocol transported over that UART. The tracker uses it
  for H4 packets alongside the same stateful peer used by the instruction
  emulator.

The port is outside the normal `cargo nxrs build` target set. Build configuration,
native device registration and host transport stay in the qualification fixture,
so production apps and services keep their existing capability contracts.
