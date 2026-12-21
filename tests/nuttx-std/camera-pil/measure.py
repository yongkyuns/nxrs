"""Identify decoded recorded images and summarize measured target resources."""

import json
import math
import statistics

import numpy as np

from prepare import FPS, FRAME_BYTES, HEADER, HEIGHT, WIDTH

UUID = b"nxrs-video-v1\0\0\0"


def identify(frame, width=WIDTH, height=HEIGHT):
    # The luma plane is already available on decoded H.264 frames.
    image = frame.to_ndarray(format="gray")
    if image.shape != (height, width):
        raise ValueError("unexpected decoded picture size")
    cell_width = min(8, width // 27)
    margin = cell_width // 4
    cells = [float(image[2:6, i * cell_width + margin:(i + 1) * cell_width - margin].mean()) for i in range(27)]
    bits = [int(cell >= 128) for cell in cells]
    if bits[:2] != [1, 0] or sum(bits[2:26]) % 2 != bits[26]:
        raise ValueError("invalid replay picture marker")
    sequence = sum(bit << i for i, bit in enumerate(bits[2:26]))
    attachments = [bytes(item)[len(UUID):] for item in frame.side_data.values() if bytes(item).startswith(UUID)]
    if len(attachments) != 1:
        raise ValueError("missing or ambiguous decoded frame annotation")
    annotation = json.loads(attachments[0])
    return sequence, annotation, image


def luma_psnr(image, raw, index):
    _, width, height, _, _, _, data_offset = HEADER.unpack_from(raw)
    frame_bytes = width * height * 2
    offset = data_offset + index * frame_bytes
    source = np.frombuffer(raw, dtype=np.uint8, count=frame_bytes, offset=offset)
    source = source.reshape(height, width * 2)[:, ::2]
    # Match the HAL's full-range YUYV contract and the decoded gray image.
    reference = source[8:].astype(float)
    mse = float(np.mean((image[8:].astype(float) - reference) ** 2))
    return 99.0 if mse == 0 else 10 * math.log10(255 ** 2 / mse)


def percentile(values, p):
    ordered = sorted(values)
    return ordered[round((len(ordered) - 1) * p)]


def summarize(rows, metrics, labels, raw, clip_frames, dma_buffers=3):
    if len(rows) < 2 or len(metrics) < 2:
        raise ValueError("insufficient video or device resource observations")
    start, end = rows[0]["host_us"], rows[-1]["host_us"]
    seconds = (end - start) / 1e6
    epochs = {m["epoch_us"] for m in metrics if start <= m["host_us"] <= end}
    if len(epochs) != 1:
        raise ValueError("missing metrics or camera session changed during measurement")
    epoch = epochs.pop()
    samples = [m for m in metrics if m["epoch_us"] == epoch]
    offsets = [m["host_us"] - m["wall_us"] for m in samples]
    offset = min(offsets)
    samples = [m for m in samples if start <= m["host_us"] <= end]
    if len(samples) < 2:
        raise ValueError("insufficient resource samples inside the video window")
    first, last = samples[0], samples[-1]
    elapsed = last["wall_us"] - first["wall_us"]
    completed = last["delivered"] - first["delivered"]
    if elapsed <= 0 or completed <= 0:
        raise ValueError("replay source made no measured progress")
    # Capture time determines the absolute sample on the virtual source clock.
    # The independent immutable image marker must agree with the clip index.
    epoch_ms = first["epoch_ms"]
    if any(sample["epoch_ms"] != epoch_ms for sample in samples):
        raise ValueError("camera clock changed during measurement")
    marker_errors = 0
    timestamp_errors = 0
    for row in rows:
        sequence = round((row["capture_ms"] - epoch_ms) * FPS / 1000)
        row["sequence"] = sequence
        if row["capture_ms"] != epoch_ms + sequence * 1000 // FPS:
            timestamp_errors += 1
        if sequence < 0 or raw[HEADER.size + sequence % clip_frames] != row["marker"]:
            marker_errors += 1
    latency = [(row["host_us"] - offset - epoch - row["sequence"] * 1e6 / FPS) / 1000 for row in rows]
    # Exact decoded product frame IDs serve as keys. An observation may refer
    # to a source frame that was superseded before delivery, which is unscored.
    images = {(row["epoch"], row["frame_sequence"]): row["sequence"] for row in rows}
    observations = {}
    for row in rows:
        latest = row.get("latest")
        if latest:
            observations[(row["epoch"], latest["frame_sequence"])] = latest
    expected = {}
    for label in labels:
        for index in range(label["first"], label["last"] + 1):
            expected[index] = label["person"]
    confusion = {"tp": 0, "tn": 0, "fp": 0, "fn": 0, "unmatched": 0, "unlabelled": 0}
    for key, observation in observations.items():
        if key not in images:
            confusion["unmatched"] += 1
            continue
        index = images[key] % clip_frames
        if index not in expected:
            confusion["unlabelled"] += 1
            continue
        positive = any(obj["class"] == "person" for obj in observation["objects"])
        category = ("tp" if positive else "fn") if expected[index] else ("fp" if positive else "tn")
        confusion[category] += 1
    scored = sum(confusion[k] for k in ("tp", "tn", "fp", "fn"))
    bad_sequence = sum(b["sequence"] <= a["sequence"] or b["epoch"] != a["epoch"]
                       or b["frame_sequence"] <= a["frame_sequence"] or b["capture_ms"] < a["capture_ms"]
                       for a, b in zip(rows, rows[1:]))
    capture_errors = [abs((b["capture_ms"] - a["capture_ms"]) -
                          (b["sequence"] - a["sequence"]) * 1000 / FPS)
                      for a, b in zip(rows, rows[1:])]
    return {
        "seconds": seconds, "decoded_frames": len(rows), "decoded_fps": (len(rows) - 1) / seconds,
        "raw_scheduled_fps": completed * 1e6 / elapsed,
        "raw_borrow_fps": (last["borrowed"] - first["borrowed"]) * 1e6 / elapsed,
        "encoded_fps": (rows[-1]["frame_sequence"] - rows[0]["frame_sequence"]) / seconds,
        "raw_superseded": last["skipped"] - first["skipped"],
        "sequence_errors": bad_sequence,
        "marker_errors": marker_errors,
        "capture_timeline_error_p95_ms": percentile(capture_errors, .95),
        "capture_timeline_error_max_ms": max(capture_errors),
        "capture_timeline_errors": timestamp_errors,
        "luma_psnr_db_min": min(r["psnr"] for r in rows),
        "luma_psnr_db_median": statistics.median(r["psnr"] for r in rows),
        "latency_estimate_ms": {"median": statistics.median(latency), "p95": percentile(latency, .95), "max": max(latency)},
        "serial_clock_offset_spread_ms": (max(offsets) - min(offsets)) / 1000,
        "fresh_detections": len(observations), "fresh_detection_hz": len(observations) / seconds,
        "classification": confusion, "accuracy": (confusion["tp"] + confusion["tn"]) / scored if scored else None,
        "cpu_percent": [100 * (1 - (last[f"idle{i}_us"] - first[f"idle{i}_us"]) / elapsed) for i in range(first.get("cpu_count", 2))],
        "memory": {key: {"first": first[key], "last": last[key], "min": min(m[key] for m in samples),
                          "max": max(m[key] for m in samples)}
                   for key in ("user_free", "user_largest", "kernel_free", "kernel_largest", "user_used", "kernel_used")},
        "replay_copy_peak_us": max(m["max_copy_us"] for m in samples),
        "replay_copy_mean_us": (last["total_copy_us"] - first["total_copy_us"]) / completed,
        "fixture_cache_heap_bytes": first["cache_heap_bytes"],
        "user_heap_used_without_fixture_cache": last["user_used"] - first["cache_heap_bytes"],
        "estimated_product_user_heap_used": (last["user_used"] - first["cache_heap_bytes"] + dma_buffers * HEADER.unpack_from(raw)[1] * HEADER.unpack_from(raw)[2] * 2
            if dma_buffers is not None else None),
        "user_heap_free_without_fixture_cache": last["user_free"] + first["cache_heap_bytes"],
    }
