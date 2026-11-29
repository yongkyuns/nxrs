//! Test-only positive deadlock and ordinary contention witnesses.
use std::hint::black_box;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Barrier, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

static A: Mutex<u32> = Mutex::new(20748);
static B: Mutex<u32> = Mutex::new(31415);
static TIDS: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];

unsafe extern "C" {
    fn dl_native_tid() -> i32;
    fn dl_waiting(first: i32, second: i32) -> i32;
    fn dl_checkpoint();
}

#[inline(never)]
#[no_mangle]
fn dl_a_waits_b() -> MutexGuard<'static, u32> {
    let guard = B.lock().unwrap(); // SITE_A
    black_box(&guard);
    guard
}

#[inline(never)]
#[no_mangle]
fn dl_b_waits_a() -> MutexGuard<'static, u32> {
    let guard = A.lock().unwrap(); // SITE_B
    black_box(&guard);
    guard
}

#[inline(never)]
#[no_mangle]
fn dl_control_waits_a() -> MutexGuard<'static, u32> {
    let guard = A.lock().unwrap(); // SITE_CONTROL
    black_box(&guard);
    guard
}

fn spawn<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> thread::JoinHandle<T> {
    thread::Builder::new()
        .name(name.into())
        .stack_size(65536)
        .spawn(work)
        .unwrap()
}

fn await_blocked(workers: usize) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let a = TIDS[0].load(Ordering::Acquire);
        let b = TIDS[1].load(Ordering::Acquire);
        if a > 0 && (workers == 1 || b > 0)
            && unsafe { dl_waiting(a, if workers == 1 { 0 } else { b }) } == 1
        {
            return;
        }
        assert!(Instant::now() < deadline, "worker did not reach native wait");
        thread::sleep(Duration::from_millis(10));
    }
}

fn deadlock() -> ! {
    let gate = Arc::new(Barrier::new(3));
    let g = gate.clone();
    let _a = spawn("dl_a", move || {
        let first = A.lock().unwrap();
        g.wait();
        TIDS[0].store(unsafe { dl_native_tid() }, Ordering::Release);
        let second = dl_a_waits_b();
        black_box((&first, &second));
        panic!("deadlocked worker A progressed");
    });
    let g = gate.clone();
    let _b = spawn("dl_b", move || {
        let first = B.lock().unwrap();
        g.wait();
        TIDS[1].store(unsafe { dl_native_tid() }, Ordering::Release);
        let second = dl_b_waits_a();
        black_box((&first, &second));
        panic!("deadlocked worker B progressed");
    });
    gate.wait();
    await_blocked(2);
    unsafe { dl_checkpoint() };
    thread::sleep(Duration::from_millis(100));
    await_blocked(2);
    println!("DL_COLLECTOR_ALIVE");
    unsafe { dl_checkpoint() };
    loop {
        thread::sleep(Duration::from_secs(1));
    }
}

fn control() {
    let first = A.lock().unwrap();
    let worker = spawn("dl_control", || {
        TIDS[0].store(unsafe { dl_native_tid() }, Ordering::Release);
        let second = dl_control_waits_a();
        *second + 1
    });
    await_blocked(1);
    unsafe { dl_checkpoint() };
    drop(first);
    let value = worker.join().unwrap();
    assert_eq!(value, 20749);
    println!("DL_CONTROL_JOIN value={value}");
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("deadlock") => deadlock(),
        Some("control") => control(),
        _ => panic!("expected deadlock or control"),
    }
}
