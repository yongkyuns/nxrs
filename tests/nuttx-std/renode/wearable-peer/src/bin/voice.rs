fn main() {
    voice_wearable::entry::run_with_providers(
        nxrs_renode_wearable_peer::credentials,
        nxrs_renode_wearable_peer::identity,
    )
    .expect("voice wearable");
}
