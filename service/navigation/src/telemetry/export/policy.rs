//! Validate application-supplied traffic and retention budgets before acquisition.
use messaging::pooled::{self, CAPACITY, MAX_CAPACITY};
use std::{collections::TryReserveError, fmt, io};

/// Capture setup retains the exact budget or allocation failure inline.
#[derive(Debug)]
pub enum CaptureSetupError {
    /// A configured source rate is invalid.
    InvalidRate,
    /// The required retention exceeds the fixed pool capacity.
    TooManyRecords {
        /// Required number of records for the declared traffic and stall interval.
        required: u64,
        /// Required communications stall coverage in milliseconds.
        stall_ms: u32,
        /// Additional records reserved for burst delivery.
        burst_records: u32,
    },
    /// The required capacity falls outside the supported pool range.
    InvalidCapacity(usize),
    /// Preallocating the Protobuf encoder workspace failed.
    ProtobufWorkspace {
        /// Requested Protobuf workspace size in bytes.
        bytes: usize,
        /// Allocation reservation error.
        cause: TryReserveError,
    },
    /// Allocating or admitting the fixed scalar pool failed.
    Pool {
        /// Requested number of pool slots.
        capacity: usize,
        /// Retained pool setup error.
        cause: pooled::SetupError,
    },
}

impl CaptureSetupError {
    /// Classify the setup failure as an ordinary I/O error kind.
    pub fn kind(&self) -> io::ErrorKind {
        match self {
            Self::ProtobufWorkspace { .. } => io::ErrorKind::OutOfMemory,
            Self::Pool {
                cause: pooled::SetupError::Allocation(_),
                ..
            } => io::ErrorKind::OutOfMemory,
            _ => io::ErrorKind::InvalidInput,
        }
    }
}

impl fmt::Display for CaptureSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRate => f.write_str("capture requires a nonzero resolved IMU rate"),
            Self::TooManyRecords { required, stall_ms, burst_records } => write!(f,
                "capture needs {required} slots for a {stall_ms} ms stall and {burst_records} burst records; maximum capacity is {MAX_CAPACITY}"),
            Self::InvalidCapacity(capacity) => write!(f, "invalid capture capacity {capacity}"),
            Self::ProtobufWorkspace { bytes, cause } => write!(f, "Protobuf capture workspace ({bytes} bytes): {cause}"),
            Self::Pool { capacity, cause } => write!(f, "capture reservation for {capacity} slots: {cause}"),
        }
    }
}

impl std::error::Error for CaptureSetupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Pool { cause, .. } => Some(cause),
            Self::ProtobufWorkspace { cause, .. } => Some(cause),
            _ => None,
        }
    }
}

/// Retention to admit before reserving the fixed scalar pool.
///
/// The heap limit covers requested Rust storage for the pool and its control
/// allocation. Allocator bookkeeping, clock/wake state, the fixed Protobuf
/// workspace, transport buffers and task stacks remain separate. An admitted arena remains reserved while idle.
#[derive(Clone, Copy, Debug)]
pub struct CaptureBudget {
    /// Maximum requested Rust allocation bytes for the retained pool.
    pub max_requested_bytes: usize,
    /// Required stall coverage in milliseconds.
    pub stall_ms: u32,
    /// Additional records reserved for burst delivery.
    pub burst_records: u32,
}

impl CaptureBudget {
    fn required_slots(self, rates: [u32; 2], gnss_rate: u32) -> u64 {
        let during_stall =
            |rate: u32| (u64::from(rate) * u64::from(self.stall_ms)).div_ceil(1_000_000);
        during_stall(rates[0])
            + during_stall(rates[1])
            + 2 * during_stall(gnss_rate)
            + u64::from(self.burst_records)
    }

    pub(super) fn validate(
        self,
        rates: [Option<u32>; 2],
        gnss_rate: u32,
    ) -> Result<usize, CaptureSetupError> {
        // Failed/unsupported sources have no admitted traffic. Their original
        // acquisition errors remain the application's responsibility.
        if rates.contains(&Some(0)) {
            return Err(CaptureSetupError::InvalidRate);
        }
        let required = self.required_slots(rates.map(|rate| rate.unwrap_or(0)), gnss_rate);
        if required > MAX_CAPACITY as u64 {
            return Err(CaptureSetupError::TooManyRecords {
                required,
                stall_ms: self.stall_ms,
                burst_records: self.burst_records,
            });
        }
        Ok((required as usize).max(CAPACITY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUDGET: CaptureBudget = CaptureBudget {
        max_requested_bytes: 22 * 1024,
        stall_ms: 2_000,
        burst_records: 64,
    };

    #[test]
    fn supported_rates_fit_the_declared_stall_and_burst() {
        assert_eq!(BUDGET.required_slots([100_000, 100_000], 2_000), 472);
        assert_eq!(BUDGET.required_slots([104_000, 104_000], 2_000), 488);
        BUDGET
            .validate([Some(104_000), Some(104_000)], 2_000)
            .unwrap();
        BUDGET.validate([Some(200_000), None], 2_000).unwrap();
    }

    #[test]
    fn rate_budget_rejects_overcommit_instead_of_reducing_stall_cover() {
        BUDGET
            .validate([Some(110_000), Some(110_000)], 2_000)
            .unwrap();
        assert_eq!(
            BUDGET.required_slots([110_000, 110_000], 2_000),
            CAPACITY as u64
        );
        assert_eq!(
            BUDGET
                .validate([Some(110_001), Some(110_000)], 2_000)
                .unwrap(),
            513
        );
        for rates in [[Some(u32::MAX), Some(u32::MAX)], [Some(0), None]] {
            assert_eq!(
                BUDGET.validate(rates, 2_000).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn extended_stall_budget_matches_admitted_rates() {
        let extended = CaptureBudget {
            stall_ms: 4_500,
            max_requested_bytes: 44 * 1024,
            ..BUDGET
        };
        assert_eq!(extended.validate([Some(100_000); 2], 2_000).unwrap(), 982);
        assert_eq!(extended.validate([Some(104_000); 2], 2_000).unwrap(), 1018);
        assert!(extended.validate([Some(110_000); 2], 2_000).is_err());
    }

    #[test]
    fn caller_selected_gnss_rate_and_retention_are_accounted() {
        assert_eq!(BUDGET.required_slots([100_000, 100_000], 10_000), 504);
        assert_eq!(BUDGET.validate([Some(111_000); 2], 10_000).unwrap(), 548);
        let short = CaptureBudget {
            stall_ms: 100,
            burst_records: 0,
            ..BUDGET
        };
        short.validate([Some(1_000_000); 2], 10_000).unwrap();
        let large = CaptureBudget {
            stall_ms: u32::MAX,
            burst_records: u32::MAX,
            ..BUDGET
        };
        assert!(large.validate([Some(u32::MAX); 2], u32::MAX).is_err());
    }
}
