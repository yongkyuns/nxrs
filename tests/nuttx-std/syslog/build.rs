use std::{env, path::PathBuf};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("nuttx") {
        return;
    }
    let directory = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("ffi");
    let source = directory.join("allocations.c");
    println!("cargo:rerun-if-changed={}", source.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for directive in nxrs_build_support::native::build_nuttx_sources(
        &directory,
        "syslog_qualification",
        &env::var("TARGET").unwrap(),
        &out,
        &[&source],
    )
    .expect("syslog qualification native code")
    {
        println!("{directive}");
    }
}
