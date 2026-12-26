# Source and license notices

The control path in `src/controller.rs` and the network contract in `src/policy.rs`
are adapted from [Pollen Robotics Microduck](https://github.com/pollen-robotics/microduck)
at commit `258add0bb8478a2bab06c63c3174f25282b2d797`, under Apache License 2.0.
The owning upstream files are `duck-control/src/obs.rs`,
`duck-control/src/model.rs`, `duck-control/src/policy.rs`,
`duck-control/src/safety.rs`, `robotd/src/control.rs`, and
`robotd-params/src/lib.rs`.

The changes replace runtime ONNX loading with fixed float32 graphs, reuse bounded
activation arrays, use float32 sensor and target arithmetic, and expose one
walking/standing controller plus a selector for the three trained packages. The
robot's daemons, other policies, skill scheduler, servo transport, IMU decoder,
and physical safety state machines are not included.

`model/velstand.f32le` contains the unchanged float32 constants from the official
`velstand.onnx` policy in
[pollen-robotics/microduck-policies](https://huggingface.co/pollen-robotics/microduck-policies/tree/236d1835b03ac7b45d962efbf2fe3a6940206112),
policy set v10, revision `236d1835b03ac7b45d962efbf2fe3a6940206112`.
The model card identifies its license as Apache 2.0. `model/model.json` records
the original ONNX SHA-256, exported SHA-256, layout, and source versions.

The full Apache License 2.0 is retained in `model/LICENSE-APACHE`.
NXRS-authored app integration and profiling remain under the repository's MIT
license. The combined app therefore carries both license notices.

`model/openmd_walk.f32le` and `model/openmd_stand.f32le` are float32 exports of
`policies/OpenMD_walk.onnx` and `policies/OpenMD_stand.onnx` from
[JoyandAI/OpenMicroDuck](https://github.com/JoyandAI/OpenMicroDuck) at commit
`b88bdd57cca4826153606ff5c8fd36d08d3ab9fc`. That repository licenses its software
under Apache License 2.0. The two weight files and their ONNX Runtime reference
data are included under that notice. No CAD or other three-dimensional model
files from OpenMicroDuck are included here; those files have a separate license.

The reference pose, action scale and absent output low-pass were checked against
[JoyandAI/microduck_rl](https://github.com/JoyandAI/microduck_rl) at commit
`c85b80c2044a3d843ebbfcb6ad1c1be0c5772b77`. The training repository's own
`LICENSE` also contains the Apache License 2.0. This is the commit used as the
training-configuration reference; it is not a record of every checkpoint's
training history. `model/openmd_walk.json` and `model/openmd_stand.json` retain
the runtime policy settings name, source hashes and export hashes. The deployment
JSON in OpenMicroDuck specifies different action scale and low-pass values; this
app intentionally uses the training settings.
