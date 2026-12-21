//! Home camera entry; native startup details belong to the selected platform.
#![forbid(unsafe_code)]

use camera::Device;

fn main() {
    let result = home_cam::run(|| device::camera::primary_camera().open());
    if let Err(error) = result {
        eprintln!("CAMERA_FAIL error={error}");
        std::process::exit(1);
    }
}
