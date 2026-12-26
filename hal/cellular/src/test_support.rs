use crate::{Error, LinkState, Status};
use std::net::Ipv4Addr;

#[path = "platform/nuttx/frames.rs"]
mod frames;

#[test]
fn route_generation_survives_same_address_recovery_between_observations() {
    let mut state = LinkState {
        status: Status::Connecting,
        interface_index: None,
        generation: 0,
    };
    let online = Status::Online {
        address: Ipv4Addr::new(192, 0, 2, 2),
    };
    assert!(state.update(online, core::num::NonZeroU32::new(2)));
    let before = state;
    assert!(state.update(Status::Retrying(Error::LinkLost), None));
    assert!(state.update(online, core::num::NonZeroU32::new(2)));
    assert_eq!(state.status, before.status);
    assert_eq!(state.generation, before.generation + 1);

    assert!(!state.update(online, core::num::NonZeroU32::new(2)));
    assert_eq!(state.generation, before.generation + 1);
    assert!(state.update(
        Status::Online {
            address: Ipv4Addr::new(192, 0, 2, 3),
        },
        core::num::NonZeroU32::new(2)
    ));
    assert_eq!(state.generation, before.generation + 2);
    let current = state.status;
    assert!(state.update(current, core::num::NonZeroU32::new(3)));
    assert_eq!(state.generation, before.generation + 3);
    assert_eq!(state.interface_index, core::num::NonZeroU32::new(3));
}
