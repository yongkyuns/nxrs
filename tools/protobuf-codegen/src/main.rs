//! Host-only generation of bounded Protobuf messages for NXRS capabilities.
use micropb_gen::EncodeDecode;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [mode, schema, output] = args.as_slice() else {
        return Err(
            "usage: nxrs-protobuf-codegen <encode|decode|both> <schema.proto> <output.rs>".into(),
        );
    };
    let mode = match mode.to_str() {
        Some("encode") => EncodeDecode::EncodeOnly,
        Some("decode") => EncodeDecode::DecodeOnly,
        Some("both") => EncodeDecode::Both,
        _ => return Err("expected encode, decode or both".into()),
    };
    nxrs_protobuf_codegen::generate(mode, &PathBuf::from(schema), &PathBuf::from(output))
}
