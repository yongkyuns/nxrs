//! Independent ONNX Runtime outputs and the upstream observation/target contract.
#![forbid(unsafe_code)]

use microduck::{
    build_observation, Command, ControlError, Controller, JointState, Policy, PolicyModel, Sensors,
    ACTION_LEN, HOME_POSITION, JOINT_COUNT, MODEL_BYTES, MODEL_MACS, MOUTH_INDEX, OBSERVATION_LEN,
    OPENMD_STAND_PACKAGE, OPENMD_WALK_PACKAGE,
};

const POLICY_GOLDEN: &[u8] = include_bytes!("../model/policy_golden.f32le");
const CONTROLLER_GOLDEN: &[u8] = include_bytes!("../model/controller_golden.f32le");
const OPENMD_WALK_POLICY_GOLDEN: &[u8] = include_bytes!("../model/openmd_walk_policy_golden.f32le");
const OPENMD_STAND_POLICY_GOLDEN: &[u8] =
    include_bytes!("../model/openmd_stand_policy_golden.f32le");
const OPENMD_WALK_CONTROLLER_GOLDEN: &[u8] =
    include_bytes!("../model/openmd_walk_controller_golden.f32le");
const OPENMD_STAND_CONTROLLER_GOLDEN: &[u8] =
    include_bytes!("../model/openmd_stand_controller_golden.f32le");
const TOLERANCE: f32 = 1e-4;

fn floats<const N: usize>(bytes: &[u8]) -> [f32; N] {
    assert_eq!(bytes.len(), N * 4);
    std::array::from_fn(|i| f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap()))
}

fn near(actual: &[f32], expected: &[f32], context: &str) {
    assert_eq!(actual.len(), expected.len());
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() <= TOLERANCE,
            "{context}[{index}]: actual {actual}, expected {expected}"
        );
    }
}

#[test]
fn trained_policy_matches_onnx_runtime() {
    let row_bytes = (OBSERVATION_LEN + ACTION_LEN) * 4;
    for (model, golden) in [
        (PolicyModel::Velstand, POLICY_GOLDEN),
        (PolicyModel::OpenMdWalk, OPENMD_WALK_POLICY_GOLDEN),
        (PolicyModel::OpenMdStand, OPENMD_STAND_POLICY_GOLDEN),
    ] {
        assert_eq!(golden.len(), 32 * row_bytes);
        let mut policy = Policy::for_model(model);
        let mut maximum_error = 0.0_f32;
        for row in golden.chunks_exact(row_bytes) {
            let observation = floats::<OBSERVATION_LEN>(&row[..OBSERVATION_LEN * 4]);
            let expected = floats::<ACTION_LEN>(&row[OBSERVATION_LEN * 4..]);
            let actual = policy.infer(&observation).unwrap();
            near(&actual, &expected, "policy action");
            for (actual, expected) in actual.iter().zip(expected) {
                maximum_error = maximum_error.max((actual - expected).abs());
            }
        }
        println!("{model:?}: 32 ONNX cases, maximum absolute error {maximum_error}");
    }
}

#[test]
fn observation_matches_upstream_layout_and_skips_only_the_mouth() {
    let sensors = Sensors {
        gyro_rad_s: [1.0, 2.0, 3.0],
        gravity: [4.0, 5.0, 6.0],
        joints: JointState {
            position_rad: std::array::from_fn(|joint| {
                HOME_POSITION[joint] + (joint + 1) as f32 * 0.125
            }),
            velocity_rad_s: std::array::from_fn(|joint| 100.0 + joint as f32),
        },
    };
    let command = Command {
        velocity: [300.0, 301.0, 302.0],
        head: [400.0, 401.0, 402.0, 403.0],
        body: [500.0, 501.0, 502.0],
        mouth_open: 1.0,
    };
    let previous = std::array::from_fn(|slot| 200.0 + slot as f32);
    let observation = build_observation(&sensors, &command, &previous);
    let expected = [
        1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0, 1.125,
        1.375, 1.5, 1.625, 1.75, 1.875, 100.0, 101.0, 102.0, 103.0, 104.0, 105.0, 106.0, 107.0,
        108.0, 110.0, 111.0, 112.0, 113.0, 114.0, 200.0, 201.0, 202.0, 203.0, 204.0, 205.0, 206.0,
        207.0, 208.0, 209.0, 210.0, 211.0, 212.0, 213.0, 300.0, 301.0, 302.0, 400.0, 401.0, 402.0,
        403.0, 0.0, 0.0, 500.0, 501.0, 502.0, 0.0,
    ];
    assert_eq!(expected.len(), OBSERVATION_LEN);
    near(&observation, &expected, "observation");
}

fn expected_targets(golden: &[u8], step: usize) -> [f32; JOINT_COUNT] {
    let row_bytes = (ACTION_LEN + JOINT_COUNT) * 4;
    let offset = step * row_bytes + ACTION_LEN * 4;
    floats(&golden[offset..offset + JOINT_COUNT * 4])
}

#[test]
fn controller_matches_upstream_raw_feedback_and_lowpass_sequence() {
    let row_bytes = (ACTION_LEN + JOINT_COUNT) * 4;
    assert_eq!(CONTROLLER_GOLDEN.len(), 8 * row_bytes);
    let mut controller = Controller::new();
    for step in 0..8 {
        let targets = controller
            .step(&Sensors::default(), &Command::default())
            .unwrap();
        near(
            &targets.position_rad,
            &expected_targets(CONTROLLER_GOLDEN, step),
            "joint target",
        );
        assert_eq!(targets.gain, 200);
        assert_eq!(targets.clamped_joints, 0);
    }
    controller.reset();
    let restarted = controller
        .step(&Sensors::default(), &Command::default())
        .unwrap();
    near(
        &restarted.position_rad,
        &expected_targets(CONTROLLER_GOLDEN, 0),
        "reset target",
    );
}

#[test]
fn openmd_package_controller_matches_its_onnx_reference_and_training_settings() {
    for (package, golden) in [
        (&OPENMD_WALK_PACKAGE, OPENMD_WALK_CONTROLLER_GOLDEN),
        (&OPENMD_STAND_PACKAGE, OPENMD_STAND_CONTROLLER_GOLDEN),
    ] {
        let row_bytes = (ACTION_LEN + JOINT_COUNT) * 4;
        assert_eq!(golden.len(), 8 * row_bytes);
        let mut controller = Controller::for_package(package);
        let mut sensors = Sensors::default();
        sensors.joints.position_rad = package.reference_position();
        for step in 0..8 {
            let targets = controller.step(&sensors, &Command::default()).unwrap();
            near(
                &targets.position_rad,
                &expected_targets(golden, step),
                "OpenMD target",
            );
            assert_eq!(targets.gain, 200);
            assert_eq!(targets.clamped_joints, 0);
        }
        assert_eq!(package.action_scale(), [1.0; ACTION_LEN]);
        assert_eq!(package.lowpass(), [1.0; JOINT_COUNT]);
    }
}

#[test]
fn a_rejected_step_does_not_advance_action_or_filter_history() {
    let mut controller = Controller::new();
    controller
        .step(&Sensors::default(), &Command::default())
        .unwrap();
    let mut invalid = Sensors::default();
    invalid.gyro_rad_s[1] = f32::NAN;
    assert_eq!(
        controller.step(&invalid, &Command::default()),
        Err(ControlError::NonFiniteInput)
    );
    let overflow = Command {
        head: [f32::MAX; 4],
        ..Command::default()
    };
    assert_eq!(
        controller.step(&Sensors::default(), &overflow),
        Err(ControlError::NonFiniteAction)
    );
    let next = controller
        .step(&Sensors::default(), &Command::default())
        .unwrap();
    near(
        &next.position_rad,
        &expected_targets(CONTROLLER_GOLDEN, 1),
        "after rejected steps",
    );
}

#[test]
fn mouth_is_direct_and_does_not_enter_legacy_observations() {
    let mut sensors = Sensors::default();
    sensors.joints.position_rad[MOUTH_INDEX] = f32::NAN;
    sensors.joints.velocity_rad_s[MOUTH_INDEX] = f32::NAN;
    for (opening, degrees) in [(f32::NAN, -5.0), (-1.0, -5.0), (1.0, 30.0), (2.0, 30.0)] {
        let mut controller = Controller::new();
        let command = Command {
            mouth_open: opening,
            ..Command::default()
        };
        let targets = controller.step(&sensors, &command).unwrap();
        let mut expected = expected_targets(CONTROLLER_GOLDEN, 0);
        expected[MOUTH_INDEX] = degrees * std::f32::consts::PI / 180.0;
        near(&targets.position_rad, &expected, "mouth target");
    }
}

#[test]
fn final_targets_report_upstream_actuator_limits() {
    let command = Command {
        velocity: [1000.0; 3],
        ..Command::default()
    };
    let targets = Controller::new()
        .step(&Sensors::default(), &command)
        .unwrap();
    assert_ne!(targets.clamped_joints, 0);
    assert!(targets
        .position_rad
        .iter()
        .all(|value| value.abs() <= std::f32::consts::PI));
}

#[test]
fn inference_workspace_is_fixed_and_does_not_include_weights() {
    // 3 KiB of activation workspace plus the four-byte aligned model selector.
    // This host build has no pointer fields for the optional NuttX weight cache.
    assert_eq!(size_of::<Policy>(), 3076);
    assert_eq!(MODEL_BYTES, 791_584);
    assert_eq!(MODEL_MACS, 196_864);
}
