//! Shared host-only scenario input and a display boundary model.
#[path = "../../../support/panel.rs"]
mod panel;
pub use panel::Panel;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Step<E> {
    pub id: u32,
    pub at_us: u64,
    pub event: E,
}

pub fn scenario<E: serde::de::DeserializeOwned>(json: &str) -> Vec<Step<E>> {
    let steps: Vec<Step<E>> = serde_json::from_str(json).expect("valid scenario manifest");
    assert!(!steps.is_empty(), "scenario needs at least one event");
    assert!(
        steps
            .windows(2)
            .all(|pair| { pair[0].id < pair[1].id && pair[0].at_us <= pair[1].at_us }),
        "scenario events have unique increasing IDs and monotonic simulated time"
    );
    steps
}
