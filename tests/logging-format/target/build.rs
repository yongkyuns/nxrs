fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_COMPACT").is_some() {
        println!("cargo:rerun-if-changed=defmt.x");
        // NXRS first performs a relocatable Rust link with section GC. These
        // aliases are introduced only by defmt.x at NuttX's final link, so keep
        // the real upstream definitions until that final link can resolve them.
        // Do not assign dictionary addresses in the intermediate object.
        println!("cargo:rustc-link-arg=-u__defmt_default_timestamp");
        println!("cargo:rustc-link-arg=-u__defmt_default_panic");
    }
}
