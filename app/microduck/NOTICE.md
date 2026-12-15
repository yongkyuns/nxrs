# Source and license notices

The control path in `src/controller.rs` and the network contract in `src/policy.rs`
are adapted from [Pollen Robotics Microduck](https://github.com/pollen-robotics/microduck)
at commit `258add0bb8478a2bab06c63c3174f25282b2d797`, under Apache License 2.0.
The owning upstream files are `duck-control/src/obs.rs`,
`duck-control/src/model.rs`, `duck-control/src/policy.rs`,
`duck-control/src/safety.rs`, `robotd/src/control.rs`, and
`robotd-params/src/lib.rs`.

The changes replace runtime ONNX loading with a fixed float32 graph, reuse bounded
activation arrays, use float32 sensor and target arithmetic, and expose one
walking/standing controller. The robot's daemons, other policies, skill scheduler,
servo transport, IMU decoder, and physical safety state machines are not included.

`model/velstand.f32le` contains the unchanged float32 constants from the official
`velstand.onnx` policy in
[pollen-robotics/microduck-policies](https://huggingface.co/pollen-robotics/microduck-policies/tree/236d1835b03ac7b45d962efbf2fe3a6940206112),
policy set v10, revision `236d1835b03ac7b45d962efbf2fe3a6940206112`.
The model card identifies its license as Apache 2.0. `model/model.json` records
the original ONNX SHA-256, exported SHA-256, layout, and source versions.

The full Apache License 2.0 is retained in `model/LICENSE-APACHE`.
NXRS-authored app integration and profiling remain under the repository's MIT
license. The combined app therefore carries both license notices.
