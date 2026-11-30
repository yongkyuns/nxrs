# GNSS aiding: production std cost gate

The completed [production results and decision](RESULTS.md) report a
22,208-byte release aiding increment and decline the OpenOptions candidate:
independent product callers retain its proposed shared formatting dependencies.

This experiment checks whether the filesystem dependency found in the isolated
Rust/C comparison is a useful optimization target in the complete product.
It changes no application, HAL, receiver, active std patch, or product profile.

The two immutable source revisions are:

| Case | Commit | Tree |
| --- | --- | --- |
| Before orbit aiding | `ddc455aac1baeb3e993d7c8e16b7034806af356c` | `8a023e0d806e6a486e723a273ddd4e9845b51681` |
| With orbit aiding | `e2f6adc72df5044b6c2219feeff1be28158ff146` | `e166b482d2744ab0b666411d3c8e5bea204263f4` |

The candidate is exactly one commit above the baseline on the PR523/PR505 stack.
Current main has separate communications, service and time-sync changes.
Comparing that main against this candidate would mix those changes into the
aiding measurement. Results here describe the stacked product implementation,
not its integration with current main.

## Build and evidence

The branch-specific workflow builds both revisions sequentially at the same
checkout and output paths, using the normal frontend and pinned SDK:

```sh
cargo nxrs fetch tls
cargo nxrs build --app motion-tracker \
  --profile m5stack-cores3-stamp-catm \
  --trace-only-backtrace --panic-immediate-abort \
  --out target/gnss-std-production-build --clean
```

The profile already enables size optimization and fat Rust LTO. Explicit
immediate abort changes the panic policy from the earlier production pair;
it is not a behavior-equivalent optimization of panic reporting. Native
configuration, provider graph, std sources and existing patches are matched.
The selected effective policy is checked in the frontend provenance.

Each before/after pair is internally matched. The earlier retained-panic pair
used a different build output path, which also locates its private std source
copy. Comparing the two feature increments is informative; subtracting their
absolute image sizes is not a strictly isolated panic-only experiment.

`run.sh` is intended for a disposable CI checkout. It switches detached source
revisions and leaves that checkout at the last measured revision. It does not
restore an interactive working tree. The workflow retains complete ELF, binary,
map, section, symbol, relocation, source and build receipts, together with its
report helpers. It runs the existing target ABI and windowed-stack gates and
the candidate's architecture and host HAL boundary checks. It does not boot or
flash firmware.

`compare.py` enforces exact source identities, clean source status, matching
inputs, artifact hashes and the intended release policy. It uses the existing
`rtos_harness.images` accounting. Linked code/data, resident static RAM and
unpadded binary length are distinct measurements; image padding is not library
code.

`account.py` reuses the existing isolated experiment's ELF/map parser for a
complete ledger and changed function identities. Alias ranges are deduplicated,
overlaps are rejected, and function bodies, literals, padding, rodata and other
initialized sections reconcile exactly. Named bodies can contain inlined
library code; these names do not isolate a causal Rust-language cost.

`production_preflight.py` audits selected std dependencies. It proves retained
constructor calls using relocations, final instruction bytes, final literal
values and exact ELF/map ranges. It also records the actual Unicode table
payload hashes. Removing a dependency edge from filesystem opening cannot
remove code still reached by other live callers. Local code generation could
still change, so retained shared roots do not prove an exact-zero patch saving.

## Replay without a compiler or emulator

After extracting the referenced workflow artifact into `evidence/`, verify its
helper manifest and replay its report:

```sh
(cd evidence && sha256sum -c helpers.sha256)
PYTHONPATH=evidence/helpers python3 -B evidence/helpers/compare.py evidence
```

From a checkout containing this experiment and the existing parser, additional
read-only calculations are:

```sh
python3 -B tests/experiments/gnss-std-production/account.py \
  --evidence evidence \
  --parser tests/gnss-language-comparison/attribution.py \
  --out analysis/production-accounting.json
python3 -B tests/experiments/gnss-std-production/production_preflight.py \
  --baseline evidence/baseline --candidate evidence/candidate \
  --attribution tests/gnss-language-comparison/attribution.py \
  --out analysis/production-retention.json
```

The calculations write only their requested reports. They do not reproduce
firmware execution, heap or stack high-water measurements, hardware behavior,
or physical CPU/latency performance. The historical runtime qualification and
isolated Rust/C comparison retain their own source and policy scope.
