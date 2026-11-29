"""Negative controls for the evidence gate; these are not target evidence."""
import importlib.util
import json
from pathlib import Path
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("time_sync_oracle_tested", HERE / "oracle.py")
oracle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oracle)


def observation(name, request, elapsed):
    correction = ((request > 0) - (request < 0)) * min(abs(request) * 1000, elapsed // 2000)
    return dict(kind="observation", name=name, request_us=request, reference_ns=elapsed,
                monotonic_ns=elapsed, wall_ns=elapsed + correction, uncertainty_ns=220_000,
                reads=1_000_000, max_read_span_ns=10_000, max_pair_bound_ns=230_000)


def status(name, state, *, age=1_000_000, pending=0):
    return dict(kind="controller", name=name, state=state, initialized=True, source=0,
                age_ns=age, bound_ns=abs(pending) * 1000 + 350_000,
                pending_known=True, pending_us=pending)


def records(variant="controller"):
    rows = [dict(kind="begin", schema=1, variant=variant, tick_us=100),
            observation("baseline", 0, 250_000_000)]
    if variant == "controller":
        rows.append(dict(kind="hal_admission", slew_rate_ppm=500, exclusive=True, pre_epoch=True))
        for name, request in (("positive", 2000), ("negative", -2000)):
            rows.append(observation(name, request, 1_250_000_000))
            pending = 1375 if request > 0 else -1375
            rows.append(dict(kind="hal_pending", name=name, request_us=request,
                             elapsed_ns=1_250_000_000, pending_us=pending,
                             uncertainty_us=2, cancelled_us=pending))
        for request in (2_500_123, -2_500_123):
            rows.append(dict(kind="hal_range", request_us=request, pending_us=request,
                             rejected_unchanged=True))
        rows += [dict(kind="hal_lifecycle", reopened=True, drop_preserved=True,
                      set_cleared=True, reference_elapsed_ns=3_000_000_000),
                 status("seed", "Checking"), status("seed_checked", "Synchronized"),
                 status("controller_positive", "Adjusting", pending=2000),
                 observation("controller_positive", 2000, 4_500_000_000),
                 status("positive_settled", "Synchronized", age=4_500_000_000),
                 status("before_replacement", "Adjusting", age=1_000_000_000, pending=1500),
                 status("controller_negative", "Adjusting", pending=-2000),
                 observation("controller_negative", -2000, 4_500_000_000),
                 status("negative_settled", "Synchronized", age=4_500_000_000),
                 dict(kind="rejected", name="reordered", unchanged=True),
                 status("holdover", "Holdover", age=6_500_000_000),
                 status("refreshed", "Synchronized"), status("resumed", "Synchronized"),
                 dict(kind="lifecycle", old_epoch_rejected=True, controller_bytes=512,
                      reference_elapsed_ns=16_000_000_000)]
    rows.append(dict(kind="complete", schema=1, variant=variant,
                     reference_elapsed_ns=17_000_000_000 if variant == "controller" else 300_000_000))
    return rows


def transcript(rows):
    return "\n".join(oracle.PREFIX + json.dumps(row) for row in rows)


def wait_record(name, action, step, *, elapsed=None, start=50_000_000, span=10_000,
                uncertainty=22_000):
    requested = 250_000_000 if step else 1_250_000_000
    elapsed = requested if elapsed is None else elapsed
    offset = start + span // 2
    pending_elapsed = elapsed - offset + 10_000
    sign = 1 if action > 0 else -1
    correction = action if step else sign * min(abs(action) * 1000, (elapsed - offset) // 2000)
    pending = 0 if step else sign * max(abs(action) - pending_elapsed // 2_000_000, 0)
    return dict(kind="wait", name=name, step=step, action=action, requested_ns=requested,
                reference_ns=elapsed, monotonic_ns=elapsed, wall_ns=elapsed + correction,
                uncertainty_ns=uncertainty, action_offset_ns=start,
                action_completed_offset_ns=start + span, request_offset_ns=offset,
                request_span_ns=span, pending_elapsed_ns=pending_elapsed,
                pending_uncertainty_us=2, pending_us=pending)


def cores3_records(variant="controller"):
    rows = records(variant)
    rows[0].update(schema=2, tick_us=1000, clock_resolution_ns=1000, reference="timg1-xtal20mhz")
    rows[-1]["schema"] = 2
    for row in rows:
        if row["kind"] == "observation":
            row.update(uncertainty_ns=22_000, max_pair_bound_ns=23_000)
    if variant == "controller":
        rows[-1]["reference_elapsed_ns"] = 20_000_000_000
        rows[-1:-1] = [wait_record(name, action, step) for name, action, step in (
            ("positive", 2000, False), ("negative", -2000, False),
            ("forward", 3_000_000_000, True), ("backward", -3_000_000_000, True))]
    return rows


class OracleTests(unittest.TestCase):
    def test_complete_inventories(self):
        for variant in ("baseline", "controller"):
            rows = records(variant)
            result = oracle.analyze(transcript(rows), variant)
            self.assertEqual(result, dict(
                qualified=True, variant=variant,
                observations=[row for row in rows if row["kind"] == "observation"],
                controller_states=[row for row in rows if row["kind"] == "controller"],
                complete=rows[-1],
                limits=["Explicit instruction-driven QEMU model; no physical RTC/sleep qualification.",
                        "Dense sample extrema and API failure checks are enforced by target Rust assertions.",
                        "Source observations are synthetic policy inputs; GNSS/NTP source quality is not measured."]))
            self.assertEqual(result, oracle.analyze(transcript(rows), variant, profile="mps2"))

    def test_incomplete_duplicate_or_wrong_variant(self):
        rows = records()
        for changed in (rows[:-1], rows + [rows[-1]], rows[1:]):
            with self.assertRaises(ValueError):
                oracle.analyze(transcript(changed), "controller")
        with self.assertRaises(ValueError):
            oracle.analyze(transcript(rows), "baseline")

    def test_wrong_measurement_and_quality_controls(self):
        changes = [
            (1, "monotonic_ns", 900_000_000),
            (1, "max_pair_bound_ns", 500_000),
            (1, "wall_ns", 260_000_000),
            (1, "reads", 1),
            (2, "exclusive", False),
            (4, "pending_us", 2000),
            (4, "uncertainty_us", 1000),
            (7, "rejected_unchanged", False),
            (9, "drop_preserved", False),
            (11, "bound_ns", 2_000_000),
            (11, "pending_us", 100),
            (11, "pending_known", False),
            (11, "source", 1),
            (12, "state", "Synchronized"),
            (12, "pending_us", -2000),
            (12, "bound_ns", 100_000),
            (14, "age_ns", 6_000_000_000),
            (15, "pending_us", 0),
            (16, "pending_us", -3500),
            (20, "age_ns", 12_000_000_000),
            (23, "old_epoch_rejected", False),
            (23, "controller_bytes", 1_000_000),
            (24, "reference_elapsed_ns", 60_000_000_000),
        ]
        for index, key, value in changes:
            with self.subTest(index=index, key=key, value=value):
                rows = records()
                rows[index][key] = value
                with self.assertRaises(ValueError):
                    oracle.analyze(transcript(rows), "controller")

    def test_types_and_extra_fields(self):
        for key, value in (("tick_us", True), ("schema", "1"), ("unrecorded", 1)):
            rows = records()
            rows[0][key] = value
            with self.assertRaises(ValueError):
                oracle.analyze(transcript(rows), "controller")
        rows = records()
        del rows[12]["pending_known"]
        with self.assertRaises(ValueError):
            oracle.analyze(transcript(rows), "controller")

    def test_panics_are_not_hidden_by_completion(self):
        for marker in ("PANIC", "panic:", "panicked at", "Assertion failed"):
            with self.assertRaises(ValueError):
                oracle.analyze(transcript(records()) + "\n" + marker, "controller")


class CoreS3OracleTests(unittest.TestCase):
    def analyze(self, rows, variant="controller"):
        return oracle.analyze(transcript(rows), variant, profile="esp32s3-systimer")

    def reject_changes(self, changes):
        for index, values in changes:
            with self.subTest(index=index, values=values):
                rows = cores3_records()
                rows[index].update(values)
                with self.assertRaises(ValueError):
                    self.analyze(rows)

    def test_complete_profile_inventories(self):
        for variant, count in (("baseline", 3), ("controller", 29)):
            rows = cores3_records(variant)
            self.assertEqual(len(rows), count)
            result = self.analyze(rows, variant)
            self.assertTrue(result["qualified"])
            self.assertEqual(result["profile"], "esp32s3-systimer")
            self.assertEqual(result["waits"], [row for row in rows if row["kind"] == "wait"])
        self.assertLess(cores3_records()[-2]["wall_ns"], 0)

    def test_profile_metadata_cannot_be_inferred_or_mixed(self):
        self.reject_changes([
            (0, {"schema": 1}), (0, {"tick_us": 100}),
            (0, {"clock_resolution_ns": 1_000_000}),
            (0, {"reference": "systimer"}), (0, {"reference": "timg0-xtal20mhz"}),
            (28, {"schema": 1}), (28, {"variant": "baseline"}),
        ])
        with self.assertRaises(ValueError):
            oracle.analyze(transcript(cores3_records("baseline")), "baseline")
        with self.assertRaises(ValueError):
            self.analyze(records("baseline"), "baseline")
        with self.assertRaises(ValueError):
            oracle.analyze(transcript(records()), "controller", profile="unknown")

    def test_wait_inventory_and_order_are_exact(self):
        original = cores3_records()
        changed_sequences = [original[:24] + original[25:], original + [original[-1]],
                             original[:24] + [original[24]] + original[24:]]
        for left, right in ((23, 24), (24, 25), (26, 27), (27, 28)):
            changed = original.copy()
            changed[left], changed[right] = changed[right], changed[left]
            changed_sequences.append(changed)
        changed = original.copy()
        changed[25] = original[24]
        changed_sequences.append(changed)
        for rows in changed_sequences:
            with self.subTest(kinds=[(row["kind"], row.get("name")) for row in rows]):
                with self.assertRaises(ValueError):
                    self.analyze(rows)

    def test_every_record_has_exact_fields_and_types(self):
        for index, row in enumerate(cores3_records()):
            for key, value in row.items():
                wrong_type = True if type(value) is int else 1
                with self.subTest(index=index, key=key, fault="type"):
                    rows = cores3_records()
                    rows[index][key] = wrong_type
                    with self.assertRaises(ValueError):
                        self.analyze(rows)
                with self.subTest(index=index, key=key, fault="missing"):
                    rows = cores3_records()
                    del rows[index][key]
                    with self.assertRaises(ValueError):
                        self.analyze(rows)
            with self.subTest(index=index, fault="extra"):
                rows = cores3_records()
                rows[index]["unrecorded"] = 1
                with self.assertRaises(ValueError):
                    self.analyze(rows)

    def test_dense_clock_drift_corrections_and_uncertainty(self):
        self.reject_changes([
            (1, {"monotonic_ns": 250_030_000}), (1, {"wall_ns": 250_030_000}),
            (1, {"reads": 2}), (1, {"max_read_span_ns": -1}),
            (1, {"uncertainty_ns": 1999}), (1, {"max_pair_bound_ns": 500_000}),
            (1, {"monotonic_ns": -1}), (3, {"wall_ns": -1}),
            (3, {"wall_ns": 1_250_000_000}), (5, {"wall_ns": 1_250_000_000}),
            (13, {"wall_ns": 4_500_000_000}), (17, {"wall_ns": 4_500_000_000}),
            (4, {"pending_us": 2000}), (6, {"pending_us": -2000}),
            (4, {"uncertainty_us": 100}),
            (3, {"max_read_span_ns": 350_000, "max_pair_bound_ns": 400_000,
                 "uncertainty_ns": 702_000, "wall_ns": 1_250_000_000}),
            (1, {"max_read_span_ns": 100_000, "max_pair_bound_ns": 300_000,
                 "uncertainty_ns": 200_000, "wall_ns": 250_125_000}),
        ])

    def test_wait_action_pending_and_clock_arithmetic(self):
        self.reject_changes([
            (24, {"step": True}), (24, {"action": -2000}),
            (24, {"requested_ns": 250_000_000}),
            (24, {"monotonic_ns": 1_250_022_001}), (24, {"monotonic_ns": -1}),
            (24, {"wall_ns": 1_250_000_000}), (25, {"wall_ns": 1_250_000_000}),
            (24, {"wall_ns": -1}), (25, {"wall_ns": 1_250_600_000}),
            (26, {"wall_ns": 250_000_000}), (27, {"wall_ns": 250_000_000}),
            (26, {"wall_ns": -2_750_000_000}), (27, {"wall_ns": 3_250_000_000}),
            (24, {"pending_us": 2000}), (25, {"pending_us": -2000}),
            (24, {"pending_us": -1400}), (24, {"pending_us": 0}),
            (24, {"pending_us": 1450}), (25, {"pending_us": -1450}),
            (26, {"pending_us": 1}), (27, {"pending_us": -1}),
            (24, {"pending_uncertainty_us": 1}), (24, {"pending_uncertainty_us": 100}),
            (24, {"pending_elapsed_ns": 1_199_994_999}),
            (24, {"pending_elapsed_ns": -1}), (24, {"pending_elapsed_ns": 60_000_000_000}),
            (24, {"request_offset_ns": 50_000_000}), (24, {"request_span_ns": -1}),
            (24, {"uncertainty_ns": 1999}),
        ])

    def test_entire_action_must_overlap_the_wait(self):
        for index in range(24, 28):
            original = cores3_records()[index]
            for start, span in ((0, 10_000), (-10_000, 20_000),
                                (original["reference_ns"] - 10_000, 15_000),
                                (original["reference_ns"], 10_000)):
                with self.subTest(name=original["name"], start=start, span=span):
                    rows = cores3_records()
                    rows[index] = wait_record(original["name"], original["action"], original["step"],
                                              start=start, span=span)
                    with self.assertRaises(ValueError):
                        self.analyze(rows)

    def test_sleep_uses_scheduler_tick_and_bounded_lateness(self):
        for index in range(24, 28):
            original = cores3_records()[index]
            requested = original["requested_ns"]
            for elapsed, accepted in ((requested - 1_000_000, True),
                                      (requested - 1_000_001, False),
                                      (requested + requested // 50 + 22_000, True),
                                      (requested + requested // 50 + 22_001, False)):
                with self.subTest(name=original["name"], elapsed=elapsed):
                    rows = cores3_records()
                    rows[index] = wait_record(original["name"], original["action"], original["step"],
                                              elapsed=elapsed)
                    if accepted:
                        self.assertTrue(self.analyze(rows)["qualified"])
                    else:
                        with self.assertRaises(ValueError):
                            self.analyze(rows)

    def test_wait_uncertainty_cannot_hide_missing_slew_step_or_reversal(self):
        self.reject_changes([
            (24, {"uncertainty_ns": 600_000, "wall_ns": 1_250_000_000}),
            (25, {"uncertainty_ns": 600_000, "wall_ns": 1_250_000_000}),
            (26, {"uncertainty_ns": 3_000_000_000, "wall_ns": 250_000_000}),
            (27, {"uncertainty_ns": 3_000_000_000, "wall_ns": 250_000_000}),
            (24, {"uncertainty_ns": 3_000_000_000, "monotonic_ns": -1}),
            (24, {"uncertainty_ns": 500_000_000, "reference_ns": 1_500_000_000}),
            (24, {"pending_uncertainty_us": 1000, "pending_us": 2000}),
        ])
        rows = cores3_records()
        rows[24] = wait_record("positive", 2000, False, span=478_000)
        with self.assertRaises(ValueError):
            self.analyze(rows)

    def test_completion_covers_all_waits_and_post_wait_queries(self):
        rows = cores3_records()
        minimum = rows[23]["reference_elapsed_ns"] + sum(
            row["request_offset_ns"] + row["pending_elapsed_ns"] for row in rows[24:28])
        rows[-1]["reference_elapsed_ns"] = minimum
        self.assertTrue(self.analyze(rows)["qualified"])
        rows[-1]["reference_elapsed_ns"] -= 1
        with self.assertRaises(ValueError):
            self.analyze(rows)
        self.reject_changes([(28, {"reference_elapsed_ns": 60_000_000_000})])

    def test_panics_are_not_hidden_by_core_completion(self):
        for marker in ("PANIC", "panic:", "panicked at", "Assertion failed"):
            with self.assertRaises(ValueError):
                oracle.analyze(transcript(cores3_records()) + "\n" + marker, "controller",
                               profile="esp32s3-systimer")


if __name__ == "__main__":
    unittest.main()
