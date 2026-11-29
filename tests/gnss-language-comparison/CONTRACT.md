# Isolated GNSS aiding language comparison

This is a qualification experiment under `tests/`, based on production source
`e2f6adc72df5044b6c2219feeff1be28158ff146`. It does not replace the production HAL.
The explicit user request authorizes independent C behavior for this experiment.

## Question and controls

Build C baseline, C full, Rust baseline and Rust full for the same ESP32-S3/NuttX
profile. Baselines retain the identical C input/observation runner and omit the
pipeline. Report total images, baseline cost and the difference of incremental
pipeline costs. The target compilers are supported Rust/LLVM and C/GCC; this
measures those implementations/libraries/toolchains, not a universal language tax.

Each full implementation owns request/header processing, one payload allocation,
cache framing/CRC and file lifetime, UBX validation, calendar/time arithmetic,
partial-write state, pacing, cancellation and cleanup. The common C runner only
prepares files/bytes, injects stream outcomes, supplies a logical clock and records
outputs/resources. Rust uses `std::io` and `std::fs`; C uses POSIX files. No parser,
CRC, date selection or pipeline state belongs in the common runner.

This transaction app excludes TLS/provider HTTP/radio setup, worker creation,
mutexes, HAL cross-thread mailbox coordination and actual NAV/PPS parsing. An
owner-loop heartbeat establishes only cooperative progress. Those exclusions
prevent attributing the isolated-app delta directly to all production aiding code.

## ABI and lifecycle

`contract.h` is the sole test ABI. `aiding_run` executes one transaction and fills
the report, returning zero on an ordinary terminal result. A nonzero return is a
harness/ABI failure. Both baselines return RESULT_BASELINE with zeroed reports.
Both application entry points pass their run/layout function pointers to the
common `bench_main` runner. This gives the Rust partial link explicit roots and
uses the same indirect call boundary in all four controls.
Full implementations use exactly one payload allocation at a time. Rust owns it
with a Vec/Box and Drop; C uses zero-initialized malloc/calloc ownership and explicit
cleanup. Allocation failure is injected before the allocation in both versions.
Call payload acquired/released observations exactly once after successful
allocation/before release; those count payloads, not every standard-library or
kernel allocation. State size is the size of the actual transaction state object;
temporary call frames are measured separately.

The source/request/UART primitives return partial I/O, zero/EOF, EAGAIN, EINTR or
EIO according to the same runner script. Their counters and output bytes are
observed outside either implementation. Source/request chunks can be short;
one downloader turn performs one stream operation and requests <=1024 body bytes.
Cache I/O uses actual filesystem operations. The common clock starts at 1,000,000
microseconds and advances by the case's declared tick on each `bench_step` call
(normally 1,000 us). Call it exactly once at the beginning of each owner-loop
turn. Helpers use that turn's timestamp or `bench_now`, which does not advance.
The runner can jump the clock at a specified observed UART boundary for expiry
tests. No wall-clock sleeps or file I/O are hidden in that clock.

Fixed phase schedule: Request -> Flush -> Header -> Body -> Admission -> TX.
Each stream phase uses one turn per operation. Header decode/allocation occurs
in its final read turn; body receipt/time conversion and optional cache save
occur in its final read turn. Admission begins on the NEXT turn. CACHE loads on
the first turn and enters Admission on the NEXT turn. Admission consumes one
turn per Busy poll; its first non-Busy turn validates/prepares and sets deadlines.
TX starts on the NEXT turn, checking cancellation before deadlines. A completed
frame selects the next frame in the same turn. Cache reports received_us equal
to fresh_observed_us and request_started_us zero. File close return is ignored
in C as with Rust File Drop; writes, sync and rename results remain checked.

The independently emitted aiding_layout array is: sizeof/alignof bench_case,
sizeof/alignof bench_report, offsetof case fresh_utc_ms/cache_path and offsetof
report request_started_us/initial_transport_us. The runner checks all eight
against its C compilation before entering the workload.

## Download and cache

NXA1 request (13 B): magic, opaque format[4], product u8, horizon u8, max BE24.
Product is 0 live / 1 predicted; live horizon must be zero, predicted nonzero.
The limit must be 1..65536. Response (26 B): magic, status u8, format[4], product,
UTC i64BE ms, error u32BE ms, body length u32BE. Require exact echoed identity.
Nonzero status is unavailable only when every byte after product is zero.
Reject zero/oversize length before allocating. Read exactly the declared body;
the transaction owns one source response, so trailing stream bytes are not part
of that artifact. Stamp before the first request-write attempt and after the last
body read; preserve the original stamp across EAGAIN/EINTR. Flush is its own step.
Deadline is 45,000,000 us from the first turn; zero write/EOF or fatal I/O fails.

Acquire DOWNLOAD ignores the cache. SAVE downloads and attempts predicted cache
publication, then injects even if saving fails. CACHE loads only the cache with
the fresh time fields from the case, performs no source/request I/O, and does not
silently download on a bad record. Policy-level fallback is outside this scope.

NXAC header (18 B): `NXAC` + version1 + format[4] + product + length BE32 + CRC BE32.
CRC32 is the standard reflected polynomial0xedb88320, complemented at each end,
over the first14 header bytes followed by payload. Require predicted product,
matching format, nonzero bounded body, exact EOF and CRC. Save removes an orphan
reserved .part, creates it exclusively, writes header/body, syncs, closes, then
renames. An injected sync/rename failure is raised immediately before that
operation; close/remove the temporary and preserve the prior published record.
Other real filesystem failures use the same cleanup. Cache malformed/truncated
records are INVALID; a filesystem operation failure is IO. Cache save failure
does not change delivery outcome; `cache_saved` remains zero.

## Time contract

The scoped app accepts UTC from 2000-01-01 inclusive through 2100-01-01 exclusive;
other UTC is INVALID. Holdover is12,000,000 us and drift1000 ppm. All arithmetic
must reject overflow/future observations, and both versions preserve the same
checks. A downloaded sample is anchored at final body receipt. Base uncertainty
ns = source_error_ms*1e6 + (elapsed_us+ceil(elapsed_us/1000))*1000, where elapsed_us
= received_us-request_started_us+1000. A cache sample uses supplied fresh UTC,
observed timestamp and error_ms*1e6 directly.

At now: age=now-observed (reject future or age>12,000,000), UTC=sample+age/1000 ms,
error_ns=base_error_ns+age+(age%1000)*1000. This is the production1000-ppm formula
within the declared domain. Whole-date admission requires earliest and latest
receipt bounds to identify the same UTC day, using ceil(error_ns/1e6)+1 ms.
Use real Gregorian conversion, including month/leap-day validation for ANO.

## Receiver profile and delivery

The concrete test receiver profile is MGA1. Validate the ENTIRE payload before
any UART byte, using UBX sync/checksum/class0x13, exact lengths and version0:
INI id0x40,type0x10,len24; live GPS EPH id0,type1,len68; ALM id0,type2,len36;
live support id0,type4/5/6,len40/20/16; predicted ANO id0x20,type0,len76.
SV1..32; ANO GNSS id0 (GPS), date bytes year-since2000/month/day valid Gregorian.
Unsupported class/type/version/constellation is UNSUPPORTED; bad framing/checksum,
length/SV/date or duplicate selected SV/ALM/support is INVALID. Require at least
one EPH for live (otherwise INVALID) or selected-day ANO for predicted (otherwise
EXPIRED). ANO on other days is still fully validated. Stored INI is always skipped.

Generate INI-TIME_UTC (32 B) and forward selected original records in order.
Payload fields match production: type0x10, version0, flags0x80 at payload[3],
year LE16 at4, month/day/h/m/s at6..10, nanoseconds LE32 at12, accuracy seconds
LE16 at16 and accuracy fractional ns LE32 at20; other bytes zero.

Use115200 baud, wire_us=ceil(bytes*10*1e6/115200), and20,000 us after estimated
drain between frames. Transaction deadline30,000,000 us from admission; each
frame deadline min(transaction, ready_time+1,000,000). Before a frame's first
accepted byte, transport_us=frame_deadline-now+max(queued_until-now,0)+wire_us.
For predicted data, recheck the entire date interval through transport against
the admitted day. Regenerate INI until its first byte is accepted; then keep its
bytes immutable. INI accuracy_ns=error_at(now+transport)+transport*1000+1e6.
Reject accuracy seconds>65535. `initial_at_us` and `initial_transport_us` record
the timestamp/budget of the first accepted INI byte, not earlier EAGAIN attempts.

One UART write attempt per owner turn. Update queued_until=max(queued_until,now)
+wire_us(accepted_bytes). A terminal successful write is OK/Unconfirmed; it does
not assert receiver acceptance. Fatal UART I/O is IO. Deadline is TIMEOUT. A
cancel/timeout/fatal I/O after an incomplete frame quarantines the transport;
otherwise quarantine is clear. `cancel_after_tx` is checked before each UART
advance against total accepted bytes; zero cancels before the initial frame.
Busy admission polls retain the same allocation and original time reference.

## Evidence

An independent Python corpus uses struct/zlib/datetime and exact request/cache/
UART bytes. Compare each implementation against that oracle, not only each other.
Record target linked flash/static RAM, function/rodata attribution, payload counts,
state size, observed heap samples, fixed frames and actual task stack watermark.
Guest execution time is emulator evidence only. Do not label it physical latency.
