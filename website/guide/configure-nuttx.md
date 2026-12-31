# Configure NuttX

Use `cargo nxrs config` to edit the native settings for the application and profile you intend to build. Initialize the pinned NuttX sources in the SDK first. Run the command from your application directory, or select an application explicitly from the SDK checkout.

On macOS, NXRS uses `python3` and downloads any missing pinned Kconfig tools to `target/nxrs-config` on first use. The cache works offline after the download. On other hosts, install the [NuttX host tools](https://nuttx.apache.org/docs/latest/quickstart/install.html). From the SDK checkout, run `python3 -m pip install -c tools/build/nuttx/python-constraints.txt kconfiglib` in the Python environment used by `olddefconfig`.

**Save & sync also needs the target's compiler and SDK** to prepare build inputs. The [firmware setup](firmware.md#prepare-ubuntu) supplies these for the ESP32-S3 tutorial.

```sh
cargo nxrs config event_demo-cores3
```

With no arguments, the terminal command offers application and NuttX target choices. From an application directory, it infers the Cargo package. Use the same `--manifest-path`, `--target`, and ordered `--overlay` arguments as your build for an external application or product variant. `cargo nxrs config --help` lists selections and examples.

Press **F3** to browse NuttX product profiles in the editor. Type a profile or board name to filter the list, then use ↑ and ↓ and press Enter to open a profile for the current application. The editor keeps your command-line overlays and checks that the selected profile works with them. If you have unsaved edits, you can cancel and save them first. A failed switch leaves the current profile and draft open.

Save & sync uses the selected profile's usual output directory under `target/build`. An explicit `--out` applies to the profile selected at launch.

## Edit a native setting

1. **Find a setting.** The editor opens at the top of the NuttX menu with the prompts available in the current configuration. The table aligns setting names, effective values, and status. Group rows open another menu. Use ↑ and ↓ to move, Enter or → to open a group, and ← to go up. Press `z` to show unavailable prompts. Use `g` to jump to a group, or `/` to search globally by prompt or native symbol, such as `CONFIG_DEBUG_ASSERTIONS`. Escape returns to the menu you were browsing. On a setting, press Enter to read its details and see the exact symbol name.
2. **Understand its state.** The summary shows the effective value and any restriction on editing. Press `p` for the relationship map. Its arrows show condition inputs, incoming and outgoing `select` and `imply` rules, and settings that reference this setting in their conditions. Use Enter to follow a link and Escape to return. Press `t` for the exact native expressions, defaults, and source locations.
3. **Make an edit.** Press Space to change the value. NuttX evaluates dependencies and permitted values; a requested value that cannot take effect appears as a problem. Edited settings are marked in the list. Press `c` to toggle the Changed filter for settings requested in the current draft.
4. **Review and save.** Press `r` or uppercase `S` to review. Blocking problems appear first. The bar chart counts effective value changes by top-level NuttX group after resolution. A setting with several locations counts once. Check the destination files and before-and-after values, then press `S` in Review to save and sync. After success, the saved configuration becomes the new baseline for later edits.

**Location** shows where NuttX organizes a setting. **Requires** shows the condition that restricts it. **Enabled by** lists other settings currently selecting its value. A link in the map can be conditional, including alternatives and negated inputs. Use the chart and value changes in Review to see what actually changed in the draft. **Owned by** identifies read-only values supplied by build requirements or resources. Supported I2C and UART pin edits update their owning resource field in the profile or overlay.

Tab switches between Settings and Detail; the active pane is emphasized. Escape closes a popup, returns from a detail or prerequisite, or clears a list filter. It never quits the editor. Use `d` to remove an ordinary native override; for a resource pin, it discards that pin's unsaved edit. Press `q` or Ctrl-C to quit; unsaved edits require confirmation before being discarded. Previously saved edits remain.

The Changed view tracks your draft requests. Pending values appear immediately while NuttX resolves the latest draft in the background. You can navigate and edit settings that were available in the last resolved configuration. Newly enabled settings become editable when their native conditions resolve. Review may show additional effective changes. Save & sync becomes available after the latest draft resolves.

In a terminal that reports mouse input, click the toolbar, a group or setting, a profile layer, or a row in a picker. Use the wheel over a list to move its selection, or over details and Review to scroll. Click a setting to view it, then press Space to edit. The activity indicator names the current background task and clears when it finishes. Set `NO_COLOR=1` to use text and emphasis without syntax colors.

## Edit a profile or overlay

Press **F2** to list the TOML profile and overlay files in the order NXRS applies them. Open a layer, then choose a section. Each section groups fields under one top-level TOML key. **General** holds fields that are outside a table. The settings table aligns names and values, and the inspector shows the selected field's full value, source, and edit status. Use Tab to focus and scroll the inspector. Space edits an existing value or list entry using TOML syntax. Review shows the file that will change. An inherited file may be shared by other profiles. Session selectors such as `extends` and `overlays` are read-only in this view.

Press **/** to search all loaded layers or **f** to filter one layer. Match field names, values, source paths, or direct `CONFIG_*` symbols. Results update as you type. Enter keeps the results so you can edit a match. Escape cancels typing or clears the results. The selected result shows its source file.

Fields that directly name a native symbol show its `CONFIG_*` name. After editing a field, press **i** to compare the current draft with the same draft without that edit. A later overlay can override the field, and settings used only by the Rust build can leave the Kconfig values unchanged. Use **d** to discard an individual field edit. Review shows the combined effects of the full draft. Press F2 to return to the native menu.

Press **F4** to inspect the resolved configuration, including inherited profile
values, HAL bindings, build and resource budgets, and Cargo's selected production
packages and effective features. Open a section or search with `/`. The worker
resolves Cargo on demand using the selected target compiler. If the SDK is
unavailable, the view shows the feature requests and explains why component
resolution is pending. F2 opens the authored settings for editing. The NuttX
menu continues to show effective native settings. `cargo nxrs config show`
provides the same combined report as JSON.

<span id="resource-mutex-defaults"></span>

For the native mutex policy and its scheduling implications, see [Services and concurrency](services.md#bound-execution-and-interference).

## Where settings are saved

The native board `defconfig` supplies the board defaults. When maintaining a
custom board, put shared hardware and native defaults in that file. NXRS checks
its authored values against the native board configuration before checking the
selected product. The configuration inspector shows the board setting and any
profile override. Additional product settings go directly into the profile or overlay:

```toml
[kconfig.values]
DEBUG_FEATURES = true
DEBUG_ASSERTIONS = true
RAMLOG_BUFSIZE = 4096
```

Use the symbol name without `CONFIG_`. A boolean maps to `y` or `n`, and an
integer maps to the native decimal literal. Use a string for other native
literals such as `"0x03"`, `"m"`, or `'"/dev/kmsg"'`. These explicit requests
must take effect in NuttX. Kconfig derives values such as the SPIRAM size from
native hardware choices. Use `cargo nxrs config show` to inspect those values.
The build also checks mandatory settings owned by capabilities and BSP resources.

The editor saves an ordinary change in the selected profile, or in the active
overlay that already supplies the setting. Review shows the exact destination.
Removing an override reveals the inherited value. Existing `.conf` inputs
remain supported for imported native fragments. NuttX still produces its own
`.config` during resolution.

## Check, build, and recover

Scripts use explicit selections and the same native resolution as the editor:

```sh
cargo nxrs config check event_demo-cores3
cargo nxrs config show event_demo-cores3
cargo nxrs config explain CONFIG_DEBUG_ASSERTIONS event_demo-cores3
cargo nxrs build event_demo-cores3
```

`check` reports configuration problems; `show` prints JSON; `explain` describes one setting's dependencies and ownership. The ordinary build consumes the saved profile, overlay, and resource inputs. Save & sync refreshes prepared inputs and any [Zed context](../../docs/editor-setup.md) already bound to that output directory; select that context once with `cargo nxrs editor --build-dir <path>`.

**Saved; sync failed** means the source edits are already present. Fix the reported compiler, SDK, or preparation problem, then press `S` again in review to retry. External source edits require reopening the selection before publishing another draft. If a source publication was interrupted, run `cargo nxrs config recover` before reopening. A save with no changes leaves sources and the existing build cache untouched.
