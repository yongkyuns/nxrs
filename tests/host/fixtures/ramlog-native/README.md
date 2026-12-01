# Native RAMLOG host witness

`drivers/syslog/ramlog.c`, `include/nuttx/list.h` and `list_type.h` are unchanged
files from the NuttX revision in `provenance.json`. Their upstream licenses remain
in the files. The offline copies keep the ordinary host CI control executable
without initializing the complete NuttX submodule. The test checks their hashes,
the repository revision pin, matching source when present, and the absence of an
active patch touching these files. Update the witness with any relevant native
source change; do not silently skip it.

`witness.c` includes that actual driver. Its only substitutions are kernel edges,
host critical-section serialization, and observation of memory/allocator calls.
It seeds private head/tail counters near `UINT32_MAX` to expose wrap behavior
without producing four gigabytes of log output. The 4096-byte total-storage
negative control has a 4088-byte payload and loses byte ordering across counter
wrap. The production 4104-byte total provides an eight-byte header and a
4096-byte payload, preserving modulo continuity for a live reader.

The controls demonstrate byte-oriented overwrite, temporary empty reads,
single-write exclusion, early initialization, and native per-open allocation
versus no allocation in normal read/write. They do not establish target ABI,
interrupt latency, scheduler behavior, total system allocation, or physical
timing. A newly opened reader after the native head counter wraps also cannot
recover all historical bytes from this native header; the production owner opens
once during startup. Native counters do not provide an exact overwritten-byte
count or complete-record retention.

Run from the repository root:

```sh
python -m unittest discover -s tests/host -p test_ramlog_buffer.py -v
```
