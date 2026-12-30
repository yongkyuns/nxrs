# Build and platform selection

For ordinary builds, choose an application and a target. The application determines what runs. The target identifies the hardware, operating system and toolchain. NXRS resolves the configuration from those inputs and validates the application's requirements before preparation.

`cargo nxrs` is a host tool in `tools/build`. It prepares the SDK, invokes Cargo and NuttX, and checks the resulting artifacts. It can also sign and package images. Its own dependencies stay on the host. For a first build and boot, use the [firmware walkthrough](../website/guide/firmware.md).

```sh
cargo nxrs targets --all
cargo nxrs build motion_tracker-cores3 --dry-run
cargo nxrs build motion_tracker-cores3
```

The identifier is `app-target`, with underscores for words inside either field. Equivalent named
options are `--app motion-tracker --target cores3`. Each target has a default profile. An
application can select an existing variant through `app/<app>/targets.toml`. Use `profile_` to
select an exact configuration name when it also matches a normal target. The compatible
`--platform` and `--profile` options remain available. See [profiles and
overlays](../website/guide/profiles.md) for configuration inspection and changes.

A dry run validates declared configuration and required-capability admission. The real build
also validates native settings, generated inputs and artifacts. Test profiles under
`tests/profiles/` select explicit mock or simulated devices. Host contract builds can use Cargo
without a selected profile. Hardware qualification depends on the actual target and workload.

## Nordic application-core link qualification

The [nRF5340](../platform/nuttx/nrf53/nrf5340/profile.toml) and [nRF52840](../platform/nuttx/nrf52/nrf52840/profile.toml) profiles use the ARM hard-float Rust std path. The nRF5340 application core has 1 MiB flash and 512 KiB SRAM; nRF52840 has 1 MiB flash and 256 KiB SRAM. Native controller/host linkage is covered by the [Nordic RPTUN fixture](../tests/nuttx-std/nordic-rptun/README.md). The RTC qualification profile exercises tickless idle and long alarms. Link and emulator tests establish only the paths exercised. Physical Nordic wake latency, current, radio and peripheral behavior require board tests.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/build-system.md#nordic-application-core-link-qualification).

<span id="accepted-follow-up-and-current-behavior"></span>

## Build preparation and device construction

[Static device composition](peripheral-composition.md#static-device-composition) defines the shared build preparation, additive driver features and canonical device ownership. The frontend prepares validated inputs before Cargo compiles the selected graph; package adapters consume them. Keep native source with its runtime owner and reject stale or cross-profile generated inputs. Use the same preparation path for in-tree and external applications.

## Shared declarative sensor preparation

The [device catalogue](../platform/device/README.md) imports driver-owned binding declarations
through optional dependencies with device metadata. The shared renderer validates resources and aliases and
generates typed construction for the consumed devices. `configure_composition()` checks the
immutable handoff and copies generated inputs into package `OUT_DIR`.

The handoff is keyed by resolved profile, compiler target, package inputs and generator
revision. `provider-selection.json` records the handoff; `resolved-composition.binding-inputs`
records binding paths and hashes. Changed catalogues, dependencies and resource mappings
invalidate it. Unchanged generated files retain their timestamps. The build checks direct
construction-module use in selected local production consumers; this is a source audit and does
not expand generated code or macros.

Use [static-device
composition](peripheral-composition.md#static-device-composition-preparation-and-generated-input-handoff) for the
detailed workflow and [peripheral composition](peripheral-composition.md) for the configuration
schema.

## Configuration and ownership

For a conventional Cargo binary in `src/main.rs`, NXRS defaults to the package
name. A single explicit `[[bin]]` also supplies the binary name. NXRS derives the
shell command from the binary name (replacing hyphens with underscores), uses
priority 100 and reserves a 32 KiB entry stack. Optional firmware metadata
overrides the binary, command, priority and stack size. Optional `required-capabilities` metadata supplies early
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
aliases and ordered overlays. Its [implementation plan](peripheral-composition.md#composition-qualification)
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
CoreS3 uses this mechanism for its source under `platform/nuttx/esp32s3/cores3/board/`.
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

Relative build paths (`--manifest-path`, `--out`, `--overlay`, `--html` and
`--target-c-source`) use the current directory outside the SDK. Inside the SDK,
or when using `--workspace-root <path>`, they use the SDK root. This also applies
to profile and config selection. Command help, including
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

The build checks that the final native configuration satisfies the requests and
the settings owned by profile choices such as `board`, `cpus`, memory placement,
settings write policy and BSP resources. Kconfig computes derived symbols
from their native choices. For example, select
`ESP32S3_DATA_CACHE_LINE_32B = true` and inspect the effective cache line size
with `cargo nxrs config show`. Tests can check derived results for specific
qualification scenarios.

Use the reserved string `"default"` to release an inherited request when the
selected variant no longer needs it. The editor's reset removes a local
assignment, revealing the inherited value. Use `[kconfig.values]` for product choices, and
native Kconfig or the existing build and BSP checks for derived and mandatory settings.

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

Every NuttX profile declares math requirements, directly or through inheritance. For example,
Cortex-M33 supports hardware single precision and uses software double precision:

```toml
target = "thumbv8m.main-nuttx-eabihf"

[math]
library = "toolchain"
f32 = "hardware"
f64 = "software"
software-reason = "Cortex-M33 has a single-precision FPU; double-precision arithmetic uses toolchain routines."
```

| Target | `f32` | `f64` |
| --- | --- | --- |
| Cortex-M33 hard-float, Xtensa ESP32-S3 | Hardware | Software |
| Cortex-M33 soft-float qualification | Software | Software |
| AArch64 NuttX Darwin SIM | Hardware | Hardware |

Software arithmetic requires an explicit reason. The [math policy](../tools/build/src/math.rs)
validates target mode, requires `CONFIG_LIBM_TOOLCHAIN=y` and excludes competing math providers
and Rust `libm` from the runtime graph. Use the existing standard/platform math features of
dependencies. Transcendental functions still use the platform library.

Embedded partial linking selects retained math and floating-point runtime helpers from the
configured native archives. The [artifact checker](../tools/build/nuttx/check-math.py) verifies
provider identity, code generation, hard-float ABI and FPU context instructions in the actual
linked image. Darwin SIM checks `libSystem` imports. A successful build emits
`math-report.json`; failed checks remove stale success evidence. Numerical correctness, actual
timing and physical context-switch behavior need their own tests.

The legacy RV32IMAC fixture may explicitly use NuttX software math because its qualification
toolchain lacks `libm`. This exception is confined to that test and cannot be selected by a
product profile.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/build-system.md#explicit-math-requirements).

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

The ABI checker measures selected native and Rust layouts and writes `abi-report.json`,
including rejected comparisons. The [owner qualification
tests](../tests/owner-qualification/README.md) exercise priority donation, nested ownership,
release and reuse. Qualify native locks, physical timing and heap/stack costs on the intended
product.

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

The NXRS Cargo release profile uses `opt-level = "z"` and one code generation
unit. Per-package overrides include `"s"` for Motion Tracker and level 3 for
image processing and detection. [Workspace release settings](../Cargo.toml)

NuttX builds enable size optimization by default, including fat cross-crate
Rust LTO. Detached Cargo workspaces inherit the same base optimization level
and code generation unit count when those values are absent from their Cargo
release profile, merged Cargo configuration and environment. Explicit optimization
levels, code generation unit counts and per-package overrides remain available
for performance-sensitive code. Diagnostic builds retain debug metadata at
level 1; ordinary size builds use level 0.

Set `size-optimized = false` in a profile's `[build]` table to select the
standard Cargo release settings, disable LTO and keep debug metadata at level 1.
`--size-optimized` remains available for existing build commands.

Size-optimized ESP32-S3 NuttX builds also default to compact LLVM inlining.
The frontend passes `-Cllvm-args=-inline-threshold=0` to rustc, so more calls
share a single compiled body. This code-generation policy applies to the
Rust code compiled for the firmware, including application code and
dependencies. Set `compact-inlining = false` in the profile's `[build]` table
to compare with LLVM's standard policy. Keep the other build settings fixed.
The effective choice is recorded as `compact_inlining` in `provenance.txt`.

### Measured effect on Motion Tracker

Compact inlining reduced linked flash by 58,860 B (6.5%) in the matched CoreS3 + CatM build at `1311c022` with the ESP Rust 1.100.0.0 toolchain. A later build using `opt-level = "s"` for Motion Tracker saved 6,176 B. Static RAM was unchanged in each pair. Inlining can change stack depth and runtime timing; compare the complete product with the same settings and measure both.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/build-system.md#measured-effect-on-motion-tracker).

### ESP32-S3 Simple Boot flash layout

Flat, unsigned ESP32-S3 NuttX Simple Boot builds automatically try to
reduce flash padding. The build measures the ROM-loaded prefix and relinks
flash code at the first suitable offset. It keeps the stock layout if that
offset needs another MMU page, fails validation, or leaves the binary the
same size or larger. The build record includes the selected IROM page offset.
Encrypted images, PSRAM-mirrored code or data, and multi-image flash layouts
use native packaging.

## Cargo component selection

Components are ordinary Cargo packages. Additive features select optional algorithms, formats,
integrations, diagnostics and drivers. Keep app/service code platform-free and select native
providers at HAL module boundaries.

- Profile `[cargo.features]` merges by feature name through inheritance and overlays. A later
  `false` removes an earlier request. `[cargo] default-features = false` disables entry-package
  defaults. Cargo still enables features required by dependency edges.
- Build options `--features` (repeatable) and `--no-default-features` add explicit experiment
  choices. The frontend queries the actual target/compiler graph and adds the detector model
  through the declared direct detector dependency.
- `[package.metadata.nxrs] diagnostic-features = ["probe"]` admits existing diagnostics for
  consumed packages. Catalogue features forward through ordinary weak dependency edges; absent
  forwarding fails with a diagnostic.
- `package.metadata.nxrs.profile-features` names optional adapter `feature` and
  `consumer-feature` pairs for bound capabilities and selected software operation. The entry
  declares the adapter owner as a direct dependency. Forcing an unbound adapter fails.
- Driver aliases and catalogue-owned `resource-features` map the consumed device and bus
  combinations to additive features. Use the normal NuttX frontend; unconsumed capabilities do
  not activate their device packages or resource adapters.

A dry run leaves `dependency_resolution` pending. Build and `config show` use the actual Cargo
graph, recording package, driver, model, capability and diagnostic features. The editor F4 view
reads the same graph. `provider-selection.json` records available bindings, which can include
unconsumed devices. Check actual linked target packages and native helpers as well as image
contents.

The [device-composition fixture](../tests/nuttx-std/device-composition/README.md) and
[`check-device-closure.py`](../tools/check-device-closure.py) cover stock/replacement sensor
builds, two identical and mixed IMU instances, aliases and GNSS-only selection. They verify
actual target Cargo output, native helpers and final ELF objects against the build receipts. Use
the fixture for reproduction and limits. Physical acquisition and runtime memory remain separate
measurements.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/build-system.md#cargo-component-selection).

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

The [concurrent builds fixture](../tools/qualify-concurrent-builds.py) builds the same application against two sensor profiles in separate output directories. It checks overlapping execution, correct generated inputs and selected drivers, isolated native and Rust SDK state, and final artifacts. Run from a clean Linux x86-64 checkout with the pinned tools:

```sh
python3 tools/qualify-concurrent-builds.py \
  --out target/firmware/event-demo/concurrent-profiles \
  --revision "$(git rev-parse HEAD)"
```

The `event-demo-concurrent-profiles` CI artifact includes the evidence and [replay checker](../tools/check-concurrent-builds.py). Compilation overlap does not establish physical sensor concurrency.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/build-system.md#concurrent-profile-qualification).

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

An external product retains its own manifest, lockfile and ordinary Rust `main()`.
Install the frontend from the SDK checkout:

```sh
cargo install --path tools/build --locked
```

From the product package directory, use `cargo nxrs build --target <target>`.
Build, configuration and profile inspection discover the nearest Cargo package.
Build and config require an explicit package manifest or a member directory
when invoked from a virtual workspace. Use `--manifest-path` or `--bin` to select another manifest or binary.

The SDK is selected by `--workspace-root`, an enclosing SDK checkout, then
`NXRS_SDK_ROOT`, then the checkout used at installation. Reinstall the frontend
after updating that checkout. The repository Cargo aliases still work without
installation. Use `cargo firmware` in the SDK checkout to avoid Cargo’s warning
when the installed subcommand and the legacy `nxrs` alias are both available.
External packages default to their own `target/build/<app-target>/`.
In-tree applications and fixtures use the SDK's `target/build/` as before.
Generate an application lockfile with ordinary Cargo before the first firmware
build. Portable host Cargo fixtures supply `NXRS_SDK_ROOT` when needed. Declared dependency packages contain their
own source and build adapters.

The product workspace may supply its own composition crate through
`workspace.metadata.nxrs.device-catalogue`. The catalogue and driver binding declarations remain
ordinary local path dependencies, including workspace inheritance and renamed dependencies. The
[composition guide](../platform/device/README.md#own-the-catalogue-in-an-external-product)
explains the declaration, build and limitations. The [detached consumer
tests](../tests/host/test_external_consumers.py) cover dependency closure and software
operations without relying on sibling SDK sources.
