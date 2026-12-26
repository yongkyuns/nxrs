fn main() {
    println!("cargo:rerun-if-changed=host-defmt.x");
    let script =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("host-defmt.x");
    println!("cargo:rustc-link-arg=-T{}", script.display());
    // Interned addresses are small absolute IDs, never runtime pointers.
    println!("cargo:rustc-link-arg=-no-pie");
}
