# Build and platform selection

For ordinary builds, choose an application and a target. The application determines what runs. The target identifies the hardware, operating system and toolchain. NXRS resolves the configuration from those inputs and validates the application's requirements before preparation.

`cargo nxrs` is a host tool in `tools/build`. It prepares the SDK, invokes Cargo and NuttX, and checks the resulting artifacts. It can also sign and package images. Its own dependencies stay on the host. For a first build and boot, use the [firmware walkthrough](../website/guide/firmware.md).

```sh
cargo nxrs targets
cargo nxrs apps
cargo nxrs build home_cam-freenove_wroom
cargo nxrs build event_demo-cores3
cargo nxrs build motion_tracker-cores3 --dry-run
cargo nxrs build std_demo-macos
cargo nxrs build --help
```

The build identifier has two fields, `app-target`. Use underscores for words within a field. Existing Cargo package and application directory names keep their hyphens. The equivalent named options are `--app motion-tracker --target cores3`.

| Target | Hardware / environment | Default configuration |
| --- | --- | --- |
| `freenove_wroom` | ESP32-S3 WROOM / Freenove N16R8, NuttX | `esp32s3-camera-stream-startup` |
| `cores3` | M5Stack CoreS3, NuttX | `m5stack-cores3-gnss` |
| `pico2w` | Raspberry Pi Pico 2 W / RP2350, NuttX | `pico2w-radio` |
| `nrf52840` | nRF52840 DK Cortex-M4F, NuttX (link qualification) | `nrf52840-dk` |
| `nrf5340` | nRF5340 DK application core, NuttX (link qualification) | `nrf5340-dk` |
| `linux` | Native Linux | `linux` |
| `macos` | Native macOS | `macos` |
| `windows` | Native Windows | `windows` |
| `web` | Browser, `wasm32-unknown-emscripten` | `web` |

Each target has an existing platform default under `platform/`. An application can declare a different default for a target in `app/<app>/targets.toml`. For example, Motion Tracker selects the dual-IMU CoreS3 configuration, while Event Demo uses the board default. These files name existing validated profiles and contain no duplicated wiring or Kconfig settings. If the selected configuration lacks an application's required capability, NXRS reports it before preparation.

Use `--dry-run` to inspect the resolved configuration before building. The profile files continue to own the exact board resources, bindings and native settings. Qualification and hardware variants can be selected as explicit targets using the existing configuration name with underscores. List them with `cargo nxrs targets --all`. For example, `event_demo-esp32s3_qemu_mock` selects the exact QEMU configuration. Use the `profile_` prefix when a configuration name also matches a normal target, or when a script needs to pin the exact configuration irrespective of application defaults. Legacy `--platform` and `--profile` flags remain available for compatibility.

```sh
cargo nxrs build event_demo-pico2_mock --dry-run
```

The configurations in `tests/profiles/` are explicit test inputs. On a desktop, `mock` provides scripted test providers and `simulation` provides coordinated IMU/GNSS data. A build without a profile checks portable HAL contracts with hardware acquisition unbound.

Use `--overlay` to adjust devices, resources, or aliases on a profile with
[peripheral composition](peripheral-composition.md#bindings-and-overlays), or to
add profile settings such as a console binding and `[kconfig.values]` requests. See
[Profiles and overlays](../website/guide/profiles.md#apply-an-overlay) for the
fields a TOML overlay can add.

Profile resolution rejects unknown top-level fields and unknown or mistyped
`[build]`, `[kconfig.values]`, and `[kconfig.require]` fields before inheritance or SDK
preparation. Keep product-owned annotations under `[metadata]`; NXRS retains
them as source data but they do not select firmware behavior. This catches a
misspelled `[build]` table in the same way for profile inspection, dry runs,
configuration and builds.

Platform admission does not imply every HAL is implemented or physically
qualified. CoreS3 sensor wiring still needs physical qualification. Desktop
camera replay, recording, and UDP use portable Cargo features. The Windows
profile admits detector acquisition. Web currently builds
the Emscripten thread qualification; hardware HALs are unbound. Stock
`wasm32-unknown-unknown` does not provide these std threads.

## Nordic application-core link qualification

The [nRF5340 DK profile](../platform/nrf5340/profile.toml) uses the pinned
NuttX `nrf5340-dk:nsh_cpuapp` board and the existing Cortex-M33 hard-float
Rust std toolchain. Use the ordinary ARM build path:

```sh
cargo nxrs build std_demo-nrf5340 --out target/firmware/std-demo/nrf5340-dk
cargo nxrs build ao_stress-nrf5340 --out target/firmware/ao-stress/nrf5340-dk
```

The application core uses tickless SysTick and its independent UART NSH
console. The current NuttX SysTick driver implements the timer API in
scheduler ticks. The watchdog cancellation fix uses that same API, avoiding
an unresolved timespec cancellation symbol. This BSP's SysTick idle loop
does not enter WFI/WFE. The separate `nrf5340-dk-rtc` qualification profile
selects RTC0 and its 32.768 kHz crystal, allowing the native idle path to
enter WFI. The RTC driver uses absolute tick deadlines at 30.518 µs
resolution and a bounded compare-programming path. Its 24-bit counter wraps
every 512 seconds, so the overflow interrupt must run at least once per wrap.
The register-model test covers long alarms, pending wrap, compare races and
cancellation. The normal `std-demo` build with `--profile nrf5340-dk-rtc`
links at 167,556 bytes of flash and 7,212 bytes of static SRAM, passes all
134 target ABI checks and uses a single WFI instruction in its idle function.
Clock accuracy, wake latency and idle current still need physical measurement
before selecting RTC for products.
See the [nRF5340 RTC specification](https://docs.nordicsemi.com/r/bundle/ps_nrf5340/page/rtc.html-compare_feature).

The app-core linker window is 1 MiB flash and 512 KiB SRAM. The base profile
does not start the network core or select RPTUN; enabling the latter reserves
32 KiB of app-core SRAM. The separate [native controller link test](../tests/nuttx-std/nordic-rptun/README.md)
builds the network-core controller and app-core Bluetooth host with NuttX
RPMsg HCI. It verifies linking and memory placement for both images. HALs
remain unbound until their concrete native resources
are supported and selected. A link-checked ELF is evidence of compilation,
ABI and memory placement. Boot, interrupt timing, RF, power and peripheral
operation remain unqualified on Nordic hardware. Track further work in
[#675](https://github.com/yongkyuns/nxrs/issues/675) and its
[parent](https://github.com/yongkyuns/nxrs/issues/674).

The [nRF52840 DK profile](../platform/nrf52840/profile.toml) uses the same
ordinary ARM build and ABI checks with the existing `thumbv7em-nuttx-eabihf`
target and Cortex-M4F. It sets the native NSH configuration's RAM size to
256 KiB to match its linker window, and enables the single-precision FPU to
match the hard-float ABI. The flash window is 1 MiB.

```sh
cargo nxrs build std_demo-nrf52840 --out target/firmware/std-demo/nrf52840-dk
```

This initial profile uses tickless SysTick and leaves optional HALs unbound.
The clean native `std-demo` link at `a625007e` used 166,708 B of flash and
6,988 B of static SRAM and passed 134 ABI checks. Physical boot, radio,
entropy, sensor and power qualification remain open.

## Accepted follow-up and current behavior

The [declarative build/static-device decision](static-device-composition.md)
moves HAL-local host work into shared build preparation. IMU and GNSS now use
driver-owned catalogs, additive Cargo features, and canonical device instances.
The full pre-Cargo configuration and native-helper handoff is tracked in
[issue #246](https://github.com/yongkyuns/nxrs/issues/246).

Extend the existing pre-Cargo preparation path. Package-owned catalogs declare supported implementations and resource
constraints. Rust defines the configuration and constructor types. Shared resource
rendering supplies validated configuration and
concrete per-device declarations. There must be no chip-specific emitter,
hardcoded sibling catalog inclusion, profile-provided Rust source or redundant
`source` selector alongside ordinary feature-gated modules.

Driver availability uses optional dependencies and additive Cargo features.
Profiles choose physical instances; several instances may share one driver.
Feature activation must use valid Cargo edges before target compilation and work
for transitive/detached consumers without hardware choices in application or
service source/manifests. Cargo remains the dependency resolver.

Deleting HAL build scripts also requires replacing their `OUT_DIR` handoff,
per-package provider flags, native compilation/link outputs and freshness
tracking. Keep ABI source with its runtime owner and compile only consumed,
feature-enabled helpers with the selected target context. One global provider
flag cannot replace per-HAL selection.

The [follow-up plan](peripheral-composition-plan.md#static-device-follow-up)
requires a concrete generated-input contract for normal builds, plain Cargo
build/check/test/doc, no-profile contracts and detached packages. Generated
outputs stay outside source, carry target/configuration/schema/generator
identity, and reject stale inputs and concurrent-build contamination. The
existing native-header, helper-exclusion and incremental-evidence gates remain.

## Shared declarative sensor preparation

Each sensor catalogue imports its drivers' package-relative binding declarations
through renamed optional NuttX dependencies. For example:

```toml
[package.metadata.nxrs]
device-capabilities = ["gnss"]

[features]
gnss = ["dep:nxrs-gnss"]

[target.'cfg(target_os = "nuttx")'.dependencies]
ubx = { package = "nxrs-ubx-driver", path = "../driver/ubx", optional = true }
```

Catalog version 2 declares compatible devices, bus constraints and a single
`implementation` identifier naming a type exported by the registered driver.
The dependency alias qualifies that type and supplies its implicit Cargo feature.
Composition profiles/overlays remain version 1.
The renderer emits typed I²C, SPI, or UART bindings and one static instance per
configured endpoint. Named accessors and aliases borrow that instance. The HAL
owns acquisition and releases the instance only after delivery and cleanup retire.

After Cargo resolves the production graph, the build controller checks its local
production consumers for direct construction-module use. The selected catalogue
must match the resolved binding declarations; adding `device-capabilities` to an
application does not exempt it. HAL capability packages retain their construction
and qualification APIs. The source check excludes host build dependencies, comments,
string literals, build output and nested packages, and does not expand macros or
generated consumer code. It reserves `construction` paths/imports in checked local
consumer source, as the repository audit does, including unrelated local modules
with that name. See the [ownership boundary](static-device-composition.md#permanent-device-objects-and-temporary-sessions).

The controller renders consumed path catalogues through shared binding validation. It publishes
immutable configuration files and a handoff keyed by profile, compiler target,
package inputs and generator revision. `provider-selection.json` records the
handoff path. The common `configure_composition()` adapter verifies those inputs and
output hashes before copying the files into its package's `OUT_DIR`.

Explicit host fixtures use the same renderer through
`nxrs-build-support::preparation::prepare_package`. NuttX product builds require
the frontend's validated receipt and prepared inputs. Provider flags and
simulation configuration continue through their generic package adapters.

Profile resolution loads package declarations for explicit `[hal]` keys,
including a provider of `"none"` when its unselected physical devices must be
validated. It does not scan unrelated HAL catalogs. An isolated package without
a selected profile can compile its contract without an SDK or sibling HAL
directories. A selected complete profile may read its declared SDK metadata;
that does not add packages to the consumer's Cargo graph.

Manifest and catalog bytes participate in receipt dependencies,
the input fingerprint and Cargo rebuild tracking. The report's
`resolved-composition.binding-inputs` records their paths and hashes.
`binding-sources` reports SDK-relative paths for contained catalogs and absolute
paths for external catalogs. A copied consumer package must preserve binding
contents, driver registrations and normalized `resource-features` mappings.
Packaging-only manifest differences and TOML table order may differ; the actual
manifest is also tracked. Generated files retain their timestamps when content is unchanged.
An output ownership record removes an obsolete generated Rust file when configuration is removed, while preserving unrelated outputs and native archives.

## Configuration and ownership

The application's firmware metadata table owns entry facts: binary, command,
priority and stack size. Optional `required-capabilities` metadata supplies early
admission checks; Cargo dependencies select components. App/service source and
manifests stay platform-free. Application-entry metadata under
`package.metadata.nxrs` accepts `firmware`, `required-capabilities`, and the boolean
`qualification-only` fixture marker. Build planning and deployment preflight both
validate this parent table and reject unknown fields, so misspelled metadata cannot
silently select firmware defaults or skip capability admission. Other tools' metadata stays
independent. Declarative platform profiles select hardware
resources, capabilities, execution/model budgets and OS build settings. HAL
implementations stay in their owning HAL crates.

The [peripheral composition design](peripheral-composition.md) defines the
implemented versioned profile schema for device instances, resource references,
roles and ordered overlays. Its [implementation plan](peripheral-composition-plan.md)
records resolver/build-script agreement, input fingerprints, Cargo dependency
handling and detached-consumer checks. Use `cargo nxrs profile` to inspect a
resolved graph and repeat `--overlay` on profile inspection or build commands
to apply command-line overlays. Named profiles may also declare ordered
overlays. The build frontend and direct Cargo consumers both use the versioned resolver.

Firmware manifests point to Cargo adapters under `tools/build-support/cargo`
or `tools/detector-build-support` through declared build dependencies. Tooling
owns profile validation, code generation, native compilation and SDK preparation.
The CLI uses the same host support packages. Model dependency
features follow the profile automatically. There is no shell environment-file
interpreter or Python platform resolver. Existing qualification entry scripts
are compatibility adapters; numerical reference/oracle tests remain independent.

Upstream NuttX Make/Kconfig/configure scripts, compilers, CMake and the pinned
`imgtool`/Espressif SDK remain external tools. Python remains a prerequisite for
those vendor tools and independent qualification tests. Compiler installation
and experimental compiler/OS research harnesses remain separate setup/test work.

## Inputs and outputs

Prepare the pinned sources explicitly; Cargo build scripts do not fetch:

```sh
cargo nxrs fetch tls
cargo nxrs fetch detector
```

NuttX needs its existing qualified toolchains. Rust discovers the pinned Xtensa
bundle beneath `target/qemu-tools` (or `NXRS_QEMU_TOOLS_DIR`) directly. Explicit
native-board setups can supply their compiler paths and SDK as before. A private
SDK copy receives checked patches; the installed SDK is not modified. The final
build checks the actual std source, device libc ABI, ELF, symbols and Kconfig.

Signed profiles retain the existing required inputs:
`NXRS_FIRMWARE_SIGNING_KEY`, `NXRS_FIRMWARE_VERIFY_KEY`,
`NXRS_FIRMWARE_VERSION` and `NXRS_FIRMWARE_SECURITY_COUNTER`. Packaging verifies
against the independently supplied public root before publishing an image.
Build/package commands do not flash, provision or program eFuses.

App-target builds, including qualification targets, use `target/build/<app-target>/` by default. The legacy explicit-profile form retains `target/build/<binary>/<profile>/`; `--out` overrides either.
An ownership marker prevents reuse of unrelated output directories. Empty
folders and regular log-only folders can be adopted for qualification drivers.
Rebuilds clear old success evidence. Provider/profile hashes, SDK patch records,
ABI/source checks and final image hashes accompany NuttX artifacts.

A NuttX profile can select a project-owned board with `board-dir = "board"`.
The directory is relative to the profile that declares it, including through
inheritance, and must remain inside the selected profile workspace. The existing
`board = "esp32s3-m5-cores3:nsh"` value supplies the board identity and configuration.
CoreS3 uses this mechanism for its source under `platform/cores3/board/`.
The builder copies those files to the owned output's `board/` directory and
configures NuttX through its native custom-board interface. It does not insert
the board into the upstream source tree.

Every board file is a hashed profile input. Resolution rejects symlinks and
unsupported file types; staging checks for edits, additions and removals since
resolution. `board-source.json` records the source inventory and staged identity.
The copied board, including headers reached through NuttX's board symlink, is
part of native cache validation and final build evidence. Configuration owns the
custom-board path so an overlay cannot redirect compilation to another tree.

Use `--manifest-path` and optional `--bin` for qualification binaries. The Web
builder accepts an optional `--html` template containing one `__NXRS_SCRIPT__`
marker and publishes its verified JS/WASM pair under `site/`.

Relative build paths (`--manifest-path`, `--out`, `--html` and
`--target-c-source`) are relative to the selected NXRS workspace root. The
standalone controller accepts `--workspace-root <path>` before its subcommand;
this also applies to `profile` and `config`. Command help, including
`config check --help` and `config explain --help`, needs no workspace.
Application discovery reports malformed app manifests instead of hiding them.

### Inspect effective policies and configured budgets

The authored TOML field definitions live in
[`tools/build-support/schema/fields.json`](../tools/build-support/schema/fields.json).
The profile resolver checks each authored layer against these definitions before
merging. The resolver still checks the full graph, device ownership and native
configuration. The field definitions, HAL manifests, driver binding files and BSP
resource mappings also supply `cargo nxrs profile schema` and `cargo nxrs profile
discover`. The latter can describe a single dotted field path with `--field`.

Run `cargo nxrs profile generate` when changing any of these declarations. This
refreshes the editor schemas and the [profile settings reference](profile-settings.md).
CI checks the generated files with `cargo nxrs profile generate --check`.

`cargo nxrs profile --platform m5stack-cores3-dual-imu` includes `setting-sources`
to show where each profile field was written, `build-policy` for the NuttX size, inlining,
panic and ABI choices, and `resource-budgets` for profile-owned stacks and
priorities. Each policy value identifies an explicit profile or command-line
selection, or the default rule that supplied it. The policy resolver is shared
with the real build. A `[build]` table in a child profile replaces the inherited
table as a unit; omitted settings then use the frontend defaults.

Use `cargo nxrs build motion_tracker-cores3
--dry-run` with the actual build flags to include the registered command's
stack and priority and any diagnostic override. If `[init]` selects an application
startup entry, `resource-budgets.startup-entry` separately reports the stack and
priority selected by the real init resolver, including their origins. Explicit
`[init]` values override the registered command defaults; `--stack-size` and
`--priority` set those command defaults. Profile-only inspection uses the default
build flags. `cargo nxrs config show` adds effective native
stack settings, who controls them, and where their values come from after native
resolution. The real build retains the selected policy and configured budgets
in `provider-selection.json`.

These are configured budgets, not a complete runtime memory inventory. A profile
can admit a capability that the app does not link, and acquisition stacks are
per physical device. Source-owned workers, actual task counts, observed stack
use and remaining headroom require the product's runtime qualification. For
example, Motion Tracker owns its communications stack in its application code;
the configuration report does not infer that budget by parsing Rust source.

## NuttX configuration

Use `cargo nxrs config event_demo-cores3` to edit the native
configuration for a selected build. The [configuration guide](../website/guide/profiles.md#configure-nuttx)
documents prerequisites, native group browsing, search and dependency navigation,
review, source ownership, repeat saves, and failure recovery. `config check`,
`config show`, and `config explain CONFIG_SYMBOL` use the same native
`olddefconfig` resolution with the same selection flags. Preparation validates
the subsequent Make context, and the build checks configuration and header
identities after linking.

The editor keeps one prepared board tree per checkout under
`target/nxrs-config/inspection`. It reuses the tree after a clean close when
the pinned sources, patches, and board inputs match. An interrupted or
concurrent editor uses a separate tree. Reopening the same selection restores
search and groups from the last menu while NuttX loads current values. Editing
becomes available after resolution. During editing, one Kconfiglib model
returns updates for changed settings. Save & sync checks the reviewed draft
with standalone `olddefconfig` before writing the source files.

The native board `defconfig` supplies board defaults. NXRS validates the
original assignments in custom board definitions against the standalone native
board configuration, including symbol types and effective values. This catches
settings that `olddefconfig` would silently discard. Host and application paths
follow NuttX's preparation rules. Product profiles may override board defaults
and change which dependencies are active. The pinned upstream board definitions
continue to use NuttX's native preparation.

BSP resource bindings and build rules supply their generated settings. Put
additional product-specific native requests directly in profiles and TOML overlays:

```toml
[kconfig.values]
DEBUG_FEATURES = true
DEBUG_ASSERTIONS = true
RAMLOG_BUFSIZE = 4096
```

Use native symbol names without the `CONFIG_` prefix. Boolean and integer
values map to native Kconfig literals. Strings preserve native literal syntax,
for example `"0x03"`, `"m"`, or `'"/dev/kmsg"'`. The resolver merges these
requests by symbol in profile inheritance order, then applies declared and
command-line overlays in order. Direct `--kconfig-*` requests apply last.
The editor saves native changes in the selected profile, or in the active
overlay that supplies the symbol. Review identifies the destination.

`[kconfig.require]` asserts the effective value of an independently derived
or mandatory setting without assigning it. Use the same symbol and literal
syntax as `[kconfig.values]`. Native Kconfig verifies both tables. The build
and BSP still enforce settings they own, including those selected by `cpus`
and resource bindings. A later profile or overlay can replace an individual
entry in either table. Use the reserved string `"default"` to release an
inherited assignment or assertion when the selected variant no longer needs it.
The editor's reset removes a local assignment, revealing the inherited value.

Existing profiles using `enable`, `disable`, or `set` lists should migrate to
`[kconfig.values]`. Convert independent `require` and `forbid-regex` checks to
`[kconfig.require]`, using `false` to assert a disabled symbol. Profiles and
overlays use the same merge rule, so `kconfig-add` is retired.

Existing `nuttx-config` references and native `.conf` overlays remain supported
for importing Kconfig fragments. The referenced fragment is applied at its
declaring profile's position, before that profile's TOML requests. Imported
overlays retain their declared order. New NXRS
configuration lives in the profile or its TOML overlays.

Save & sync prepares native headers and Rust inputs without compiling the
firmware. It refreshes a Zed context already bound to the selected output.
The next ordinary build reads the same sources; their content hashes participate
in preparation and cache identity. Generated `resolved.config` and native
headers are outputs, not configuration sources.

### Explicit math requirements

Every NuttX profile must declare its math requirements, directly or through
profile inheritance. Platform math uses the selected toolchain's C math library
and the instructions admitted by its Rust target and native compiler flags.
For example, a Pico 2 profile declares:

```toml
target = "thumbv8m.main-nuttx-eabihf"

[math]
library = "toolchain"
f32 = "hardware"
f64 = "software"
software-reason = "Cortex-M33 has a single-precision FPU; double-precision arithmetic uses toolchain routines."
```

The software setting is an explicit allowance. The build requires a nonempty
`software-reason` whenever either width uses software arithmetic, and rejects
missing requirements or modes that contradict the target. The supported
combinations are:

| Rust target | `f32` arithmetic | `f64` arithmetic |
| --- | --- | --- |
| `thumbv8m.main-nuttx-eabihf` | Hardware | Explicit software allowance |
| `xtensa-esp32s3-nuttx` | Hardware | Explicit software allowance |
| `thumbv8m.main-nuttx-eabi` | Explicit software allowance | Explicit software allowance |
| `aarch64-nuttx-sim-darwin` | Hardware | Hardware |

Pico 2 product profiles use the hard-float target, matching C calling
conventions and enabled NuttX FPU context handling. The soft-float Cortex-M33
target remains available for explicitly selected qualification baselines.
ESP32-S3 context handling comes from the Xtensa coprocessor configuration.

The [math policy](../tools/build/src/math.rs) owns the native library and
floating-point settings. It selects `CONFIG_LIBM_TOOLCHAIN=y`, rejects competing
math libraries and conflicting overrides, and requires a native link map.
The selected normal target dependency graph must also exclude the portable
Rust `libm` package. Math dependencies must enable their platform implementation;
for the fusion and algebra libraries that means their existing `std` feature.
Host build dependencies and development dependencies are outside that firmware
graph check.

The UBX driver selects the existing `std` implementations of `kinavis-kernel`
and `kinavis-ubx`, replacing its previous explicit `libm` choice. A dependency
that only supplies portable math is unsupported by these toolchain-math
profiles until it provides a platform implementation. The build reports the
dependency conflict instead of silently changing the declared requirements.

Hardware arithmetic does not imply a processor instruction for every math
function. Transcendental functions such as sine use the platform C library.
Double-precision operations on the two embedded hardware targets remain
software operations under their declared allowance. The policy verifies the
selected implementation; it makes no claim that every toolchain routine is
the fastest possible implementation for a board.

For embedded targets, the Rust partial link first identifies the C math
functions and floating-point runtime helpers that the application retains,
including arithmetic, conversions and comparisons. A second partial link
selects those definitions from the native compiler's selected `libm.a` and
`libgcc.a`, before Rust's generic weak definitions. An internal helper exported
by both libraries belongs to `libm.a`, matching the native archive order.
A retained runtime helper
without a native implementation stops the build. This selects only the required
functions; it does not force entire archives or add roots to the final firmware
link.

After the final firmware link, the
[artifact check](../tools/build/nuttx/check-math.py) compiles arithmetic probes
against the measured Rust SDK and native compiler context. It verifies emitted
addition, multiplication and division for both widths, Cortex-M and AArch64
square-root instructions, platform sine calls, and the hard-float ABI where
required. ESP32-S3 division calls `__divsf3`; the check also verifies the selected
native archive's `div0.s` and `divn.s` assistance instructions.
For embedded hardware square root it follows the selected toolchain routine
and its named helpers, including the ESP32-S3 square-root assist instruction
in its compiler runtime.

Every retained platform math function and floating-point runtime helper must
name its selected archive in the native link map, or come from the measured
Rust input whose partial link map records that native provider. This includes
functions such as `ceil`, for which Rust can otherwise retain a generic builtin
definition. The check compares the packaged object bytes with the measured
input. On ESP32-S3, an absolute ROM helper is accepted only at its exact address
in the pinned vendor ROM table. This verifies the same platform provider
available to native C; ROM instructions are outside the firmware ELF and are
not disassembled by this check.

Protected builds check both the kernel and user image. The check also verifies
the linked FPU context save and restore instructions. The Darwin simulator
checks that its retained standard math symbols import `libSystem`, rejecting
application definitions and imports from another library. Its probes request
the exact exported names from LLVM so local Mach-O aliases cannot hide a
required function.

A successful build writes `math-report.json` with the requirements, input hashes,
probe commands and selected provider. A dry run records requirements only.
A failed check stops the build before successful image publication and removes
a prior math report. The report establishes the checked instructions, ABI and
library ownership. Numerical regression tests, target timing measurements and
physical FPU context-switch qualification remain separate evidence.

The legacy runners under `tests/nuttx-std` use the same Make context capture
before their Rust partial link. They retain `native-context.json`,
`qualification-math.json` and the selected archive paths and hashes in
`rust-link.json`. ARM and Xtensa select toolchain math. The RV32IMAC test
baseline explicitly selects NuttX's C software math library because that target
has no FPU and its qualification SDK has no toolchain `libm`. It builds that
archive before Rust and still requires the compiler's native `libgcc`.
The exception requires the exact legacy target, a reason, matching configuration
and header hashes, and the flat no-FPU NuttX math configuration. A supplied
toolchain math archive makes the exception invalid. This is a compatibility
baseline, not a supported product target or hardware-optimization result;
`cargo nxrs` product profiles cannot select this exception.

Staged arithmetic and service qualification also require a measured context
from their prepared native tree. They reject stale Rust inputs and changed
compiler, header or Make settings before relinking. Frozen bundles from another
prepared tree must be rebuilt with the current explicit context contract.

### Resource mutex policy

Ordinary NuttX builds through `cargo nxrs` enable priority inheritance for
resource mutexes. Application code keeps using `std::sync::Mutex`; the pinned
Rust pthread implementation inherits the NuttX default protocol. The frontend
owns these native settings for every NuttX profile:

| Symbol | Normal value | Purpose |
| --- | --- | --- |
| `CONFIG_PRIORITY_INHERITANCE` | `y` | Enable kernel priority inheritance. |
| `CONFIG_PTHREAD_MUTEX_DEFAULT_PRIO_INHERIT` | `y` | Give default pthread mutexes the inheritance protocol. |
| `CONFIG_PTHREAD_MUTEX_DEFAULT_PRIO_NONE` | `n` | Exclude the competing default protocol. |
| `CONFIG_SEM_PREALLOCHOLDERS` | `0` | Keep one holder record with each resource mutex instead of using a shared finite holder pool. |

The last setting selects NuttX's embedded holder representation. Zero does not
mean that ownership tracking is disabled. A resource mutex has one owner;
each contended mutex can retain that owner without consuming a record from a
global pool. Notification and counting semaphores remain `SEM_PRIO_NONE`.
They must not be treated as resource mutexes or assigned inheritance merely
because the kernel supports it. Multiple simultaneous owners of a counting
semaphore are outside this embedded-holder contract.

This representation increases the native semaphore object's storage, including
notification semaphores whose protocol remains `NONE`. It also changes the
storage needed by pthread mutexes, condition variables and rwlocks. Account for
the resulting static and dynamic memory in each product; removing the global
pool does not make inheritance or its bookkeeping free.

The [policy implementation](../tools/build/src/mutex_policy.rs) rejects
conflicting profile values, native fragments, overlays and raw `--kconfig-*`
requests. The configuration editor shows the values as owned by the NXRS
resource-mutex policy. Configuration checks and real builds verify the effective
values after native resolution; a dry run checks requests without establishing
that the target Kconfig admits them. Build evidence records a versioned
`mutex_policy` object with the selected mode, source, reason, protocol, holder
representation and required Kconfig values. It appears in dry-run and
configuration reports and in the build's `kconfig-requests.json`.
Its `default_pthread_mutex_protocol` field describes the default pthread/std
mutex protocol, not every native lock in the image.

Two explicit controls support qualification experiments:

| `--qualification-mutex-policy` | Kernel PI | Default mutex protocol | Intended control |
| --- | --- | --- | --- |
| `no-inherit` | Enabled | `NONE` | Isolate default mutex inheritance while retaining kernel support. |
| `kernel-pi-disabled` | Disabled | `NONE` | Reproduce a named baseline that predates the normal policy. |

The `no-inherit` control changes the default pthread/std mutex protocol while
leaving kernel PI enabled. Native `nxmutex` resource locks still inherit in that
control. Locks with explicit protocol choices retain their own contracts.

Either control requires a nonempty, one-line
`--qualification-mutex-reason` and an entry package with
`package.metadata.nxrs.qualification-only = true`. Supplying a reason without
a control is also rejected. A profile's directory, name or ancestry does not
authorize an exception. The control and reason are build inputs, so pass the
same selection when inspecting and building an experiment. They are not product
profile settings. The [owner qualification workflow](../tests/owner-qualification/README.md)
supplies these inputs for its negative controls and uses the normal policy for
the inheritance suite. The [MPSC comparison](../tests/mpsc-comparison/README.md)
retains its explicitly named kernel-PI-off baseline.

Priority inheritance allows an eligible mutex holder to run at a blocked
waiter's higher priority. It does not prevent lock cycles, bound critical
sections, repair a queue reservation stalled by preemption, or establish an
application deadline. Keep the ownership, wait, overload and shutdown contracts
in the [concurrency design](concurrency-event-communication.md).

The pinned SDK patch reserves storage for the changed NuttX pthread layouts.
On the qualified 32-bit configurations, `pthread_rwlock_t` needs 92 bytes
without `CONFIG_PTHREAD_MUTEX_TYPES` and 96 bytes with mutex types and
robust-capable mutexes. The latter includes `CONFIG_PTHREAD_MUTEX_BOTH` even
when `CONFIG_PTHREAD_MUTEX_DEFAULT_UNSAFE` selects the default behavior:
the native mutex still retains its robust fields and recursive count. The SDK
reserves 96 bytes for this opaque rwlock. Other layout-changing settings,
including mutex backtrace storage, still require the effective target check.
After linking, the ABI comparison gate checks the selected target libc types
against the native headers before accepting the build. A rejected comparison
still writes `abi-report.json` with the measured native/Rust values and the
build inputs. Its size and alignment
coverage of `pthread_rwlock_t` establishes layout compatibility, not priority
donation behavior for Rust `RwLock`. The owner fixture exercises ordinary Rust
mutex donation, nested ownership, release and reuse. A new or external SDK,
binary native component, or additional
native feature still needs matching ABI and runtime qualification; the default
does not establish the protocol of every opaque native lock. Physical target
timing, contention under product load, and stack/heap costs remain separate
qualification work. Existing receipts retain their original source and policy
claims rather than acquiring the new default during replay.

## Native qualification settings

NuttX uses a size-optimized Rust standard library and immediate panic abort by
default. Use `cargo nxrs build --panic-diagnostics ...` for formatted panic
reports and full backtrace support. An explicit trace-only setting retains
panic reports unless immediate abort is also selected. When backtraces are
enabled, trace-only reports show raw addresses. The effective settings are
recorded with the build settings.

The CoreS3 `m5stack-cores3-dual-imu` profile and its `m5stack-cores3-stamp-catm`
child inherit the immediate-abort default. Their release images do not retain
formatted panic reporting. `--panic-diagnostics` selects reporting for a
diagnostic build. An explicit trace-only reporting selection has different
defaults; check `build-policy` with the actual build flags instead of inferring
the result from a profile name.

`panic = "abort"` selects termination instead of unwinding; it does not itself
skip payload formatting or the panic hook. In the pinned std source a dynamic panic
payload can allocate a `String` before a custom hook runs. Panic reporting also
uses thread-local state, the hook lock, the backtrace lock and output I/O.
The trace-only backtrace patch removes its unnecessary working-directory lookup
and path allocation; it does not make the whole panic or OOM path heap-free.
The current SDK's immediate mode selects `-C panic=immediate-abort` and reaches
`core::intrinsics::abort` without Rust panic reporting. Its target instruction
and exception handling need separate qualification. The ordinary reporting
`panic=abort` runtime instead reaches libc `abort()`, which the pinned NuttX
implements with `_exit(EXIT_FAILURE)`. Neither establishes a guaranteed MCU
reset. See the [pinned audit](history/2026-11-29-formatting-failure-paths.md)
for source and linked-image evidence and remaining requirements.

For an instrumented build, set `diagnostics = true` in the profile's
`[build]` table. It enables kernel and application tracing, heap request counters,
stack high-water measurements, source symbols, and the final linker map on flat
NuttX with the default allocator. The fixed trace buffer defaults to 32768 bytes
and preserves the start. `diagnostics-trace-bytes` selects a multiple of four
from 4096 through 4194304. Optional `diagnostics-heap-backtrace-depth` selects
0..16 allocator frames (0 retains task identity only); leaving it unset preserves
the target's setting. Both options require diagnostics. Start a trace from NSH
when reproducing a problem. See
[NuttX diagnostics](nuttx-memory-qualification.md#diagnostic-builds) for commands
and how to read the results.

NuttX builds accept repeated `--kconfig-enable SYMBOL`,
`--kconfig-disable SYMBOL`, and `--kconfig-set NAME=VALUE` arguments. Use native
symbol names without the `CONFIG_` prefix. Values are literal Kconfig booleans
or tristates (`y`, `m`, `n`), decimal integers, hexadecimal integers, or quoted
strings. Preserve the double quotes in a string value by quoting the complete
assignment for your shell. These inputs are recorded in build evidence, so keep
credentials and private keys out of them.

Command-line settings override profile values, subject to the profile's
assertions, BSP resource wiring, generated init settings, and
the builder's required ABI/runtime configuration, including the
[resource mutex policy](#resource-mutex-policy). Conflicting repeated requests
are rejected; repeating the same value is allowed. `--dry-run` reports the
requested values as `kconfig_overrides`. A real build verifies them again after
`olddefconfig` and retains the effective `resolved.config`; a dry run does not
establish that the target's Kconfig admits a symbol or value. The requests also
help identify cached native builds and are recorded with the build inputs.

## Firmware compiler optimization

The NXRS Cargo release profile uses `opt-level = "z"`. Per-package overrides
include `"s"` for Motion Tracker and level 3 for image processing and
detection. External Cargo workspaces choose their own release optimization
levels. [Workspace release settings](../Cargo.toml)

For NuttX, `size-optimized = true` in the profile's `[build]` table enables
fat cross-crate Rust LTO and sets debug metadata to level 0, or level 1 for a
diagnostic build. When size optimization is off, the frontend sets
`lto = false` and debug metadata to level 1. `--size-optimized` selects the
same policy when the profile leaves it unset.

Size-optimized ESP32-S3 NuttX builds also default to compact LLVM inlining.
The frontend passes `-Cllvm-args=-inline-threshold=0` to rustc, so more calls
share a single compiled body. This code-generation policy applies to the
Rust code compiled for the firmware, including application code and
dependencies. Set `compact-inlining = false` in the profile's `[build]` table
to compare with LLVM's standard policy. Keep the other build settings fixed.
The effective choice is recorded as `compact_inlining` in `provenance.txt`.

### Measured effect on Motion Tracker

Two CoreS3 + Stamp CatM builds at NXRS revision `1311c022` used the same
ESP Rust 1.100.0.0 toolchain and byte-identical resolved NuttX configuration.
Changing the LLVM threshold saved **58,860 B of linked flash (6.5%)**.
The original comparison reported a similar reduction. [Original measurement](https://github.com/yongkyuns/nxrs/pull/531)

| Measurement | Standard inlining | Compact inlining |
| --- | ---: | ---: |
| Executable flash | 756,928 B | 697,332 B |
| Read-only flash | 67,600 B | 68,336 B |
| Total linked flash | 905,032 B | 846,172 B |
| Static RAM | 153,908 B | 153,908 B |

The `.flash.text` section shrank by 59,596 B and `.flash.rodata` grew by
736 B. The communications worker and tracker loop shrank by 18,796 B and
17,580 B respectively. Those functions include inlined code from dependencies.
In the compact build, nine sites share one 107-byte display bounds check, and
six sites share one 119-byte telemetry cleanup function. [Display bounds check](../hal/display/src/graphics.rs) · [Telemetry cleanup](../service/navigation/src/telemetry/export.rs)

The gain depends on the compiler settings and workload. A later matched
CoreS3 + Stamp CatM comparison at `50260e5f` used `opt-level = "s"` for the
tracker and saved 6,176 B of linked flash (842,368 B to 836,192 B). Static RAM
was 158,036 B in both builds.

In the `1311c022` comparison, the tracker loop's own stack frame grew from
6,160 B to 6,288 B. The ESP32-S3 coexistence workflow checks stack usage and full-rate BLE export
under cellular load in QEMU. CI also checks linked flash, unpadded image size,
and static RAM for the ESP32-S3 RAM controls and CoreS3 sensor build. Peak
stack use and timing on physical hardware remain separate measurements.

### ESP32-S3 Simple Boot flash layout

Flat, unsigned ESP32-S3 NuttX Simple Boot builds automatically try to
reduce flash padding. The build measures the ROM-loaded prefix and relinks
flash code at the first suitable offset. It keeps the stock layout if that
offset needs another MMU page, fails validation, or leaves the binary the
same size or larger. The build record includes the selected IROM page offset.
Encrypted images, PSRAM-mirrored code or data, and multi-image flash layouts
use native packaging.

## Cargo component selection

Components are ordinary Cargo packages. Additive Cargo features may enable
optional algorithms, formats, integrations and driver code. App/service code
remains platform-free; OS selection stays at HAL module/factory boundaries.
`probe` remains the diagnostic opt-in. An explicit diagnostic profile selects
the existing probe features declared by consumed providers; ordinary builds do
not add them. The detector's model features
still follow the selected product profile.

A package declares its existing diagnostic entry point through
`[package.metadata.nxrs] diagnostic-features = ["probe"]`. Catalogues forward
that feature through ordinary weak Cargo edges such as `nxrs-imu?/probe` and
`nxrs-gnss?/probe`. The build controller queries Cargo again after feature
selection. This supports renamed and detached composition dependencies while
leaving unused optional capabilities absent. A consumed provider without an
enabled forwarding route fails with a diagnostic rather than silently omitting
its requested probes. Completed build and editor receipts record the selected
`diagnostic_features` alongside the driver and model features.

Keep optional product feature requests in the profile or its overlays. For
example, `[cargo.features]` with `probe = true` requests the existing app
feature. Each feature merges by name in inheritance and overlay order. A
later `false` removes the earlier request. `[cargo] default-features = false`
disables the entry package's default features. Required software dependencies
and their features stay in Cargo manifests. Cargo features are additive, so a
profile cannot disable a feature required by a dependency. HAL bindings and
detector models continue to select their own implementation features.

`build` accepts repeated `--features` (or the compatible `--feature` spelling)
with comma- or space-separated values, plus `--no-default-features`, for
explicit experiments. These add to the resolved profile requests. Native,
NuttX and Web builds use the same feature selection. Cargo owns dependency
and feature semantics, including dependencies' own defaults.
The controller queries Cargo's production graph using that complete build command,
including the real target/compiler and any Cargo configuration. Cargo resolves
optional and target dependencies, aliases and workspace inheritance. A profile's
detector model is added through the app's enabled direct detector dependency; the
model is not forwarded through services or selected in an app manifest. An
external transitive-only detector cannot be given a feature by Cargo and fails
with a direct-dependency diagnostic.

Dry runs reject backend-incompatible switches before any build starts. Their
`dependency_resolution` is `pending`, with null `model_features`, `driver_features` and `capability_features`.
Resolving a NuttX custom target waits for its actual compiler and target spec.
Completed builds record the selected production packages and their effective
features in `dependency_resolution.package_features`, along with the model and
driver feature requests added by the frontend. `config show` and the editor's
F4 view resolve the same graph using the target compiler and effective NuttX
configuration. If the compiler environment is unavailable, component resolution
is marked pending. The `capability_features` report records
optional adapters added from a consumed package's
`package.metadata.nxrs.profile-features` table. Each key names a HAL capability
and each value is a table with `feature` and `consumer-feature`. Both
name ordinary declared Cargo features. The consumer feature must select the
independent software operation that needs the adapter. Only bound capabilities
are selected. The firmware entry package declares the adapter owner as a direct
dependency, including when the entry embeds an application as a library.
Explicitly forcing an unbound adapter is rejected.
The `driver_features` report includes
the catalogue's required resource features as well as chip features.
Dry runs do not claim compiler, SDK, binary-target or physical-resource qualification.

The IMU catalogue's `bmi270` and `lsm6dso` features and the GNSS catalogue's
`ubx` feature enable optional NuttX drivers. `cargo nxrs build` requests the
features for the configured devices in each consumed catalogue. For example,
`cargo nxrs build event_demo-cores3` selects BMI270 and UBX.
These are internal dependency switches; use `cargo nxrs build` for NuttX profile
builds rather than setting chip features manually. Mixed IMU profiles select both
drivers. Host driver tests compile the implementations through dev-dependencies.

The composition package also maps bus kinds to declared features with
`package.metadata.nxrs.resource-features`. Required resource features join the
same Cargo feature proposal: I2C-only, SPI-only and mixed IMU profiles select the
corresponding adapters. An unconsumed capability activates neither its drivers
nor its resource features. Prepared native helpers follow the resulting graph;
final linked code and data still require image-level evidence. Feature names
belong to the catalogue, not a global allowlist.

The isolation audit uses full Cargo package metadata and observed compiler
artifacts. It checks target packages separately from host build tools, retains
registry packages, rejects unknown artifact identities, and records the observed
sets. `provider-selection.json` describes profile bindings, including available
bindings that an application may not consume; it is not a compiled-package list.

The event-demo workflow also checks its two existing CoreS3 images with the
test-only `tools/check-device-closure.py` audit. After building the stock BMI270
profile and `tests/host/fixtures/lsm6dso-overlay.toml` into their separate output
directories, use the pinned target tools to inspect the completed pair:

```sh
source target/qemu-tools/environment.sh
python3 tools/check-device-closure.py \
  --bmi270-out target/firmware/event-demo/cores3 \
  --lsm6dso-out target/firmware/event-demo/cores3-lsm6dso \
  --revision "$(git rev-parse HEAD)" \
  --report target/firmware/event-demo/device-closure.json
```

This audit binds the selected packages, prepared configuration and target Cargo
artifacts to the successful build's hashes and actual Rust/final ELFs. Its
report includes identifiable permanent device objects and their symbol sizes;
it does not treat absent symbol names as sufficient driver-exclusion evidence.
Evidence from both build directories and the report is retained in the
`event-demo-esp32s3-nuttx` CI artifact. See the
[D5 evidence scope](peripheral-composition-plan.md#paired-cores3-linked-device-evidence)
for the limits of this paired test.

A separate job in the same workflow builds a finite composition matrix using
the qualification-only consumers under
[`tests/nuttx-std/device-composition`](../tests/nuttx-std/device-composition/README.md).
Every case declares two IMUs and one GNSS receiver. The two IMU-only builds use
two BMI270 instances and a BMI270/LSM6DSO pair respectively; the GNSS-only build
uses the mixed profile with the IMU capability unconsumed. Separate packages
keep the normal Cargo dependency graph specific to each capability.

After the three builds, the same checker accepts the complete matrix as an
alternative to its original pair:

```sh
source target/qemu-tools/environment.sh
python3 tools/check-device-closure.py \
  --same-model-out target/firmware/device-composition/two-bmi270 \
  --mixed-out target/firmware/device-composition/mixed-imu \
  --gnss-only-out target/firmware/device-composition/gnss-only \
  --revision "$(git rev-parse HEAD)" \
  --report target/firmware/device-composition/device-matrix.json
```

The matrix checks the exact selected driver packages and native helpers, alias
accessors, and per-instance objects in both Rust and final NuttX ELFs. Final
objects must occupy distinct, non-overlapping address ranges. An unconsumed
capability must contribute no NXRS target packages, native helpers or device
objects, even though its devices remain in the resolved profile. The CoreS3
profile still configures native NuttX I2C/GPIO facilities; this check makes no
claim that those OS facilities are removed.

The `device-composition-esp32s3-nuttx` artifact retains all three evidence bundles
and `device-matrix.json`. These sequential cross-links establish linked
composition and storage evidence. Physical acquisition, complete allocation
accounting and simultaneous builds using different profiles retain their
separate qualification requirements.

## Incremental builds and evidence

Normal builds preserve Cargo output. NuttX also retains its configured native
trees and private SDK, and Web retains its private SDK, when a completed build's
inputs and retained bytes still match. The identity includes profile/Kconfig,
project-owned board files, entry settings, user features, pinned upstream/patch inputs, selected SDK and
compiler, and the build controller. Cargo and Make still run on every invocation;
they decide which compilation units are fresh. Generated files retain their
modification time when their content is unchanged.

Use `--clean` to discard owned compilation state and build again. Incompatible
configuration or SDK inputs also invalidate the retained configuration. A build
removes its completed-cache marker before work starts and writes it only after
all required checks succeed, so an interrupted build cannot qualify the next
reuse. A changed retained native header or private SDK file invalidates that
completed state.

Success evidence has a separate lifecycle. Each invocation removes prior image,
ABI, source-selection and build-input records and regenerates them from its Cargo
messages and actual artifacts. If Cargo reuses the Rust executable, its previous
linker receipt is accepted only with the completed cache and the exact executable
digest; `link-reuse.json` identifies that reuse. The native image is inspected
again. A failed rebuild leaves no current success bundle. Web recreates `site/`
and chooses its JS/WASM pair from the selected binary's Cargo artifact, so old
outputs from another binary cannot become the new site.

`tools/build/tests/nuttx_helper_ownership.rs` executes real Cargo and the host
C compiler to check unchanged freshness, same-path header/source changes and
exclusion of an unconsumed helper. `native_header_freshness.rs` retains the TLS
and detector checks, including changed symlinked architecture headers. These are
build ownership tests; target libc ABI and physical device behavior retain their
separate qualification gates.

### Concurrent profile qualification

`tools/qualify-concurrent-builds.py` exercises two different resolved CoreS3
configurations through the normal build frontend. The base profile selects a
BMI270 at address `0x68` on `/dev/i2c0` at 400 kHz. The existing LSM6DSO overlay
selects address `0x6a` on `/dev/i2c1` at 100 kHz. Both retain the UBX GNSS on
`/dev/ttyS1` at 921600 baud. The firmware application and service code is identical.

Prepare the pinned toolchain and NuttX submodules before starting the test,
using the prerequisites of the existing ESP32-S3 CI job. Run from a clean Linux
x86-64 checkout at the revision to be qualified:

```sh
python3 tools/qualify-concurrent-builds.py \
  --out target/firmware/event-demo/concurrent-profiles \
  --revision "$(git rev-parse HEAD)"
```

The output parent must be fresh, ignored by Git and below this checkout's
`target/`. The runner first compiles one source-bound frontend with native
Rust/Cargo 1.100.0, then launches both builds with two Cargo jobs and two NuttX
jobs per build. Both children use the installed host toolchain for Cargo
catalogue discovery. Each child owns its NuttX/apps trees, patched Rust SDK, generated
configuration, native helpers, Cargo output and firmware. The installed tool
bundle and pinned upstream source remain shared inputs. Shared Cargo-target and
patched-sysroot overrides are rejected. Install or update tools before the pair,
never while either child is running.

Qualification requires both child processes to remain alive before and after a
complete observation of both prepared input sets. The checker compares each
resolved graph and generated construction against fixed case expectations,
checks native bus/pin configuration and helper ownership, and requires the
observed inputs to remain unchanged after both builds succeed. It also checks the configuration actually
consumed by Cargo, selected and excluded target drivers, private SDK and linker
paths, source versions, final ELF types and file hashes. A shared path,
wrong-profile configuration, early child exit, build failure or deadline expiry
fails the test. Failed or interrupted orchestration retires both process
groups and retains logs plus an incomplete diagnostic record.

Successful runs publish `concurrent-builds.json` and a finite `evidence/` bundle
only after the checker has replayed a copy of that bundle. The bundle contains
the required receipts, generated and consumed configurations, native archives,
referenced native inputs, frontend, logs and final firmware. It excludes the
full SDK and Cargo intermediates. To replay a downloaded or moved bundle, use a
clean checkout of the report's exact source revision and give both relocated
output roots:

```sh
python3 tools/check-concurrent-builds.py \
  --report /path/to/evidence/concurrent-builds.json \
  --repo "$PWD" \
  --bmi270-out /path/to/evidence/bmi270 \
  --lsm6dso-out /path/to/evidence/lsm6dso
```

The event-demo ESP32-S3 CI job runs both profiles concurrently, applies the
existing firmware footprint limits to the BMI270 image and checks device closure
on both linked images. The `event-demo-concurrent-profiles` artifact retains the
qualification bundle and its output ownership receipts. The test verifies
that the builds overlap while their prepared inputs are isolated and that both
link successfully. D5 and S8 cover CPU parallelism, speedup, static device
sizes, runtime allocation and physical sensor concurrency separately.

## Native helper ownership

The NuttX controller configures Make and generates target headers before invoking
Cargo. A Make target exports its C compiler, archiver and flags into
`native-context.json`, with the target and configured-header digest.
The controller precompiles consumed NuttX resource and HAL ABI archives according
to profile admission and Cargo-selected features. Package adapters validate and
link them; missing or stale preparation fails with a rebuild diagnostic. Native
compiler environment variables must be exported before invoking the frontend,
not set only in Cargo configuration. SDK preparation retains its own build path.
NuttX owns OS drivers and registration. The low-level kernel ABI harness retains
its partial HAL fixture without a board selection; it is not a product profile.

The controller checks current compiler dependencies before reusing an archive,
including headers that newly take precedence in the include search path.
`provider-selection.json` records the prepared archive paths and hashes.
Concurrent NuttX builds use separate output directories.

Helpers for optional functionality follow the owning package's Cargo feature
through `package.metadata.nxrs.platform.<os>.required-features`; the detector's
PICO compute context is one example. This gate does not select an OS or admit a
capability. Header, source and native-context changes are Cargo build inputs.
Profile-wide helper enumeration has been removed. Explicit `--target-c-source`
inputs are reserved for qualification/application integration code, not production
HAL helpers. Link maps and symbol checks still establish what the image retains.

## External applications and package boundaries

An external product has its own workspace, lockfile and handwritten `main()`.
Pass its manifest to the same frontend and select the NXRS profile/SDK root
explicitly with `--workspace-root`. NuttX builds use this frontend, including
external products and qualification apps. Portable library tests and explicit host
fixtures may use Cargo directly; `NXRS_SDK_ROOT` supplies their profile root.
In-checkout builds can discover it. The SDK
root provides profiles and pinned native inputs and need not be the application's
Cargo workspace. No source path outside an ordinary dependency package supplies
its build script or production Rust modules.

The selected application's Cargo workspace may declare
`workspace.metadata.nxrs.device-catalogue` to use a product-owned composition
package instead of the SDK default. Driver discovery supports renamed optional
NuttX path dependencies and Cargo-normalized workspace inheritance. Receipt
revalidation retains the selected product manifest and workspace metadata, so
all adapters resolve the same catalogue. Its manifest, inherited declarations,
driver manifests and binding files are tracked inputs. See the
[composition guide](../platform/README.md#own-the-catalogue-in-an-external-product)
for the declaration and normal build command. Catalogue sources remain local
path packages; remote driver sources need a future resolved-package integration,
not a second Cargo resolver.

Worker lifetimes and readiness come from the internal `nxrs-acquisition`
dependency in `shared/acquisition`. Native preparation follows the consuming
HAL's Cargo graph.
Linux Wi-Fi and BLE share the `nxrs-linux-gio` package and one private GIO native
archive; radio schemas and device policy stay in their HALs. Unbound and mock
builds do not compile the GLib helper. `tests/host/test_external_consumers.py`
copies only declared normal/build dependency packages to a detached location,
generates a new lockfile, and exercises renamed dependencies, real replay,
recording and UDP, mock sensor joins, and joint Linux radio linking. It also
rejects profile use without an explicit SDK root in that detached location.
This establishes external application/package composition, not a crates.io
publication contract or new device qualification.
