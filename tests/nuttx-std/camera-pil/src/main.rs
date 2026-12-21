//! Home Cam with the recorded raw camera source.
mod replay;
use replay::{Clip, Replay};

fn main() {
    let result = home_cam::run(|| Clip::load().map(|clip| camera::encode_jpeg(Replay::new(clip))));
    if let Err(error) = result {
        eprintln!("CAMERA_FAIL error={error}");
        std::process::exit(1);
    }
}
