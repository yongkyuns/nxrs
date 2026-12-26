//! On-demand native resource observations. Enable the `probe` feature.
//!
//! Call [`snapshot`] before and after a workload, outside its timed inner loop.
//! Heap queries traverse allocator state and may take its lock; stack coloration
//! scans the calling task's reserved stack. The probe owns no worker, queue,
//! retained buffer or allocation hook. Unbound providers return
//! [`crate::execution::Error::Unsupported`], never a synthetic zero measurement.

use core::time::Duration;

pub use crate::platform::execution::snapshot;

/// One allocator arena, including its metadata and all of its callers.
/// Static RAM and mapped read-only data are outside these counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heap {
    pub total_bytes: usize,
    pub used_bytes: usize,
    pub free_bytes: usize,
    /// Largest free allocator chunk, including its header; this is not a
    /// guarantee that a payload of exactly this size can be allocated.
    pub largest_free_block_bytes: usize,
    /// Arena high-water mark since initialization, not just the measured run.
    pub peak_used_bytes: usize,
}

/// Calling task's stack. This is separate from static RAM and may already be
/// included in a heap arena; do not add it to heap usage again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stack {
    pub reserved_bytes: usize,
    /// Fill-pattern estimate over the task's entire lifetime, including this
    /// probe. Untouched reserved frames can make it lower than actual demand.
    pub used_high_water_bytes: usize,
}

/// Task runtime and its matching observation time from one native clock sample.
/// Compare observations from the same live task and unchanged clock setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskCpu {
    /// Cumulative runtime charged to this task, including its current slice.
    /// This may include interrupt intervals while the task is scheduled and
    /// probe overhead; it is not whole-system CPU load.
    pub run_time: Duration,
    /// Native monotonic performance-clock timestamp, with an arbitrary epoch.
    /// Divide the `run_time` difference by this timestamp difference to obtain
    /// the task's share of one core. Both differences cover the same interval,
    /// including any trailing heap query or stack scan before this sample.
    pub sampled_at: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// Native `malloc` arena. It also includes kernel allocations when the
    /// selected OS uses a shared heap.
    pub heap: Heap,
    /// A distinct native kernel arena, when present and accessible. `None`
    /// prevents counting the malloc arena twice on a unified-heap target.
    pub kernel_heap: Option<Heap>,
    /// Absent when native stack coloration is unavailable.
    pub stack: Option<Stack>,
    /// Absent without a supported extended single-core native performance
    /// clock and scheduler accounting.
    pub task_cpu: Option<TaskCpu>,
}
