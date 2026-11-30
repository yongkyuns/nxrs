# Independent review of paired runtime evidence

## Assessment

The candidate passed the existing runtime adoption gates for this emulated workload. The retained observations do not show an allocation failure, growing lifecycle leak, lost export sample, missed fixture deadline or stack-headroom violation. They also do not establish that every runtime resource metric improved. In particular, the candidate execution retained a **15,104-byte smaller largest free heap block**, accompanied by one additional free block. That is a real difference in the measured free-space layout and must remain visible in the decision.

The reduction does not by itself violate the existing contiguous-allocation budget: the candidate retains 114,472 B against the fixture's 20,480 B floor, a 93,992 B margin. Neither this single paired execution nor its counters establish the cause of the different layout. It would be incorrect to call the difference measurement noise, prove that the cleanup caused it, or claim that unchanged total free heap rules out fragmentation. A stronger requirement of no reduction in the largest free block is **not demonstrated** by this evidence; the established workload and resource gates are demonstrated. My recommendation is to accept the cleanup against those existing gates while explicitly retaining this heap-layout limitation. These observations do not justify a claim of identical heap behavior or improved overall runtime performance.

This is a read-only review of retained files. No firmware, emulator, compiler, CI rerun or remote mutation was executed.

## Heap: exactly what was measured

The raw `export.log` files contain five `/proc/meminfo` snapshots each. The first is after the full-rate BLE/cellular export session and after the stack monitor stops. Four shorter tracker startup/pairing/export/shutdown sessions follow: one warm-up and three checked cycles. Every snapshot within each execution has exactly the row below:

| Umem field | Baseline | Candidate |
| --- | ---: | ---: |
| Total heap | 289,544 B | 289,544 B |
| Used heap | 37,432 B | 37,432 B |
| Free heap | 252,112 B | 252,112 B |
| Recorded maximum used heap | 217,736 B | 217,736 B |
| Largest free block | 129,576 B | 114,472 B |
| Allocated blocks | 96 | 96 |
| Free blocks | 13 | 14 |

The candidate's largest block is 11.66% smaller. Stable totals and allocated-block counts support complete recovery to the same aggregate retained allocation size through these cycles. The additional free block and lower maximum show a more divided free-space layout at the observed endpoints. All five snapshots are stable within each execution, so the three checked cycles did not progressively worsen the candidate layout.

`check_heap_recovery()` in the pinned `coexist.py` calls `validate_heap_cycles()` in `tests/host/test_nuttx_memory.py`. That validator requires the same heap inventory and total size, exactly unchanged used/free bytes after warm-up, and a largest block at least as large as that execution's warm-up value. `coexist.py` separately requires every post-cycle largest block to be at least 20 KiB. These are **within-execution lifecycle gates**, not a requirement that baseline and candidate have identical heap layouts.

The snapshots include native and Rust allocations within NuttX's reported user heap. They are not allocator event traces and do not identify allocation addresses, order, owners or which live objects separate the free ranges. The recorded maximum-used field is a cumulative heap high-water figure; it is not a time-resolved allocation profile. The short restart commands and the main export command do not enable GNSS artifact aiding. Therefore these heap checks qualify the shared tracker/export lifecycle, not a separately measured aiding-download/cache heap peak or an aiding-specific leak census.

Evidence: [baseline export console (baseline/export.log)](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607), [candidate export console (candidate/export.log)](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607), pinned [coexist.py](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/tests/nuttx-std/tracker-sim/coexist.py), and pinned [heap validator](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/tests/host/test_nuttx_memory.py).

## Stack: compare corresponding scenarios

The summary selects the observed task instance with the lowest free percentage across all successful aiding scenarios. Its `motion_tracker` capacities, 15,672 B and 15,720 B, come from **different scenarios**. They are not a revision-to-revision capacity change in the same scenario:

| Motion Tracker scenario | Usable capacity, both revisions | Baseline touched peak | Candidate touched peak |
| --- | ---: | ---: | ---: |
| Valid time seed | 15,736 B | 11,900 B | 12,080 B |
| Live artifact | 15,720 B | 12,080 B | 12,272 B |
| Predicted artifact, first session | 15,672 B | 12,272 B | 11,900 B |
| Predicted cache, second session | 15,680 B | 11,900 B | 11,900 B |
| Separate full-rate export | 15,864 B | 11,900 B | 12,144 B |

The baseline's most-filled aiding instance is predicted session 1: 3,400/15,672 B free (21.69%). The candidate's is the live-artifact session: 3,448/15,720 B free (21.93%). The maximum touched aiding peak is 12,272 B in both revisions. The separate export peak is 244 B higher in the candidate and still leaves 3,720/15,864 B free (23.45%). The `tracker-links` observed touched peak decreases consistently by 160 B, from 11,580 to 11,420 B. The GNSS worker's minimum observed free margin decreases by 16 B, to 1,064/4,376 B (24.31%). These are observations of the exercised call paths, not proofs of all possible stack maxima.

For `touch`, the summary chooses predicted session 2 in the candidate: its usable capacity is 2,328 B rather than the baseline's 2,336 B. The measured touched peak is **1,200 B in both**. All other corresponding aiding touch instances have 2,336 B in both revisions; the separate export instances have 2,328 B in both. Thus the eight-byte difference is not increased touched stack or changed configured reservation.

The pinned NuttX [stack allocator](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/arch/xtensa/src/common/xtensa_createstack.c), [alignment definition](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/arch/xtensa/include/irq.h), [stack-frame deduction](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/arch/xtensa/src/common/xtensa_stackframe.c) and [procfs reporting](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/fs/procfs/fs_procfsproc.c) supply a concrete mechanism for such capacity differences. With `TLS_ALIGNED` off, `up_create_stack()` uses `UMM_MALLOC()` and sets the adjusted size from the allocation end rounded down to the Xtensa 16-byte stack-frame boundary. Both resolved configurations select eight-byte heap alignment. A differently aligned allocation can therefore lose eight additional bytes without any different requested stack size. NuttX then deducts the TLS/frame overhead using `up_stack_frame()`, which rounds each deduction up to 16 bytes; `/proc` reports this adjusted stack size. The touch provider's request remains 2,560 B in both sources. This verifies the alignment mechanism, but the individual allocation addresses were not retained, so the precise cause of the observed touch instance's alignment remains an inference rather than a measured fact.

All observed task instances pass the original 15% rejection floor and remain above its 20% warning target. The monitor reports effective usable capacity and colored/touched high-water, rather than the application's requested stack reservation. The deliberate guard fault is an expected final control, not an unexpected runtime crash.

Evidence: [baseline aiding runner (baseline/aiding-runner.log)](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607), [candidate aiding runner (candidate/aiding-runner.log)](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607), and the two export runner logs.

## Scheduling and export observations

The capture high-water increases from 282 to 296 samples: 55.08% to 57.81% of the 512-sample capacity. The candidate still retains 216 slots of observed headroom and passes the existing requirement that the queue remain below capacity. The maximum measured interval between BLE service calls is 29,000 µs in both, against a 100,000 µs gate. This is a firmware service-call metric, not an end-to-end packet latency measurement.

Both executions recover every injected loss, report zero sequence gaps, achieve the fixture's 100/100/2 Hz source rates, catch up after the scheduled stalls, and keep collector TLS progressing. The executions are not byte-identical scheduling realizations: the main-window decoded counts are `[6001, 6000, 120]` versus `[6005, 6004, 120]`, and replayed ciphertext is 848 versus 1,600 B. The worst host-observed dashboard gap is 2.52 versus 2.58 seconds, both below the export scenario's four-second gate. These differences are retained observations; they do not identify a causal latency or throughput change from the cleanup.

The existing 12 aiding cases and 13 tracker sessions additionally pass their packet, order, clock-interval, cache-day, failure, retirement, retry-budget, continuity and configuration-restoration checks. The target fixture does not deliberately force private submit-Busy behavior; the fresh application host tests cover that transition. One paired boot per scenario is sufficient for the stated fixture gates, but it is not a statistical performance study or physical CoreS3 qualification.

Evidence: [baseline export runner (baseline/export-runner.log)](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607), [candidate export runner (candidate/export-runner.log)](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607), and [retained comparison (comparison.json)](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607).
