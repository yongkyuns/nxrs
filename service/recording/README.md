# Persistent recording history

Voice clips and health measurements can be stored offline as bounded batches
of opaque payload bytes. This service owns the record format, commit and
retention policy. The existing [raw NOR HAL](../../hal/flash/src/lib.rs) owns
partition admission, geometry and native I/O. Camera frame recording retains
its [existing contract](../../service/media-recording/README.md).

## Use and recovery

The product selects a dedicated exclusive partition and assigns a nonzero
history ID. It retains that ID across restarts and changes it when explicitly
formatting the partition. A stream ID identifies each source recording; its
producer defines the payload format/version and sample units. Keep separate
stream IDs for capture epochs that reset their source sample offsets or clock.

Construct a `History` with the owned `flash::Partition` and either
`Retention::Preserve` or `Retention::OverwriteOldest`. Callers may batch
several contiguous samples or encoded blocks into one record. The example
below commits one encoded block.

```rust,ignore
let mut history = History::open(partition, history_id, Retention::Preserve)?;
let expected_cursor = history.range()?.next;
let committed = history.commit(
    RecordMeta {
        stream_id,
        first_sample: 640,
        sample_count: 320,
        missing_before: Gap::Known(320),
        timestamp_us,
        payload_format: 1,
        payload_version: 1,
    },
    &encoded_block,
    &mut scratch,
)?;
assert_eq!(committed, expected_cursor);
let record = history.read(committed, &mut read_buffer)?;
let bytes = &read_buffer[..record.len];
```

Each `commit` is synchronous and returns the cursor only after successful
data and commit-footer programming. It neither copies data into a background
queue nor accepts pending writes. The storage owner calls it outside the
acquisition callback, through its bounded delivery handoff. The caller retains
payload and scratch ownership. `into_partition` releases history ownership;
there is no pending write to flush or worker to join. Native erase/program
success is the HAL's durability boundary. Physical power-cut behavior remains
a target qualification gate.

One record occupies one erase sector. Preserve refuses further writes with
`Full` when all sector IDs are spent. `remaining_records` reports available
Preserve IDs to let a product reserve capacity for its terminal record;
OverwriteOldest returns no finite remaining-record count. OverwriteOldest permits reuse of the
oldest sector, including loss of that record if power fails during its erase.
For a committed record the metadata specifies source sequence/sample offset,
sample count and monotonic observation timestamp. `missing_before` is either
no known loss, a known positive count (less than `u32::MAX`), or explicitly
unknown loss. This format leaves sample-time interpretation to the source.
The recorder keeps independent stream metadata and does not infer continuity
across streams.

The half-open range `[first, next)` identifies the known retained ID window.
A reader resumes by incrementing the record ID on the same history identity,
handling these results explicitly.

- `Expired` means the cursor is older than the retained window.
- `NotCommitted` means the ID has not been reached.
- `Incomplete` means a retained ID lacks a valid commit footer.
- `Corrupt` means available commit metadata or payload fails validation.
- `AmbiguousIdentity` means recovery cannot determine the ID of damaged media.
- `WrongHistory` means the identity differs from the opened partition.
- `BufferTooSmall` reports the required payload capacity.

After a mutation failure, `WriteFailed` retains the flash error cause and
operation phase. Future operations return `NeedsReopen`. Close and reopen
the partition if the HAL requires it. Record IDs are assigned in order starting
at one; a fully staged header reserves its ID even when a restart interrupts
payload programming. Reopen discovers the highest valid ID from either the
header or footer of each sector. Consequently a cut during footer programming
may leave a valid committed batch despite an I/O error. Read the attempted
cursor before retrying its source data. An interrupted write can leave an
incomplete ID in the window. Recovery never erases or reports an incomplete
payload as committed. Independent checksums cover the header, payload and
footer to detect accidental corruption. They provide no cryptographic
integrity, encryption or authentication.

If both identity copies fail validation but the footer retains programmed
bytes, recovery cannot distinguish a damaged committed record from a torn
overwrite erase. Open exposes `Range::identity_ambiguous` and disables future
commits under that history identity. Known, intact records remain readable.
Cursors beyond the last known ID return `AmbiguousIdentity`. An incomplete
first write with an erased footer can still reopen and continue. Complete
erasure of both identity copies is undetectable without independent durable
metadata; the caller must provision a new history ID whenever known history
is discarded or media is replaced.

## Format and resource budget

All integers are little-endian. Each sector has one versioned record, with a
68-byte header at its start and a 36-byte commit footer in the separate aligned
region at its end. Header fields are the eight-byte magic `NXRSREC1`, history
ID, record ID, stream ID, first sample index, time in microseconds (each
`u64`), count, preceding missing count (`0` = none, `u32::MAX` = unknown),
payload length (each `u32`), format and payload version (each `u16`), and
CRC-32/ISO-HDLC (`u32`). Payload immediately follows. The footer contains
magic `NXRCMIT1`, history and record ID (`u64` each), header CRC, payload
CRC, and footer CRC (`u32` each). Padding retains the erased byte. The footer
is programmed only after the preceding writes complete.

For a 4096-byte erase sector and 256-byte program unit, the usable payload
is 3772 bytes. Twenty-two 164-byte mono IMA blocks at 20 ms/block fit, covering
440 ms. One sector per full batch costs approximately 9.3 kB/s at that rate
and fills a 64 MiB partition in about 2 hours or a 32 MiB partition in about
1 hour. Smaller batches consume space and cycle sectors faster; one 20 ms audio
block per sector would consume 204.8 kB/s. Choose batch size from source
deadlines and explicit buffer capacity. Five 640-byte PCM blocks fit for an
uncompressed reference, using one sector per 100 ms. The recorder verifies
the entire destination sector with the caller's scratch and erases only if
any byte is programmed. Interrupted writes and overwritten records still
require erase before reuse. Records remain distributed across the partition
without a separate frequently rewritten journal.

`History` stores fixed geometry/identity/cursor/retention state and the owned
partition. The host test measures 56 bytes for `History<()>` (excluding the
partition) and zero allocator calls during first and repeated construction,
commits, reads, eviction and recovery. There is no queue or thread. A caller
uses scratch of at least one program unit; larger aligned chunks reduce HAL
calls. The header and footer byte arrays total 104 bytes in the encode/read
operations. The complete compiled stack, including metadata, call frames
and native HAL work, needs target measurement. CRC uses a 64-byte table and two
lookups per input byte. With 256-byte scratch the 22-block example requires
up to sixteen 256-byte blank-check reads, fifteen 256-byte data programs, and
one 256-byte footer program. On dirty media it also requires one sector erase.
A failed blank check admits no mutation and requires reopening.
Recovery reads two fixed metadata records per sector, at most 32768 reads
(about 1.63 MiB of logical bytes) for 64 MiB at 4 KiB/sector. Read amplification
and latency depend on the native block device. Heap, native stack high-water,
latency, write endurance and current cannot be measured by the host NOR model.

## Verification

```sh
cargo test --locked -p nxrs-recording-service
```

The file-backed 4 KiB/256 B NOR model verifies independently generated header,
footer and payload bytes, exclusive creation and close/reopen. The smaller
32-byte-program, 512-byte-sector NOR model checks all 741 byte-cut prefixes
across the initial batch and another 741 across a circular overwrite. It
rejects writes not aligned or not previously erased and checks every
unaffected preceding record, cursor expiry, incomplete and corrupt reads,
capacity and recovery after interrupted commits, including errors after full
footer programming. Interrupted erases with ambiguous identity and independent
corruption of both metadata copies are explicitly read-only, preserving all
unaffected records and refusing cursor reuse. These are host tests. Integrating the storage owner with
bounded audio/health handoff, real native NOR, protected custody and matching
target performance remains open.
