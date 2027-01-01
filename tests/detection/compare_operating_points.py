#!/usr/bin/env python3
"""Compare the frozen detector scores at a common false-positive budget."""
import argparse
import hashlib
from pathlib import Path

from report import metrics


def load(path):
    rows = [tuple(map(int, line.split()[:3])) for line in path.read_text().splitlines()]
    if any(index != position or label not in (0, 1) or not 0 <= score <= 1000
           for position, (index, label, score) in enumerate(rows)):
        raise ValueError(f"invalid score rows: {path}")
    return rows


def calibration_ids(rows):
    # Stratified, deterministic split independent of model scores.
    return {
        index
        for label in (0, 1)
        for index, _, _ in sorted(
            (row for row in rows if row[1] == label),
            key=lambda row: hashlib.sha256(f"nxrs-detector-cal-v1:{row[0]}".encode()).digest()
        )[:sum(row[1] == label for row in rows) // 2]
    }


def measure(rows, threshold):
    return metrics([row[1] for row in rows], [row[2] for row in rows], threshold)


def select_threshold(rows, budget):
    negatives = sorted((score for _, label, score in rows if label == 0), reverse=True)
    # The next rejected score plus one is the lowest attainable threshold
    # satisfying the budget, including ties. 1001 means no accepted score.
    allowed = int(budget * len(negatives))
    return negatives[allowed] + 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--budget", type=float, default=0.05)
    args = parser.parse_args()
    if not 0 <= args.budget < 1:
        parser.error("budget must be in [0, 1)")
    root = Path(__file__).with_name("results")
    pico = root / "2026-10-21-pico"
    alternatives = root / "2026-10-22-alternatives"
    vww = root / "2026-10-21"
    models = {"PICO": (pico / "host-vww-scores.tsv", pico / "host-oi-scores.tsv"),
              "VWW": (vww / "scores.tsv", vww / "open-images/scores.tsv")}
    for name in ("nanodet", "fomo-159781-int8", "fomo-278974-int8"):
        models[name] = tuple(alternatives / f"{name}-{dataset}" / "scores.tsv"
                             for dataset in ("coco", "oi"))
    reference = tuple(load(path) for path in models["PICO"])
    calibration = calibration_ids(reference[0])
    print("| Model | Threshold | COCO holdout FP / recall | Open Images FP / recall |")
    print("| --- | ---: | ---: | ---: |")
    for name, paths in models.items():
        coco, oi = (load(path) for path in paths)
        if any([row[:2] for row in data] != [row[:2] for row in ref]
               for data, ref in zip((coco, oi), reference)):
            raise ValueError(f"unaligned labels or sample IDs: {name}")
        threshold = select_threshold([row for row in coco if row[0] in calibration], args.budget)
        held_out = [row for row in coco if row[0] not in calibration]
        scores = [measure(data, threshold) for data in (held_out, oi)]
        results = [f"{score['fp']}/{score['fp'] + score['tn']} / {score['recall']:.1%}"
                   for score in scores]
        print(f"| {name} | {threshold / 1000:.3f} | {results[0]} | {results[1]} |")


if __name__ == "__main__":
    main()
