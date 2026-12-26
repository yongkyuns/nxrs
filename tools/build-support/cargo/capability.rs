fn main() {
    nxrs_build_support::configure_capability().unwrap_or_else(|error| panic!("{error}"));
}
