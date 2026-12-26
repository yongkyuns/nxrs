// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, observe};
use std::hint::black_box;

fn main() {
    observe(Phase::Before);
    let value = black_box(42_u32);
    println!("samples={value}");
    observe(Phase::After);
}
