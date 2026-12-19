# Direct defmt host witness

This isolated experiment uses published `defmt = 1.2.0` and
`defmt-decoder = 1.2.0`. The producer depends only on defmt; the larger decoder
dependency graph runs on the host. Neither is a production NXRS dependency.

`workload.rs` is shared with target experiments. It contains no std calls and
exports `scalar()` (two records) and `rich()` (five records, including scalar).
The inputs and decoded messages match the text formatter control. The dynamic
`net-ready` string intentionally remains ordinary runtime data; only static
formatting metadata is removed from allocated segments.

## Reproduce

Use Rust 1.100.0 and Linux with `readelf` available:

```sh
export DEFMT_LOG=trace
export CARGO_TARGET_DIR=/tmp/nxrs-defmt-host-target
cargo build --locked --release --manifest-path tests/logging-format/defmt-host/Cargo.toml
python3 tests/logging-format/defmt-host/verify.py \
  --binaries "$CARGO_TARGET_DIR/release" --out /tmp/nxrs-defmt-host-evidence
```

`DEFMT_LOG=trace` is required to preserve the INFO workload. The upstream default
enables only ERROR. The host link retains symbols. `host-defmt.x` is
the published 1.2.0 `defmt.x.in` (MIT OR Apache-2.0), with one
`INSERT AFTER .comment` directive to extend the host's normal linker layout.
Target experiments apply the script at the final firmware link, with the
nonallocated `.defmt` output section based at address zero so ESP's image
packager omits it; the inner `. = 1` still reserves ID zero. NXRS's preceding
partial link also retains the upstream default timestamp and panic functions
until the final script can resolve their aliases. Link arguments on an
archived Rust static library alone are insufficient.

The wrapper `logging-defmt-decode ELF CAPTURE` calls the upstream table parser
and stream decoder directly. It does not contain another wire implementation.
It can also decode target captures when given their matching final ELF.

## Host results

The checked run produced 20 bytes for the scalar corpus and 56 for rich, with
zero allocator calls during each corpus. These counts include rzCOBS framing
and the first stream separator. They exclude a timestamp, firmware identity,
packet headers, retransmission and transport security. Subsequent identical
corpora on the same encoder omit the one-byte initial separator.

The actual producer ELF has a nonallocated `.defmt` section. All five static
format strings are present in nonloaded metadata and absent from every
`PT_LOAD` payload. `net-ready` is present in a loadable payload as an explicit
positive control. The `.defmt` section's ten bytes are ID placeholders, not the
total size of the host dictionary; the strings live in ELF symbol names.

The executable checks also cover:

- A frame larger than the 128-byte staging capacity: discard it completely,
  then decode both following scalar records.
- A full capture: discard two complete records, restore capacity and decode
  both following records.
- Four host threads starting at a barrier: all 320 expected records decode,
  with no interleaved or incomplete frames.
- A deliberately invalid rzCOBS frame: the upstream decoder reports one
  malformed frame and decodes the four remaining rich records.
- An ELF without a dictionary: the decoder refuses it.

The allocation count for the concurrency case includes thread/Arc/Vec setup;
it is not presented as per-record allocation. The host transport uses a
thread-local fixed frame and one mutex-protected fixed capture. It is an
executable host concurrency witness, not a production NuttX logger and not an
ISR, SMP, scheduling, latency or physical probe qualification. Host executable
size is not used as an embedded flash result.

The decoder cannot inherently detect a *different valid* dictionary that
happens to accept the IDs. Telemetry must bind captures to the exact firmware
identity and retain that firmware's decodable ELF. rzCOBS is framing, not a
substitute for that identity or data-integrity protection.

## Sources

- [defmt application setup and static-library link requirements](https://defmt.ferrous-systems.com/setup)
- [Logger framing contract](https://docs.rs/defmt/1.2.0/defmt/trait.Logger.html)
- [Encoding and recovery](https://defmt.ferrous-systems.com/encoding)
- [Format adapters retain core::fmt on-device](https://defmt.ferrous-systems.com/format)

Do not use `Display2Format(record.args())` as a substitute for direct typed
defmt calls in this comparison: that bridge still formats on the target.
