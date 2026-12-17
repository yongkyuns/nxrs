//! Isolated process: libtest's concurrent harness allocations cannot enter a window.
#![forbid(unsafe_code)]

use microduck::{
    Command, ControlError, Controller, MotionError, Movement, MovementController, Sensors,
    OPENMD_HD1910,
};
use nxrs_allocation_probe::Tracking;
use std::alloc::System;
use std::hint::black_box;

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

fn main() {
    nxrs_allocation_probe::begin_measurement();
    let before = ALLOCATOR.snapshot();
    {
        // Includes construction, cold first use, steady state, errors, reset,
        // package selection and destruction; not just a warmed inference kernel.
        let mut controller = Controller::new();
        let sensors = Sensors::default();
        let command = Command::default();
        for _ in 0..16 {
            black_box(
                controller
                    .step(black_box(&sensors), black_box(&command))
                    .unwrap(),
            );
        }
        let mut invalid = sensors;
        invalid.gravity[0] = f32::NAN;
        assert_eq!(
            controller.step(&invalid, &command),
            Err(ControlError::NonFiniteInput)
        );
        let overflow = Command {
            head: [f32::MAX; 4],
            ..command
        };
        assert_eq!(
            controller.step(&sensors, &overflow),
            Err(ControlError::NonFiniteAction)
        );
        controller.reset();
        black_box(controller.step(&sensors, &command).unwrap());

        let mut movement =
            MovementController::new(&OPENMD_HD1910, Movement::Walk, &sensors).unwrap();
        for _ in 0..8 {
            black_box(movement.step(&sensors, &command).unwrap());
        }
        movement.select(Movement::Stand, &sensors).unwrap();
        for _ in 0..8 {
            black_box(movement.step(&sensors, &command).unwrap());
        }
        invalid.joints.position_rad[0] = f32::NAN;
        assert_eq!(
            movement.select(Movement::Walk, &invalid),
            Err(MotionError::NonFiniteState)
        );
        black_box(movement.step(&sensors, &command).unwrap());
    }
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "microduck", "controller", "whole-lifetime");
}
