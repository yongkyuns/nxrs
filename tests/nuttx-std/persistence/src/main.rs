#[cfg(target_os = "nuttx")]
mod native {
    use settings::{Error, Store};

    unsafe extern "C" {
        fn persistence_mount(clear: bool) -> i32;
        fn persistence_arm(step: u32, short_write: bool);
        fn persistence_mutations() -> u32;
        fn persistence_erases() -> u32;
        fn persistence_arm_read(step: u32);
        fn persistence_reads() -> u32;
        fn persistence_corrupt(bytes: *const u8, length: usize) -> i32;
        fn persistence_crc(bytes: *const u8, length: usize) -> u8;
    }

    fn mount(clear: bool) {
        // The preceding Store has been dropped; the fixture owns the flash bytes.
        assert_eq!(unsafe { persistence_mount(clear) }, 0);
    }

    const OLD: [u8; 64] = [0x35; 64];
    const NEW: [u8; 64] = [0x69; 64];
    const KEY: &str = "camera.wifi";

    fn read(store: &mut impl Store) -> Result<[u8; 64], Error> {
        let mut bytes = [0; 64];
        assert_eq!(store.get(KEY, &mut bytes)?, Some(bytes.len()));
        Ok(bytes)
    }

    fn setup(gc: bool, updates: u32) -> impl Store {
        mount(true);
        let mut store = settings::open().unwrap();
        let result = store.set(KEY, &OLD);
        if result.is_err() {
            println!("PERSISTENCE_SETUP_ERROR {result:?}");
        }
        result.unwrap();
        if gc {
            store.set("anchor", &[0x51; 64]).unwrap();
            for index in 0..updates {
                store.set(KEY, value(index)).unwrap();
            }
        }
        store
    }

    fn value(index: u32) -> &'static [u8; 64] {
        if index % 2 == 0 {
            &NEW
        } else {
            &OLD
        }
    }

    fn interrupted() {
        for gc in [false, true] {
            // Find a real collection operation in the native driver, independent
            // of its private metadata layout and sector overhead.
            let mut store = setup(gc, 0);
            let limit = if gc { 128 } else { 1 };
            let updates = (0..limit)
                .find(|&index| {
                    unsafe { persistence_arm(0, false) };
                    store.set(KEY, value(index)).unwrap();
                    !gc || unsafe { persistence_erases() } > 0
                })
                .expect("native collection");
            let operations = unsafe { persistence_mutations() };
            assert!(operations >= 3);
            drop(store);
            for short in [false, true] {
                for step in 1..=operations {
                    println!("PERSISTENCE_CUT gc={gc} step={step} short={short}");
                    let mut store = setup(gc, updates);
                    unsafe { persistence_arm(step, short) };
                    let result = store.set(KEY, value(updates));
                    println!("PERSISTENCE_CUT_RESULT {result:?}");
                    assert!(result.is_err(), "cut={step} short={short}");
                    // The native mount is shared by every settings handle.
                    // A media error must not appear as a missing key.
                    let before = unsafe { persistence_mutations() };
                    assert_eq!(store.get(KEY, &mut [0; 64]), Err(Error::Io));
                    assert_eq!(store.set(KEY, &OLD), Err(Error::Io));
                    drop(store);
                    let mut reopened = settings::open().unwrap();
                    assert_eq!(reopened.get(KEY, &mut [0; 64]), Err(Error::Io));
                    assert_eq!(reopened.remove(KEY), Err(Error::Io));
                    assert_eq!(unsafe { persistence_mutations() }, before);
                    drop(reopened);
                    mount(false);
                    let mut store = settings::open().unwrap();
                    let recovered = read(&mut store);
                    if !matches!(recovered, Ok(OLD | NEW)) {
                        println!("PERSISTENCE_RECOVER_RESULT {recovered:?}");
                    }
                    assert!(matches!(recovered, Ok(OLD | NEW)));
                    if gc {
                        let mut anchor = [0; 64];
                        assert_eq!(store.get("anchor", &mut anchor), Ok(Some(64)));
                        assert_eq!(anchor, [0x51; 64]);
                    }
                    store.set(KEY, &OLD).unwrap();
                    assert_eq!(read(&mut store), Ok(OLD));
                }
            }
            println!("PERSISTENCE_CUT_PASS gc={gc} cuts={operations} modes=2");
        }
        let mut store = setup(false, 0);
        unsafe { persistence_arm_read(0) };
        assert_eq!(read(&mut store), Ok(OLD));
        let reads = unsafe { persistence_reads() };
        assert!(reads > 0);
        for step in 1..=reads {
            unsafe { persistence_arm_read(step) };
            let mut output = [0; 64];
            let result = store.get(KEY, &mut output);
            println!("PERSISTENCE_READ_CUT step={step} result={result:?}");
            assert_eq!(result, Err(Error::Io));
        }
        unsafe { persistence_arm_read(0) };
        assert_eq!(read(&mut store), Ok(OLD));
        println!("PERSISTENCE_INTERRUPT_PASS append_and_collection=1 short_reads={reads}");
    }

    fn corrupt() {
        // Exercise both an ordinary checksum and a checksum equal to erased flash.
        let mut erased_crc = [0x7b; 64];
        erased_crc[63] = (0..=255)
            .find(|&byte| {
                erased_crc[63] = byte;
                (unsafe { persistence_crc(erased_crc.as_ptr(), erased_crc.len()) }) == 0xff
            })
            .unwrap();
        for payload in [OLD, erased_crc] {
            mount(true);
            let mut store = settings::open().unwrap();
            store.set(KEY, &payload).unwrap();
            assert_eq!(
                unsafe { persistence_corrupt(payload.as_ptr(), payload.len()) },
                0
            );
            for _ in 0..2 {
                assert_eq!(read(&mut store), Err(Error::Corrupt));
            }
            drop(store);
            mount(false);
            let mut store = settings::open().unwrap();
            assert_eq!(read(&mut store), Err(Error::Corrupt));
            let mut collections = 0;
            for index in 0..128 {
                unsafe { persistence_arm(0, false) };
                store.set("churn", value(index)).unwrap();
                collections += unsafe { persistence_erases() };
                if collections >= 3 {
                    break;
                }
            }
            assert!(collections >= 3);
            assert_eq!(read(&mut store), Err(Error::Corrupt));
            drop(store);
            mount(false);
            let mut store = settings::open().unwrap();
            assert_eq!(read(&mut store), Err(Error::Corrupt));
            // Replacing the rejected record with bytes identical to the
            // damaged flash must still repair its checksum.
            let mut repaired = payload;
            repaired[0] ^= 1;
            store.set(KEY, &repaired).unwrap();
            assert_eq!(read(&mut store), Ok(repaired));
            store.set(KEY, &NEW).unwrap();
            assert_eq!(read(&mut store), Ok(NEW));
        }
        println!("PERSISTENCE_CORRUPT_PASS ordinary_and_erased_crc=1 repair=1");
    }

    fn full() {
        let mut store = setup(false, 0);
        let value = [0x42; 512];
        let mut accepted = 0;
        for index in 0..32 {
            match store.set(&format!("fill.{index}"), &value) {
                Ok(()) => accepted += 1,
                Err(Error::Full) => break,
                result => panic!("unexpected fill result {result:?}"),
            }
        }
        assert!((1..32).contains(&accepted));
        assert_eq!(read(&mut store), Ok(OLD));
        drop(store);
        mount(false);
        let mut store = settings::open().unwrap();
        assert_eq!(read(&mut store), Ok(OLD));
        for index in 0..accepted {
            let mut observed = [0; 512];
            assert_eq!(
                store.get(&format!("fill.{index}"), &mut observed),
                Ok(Some(512))
            );
            assert_eq!(observed, value);
            store.remove(&format!("fill.{index}")).unwrap();
        }
        store.set(KEY, &NEW).unwrap();
        drop(store);
        mount(false);
        assert_eq!(read(&mut settings::open().unwrap()), Ok(NEW));
        println!("PERSISTENCE_FULL_PASS accepted={accepted} recovered=1");
    }

    pub fn run() {
        match std::env::args().nth(1).as_deref() {
            Some("interrupt") => interrupted(),
            Some("corrupt") => corrupt(),
            Some("full") => full(),
            _ => panic!("choose interrupt, corrupt or full"),
        }
    }
}

fn main() {
    #[cfg(target_os = "nuttx")]
    native::run();
}
