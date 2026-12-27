fn main() {
    nxrs_smartwatch::run_with_providers(
        nxrs_renode_wearable_peer::credentials,
        nxrs_renode_wearable_peer::identity,
    )
    .expect("smartwatch");
}
