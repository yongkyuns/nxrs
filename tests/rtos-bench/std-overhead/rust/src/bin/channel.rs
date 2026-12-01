// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::hint::black_box;
use std::process::ExitCode;
use std::sync::mpsc::{TrySendError, sync_channel};

fn main() -> ExitCode {
    observe(Phase::Before);
    let (send, recv) = sync_channel(4);
    for index in 0..4_u8 {
        if send.try_send(black_box([index; 16])).is_err() {
            return ExitCode::FAILURE;
        }
    }
    observe(Phase::Live);
    let mut passed =
        matches!(send.try_send([9; 16]), Err(TrySendError::Full(value)) if value == [9; 16]);
    for index in 0..4_u8 {
        passed &= recv.try_recv() == Ok([index; 16]);
    }
    drop(send);
    drop(recv);
    observe(Phase::After);
    exit(passed)
}
