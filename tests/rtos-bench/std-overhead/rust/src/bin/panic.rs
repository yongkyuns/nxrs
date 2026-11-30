// SPDX-License-Identifier: MIT
fn main() {
    if std::env::args_os().nth(1).is_some() {
        panic!("std-overhead deliberate panic");
    }
}
