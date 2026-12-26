use crate::execution::probe::{Heap, Snapshot, Stack, TaskCpu};
use crate::execution::Error;
use core::time::Duration;

const STACK: i32 = 1;
const CPU: i32 = 2;
const KERNEL_HEAP: i32 = 4;

unsafe extern "C" {
    fn execution_resource_snapshot(
        heap: *mut i64,
        kernel_heap: *mut i64,
        stack: *mut u64,
        cpu: *mut i64,
    ) -> i32;
}

fn heap(values: [i64; 5]) -> Result<Heap, Error> {
    let [total, used, free, largest, peak] = values;
    Ok(Heap {
        total_bytes: usize::try_from(total).map_err(|_| Error::Io)?,
        used_bytes: usize::try_from(used).map_err(|_| Error::Io)?,
        free_bytes: usize::try_from(free).map_err(|_| Error::Io)?,
        largest_free_block_bytes: usize::try_from(largest).map_err(|_| Error::Io)?,
        peak_used_bytes: usize::try_from(peak).map_err(|_| Error::Io)?,
    })
}

fn duration(seconds: i64, nanos: i64) -> Result<Duration, Error> {
    if seconds < 0 || !(0..1_000_000_000).contains(&nanos) {
        return Err(Error::Io);
    }
    Ok(Duration::new(seconds as u64, nanos as u32))
}

/// Observe native heaps and the calling task; no resources are retained.
pub fn snapshot() -> Result<Snapshot, Error> {
    let mut user_heap = [0; 5];
    let mut kernel_heap = [0; 5];
    let mut stack = [0; 2];
    let mut cpu = [0; 4];
    // SAFETY: each output has the exact element type and count expected by the
    // private target-header helper. It reads only the current task's TCB and
    // native allocator observations; no pointer survives this call.
    let available = unsafe {
        execution_resource_snapshot(
            user_heap.as_mut_ptr(),
            kernel_heap.as_mut_ptr(),
            stack.as_mut_ptr(),
            cpu.as_mut_ptr(),
        )
    };
    if available < 0 || available & !(STACK | CPU | KERNEL_HEAP) != 0 {
        return Err(Error::Io);
    }
    let stack = if available & STACK != 0 {
        let [reserved, used] = stack;
        if reserved == 0 || used > reserved {
            return Err(Error::Io);
        }
        Some(Stack {
            reserved_bytes: usize::try_from(reserved).map_err(|_| Error::Io)?,
            used_high_water_bytes: usize::try_from(used).map_err(|_| Error::Io)?,
        })
    } else {
        None
    };
    let task_cpu = if available & CPU != 0 {
        let [run_seconds, run_nanos, sample_seconds, sample_nanos] = cpu;
        Some(TaskCpu {
            run_time: duration(run_seconds, run_nanos)?,
            sampled_at: duration(sample_seconds, sample_nanos)?,
        })
    } else {
        None
    };
    Ok(Snapshot {
        heap: heap(user_heap)?,
        kernel_heap: if available & KERNEL_HEAP != 0 {
            Some(heap(kernel_heap)?)
        } else {
            None
        },
        stack,
        task_cpu,
    })
}
