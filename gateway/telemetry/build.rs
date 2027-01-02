use std::path::PathBuf;

fn main() {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../service/navigation/proto");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-env-changed=PROTOC");
    for (name, target) in [
        ("sensor.proto", "sensor.rs"),
        ("capture-info.proto", "capture_info.rs"),
        ("position.proto", "position.rs"),
    ] {
        nxrs_protobuf_codegen::generate(
            micropb_gen::EncodeDecode::DecodeOnly,
            &source.join(name),
            &out.join(target),
        )
        .expect("generate bounded tracker decoder");
    }
    let logging = source.join("../../logging/proto");
    println!("cargo:rerun-if-changed={}", logging.display());
    nxrs_protobuf_codegen::generate(
        micropb_gen::EncodeDecode::DecodeOnly,
        &logging.join("log.proto"),
        &out.join("log.rs"),
    )
    .expect("generate bounded syslog decoder");
}
