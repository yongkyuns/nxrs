use crate::{Error, LinkState, Status};
use std::net::Ipv4Addr;

#[path = "platform/nuttx/frames.rs"]
mod frames;

#[test]
fn route_generation_survives_same_address_recovery_between_observations() {
    let mut state = LinkState {
        status: Status::Connecting,
        generation: 0,
    };
    let online = Status::Online {
        address: Ipv4Addr::new(192, 0, 2, 2),
    };
    assert!(state.update(online));
    let before = state;
    assert!(state.update(Status::Retrying(Error::LinkLost)));
    assert!(state.update(online));
    assert_eq!(state.status, before.status);
    assert_eq!(state.generation, before.generation + 1);

    assert!(!state.update(online));
    assert_eq!(state.generation, before.generation + 1);
    assert!(state.update(Status::Online {
        address: Ipv4Addr::new(192, 0, 2, 3),
    }));
    assert_eq!(state.generation, before.generation + 2);
}
