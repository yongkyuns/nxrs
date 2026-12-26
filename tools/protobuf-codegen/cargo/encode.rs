fn main() {
    nxrs_protobuf_codegen::generate_cargo_encode().expect("generate bounded Protobuf messages");
}
