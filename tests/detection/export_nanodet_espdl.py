#!/usr/bin/env python3
"""Export the selected int8 NanoDet ranges through ESP-PPQ for S3 qualification."""
import argparse
import json
from pathlib import Path

import numpy as np
import onnx
from onnx import numpy_helper
import torch
from torch.utils.data import DataLoader, Dataset

from esp_ppq.api import espdl_quantize_onnx, export_ppq_graph
from esp_ppq.api.espdl_interface import generate_test_value
from esp_ppq.core import TargetPlatform
from esp_ppq.executor import TorchExecutor
from esp_ppq.IR import QuantableOperation

from compare_operating_points import calibration_ids, load, select_threshold
from evaluate_alternatives import NanoDet, digest
from evaluate_nanodet_int8 import HEADS, RESULTS, compact_metrics, frozen_images, predict


class CalibrationImages(Dataset):
    def __init__(self, detector, rows):
        self.detector, self.rows = detector, rows

    def __len__(self):
        return len(self.rows)

    def __getitem__(self, index):
        return self.detector.prepare(self.rows[index][2].read_bytes(), 320, 240)["img"][0]


def transfer_ranges(graph, selected):
    # ESP-PPQ shares ranges across layout/elementwise operations and uses its
    # own target rounding. Transfer the selected scalar ranges to the
    # owning configurations, then recompute dependent Conv bias exponents.
    qdq = onnx.load(str(selected)).graph
    initializers = {value.name: numpy_helper.to_array(value) for value in qdq.initializer}
    ranges = {}
    for node in qdq.node:
        if node.op_type == "QuantizeLinear":
            ranges[node.input[0]] = float(initializers[node.input[1]])
        elif node.op_type == "DequantizeLinear" and node.input[0] in initializers:
            value, scale = initializers[node.input[0]], initializers[node.input[1]]
            if value.dtype == np.int8 and scale.ndim == 0:
                ranges[node.input[0].removesuffix("_quantized")] = float(scale)
    transferred = set()
    for op in graph.operations.values():
        if isinstance(op, QuantableOperation):
            for config, variable in op.config_with_variable:
                if (config.dominated_by == config and config.is_revisable()
                        and config.num_of_bits == 8 and variable.name in ranges):
                    config.scale = torch.tensor(ranges[variable.name], dtype=torch.float32)
                    transferred.add(variable.name)
    for op in graph.operations.values():
        if isinstance(op, QuantableOperation) and op.type == "Conv" and len(op.inputs) == 3:
            activation, weight, bias = op.input_quant_config
            bias.scale = activation.scale * weight.scale
    return len(transferred), len(ranges)


class VendorEngine:
    def __init__(self, graph, head):
        self.executor = TorchExecutor(graph=graph, device="cpu")
        self.head = head

    def __call__(self, image):
        outputs = self.executor.forward(image, output_names=HEADS)
        return outputs[:3], outputs[3:]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--checkpoint", type=Path, required=True)
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--host-run", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=False)
    report = json.loads((args.host_run / "report.json").read_text())
    selected = args.host_run / f"{report['selected']}.onnx"
    if digest(selected) != report["selected_sha256"]:
        raise ValueError("selected ONNX model identity changed")
    detector = NanoDet(args.source, args.checkpoint)
    if digest(args.checkpoint) != report["model"]["model_sha256"]:
        raise ValueError("checkpoint differs from the host qualification")
    pins = json.loads((RESULTS / "2026-10-21-pico/datasets.json").read_text())
    datasets = {name: frozen_images(args.data, name, pin, False)
                for name, pin in zip(("coco", "oi"), pins)}
    split = calibration_ids(load(RESULTS / "2026-10-21-pico/host-vww-scores.tsv"))
    calibration = [row for row in datasets["coco"] if row[0] in split]
    model = args.out / "nanodet.espdl"
    graph = espdl_quantize_onnx(
        str(args.host_run / "float.onnx"), str(model),
        DataLoader(CalibrationImages(detector, calibration), batch_size=1, shuffle=False),
        calib_steps=len(calibration), input_shape=[1, 3, 320, 320],
        target="esp32s3", quant_type="w8a8", device="cpu", error_report=False, skip_export=True)
    transferred, available = transfer_ranges(graph, selected)
    test_image = detector.prepare(datasets["coco"][0][2].read_bytes(), 320, 240)["img"]
    values = generate_test_value(graph, "cpu", test_image)
    export_ppq_graph(graph, TargetPlatform.ESPDL_INT8, str(model),
                     str(args.out / "quantization.json"), export_config=True, values_for_test=values)
    detector.model = VendorEngine(graph, detector.model.head)
    scores, _ = predict(detector, calibration)
    threshold = select_threshold(scores, .05)
    result = {"selected_onnx_sha256": digest(selected), "espdl_sha256": digest(model),
              "transferred_ranges": transferred, "available_ranges": available,
              "calibration": compact_metrics(scores, threshold)}
    for name, rows in (("coco", [row for row in datasets["coco"] if row[0] not in split]),
                       ("oi", datasets["oi"])):
        scores, timing = predict(detector, rows, args.out / f"{name}-scores.tsv")
        result[name] = {**compact_metrics(scores, threshold), "latency": timing}
    (args.out / "report.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
