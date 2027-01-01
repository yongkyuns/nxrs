#!/usr/bin/env python3
"""Evaluate the complete pinned NanoDet on frozen camera images.

Fit activation ranges and choose scales/operating threshold on the existing
stratified COCO calibration half. Evaluate the other half and Open Images only
after selection. ONNX Runtime is a host reference, not a firmware dependency.
"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
from pathlib import Path
import time
import urllib.request

import numpy as np
import onnx
import onnxruntime as ort
from onnx import numpy_helper
from onnxruntime.quantization import CalibrationDataReader, QuantFormat, QuantType, quantize_static
import torch

from compare_operating_points import calibration_ids, load, measure, select_threshold
from evaluate_alternatives import NanoDet, digest
from prepare import camera_jpeg
from report import latency
from report_boxes import evaluate as evaluate_boxes

RESULTS = Path(__file__).with_name("results")
HEADS = ["cls8", "cls16", "cls32", "reg8", "reg16", "reg32"]


def frozen_images(data, name, pin, fetch):
    manifest = RESULTS / "2026-10-21-pico" / pin["sample_manifest"]
    if digest(manifest) != pin["manifest_sha256"]:
        raise ValueError("frozen image manifest changed")
    records = json.loads(manifest.read_text())
    directory = data / name
    directory.mkdir(parents=True, exist_ok=True)

    def verify(item):
        index, record = item
        identity = record["id"]
        filename = f"{identity:012d}.jpg" if isinstance(identity, int) else f"{identity}.jpg"
        path = directory / filename
        if not path.exists():
            if not fetch:
                raise FileNotFoundError(f"{path}; use --fetch to restore the frozen sample")
            for attempt in range(3):
                try:
                    with urllib.request.urlopen(records["image_base"] + filename, timeout=30) as response:
                        raw = response.read(8 * 1024 * 1024 + 1)
                    break
                except OSError:
                    if attempt == 2:
                        raise
                    time.sleep(1)
            if len(raw) > 8 * 1024 * 1024 or hashlib.sha256(raw).hexdigest() != record["source_sha256"]:
                raise ValueError(f"source image changed: {filename}")
            camera_jpeg(raw, path, (record["width"], record["height"]))
        if digest(path) != record["jpeg_sha256"]:
            raise ValueError(f"camera JPEG changed: {filename}")
        return index, record["label"], path

    with ThreadPoolExecutor(max_workers=4) as pool:
        rows = list(pool.map(verify, enumerate(records["images"])))
    if len(rows) != pin["count"]:
        raise ValueError("frozen image count changed")
    return rows


class Calibration(CalibrationDataReader):
    def __init__(self, detector, rows):
        self.detector = detector
        self.rows = iter(rows)

    def get_next(self):
        row = next(self.rows, None)
        if row is None:
            return None
        return {"image": self.detector.prepare(row[2].read_bytes(), 320, 240)["img"].numpy()}


class RawHeads(torch.nn.Module):
    def __init__(self, model):
        super().__init__()
        self.model = model

    def forward(self, image):
        classes, boxes = self.model(image)
        return tuple(classes) + tuple(boxes)


def export_float(model, path):
    example = torch.zeros(1, 3, 320, 320)
    # Trace ordinary forward first. Upstream's ONNX-specific forward changes
    # class logits into probabilities and rearranges the six outputs.
    traced = torch.jit.trace(RawHeads(model).eval(), example)
    torch.onnx.export(traced, example, path, opset_version=17,
                      input_names=["image"], output_names=HEADS, do_constant_folding=True)
    onnx.checker.check_model(str(path))


def quantize(model, path, detector, rows, per_channel, options):
    quantize_static(model, path, Calibration(detector, rows), quant_format=QuantFormat.QDQ,
                    activation_type=QuantType.QInt8, weight_type=QuantType.QInt8,
                    per_channel=per_channel, extra_options=options)
    onnx.checker.check_model(str(path))


def power_of_two_ranges(float_path, average_path, rounding):
    graph = onnx.load(str(float_path)).graph
    average = onnx.load(str(average_path)).graph
    weights = {value.name: numpy_helper.to_array(value) for value in graph.initializer}
    initializers = {value.name: numpy_helper.to_array(value) for value in average.initializer}
    scales = {
        node.input[0]: float(initializers[node.input[1]])
        for node in average.node if node.op_type == "QuantizeLinear"
        and node.input[0] not in initializers and initializers[node.input[1]].ndim == 0
    }
    for node in graph.node:
        if node.op_type == "Conv":
            scales[node.input[1]] = float(np.max(np.abs(weights[node.input[1]]))) / 127
    return {
        tensor: [{"scale": np.array(2 ** rounding(math.log2(max(scale, 1e-8))), dtype=np.float32),
                  "zero_point": np.array(0, dtype=np.int8)}]
        for tensor, scale in scales.items()
    }


class Engine:
    def __init__(self, head, path, optimized):
        self.head = head
        options = ort.SessionOptions()
        options.intra_op_num_threads = options.inter_op_num_threads = 1
        options.optimized_model_filepath = str(optimized)
        self.session = ort.InferenceSession(str(path), options, providers=["CPUExecutionProvider"])
        self.operators = dict(Counter(node.op_type for node in onnx.load(str(optimized)).graph.node))

    def __call__(self, tensor):
        values = [torch.from_numpy(value) for value in self.session.run(HEADS, {"image": tensor.numpy()})]
        return values[:3], values[3:]


def verify_integer_graph(path, optimized, convolutions):
    graph = onnx.load(str(path)).graph
    values = {value.name: numpy_helper.to_array(value) for value in graph.initializer}
    for node in graph.node:
        if node.op_type in ("QuantizeLinear", "DequantizeLinear"):
            scale, zero = (values[name] for name in node.input[1:3])
            if np.any(scale <= 0) or np.any(np.frexp(scale)[0] != .5) or np.any(zero != 0):
                raise ValueError("quantization must use symmetric powers-of-two")
            if zero.dtype == np.int8:
                if scale.ndim != 0 or zero.ndim != 0:
                    raise ValueError("S8 tensors require scalar quantization")
            elif zero.dtype != np.int32 or np.any(scale != scale.flat[0]):
                raise ValueError("unexpected bias quantization")
    graph = onnx.load(str(optimized)).graph
    allowed = {"QLinearConv", "QLinearLeakyRelu", "QLinearConcat", "QLinearAdd",
               "Transpose", "Reshape", "Split", "Resize", "NhwcMaxPool",
               "QuantizeLinear", "DequantizeLinear"}
    operators = Counter(node.op_type for node in graph.node)
    boundaries = [node for node in graph.node if node.op_type == "QuantizeLinear"]
    outputs = {node.output[0] for node in graph.node if node.op_type == "DequantizeLinear"}
    if (set(operators) - allowed or operators["QLinearConv"] != convolutions
            or len(boundaries) != 1 or boundaries[0].input[0] != "image" or outputs != set(HEADS)):
        raise ValueError("optimized graph must run integer numerics between input and output")


def predict(detector, rows, scores_path=None, boxes_path=None):
    scores, times, boxes = [], [], []
    for index, label, path in rows:
        score, elapsed, _, found, truncated = detector.detect(path.read_bytes(), 320, 240)
        scores.append((index, label, score))
        times.append(elapsed)
        if boxes_path:
            boxes.append("\t".join([str(index), str(int(truncated))] +
                                   [",".join(map(str, box)) for box in found]) + "\n")
    if scores_path:
        scores_path.write_text("".join(f"{index}\t{label}\t{score}\n" for index, label, score in scores))
    if boxes_path:
        boxes_path.write_text("".join(boxes))
    return scores, latency(times)


def resources(model):
    calls = []

    def record(conv, inputs, output):
        calls.append((conv.weight.numel(), output.shape[-2] * output.shape[-1],
                      inputs[0].numel() + output.numel(), conv.out_channels))

    hooks = [conv.register_forward_hook(record) for conv in model.modules() if isinstance(conv, torch.nn.Conv2d)]
    try:
        with torch.inference_mode():
            model(torch.zeros(1, 3, 320, 320))
    finally:
        for hook in hooks:
            hook.remove()
    return {"convolutions": len(calls),
            "convolution_macs": sum(weights * pixels for weights, pixels, _, _ in calls),
            "int8_weight_bytes": sum(weights for weights, _, _, _ in calls),
            "int32_bias_bytes": 4 * sum(channels for _, _, _, channels in calls),
            "untiled_convolution_input_output_bytes": max(live for _, _, live, _ in calls)}


def compact_metrics(rows, threshold):
    result = measure(rows, threshold)
    return {key: result[key] for key in ("threshold_permille", "tp", "tn", "fp", "fn", "recall", "precision")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--checkpoint", type=Path, required=True)
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--fetch", action="store_true")
    parser.add_argument("--annotations", type=Path, help="verified COCO annotations for fixed-threshold box evaluation")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=False)
    pins = json.loads((RESULTS / "2026-10-21-pico/datasets.json").read_text())
    datasets = {name: frozen_images(args.data, name, pin, args.fetch)
                for name, pin in zip(("coco", "oi"), pins)}
    reference = load(RESULTS / "2026-10-21-pico/host-vww-scores.tsv")
    if [row[:2] for row in datasets["coco"]] != [row[:2] for row in reference]:
        raise ValueError("calibration sample order changed")
    split = calibration_ids(reference)
    calibration = [row for row in datasets["coco"] if row[0] in split]
    holdout = [row for row in datasets["coco"] if row[0] not in split]
    detector = NanoDet(args.source, args.checkpoint)
    original = detector.model
    provenance = {key: value for key, value in detector.provenance.items() if key not in ("engine", "threshold")}
    report = {"model": provenance, "engine": "ONNX Runtime CPU, one thread; upstream preprocessing and decoding",
              "onnxruntime": ort.__version__,
              "resources": resources(original), "calibration": {}, "holdout": {}}
    float_path = args.out / "float.onnx"
    average_path = args.out / "average.onnx"
    export_float(original, float_path)
    common = {"ActivationSymmetric": True, "WeightSymmetric": True, "CalibTensorRangeSymmetric": True}
    quantize(float_path, average_path, detector, calibration, True, {**common, "CalibMovingAverage": True})

    # The native S8 adapter uses scalar powers-of-two and zero zero-points.
    # Choose between two rounding rules on calibration images alone.
    for name, rounding in (("nearest", round), ("ceil", math.ceil)):
        candidate = args.out / f"{name}.onnx"
        overrides = power_of_two_ranges(float_path, average_path, rounding)
        quantize(float_path, candidate, detector, calibration, False,
                 {**common, "TensorQuantOverrides": overrides})
        detector.model = Engine(original.head, candidate, args.out / f"{name}-optimized.onnx")
        verify_integer_graph(candidate, args.out / f"{name}-optimized.onnx", report["resources"]["convolutions"])
        scores, _ = predict(detector, calibration)
        threshold = select_threshold(scores, .05)
        report["calibration"][name] = compact_metrics(scores, threshold)
    selected = max(report["calibration"], key=lambda name: (
        report["calibration"][name]["recall"], -report["calibration"][name]["fp"]))
    threshold = report["calibration"][selected]["threshold_permille"]
    report["selected"] = selected
    report["selected_sha256"] = digest(args.out / f"{selected}.onnx")
    report["selected_optimized_sha256"] = digest(args.out / f"{selected}-optimized.onnx")

    for name, path in (("float", float_path), (selected, args.out / f"{selected}.onnx")):
        detector.model = Engine(original.head, path, args.out / f"{name}-optimized.onnx")
        if name == "float":
            scores, _ = predict(detector, calibration)
            selected_threshold = select_threshold(scores, .05)
        else:
            selected_threshold = threshold
        report["holdout"][name] = {"operators": detector.model.operators}
        for dataset, rows in (("coco", holdout), ("oi", datasets["oi"])):
            scores, timing = predict(detector, rows, args.out / f"{name}-{dataset}-scores.tsv")
            prior = load(RESULTS / "2026-10-22-alternatives" / f"nanodet-{dataset}/scores.tsv")
            if any(prior[index][:2] != (index, label) for index, label, _ in scores):
                raise ValueError("reference sample order changed")
            differences = [abs(score - prior[index][2]) for index, _, score in scores]
            report["holdout"][name][dataset] = {
                **compact_metrics(scores, selected_threshold),
                "mean_absolute_score_difference_permille": float(np.mean(differences)),
                "max_absolute_score_difference_permille": max(differences), "latency": timing}
    if args.annotations:
        manifest = RESULTS / "2026-10-21-pico" / pins[0]["sample_manifest"]
        dataset = json.loads(manifest.read_text())
        raw = args.annotations.read_bytes()
        if hashlib.sha256(raw).hexdigest() != dataset["annotations_sha256"]:
            raise ValueError("COCO annotation identity changed")
        dataset["images"] = [dataset["images"][index] for index, _, _ in holdout]
        rows = [(i, label, path) for i, (_, label, path) in enumerate(holdout)]
        report["held_out_fixed_threshold_localization"] = {}
        for name in ("float", selected):
            detector.model = Engine(original.head, args.out / f"{name}.onnx", args.out / f"{name}-optimized.onnx")
            boxes = args.out / f"{name}-boxes.tsv"
            predict(detector, rows, boxes_path=boxes)
            localization = evaluate_boxes(dataset, json.loads(raw), boxes.read_text().splitlines())
            report["held_out_fixed_threshold_localization"][name] = {
                key: value for key, value in localization.items() if key != "images"}
    (args.out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
