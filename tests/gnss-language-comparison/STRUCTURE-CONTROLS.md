# Safe-Rust structural controls

These controls change only private Rust function receivers and inlining
boundaries. All standard-library APIs, validation, checked arithmetic, payload
ownership, phase timing, error handling, cleanup and native interfaces remain
unchanged. They are measurement controls, not claimed optimizations until the
matched final-image and runtime evidence is available.

## Evidence and hypotheses

The qualified reference is commit
`cccb97f5549b42a88ec1d3e8057d54e96e2f1c00`, from workflow run `46316987993`.

**Borrow control.** `Time::at`, `Time::day` and `Time::initial` consume the
immutable, 24-byte `Copy` Time value by value. The C implementation passes its
time sample by reference. The retained Rust target disassembly explicitly
copies 24 bytes before calling `Time::initial` in `State::inject` (memcpy target
load at `0x42025706`) and in admission inside `aiding_run` (`0x42026b98`).
Changing only these three receivers from `self` to `&self` tests whether the
copies and their register/stack consequences can be eliminated safely. It does
not assume those two sites explain the entire application-code difference.

**Outline control.** The qualified Rust ELF has no standalone definitions for
`State::download`, `load_cache` or `save_cache`. They are folded into the
3,081-byte `aiding_run` body, with part of the save operation in a 571-byte
`Result::and_then` specialization. `aiding_run` has a 336-byte fixed windowed
stack frame; `State::inject` has a 128-byte frame. Applying `#[inline(never)]`
only to those three acquisition/cache functions tests whether keeping their
local temporaries and control flow separate reduces code growth or register
pressure. It may instead increase code size. Each boundary is entered at most
once per transaction; no new per-byte or per-turn dispatch is introduced.

The initial memcpy observation was inspected at its actual call site: it
copies Time for initial-time generation, not a cache result. No unverified
cache-result-copy attribution is used by these controls.

## Exact variants

| Overlay | Only differences from the reference pipeline |
| --- | --- |
| `variant-borrow.rs` | `Time::at/day/initial` use `&self` |
| `variant-outline.rs` | Three `#[inline(never)]` attributes on download/load/save |
| `variant-structure.rs` | Both independent edits, six changes total |

`structure_variants.py` applies these same edits to another explicit overlay,
for example a standard-I/O cost control. It rejects missing/duplicate target
functions and will not overwrite its source. Example:

```sh
python3 structure_variants.py --source pipeline.rs --mode borrow --out variant-borrow.rs
python3 structure_variants.py --source pipeline.rs --mode outline --out variant-outline.rs
python3 structure_variants.py --source pipeline.rs --mode structure --out variant-structure.rs
```

Compile each selected overlay at the original `pipeline.rs` path with the
original binary name and release settings. Compare complete linked images,
including any newly emitted outlined callees; a smaller `aiding_run` alone is
not a net saving. Every candidate must pass the independent 61-case oracle and
the original full-program logical/output equivalence checks. Runtime stack
observations remain whole-task watermarks, not sums of individual fixed frames.

No unchecked indexing, removed validity check, changed panic policy, data-layout
change, new allocation or C implementation of behavior is part of these controls.
