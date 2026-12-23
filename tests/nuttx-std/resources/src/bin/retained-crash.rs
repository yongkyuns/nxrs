//! Destructive test commands for the native retained crash record.
use std::{env, hint::black_box, process};

unsafe extern "C" {
    fn damage_stack_margin();
    fn pin_fault_cpu(cpu: u32) -> i32;
}

fn main() {
    let mut args = env::args().skip(1);
    let command = args.next();
    if let Some(cpu) = args.next() {
        let cpu = cpu.parse().unwrap();
        assert_eq!(unsafe { pin_fault_cpu(cpu) }, 0);
    }
    match command.as_deref() {
        Some("oom") => {
            // A legal request larger than this target's complete addressable RAM.
            black_box(Vec::<u8>::with_capacity(8 * 1024 * 1024));
            process::exit(1);
        }
        Some("fallible") => {
            assert!(Vec::<u8>::new().try_reserve_exact(8 * 1024 * 1024).is_err());
            black_box(Vec::<u8>::with_capacity(64));
            println!("Fallible allocation recovered");
        }
        Some("panic") => panic!("intentional fatal test"),
        Some("abort") => process::abort(),
        Some("stack") => unsafe { damage_stack_margin() },
        _ => process::exit(2),
    }
}
