//! Host-only schema generation shared by the CLI and Cargo adapter.
use micropb_gen::{config::OptionalRepr, Config, EncodeDecode, Generator};
use std::path::{Path, PathBuf};

/// Generate a capability's bounded messages, reading the adjacent TOML file.
/// Call from a dedicated, single-threaded host generator process.
pub fn generate(
    mode: EncodeDecode,
    schema: &Path,
    output: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let schema = schema.canonicalize()?;
    let directory = schema.parent().ok_or("missing schema directory")?;
    let name = schema.file_name().ok_or("missing schema name")?;
    generate_files(mode, directory, &[PathBuf::from(name)], output)
}

fn generate_files(
    mode: EncodeDecode,
    directory: &Path,
    schemas: &[PathBuf],
    output: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    if schemas.is_empty() {
        return Err("no Protobuf schema files in proto directory".into());
    }
    let cwd = std::env::current_dir()?;
    let output = cwd.join(output);
    let protoc = match std::env::var_os("PROTOC") {
        Some(path) => path.into(),
        None => protoc_bin_vendored::protoc_bin_path()?,
    };
    // Micropb reads PROTOC and resolves the adjacent configuration from cwd.
    // The CLI and build script own their process environment.
    std::env::set_var("PROTOC", protoc);
    std::env::set_current_dir(directory)?;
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
    let result = generator.compile_protos_with_config_files(schemas, output);
    std::env::set_current_dir(cwd)?;
    result?;
    Ok(())
}

/// Generate all files in a capability-owned schema directory into one binding.
pub fn generate_cargo_encode() -> Result<(), Box<dyn std::error::Error>> {
    let directory =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").ok_or("missing manifest directory")?)
            .join("proto");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("missing output directory")?);
    println!("cargo:rerun-if-env-changed=PROTOC");
    println!("cargo:rerun-if-changed={}", directory.display());

    let mut schemas = Vec::new();
    for file in directory.read_dir()? {
        let file = file?;
        let name = PathBuf::from(file.file_name());
        if name.extension().and_then(|ext| ext.to_str()) == Some("proto") {
            schemas.push(name);
        }
    }
    schemas.sort();
    generate_files(
        EncodeDecode::EncodeOnly,
        &directory,
        &schemas,
        &out.join("messages.rs"),
    )
}
