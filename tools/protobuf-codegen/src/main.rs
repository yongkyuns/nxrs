//! Host-only generation of bounded Protobuf messages for NXRS capabilities.
use micropb_gen::{config::OptionalRepr, Config, EncodeDecode, Generator};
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
    let schema = PathBuf::from(schema).canonicalize()?;
    let output = std::env::current_dir()?.join(output);
    std::env::set_current_dir(schema.parent().ok_or("missing schema directory")?)?;
    let mut generator = Generator::new();
    generator
        .use_container_arrayvec()
        .configure(
            ".",
            Config::new()
                .optional_repr(OptionalRepr::Option)
                .no_accessors(true),
        )
        .encode_decode(mode)
        .add_protoc_arg("-I.");
    generator.compile_protos_with_config_files(
        &[schema.file_name().ok_or("missing schema name")?],
        output,
    )?;
    Ok(())
}
