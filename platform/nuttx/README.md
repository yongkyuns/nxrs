# NuttX platforms

NuttX platforms are grouped by MCU family and board. For example,
`esp32s3/cores3/` contains the CoreS3 default profile, product variants,
custom native board files, and resource mappings.

- A board's `profile.toml` defines its default configuration. Its `profiles/`
  directory contains named variants. The board directory name is the platform
  selector, so the build command is independent of the family directory.
- `resources/<native-board-id>.toml` describes NuttX registrations, device
  paths and the Kconfig settings needed to enable them. The resolver discovers
  mappings by the native board ID in the profile's `board` field. Product and
  qualification profiles can use the same mapping.
- MCU family directories hold shared target inputs such as
  `esp32s3/linker/` for the instruction-RAM layouts.
- `sim/` holds the shared native NuttX simulator mapping used by qualification
  profiles in `tests/profiles/`.

The [device catalogue](../device/README.md) constructs Rust devices from the
resolved profile. The [build frontend](../../docs/build-system.md) prepares NuttX
and invokes Cargo and Make. See the [profile guide](../../website/guide/profiles.md)
and [NuttX device access](../../docs/nuttx-device-access.md).
