use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=NXRS_PIL_RECORDING");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("recording.bin");
    if let Some(recording) = env::var_os("NXRS_PIL_RECORDING") {
        let recording = PathBuf::from(recording);
        println!("cargo:rerun-if-changed={}", recording.display());
        fs::copy(recording, output).expect("copy prepared recording");
    } else if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("nuttx") {
        panic!("Set NXRS_PIL_RECORDING to the prepared 160x120 recording");
    } else {
        // Ordinary host workspace checks do not execute this firmware fixture.
        fs::write(output, []).unwrap();
    }
}
