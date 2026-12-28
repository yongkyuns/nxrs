use nxrs_build_support::{preparation, prepared_resource, profile::Profile, resolved};
use std::{collections::BTreeSet, env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("missing workspace")?);
    let work = PathBuf::from(args.next().ok_or("missing output directory")?);
    let name = args.next().ok_or("missing selected profile")?;
    let name = name.to_str().ok_or("invalid profile")?;
    let overlay = PathBuf::from(args.next().ok_or("missing recording overlay")?);
    let target = "wasm32-nuttx-sim";
    let profile =
        Profile::resolve_with_overlays(&root, name, &[overlay])?;
    resolved::write(
        &work.join("resolved-profile.json"),
        &root,
        &profile,
        target,
        "nuttx",
    )?;
    let features = ["imu", "gnss", "battery", "display", "touch", "playback", "i2c", "axp2101"]
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    let device = root.join("platform/device");
    let configuration = preparation::prepare_consumers(
        [(device.as_path(), &features)],
        &profile,
        target,
        "nuttx",
        &work.join("configuration"),
    )?
    .ok_or("missing prepared catalogue")?;
    fs::write(
        work.join("configuration.path"),
        configuration.to_string_lossy().as_bytes(),
    )?;

    let compiler_path = env::var_os("PATH").ok_or("missing PATH")?;
    let mut selected = BTreeSet::new();
    let context = work.join("native-context.json");
    let output = work.join("native-resources");
    for directory in [
        "driver/gpio",
        "shared/acquisition",
        "hal/gnss",
        "hal/console",
        "driver/i2c",
        "hal/display",
        "hal/touch",
        "hal/settings",
        "hal/ble",
        "shared/tls",
    ] {
        let path = root.join(directory);
        if prepared_resource::selected(&path, &profile, &BTreeSet::new())? {
            prepared_resource::prepare(&path, target, &context, &output, &compiler_path)?;
            selected.insert(path.canonicalize()?);
        }
    }
    fs::write(
        output.join(prepared_resource::PACKAGE_LIST),
        serde_json::to_vec(&selected)?,
    )?;
    Ok(())
}
