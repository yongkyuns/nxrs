#!/usr/bin/env python3
"""Export the pinned Microduck policy packages and independent ONNX Runtime references.

Install requirements.txt, then run this script from any directory. The model is
downloaded from its immutable Hub revision, or supplied with --onnx for offline
use. Pass --openmd-dir to also check the two pinned OpenMD policies. --check
verifies the committed weights and compares reference outputs within the float32
tolerance used by the Rust tests; CPU math kernels may round differently.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import urllib.request

import numpy as np
import onnx
import onnxruntime as ort


UPSTREAM_COMMIT = "258add0bb8478a2bab06c63c3174f25282b2d797"
HUB_REVISION = "236d1835b03ac7b45d962efbf2fe3a6940206112"
MODEL_URL = (
    "https://huggingface.co/pollen-robotics/microduck-policies/resolve/"
    f"{HUB_REVISION}/velstand.onnx"
)
ONNX_SHA256 = "ce894d30b3343036d499bfac1102bdaa58d59a21c1b58401ecb70fb6a2f63e0a"
OPENMD_REPOSITORY = "JoyandAI/OpenMicroDuck"
OPENMD_COMMIT = "b88bdd57cca4826153606ff5c8fd36d08d3ab9fc"
OPENMD_TRAINING_REPOSITORY = "JoyandAI/microduck_rl"
OPENMD_TRAINING_COMMIT = "c85b80c2044a3d843ebbfcb6ad1c1be0c5772b77"
OPENMD_POLICY_SET = "OpenMD_policy_settings_20261028"
OPENMD_POLICIES = {
    "walk": {
        "onnx": "OpenMD_walk.onnx",
        "sha256": "24267be20b81ecfea545512d1832f4c9a49d416dc35fde2314c8505760e99402",
    },
    "stand": {
        "onnx": "OpenMD_stand.onnx",
        "sha256": "783951c98a745a80994abad3dc18681916648c7012a51dc0fe34732edc3d48c4",
    },
}
OPENMD_HOME = [0.0, -0.08726646259971647, -0.457924, 0.0, 0.452984,
               0.3490658503988659, 0.3490658503988659, 0.0, 0.0, 0.0,
               0.0, 0.08726646259971647, 0.457924, 0.0, -0.452984]
REFERENCE_TOLERANCE = 1e-4
OUTPUT = Path(__file__).resolve().parents[2] / "app/microduck/model"

# File order matches policy.rs::Model, in output-major matrix order. The second
# normalizer tensor is already stddev + epsilon; do not add epsilon a second time.
TENSORS = [
    ("obs_normalizer._mean", (1, 61)),
    ("onnx::Div_24", (1, 61)),
    ("mlp.0.weight", (512, 61)),
    ("mlp.0.bias", (512,)),
    ("mlp.2.weight", (256, 512)),
    ("mlp.2.bias", (256,)),
    ("mlp.4.weight", (128, 256)),
    ("mlp.4.bias", (128,)),
    ("mlp.6.weight", (14, 128)),
    ("mlp.6.bias", (14,)),
]


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def check_graph(
    data: bytes, expected_sha256: str, description: str
) -> tuple[onnx.ModelProto, dict[str, np.ndarray]]:
    if digest(data) != expected_sha256:
        raise ValueError(f"ONNX SHA-256 differs from the pinned {description}")
    model = onnx.load_model_from_string(data)
    onnx.checker.check_model(model, full_check=True)
    graph = model.graph
    if [(x.domain, x.version) for x in model.opset_import] != [("", 18)]:
        raise ValueError("unexpected ONNX opset")
    for values, name, shape in [(graph.input, "obs", [1, 61]), (graph.output, "actions", [1, 14])]:
        if len(values) != 1:
            raise ValueError("unexpected number of model inputs or outputs")
        tensor = values[0]
        dims = [d.dim_value for d in tensor.type.tensor_type.shape.dim]
        if tensor.name != name or dims != shape or tensor.type.tensor_type.elem_type != onnx.TensorProto.FLOAT:
            raise ValueError(f"unexpected {name} type/shape")
    expected_ops = ["Sub", "Div", "Gemm", "Elu", "Gemm", "Elu", "Gemm", "Elu", "Gemm"]
    if [node.op_type for node in graph.node] != expected_ops:
        raise ValueError("graph is not the supported normalized 61/512/256/128/14 MLP")
    # Exact SHA already pins graph edges too. Check the arithmetic assumptions
    # explicitly so a future model update cannot silently reuse this exporter.
    for node in graph.node:
        attrs = {a.name: onnx.helper.get_attribute_value(a) for a in node.attribute}
        expected = {"alpha": 1.0, "beta": 1.0, "transB": 1} if node.op_type == "Gemm" else {"alpha": 1.0} if node.op_type == "Elu" else {}
        if attrs != expected or node.domain:
            raise ValueError(f"unsupported attributes for {node.name}")
    tensors = {tensor.name: onnx.numpy_helper.to_array(tensor) for tensor in graph.initializer}
    if set(tensors) != {name for name, _ in TENSORS}:
        raise ValueError("unexpected initializer set")
    for name, shape in TENSORS:
        tensor = tensors[name]
        if tensor.shape != shape or tensor.dtype != np.float32 or not np.isfinite(tensor).all():
            raise ValueError(f"invalid initializer {name}")
    if not (tensors["onnx::Div_24"] > 0.0).all():
        raise ValueError("normalizer divisor must be positive")
    return model, tensors


def reference_session(model: onnx.ModelProto) -> ort.InferenceSession:
    options = ort.SessionOptions()
    options.intra_op_num_threads = 1
    options.inter_op_num_threads = 1
    options.graph_optimization_level = ort.GraphOptimizationLevel.ORT_DISABLE_ALL
    return ort.InferenceSession(model.SerializeToString(), options, providers=["CPUExecutionProvider"])


def observations() -> np.ndarray:
    """Physical-scale cases, plus zero/home inputs, independent of Rust code."""
    random = np.random.default_rng(0x4D4943524F445543)
    values = np.zeros((32, 61), dtype=np.float32)
    values[1:, 5] = -1.0
    values[2, 48] = 0.25  # Forward.
    values[3, 49] = 0.15  # Left.
    values[4, 50] = 0.6   # Yaw.
    values[5, :3] = [0.2, -0.4, 0.6]
    values[5, 3:6] = [0.2, -0.1, -np.sqrt(0.95)]
    values[6, 51:55] = [0.2, -0.1, 0.3, -0.15]
    values[6, 57:60] = [0.005, 0.1, -0.1]
    for observation in values[7:]:
        observation[:3] = random.uniform(-2.0, 2.0, 3)
        gravity = random.uniform(-0.35, 0.35, 3)
        gravity[2] = -1.0
        observation[3:6] = gravity / np.linalg.norm(gravity)
        observation[6:20] = random.uniform(-0.4, 0.4, 14)
        observation[20:34] = random.uniform(-3.0, 3.0, 14)
        observation[34:48] = random.uniform(-1.0, 1.0, 14)
        observation[48:51] = random.uniform(-1.0, 1.0, 3) * [0.3, 0.2, 0.7]
        observation[51:55] = random.uniform(-0.2, 0.2, 4)
        observation[57:60] = random.uniform(-1.0, 1.0, 3) * [0.005, 0.1, 0.1]
    return values


def policy_reference(session: ort.InferenceSession) -> np.ndarray:
    rows = []
    for observation in observations():
        action = session.run(["actions"], {"obs": observation[None, :]})[0][0]
        rows.append(np.concatenate((observation, action)))
    return np.asarray(rows, dtype="<f4")


def controller_reference(session: ort.InferenceSession) -> np.ndarray:
    """Eight home/idle steps using the upstream f64 target arithmetic and history.

    Matches duck-control/obs.rs, robotd/control.rs::step/apply_action, and the
    final actuator clamp. Each row is raw actions[14], then final targets[15].
    This never calls the Rust port; ONNX Runtime evaluates every network step.
    """
    home = np.array([0, -.0873, -.4579, -.0049, .4530, .3491, .3491, 0, 0, 0, 0, .0873, .4579, .0049, -.4530], dtype=np.float64)
    joints = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14]
    observation = np.zeros((1, 61), dtype=np.float32)
    observation[0, 5] = -1.0
    previous = None
    rows = []
    for _ in range(8):
        action = session.run(["actions"], {"obs": observation})[0][0]
        unbounded = home.copy()
        unbounded[joints] += 0.9 * action.astype(np.float64)
        if previous is not None:
            for joint in joints:
                alpha = 0.5 if 5 <= joint < 9 else 0.7
                unbounded[joint] = alpha * unbounded[joint] + (1.0 - alpha) * previous[joint]
        previous = unbounded
        targets = np.clip(unbounded, -np.pi, np.pi)
        targets[9] = -5.0 * np.pi / 180.0
        rows.append(np.concatenate((action, targets)))
        observation[0, 34:48] = action  # Raw feedback, never scaled/filtered targets.
    return np.asarray(rows, dtype="<f4")


def openmd_controller_reference(session: ort.InferenceSession) -> np.ndarray:
    """Eight standing steps with OpenMD's training settings.

    The training task uses scale 1.0 and no post-policy low-pass. The exporter
    fixture starts at the STAND pose and records raw actions and final targets.
    """
    home = np.array(OPENMD_HOME, dtype=np.float64)
    joints = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14]
    observation = np.zeros((1, 61), dtype=np.float32)
    observation[0, 5] = -1.0
    rows = []
    for _ in range(8):
        action = session.run(["actions"], {"obs": observation})[0][0]
        unbounded = home.copy()
        unbounded[joints] += action.astype(np.float64)
        targets = np.clip(unbounded, -np.pi, np.pi)
        targets[9] = -5.0 * np.pi / 180.0
        rows.append(np.concatenate((action, targets)))
        observation[0, 34:48] = action  # Raw feedback, never scaled/filtered targets.
    return np.asarray(rows, dtype="<f4")


def emit(path: Path, data: bytes, check: bool, reference: bool = False) -> None:
    if not check:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return
    stored = path.read_bytes()
    if reference:
        actual = np.frombuffer(data, dtype="<f4")
        expected = np.frombuffer(stored, dtype="<f4")
        if actual.shape != expected.shape or not np.allclose(actual, expected, rtol=0, atol=REFERENCE_TOLERANCE):
            raise ValueError(f"ONNX Runtime reference differs: {path}")
    elif stored != data:
        raise ValueError(f"export differs: {path}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--onnx", type=Path, help="local copy of the exact pinned ONNX model")
    parser.add_argument(
        "--openmd-dir",
        type=Path,
        help="directory containing the exact pinned OpenMD_walk.onnx and OpenMD_stand.onnx",
    )
    parser.add_argument("--check", action="store_true", help="verify assets without rewriting them")
    args = parser.parse_args()
    data = args.onnx.read_bytes() if args.onnx else urllib.request.urlopen(MODEL_URL, timeout=30).read()
    model, tensors = check_graph(data, ONNX_SHA256, "official v10 policy")
    packed = b"".join(tensors[name].astype("<f4", copy=False).tobytes() for name, _ in TENSORS)
    if len(packed) != 791_584:
        raise ValueError("unexpected packed model size")
    session = reference_session(model)
    emit(OUTPUT / "velstand.f32le", packed, args.check)
    emit(OUTPUT / "policy_golden.f32le", policy_reference(session).tobytes(), args.check, reference=True)
    emit(OUTPUT / "controller_golden.f32le", controller_reference(session).tobytes(), args.check, reference=True)
    record = {
        "model": "pollen-robotics/microduck-policies/velstand.onnx",
        "policy_set": "v10",
        "hub_revision": HUB_REVISION,
        "source_url": MODEL_URL,
        "onnx_sha256": ONNX_SHA256,
        "packed_sha256": digest(packed),
        "packed_bytes": len(packed),
        "float32_constants": len(packed) // 4,
        "dimensions": [61, 512, 256, 128, 14],
        "activation": "ELU alpha=1 after the three hidden layers",
        "normalization": "(observation - mean) / exported divisor",
        "matrix_layout": "output-major, little-endian IEEE float32",
        "dense_macs_per_step": 196_864,
        "upstream_control_commit": UPSTREAM_COMMIT,
        "reference": "ONNX Runtime CPUExecutionProvider, graph optimizations disabled, one thread",
        "reference_tolerance": REFERENCE_TOLERANCE,
        "reference_policy_cases": 32,
        "reference_controller_steps": 8,
        "license": "Apache-2.0",
    }
    emit(OUTPUT / "model.json", (json.dumps(record, indent=2) + "\n").encode(), args.check)
    if args.openmd_dir:
        for movement, policy in OPENMD_POLICIES.items():
            source = args.openmd_dir / policy["onnx"]
            data = source.read_bytes()
            model, tensors = check_graph(data, policy["sha256"], f"OpenMD {movement} policy")
            packed = b"".join(tensors[name].astype("<f4", copy=False).tobytes() for name, _ in TENSORS)
            if len(packed) != 791_584:
                raise ValueError("unexpected packed model size")
            session = reference_session(model)
            prefix = f"openmd_{movement}"
            emit(OUTPUT / f"{prefix}.f32le", packed, args.check)
            emit(OUTPUT / f"{prefix}_policy_golden.f32le", policy_reference(session).tobytes(), args.check, reference=True)
            emit(
                OUTPUT / f"{prefix}_controller_golden.f32le",
                openmd_controller_reference(session).tobytes(),
                args.check,
                reference=True,
            )
            record = {
                "model": f"{OPENMD_REPOSITORY}/policies/{policy['onnx']}",
                "policy_set": OPENMD_POLICY_SET,
                "source_repository": OPENMD_REPOSITORY,
                "source_commit": OPENMD_COMMIT,
                "source_path": f"policies/{policy['onnx']}",
                "source_url": f"https://raw.githubusercontent.com/{OPENMD_REPOSITORY}/{OPENMD_COMMIT}/policies/{policy['onnx']}",
                "training_repository": OPENMD_TRAINING_REPOSITORY,
                "training_reference_commit": OPENMD_TRAINING_COMMIT,
                "onnx_sha256": policy["sha256"],
                "packed_sha256": digest(packed),
                "packed_bytes": len(packed),
                "float32_constants": len(packed) // 4,
                "dimensions": [61, 512, 256, 128, 14],
                "activation": "ELU alpha=1 after the three hidden layers",
                "normalization": "(observation - mean) / exported divisor",
                "matrix_layout": "output-major, little-endian IEEE float32",
                "dense_macs_per_step": 196_864,
                "training_home_position_rad": OPENMD_HOME,
                "training_action_scale": 1.0,
                "training_output_lowpass": None,
                "reference": "ONNX Runtime CPUExecutionProvider, graph optimizations disabled, one thread",
                "reference_tolerance": REFERENCE_TOLERANCE,
                "reference_policy_cases": 32,
                "reference_controller_steps": 8,
                "license": "Apache-2.0",
            }
            emit(OUTPUT / f"{prefix}.json", (json.dumps(record, indent=2) + "\n").encode(), args.check)
    packages = 1 + (len(OPENMD_POLICIES) if args.openmd_dir else 0)
    print(
        f"{'Verified' if args.check else 'Exported'} {packages} packages; "
        "32 policy cases and 8 controller steps per package"
    )
    print(f"onnx={onnx.__version__} onnxruntime={ort.__version__} numpy={np.__version__}")


if __name__ == "__main__":
    main()
