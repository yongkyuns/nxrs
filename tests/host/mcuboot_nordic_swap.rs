use bootsim::{DeviceName, ImageManipulation, ImagesBuilder, NO_DEPS};
fn main() {
    bootsim::testlog::setup();
    let mut failures = 0;
    for device in [DeviceName::Nrf52840, DeviceName::Nrf52840SpiFlash] {
        println!("{device}: alignment 4, erased 0xff");
        let builder = ImagesBuilder::new(device, 4, 0xff).unwrap();
        let invalid = builder
            .clone()
            .make_bad_secondary_slot_image(ImageManipulation::BadSignature);
        let unchanged = builder
            .clone()
            .make_no_upgrade_image(&NO_DEPS, ImageManipulation::None);
        let trial = builder.clone().make_image(&NO_DEPS, false);
        let images = builder.make_image(&NO_DEPS, true);
        for (name, failed) in [
            ("bad signature", invalid.run_signfail_upgrade()),
            ("unchanged primary", unchanged.run_norevert_newimage()),
            ("basic trial revert", trial.run_basic_revert()),
            ("interrupted revert", trial.run_revert_with_fails()),
            (
                "interrupted permanent upgrade",
                images.run_perm_with_fails(),
            ),
            (
                "random interrupted permanent upgrade",
                images.run_perm_with_random_fails(5),
            ),
            ("confirmed trial", images.run_norevert()),
            (
                "status write failures",
                images.run_with_status_fails_complete(),
            ),
            (
                "status write failures and reset",
                images.run_with_status_fails_with_reset(),
            ),
        ] {
            println!("{device} {name}: {}", if failed { "FAIL" } else { "PASS" });
            failures += usize::from(failed);
        }
    }
    std::process::exit(i32::from(failures != 0));
}
