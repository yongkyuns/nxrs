use microduck::{control_tick, Command, Controller, JointTargets, RobotIo, Sensors, TickError};
use std::time::Instant;

#[test]
fn physical_device_read_failure_never_writes_targets() {
    struct FailedDevice {
        writes: u32,
    }
    impl RobotIo for FailedDevice {
        type Error = &'static str;
        fn read_sensors(&mut self, _: Option<Instant>) -> Result<Sensors, Self::Error> {
            Err("sensor timeout")
        }
        fn write_targets(
            &mut self,
            _: &JointTargets,
            _: Option<Instant>,
        ) -> Result<(), Self::Error> {
            self.writes += 1;
            Ok(())
        }
    }
    let mut device = FailedDevice { writes: 0 };
    assert_eq!(
        control_tick(
            &mut Controller::new(),
            &mut device,
            &Command::default(),
            None
        ),
        Err(TickError::Read("sensor timeout"))
    );
    assert_eq!(device.writes, 0);
}
