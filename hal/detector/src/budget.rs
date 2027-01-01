mod generated {
    include!(concat!(env!("OUT_DIR"), "/execution_budget.rs"));
}

// Model initialization and numerical execution have different measured stack
// requirements. The selected model owns the budget; the service owns the task.
cfg_if::cfg_if! {
    if #[cfg(feature = "pico-model")] {
        const STACK_BYTES: usize = if usize::BITS == 64 || cfg!(debug_assertions) {
            128 * 1024
        } else {
            68 * 1024
        };
    } else if #[cfg(feature = "person-model")] {
        const STACK_BYTES: usize = 512 * 1024;
    } else {
        const STACK_BYTES: usize = 0;
    }
}

/// Return the selected model stack and profile sampling budget, if configured.
pub fn execution_budget() -> Option<crate::ExecutionBudget> {
    Some(crate::ExecutionBudget {
        stack_bytes: STACK_BYTES,
        sample_interval_ms: generated::SAMPLE_INTERVAL_MS?,
    })
}
