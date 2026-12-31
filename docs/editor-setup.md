# Zed platform setup

An editor needs the same target choices as the build to show the right device bindings and compiler errors. For host code, select the desktop OS. For NuttX, the editor needs the resolved firmware configuration and target build inputs.

In Zed, run **task: spawn** and choose **Nxrs editor: Select app and target**.
Choose an application, then a compatible target. The task resolves the same
configuration as `cargo nxrs build <app-target>`, checks Cargo metadata and build
scripts, and activates it while you continue editing. Prepared NuttX inputs are
cached under `target/editor/<app-target>/`.

The terminal equivalent is `cargo nxrs editor select`, or select directly with
`cargo nxrs editor select motion_tracker-cores3`. Host targets are available on
the matching host OS. NuttX targets use the installed cross tools. Browser editor
preparation is not supported.

For general host editing, `cargo nxrs editor host` also loads the independent
Cargo workspaces in `website/examples/`, so navigation works between tutorials
and NXRS crates. Selecting a specific app and target returns to the main
workspace with the app's build configuration.

The preparation uses the same installed target tools as ordinary Nxrs builds.
Configure any target-specific tool environment in the ignored
`target/editor/<rust-target>.env.json` file as a JSON object of environment
variable names and string values. For example, an ESP32-S3 native SDK setup
can supply `PATH`, `RUSTC`, `NXRS_ESP32S3_NATIVE_TOOLS` and
`NXRS_QEMU_TOOLS_DIR` there. See [Build system](build-system.md#inputs-and-outputs)
for SDK requirements. SDK installation is a prerequisite.

**Nxrs editor: Show active selection** reports the current app-target.
**Nxrs editor: Check active selection** (or `cargo nxrs editor check`) verifies
Cargo metadata and the build-script command after a checkout or configuration
change. The CoreS3 CI build runs the same checks against its prepared inputs.
The macOS CI job checks the host and tutorial workspaces, then uses rust-analyzer
to resolve Blinky's timer call to the timer HAL.
If the selected inputs are stale, use **Select app and target** to prepare them again.

For qualification or an explicit configuration, use **Nxrs editor: Select explicit profile**
or `cargo nxrs editor --build-dir <path>` to activate a prepared NuttX build.
Existing prepared directories such as `target/editor/cores3` are available through
the explicit-profile task. The chosen build supplies its
resolved profile, derived features, configuration, compiler, native headers and
prepared resources. The application must belong to the NXRS workspace.

The editor command defaults to Zed's managed rust-analyzer for inactive
`cfg_if::cfg_if!` branch dimming. Rust 1.90's rust-analyzer misses macro
branches, and newer versions can miss or partly dim branches in longer
selectors. To confirm the active provider, use Go to Definition on `selected`
in the HAL's `src/platform/mod.rs`. Run the editor command for your profile
again to apply the default to an existing checkout.
See [Zed's Rust language server settings](https://zed.dev/docs/languages/rust#binary).

The WROOM camera profiles leave IMU unbound. To navigate the NuttX IMU provider,
select `esp32s3-devkit-imu-qualification` from **Nxrs editor: Select explicit profile**,
then choose `tests/nuttx-std/imu-qualification/Cargo.toml`.

## C and Objective-C

Select an editor profile once to install the project clangd settings.
Run `python3 tools/setup-clangd.py` from this checkout, then run
`editor: restart language server` from Zed's command palette (or reopen the
project). Project settings enable clangd's configuration support.

The script generates an ignored `.clangd` and `target/clangd/compile_commands.json`.
On macOS it discovers the installed SDK through `xcrun` and configures the native
HAL bridges with their include paths and Objective-C ARC, matching the native
build. Real diagnostics remain enabled for these sources and portable C files.
Rerun after moving the checkout, updating Xcode, or adding a native source.

NuttX requires a configured build's generated headers, board configuration,
compiler flags, and target headers. Empty submodules or host SDK includes cannot
provide these. Diagnostics and background indexing are therefore disabled for
unconfigured NuttX, target-specific comparison, and other-host bridge sources. Syntax
highlighting and formatting remain available; semantic navigation requires the
target headers. This also hides genuine errors in those inactive files.

To enable diagnostics for target sources, capture a compilation database from
the actual configured build (for example with Bear), then run:

```sh
python3 tools/setup-clangd.py --compile-commands /absolute/path/to/compile_commands.json
```

The database must reference source files in this checkout. A database referring
to copies in a firmware build directory does not configure their originals;
capture commands for the originals or adapt the file entries while preserving
the configured build directory and include flags. Only explicitly configured
target files regain diagnostics. Cross compilers must be understood by the
installed clangd; compiler-specific flags may need adjustment. Linux native
bridges also need their real build database for pkg-config include flags.

This setup configures editing only; it does not qualify NuttX ABI or hardware.
See the [Zed C documentation](https://zed.dev/docs/languages/c) and
[clangd configuration reference](https://clangd.llvm.org/config).
