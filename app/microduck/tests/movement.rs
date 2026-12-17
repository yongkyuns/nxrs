//! The body/motor-base table and the policy-state boundary on a movement change.
#![forbid(unsafe_code)]

use microduck::{
    body_profile, BodyId, BodyProfile, Command, Controller, JointState, MotionError, MotorBase,
    Movement, MovementBinding, MovementController, Sensors, CONTROL_HZ, HOME_POSITION, JOINT_COUNT,
    MICRODUCK_XL330, MOUTH_INDEX, OPENMD_HD1910, OPENMD_STAND_PACKAGE, OPENMD_WALK_PACKAGE,
    SWITCH_BLEND_STEPS, VELSTAND_PACKAGE,
};

const TOLERANCE: f32 = 1e-4;

fn near(actual: &[f32; JOINT_COUNT], expected: &[f32; JOINT_COUNT], context: &str) {
    for (joint, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() <= TOLERANCE,
            "{context}[{joint}]: actual {actual}, expected {expected}"
        );
    }
}

fn sensors_at(position: [f32; JOINT_COUNT]) -> Sensors {
    Sensors {
        gyro_rad_s: [0.01, -0.02, 0.005],
        gravity: [0.01, 0.0, -0.9999],
        joints: JointState {
            position_rad: position,
            velocity_rad_s: [0.02; JOINT_COUNT],
        },
    }
}

#[test]
fn body_motor_base_and_movement_resolve_to_an_explicit_package() {
    let microduck = body_profile(BodyId::Microduck, MotorBase::DynamixelXl330).unwrap();
    assert!(std::ptr::eq(microduck, &MICRODUCK_XL330));
    for movement in [Movement::Walk, Movement::Stand] {
        assert!(std::ptr::eq(
            microduck.package(movement).unwrap(),
            &VELSTAND_PACKAGE
        ));
    }

    let openmd = body_profile(BodyId::OpenMd, MotorBase::FeetechHd1910).unwrap();
    assert!(std::ptr::eq(openmd, &OPENMD_HD1910));
    assert!(std::ptr::eq(
        openmd.package(Movement::Walk).unwrap(),
        &OPENMD_WALK_PACKAGE
    ));
    assert!(std::ptr::eq(
        openmd.package(Movement::Stand).unwrap(),
        &OPENMD_STAND_PACKAGE
    ));

    // Shape compatibility does not admit another motor base.
    assert!(body_profile(BodyId::Microduck, MotorBase::FeetechHd1910).is_none());
    assert!(body_profile(BodyId::OpenMd, MotorBase::DynamixelXl330).is_none());
    assert!(microduck.package(Movement::Stand).is_some());

    for package in [
        &VELSTAND_PACKAGE,
        &OPENMD_WALK_PACKAGE,
        &OPENMD_STAND_PACKAGE,
    ] {
        assert_eq!(package.control_hz(), CONTROL_HZ);
        assert_eq!(package.action_joints().len(), 14);
        assert!(package
            .action_joints()
            .iter()
            .all(|joint| *joint as usize != MOUTH_INDEX));
    }
    assert_ne!(OPENMD_WALK_PACKAGE.model(), OPENMD_STAND_PACKAGE.model());
    assert_eq!(OPENMD_WALK_PACKAGE.action_scale(), [1.0; 14]);
    assert_eq!(OPENMD_STAND_PACKAGE.lowpass(), [1.0; JOINT_COUNT]);
    assert_eq!(VELSTAND_PACKAGE.reference_position(), HOME_POSITION);
    assert_eq!(VELSTAND_PACKAGE.action_scale(), [0.9; 14]);
    assert_eq!(
        VELSTAND_PACKAGE.lowpass(),
        [0.7, 0.7, 0.7, 0.7, 0.7, 0.5, 0.5, 0.5, 0.5, 1.0, 0.7, 0.7, 0.7, 0.7, 0.7]
    );
    let openmd_reference = [
        0.0,
        -0.087_266_46,
        -0.457_924,
        0.0,
        0.452_984,
        0.349_065_84,
        0.349_065_84,
        0.0,
        0.0,
        0.0,
        0.0,
        0.087_266_46,
        0.457_924,
        0.0,
        -0.452_984,
    ];
    assert_eq!(OPENMD_WALK_PACKAGE.reference_position(), openmd_reference);
    assert_eq!(OPENMD_STAND_PACKAGE.reference_position(), openmd_reference);
    let training_order = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14];
    for package in [
        &VELSTAND_PACKAGE,
        &OPENMD_WALK_PACKAGE,
        &OPENMD_STAND_PACKAGE,
    ] {
        assert_eq!(package.action_joints(), training_order);
    }
}

#[test]
fn custom_profiles_cannot_bypass_catalog_compatibility() {
    static WALK: [MovementBinding; 1] = [MovementBinding {
        movement: Movement::Walk,
        package: &OPENMD_WALK_PACKAGE,
    }];
    static PROFILES: [BodyProfile; 2] = [
        BodyProfile {
            body: BodyId::Microduck,
            motor_base: MotorBase::FeetechHd1910,
            movements: &WALK,
        },
        BodyProfile {
            body: BodyId::Microduck,
            motor_base: MotorBase::DynamixelXl330,
            movements: &WALK,
        },
    ];

    for profile in &PROFILES {
        assert!(profile.package(Movement::Walk).is_none());
        assert!(matches!(
            MovementController::new(profile, Movement::Walk, &Sensors::default()),
            Err(MotionError::UnsupportedMovement {
                movement: Movement::Walk,
                ..
            })
        ));
    }
}

fn expected_blend(
    from: &[f32; JOINT_COUNT],
    target: &[f32; JOINT_COUNT],
    step: usize,
) -> [f32; JOINT_COUNT] {
    let fraction = if step < SWITCH_BLEND_STEPS as usize {
        1.0 - (SWITCH_BLEND_STEPS as usize - step) as f32 / SWITCH_BLEND_STEPS as f32
    } else {
        1.0
    };
    std::array::from_fn(|joint| from[joint] + (target[joint] - from[joint]) * fraction)
}

#[test]
fn changing_package_starts_fresh_and_blends_from_the_measured_pose() {
    let sensors = sensors_at(OPENMD_WALK_PACKAGE.reference_position());
    let command = Command::default();
    let mut controller = MovementController::new(&OPENMD_HD1910, Movement::Walk, &sensors).unwrap();

    // Starting also holds the measured pose on its first output.
    let first = controller.step(&sensors, &command).unwrap();
    assert_eq!(first.position_rad, sensors.joints.position_rad);

    for _ in 0..6 {
        controller.step(&sensors, &command).unwrap();
    }
    let mut measured = sensors.joints.position_rad;
    for (joint, value) in measured.iter_mut().enumerate() {
        *value += (joint as f32 - 7.0) * 0.002;
    }
    let switch_sensors = sensors_at(measured);

    controller.select(Movement::Stand, &switch_sensors).unwrap();
    assert_eq!(controller.movement(), Movement::Stand);
    assert!(std::ptr::eq(controller.package(), &OPENMD_STAND_PACKAGE));

    // This is the first episode for the replacement policy. Its action history,
    // previous targets and filter state must all be the same as a fresh controller.
    let mut reference = Controller::for_package(&OPENMD_STAND_PACKAGE);
    for step in 0..=SWITCH_BLEND_STEPS as usize {
        let expected = reference
            .step(&switch_sensors, &command)
            .unwrap()
            .position_rad;
        let targets = controller.step(&switch_sensors, &command).unwrap();
        if step == 0 {
            assert_eq!(targets.position_rad, measured);
        }
        let blended = expected_blend(&measured, &expected, step);
        near(&targets.position_rad, &blended, "blended target");
        assert_eq!(targets.clamped_joints, 0);
    }
}

#[test]
fn reset_clears_history_and_blends_from_the_current_measured_pose() {
    let sensors = sensors_at(OPENMD_WALK_PACKAGE.reference_position());
    let command = Command::default();
    let mut controller = MovementController::new(&OPENMD_HD1910, Movement::Walk, &sensors).unwrap();
    for _ in 0..8 {
        controller.step(&sensors, &command).unwrap();
    }

    let mut measured = sensors.joints.position_rad;
    for (joint, value) in measured.iter_mut().enumerate() {
        *value += (joint as f32 - 6.0) * 0.003;
    }
    let restart_sensors = sensors_at(measured);
    let mut invalid = restart_sensors;
    invalid.joints.position_rad[6] = f32::NAN;
    assert_eq!(controller.reset(&invalid), Err(MotionError::NonFiniteState));
    assert!(std::ptr::eq(controller.package(), &OPENMD_WALK_PACKAGE));

    controller.reset(&restart_sensors).unwrap();
    let mut fresh =
        MovementController::new(&OPENMD_HD1910, Movement::Walk, &restart_sensors).unwrap();
    for step in 0..=SWITCH_BLEND_STEPS as usize {
        let targets = controller.step(&restart_sensors, &command).unwrap();
        let expected = fresh.step(&restart_sensors, &command).unwrap();
        if step == 0 {
            assert_eq!(targets.position_rad, measured);
        }
        assert_eq!(targets.position_rad, expected.position_rad);
    }
}

static STAND_ONLY_BINDINGS: [MovementBinding; 1] = [MovementBinding {
    movement: Movement::Stand,
    package: &OPENMD_STAND_PACKAGE,
}];
static STAND_ONLY: BodyProfile = BodyProfile {
    body: BodyId::OpenMd,
    motor_base: MotorBase::FeetechHd1910,
    movements: &STAND_ONLY_BINDINGS,
};

#[test]
fn a_rejected_selection_leaves_the_active_controller_and_history_unchanged() {
    let sensors = sensors_at(OPENMD_STAND_PACKAGE.reference_position());
    let command = Command::default();
    assert!(matches!(
        MovementController::new(&STAND_ONLY, Movement::Walk, &sensors),
        Err(MotionError::UnsupportedMovement {
            body: BodyId::OpenMd,
            motor_base: MotorBase::FeetechHd1910,
            movement: Movement::Walk,
        })
    ));
    let mut controller = MovementController::new(&STAND_ONLY, Movement::Stand, &sensors).unwrap();
    let mut untouched = MovementController::new(&STAND_ONLY, Movement::Stand, &sensors).unwrap();
    for _ in 0..SWITCH_BLEND_STEPS + 1 {
        let a = controller.step(&sensors, &command).unwrap();
        let b = untouched.step(&sensors, &command).unwrap();
        near(&a.position_rad, &b.position_rad, "shared start");
    }

    assert!(matches!(
        controller.select(Movement::Walk, &sensors),
        Err(MotionError::UnsupportedMovement {
            body: BodyId::OpenMd,
            motor_base: MotorBase::FeetechHd1910,
            movement: Movement::Walk,
        })
    ));
    assert_eq!(controller.movement(), Movement::Stand);
    assert!(std::ptr::eq(controller.package(), &OPENMD_STAND_PACKAGE));
    let after_rejection = controller.step(&sensors, &command).unwrap();
    let baseline = untouched.step(&sensors, &command).unwrap();
    near(
        &after_rejection.position_rad,
        &baseline.position_rad,
        "after rejected selection",
    );

    let mut invalid = sensors;
    invalid.joints.position_rad[4] = f32::NAN;
    let mut openmd = MovementController::new(&OPENMD_HD1910, Movement::Stand, &sensors).unwrap();
    assert_eq!(
        openmd.select(Movement::Walk, &invalid),
        Err(MotionError::NonFiniteState)
    );
    assert_eq!(openmd.movement(), Movement::Stand);
}

#[test]
fn movements_that_share_a_package_do_not_reset_its_state() {
    let sensors = sensors_at(VELSTAND_PACKAGE.reference_position());
    let command = Command::default();
    let mut selected = MovementController::new(&MICRODUCK_XL330, Movement::Walk, &sensors).unwrap();
    let mut baseline = MovementController::new(&MICRODUCK_XL330, Movement::Walk, &sensors).unwrap();
    for _ in 0..SWITCH_BLEND_STEPS + 2 {
        selected.step(&sensors, &command).unwrap();
        baseline.step(&sensors, &command).unwrap();
    }
    assert!(std::ptr::eq(selected.package(), baseline.package()));

    // `velstand` serves both movement labels. The label can change between ticks
    // without throwing away the action and filter history of that same package.
    selected.select(Movement::Stand, &sensors).unwrap();
    assert_eq!(selected.movement(), Movement::Stand);
    assert_eq!(baseline.movement(), Movement::Walk);
    let selected_targets = selected.step(&sensors, &command).unwrap();
    let baseline_targets = baseline.step(&sensors, &command).unwrap();
    assert_eq!(selected_targets.position_rad, baseline_targets.position_rad);
}
