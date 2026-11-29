"""Strict inventory and independent arithmetic for production time API output."""
import json

PREFIX = "TIME_SYNC "
SECOND = 1_000_000_000
FIELDS = {
    "begin": "schema variant tick_us",
    "observation": "name request_us reference_ns monotonic_ns wall_ns uncertainty_ns reads max_read_span_ns max_pair_bound_ns",
    "hal_admission": "slew_rate_ppm exclusive pre_epoch",
    "hal_pending": "name request_us elapsed_ns pending_us uncertainty_us cancelled_us",
    "hal_range": "request_us pending_us rejected_unchanged",
    "hal_lifecycle": "reopened drop_preserved set_cleared reference_elapsed_ns",
    "controller": "name state initialized source age_ns bound_ns pending_known pending_us",
    "rejected": "name unchanged",
    "lifecycle": "old_epoch_rejected controller_bytes reference_elapsed_ns",
    "wait": "name step action requested_ns reference_ns monotonic_ns wall_ns uncertainty_ns action_offset_ns action_completed_offset_ns request_offset_ns request_span_ns pending_elapsed_ns pending_uncertainty_us pending_us",
    "complete": "schema variant reference_elapsed_ns",
}
STRINGS = {"kind", "variant", "name", "state", "reference"}
BOOLS = {"exclusive", "pre_epoch", "rejected_unchanged", "reopened", "drop_preserved",
         "set_cleared", "initialized", "pending_known", "unchanged", "old_epoch_rejected", "step"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def analyze(text, variant, *, profile="mps2"):
    require(variant in ("baseline", "controller"), "unknown software variant")
    require(profile in ("mps2", "esp32s3-systimer"), "unknown clock profile")
    cores3 = profile == "esp32s3-systimer"
    schema = 2 if cores3 else 1
    clock_resolution_ns = 1_000 if cores3 else 100_000
    endpoint_floor = 2 * clock_resolution_ns
    begin = {"kind": "begin", "schema": schema, "variant": variant,
             "tick_us": 1000 if cores3 else 100}
    if cores3:
        begin.update(clock_resolution_ns=clock_resolution_ns, reference="timg1-xtal20mhz")
    require(not any(marker in text for marker in ("PANIC", "panic:", "panicked at", "Assertion failed")),
            "target reported a kernel/Rust failure")
    rows = [json.loads(line[len(PREFIX):]) for line in text.replace("\r", "").splitlines()
            if line.startswith(PREFIX)]
    require(len(rows) == (3 if variant == "baseline" else 29 if cores3 else 25),
            "incomplete or duplicated transcript")
    index = 0

    def take(kind, name=None):
        nonlocal index
        row = rows[index]
        index += 1
        require(type(row) is dict and row.get("kind") == kind, f"record {index}: expected {kind}")
        fields = set(begin) if kind == "begin" else {"kind", *FIELDS[kind].split()}
        require(set(row) == fields, f"{kind}: missing/extra field")
        for key, value in row.items():
            expected = str if key in STRINGS else bool if key in BOOLS else int
            require(type(value) is expected, f"{kind}.{key}: wrong type")
        if name is not None:
            require(row["name"] == name, f"{kind}: wrong sequence")
        return row

    observations, states, waits = [], [], []
    controller_elapsed = 0

    def observation(name, request, duration):
        row = take("observation", name)
        require(row["request_us"] == request, "correction differs from requested public operation")
        elapsed, mono, wall = (row[key] for key in ("reference_ns", "monotonic_ns", "wall_ns"))
        uncertainty, span, bound = (row[key] for key in
                                    ("uncertainty_ns", "max_read_span_ns", "max_pair_bound_ns"))
        require(duration <= elapsed < duration + SECOND // 10, "observation window differs")
        require(row["reads"] >= 2 and 0 < span < elapsed, "missing dense read observations")
        require(endpoint_floor <= uncertainty <= endpoint_floor + 2 * span, "incoherent endpoint bracket")
        require(endpoint_floor + span <= bound < 500_000, "dense read budget cannot exclude old staircase")
        if cores3:
            require(uncertainty < min(500_000, elapsed // 2000),
                    "endpoint uncertainty can conceal a 500 ppm clock error")
        require(abs(mono - elapsed) <= uncertainty, "std Instant differs from independent counter")
        expected = ((request > 0) - (request < 0)) * min(abs(request) * 1000, elapsed // 2000)
        require(abs(wall - mono - expected) <= uncertainty, "wall correction differs from 500 ppm elapsed budget")
        require(elapsed <= row["reads"] * (bound - endpoint_floor) * 2000,
                "sample count contradicts interval bound")
        observations.append(row)

    def wait(name, action, step):
        row = take("wait", name)
        requested = SECOND // 4 if step else 5 * SECOND // 4
        require(row["action"] == action and row["step"] == step and row["requested_ns"] == requested,
                "wait action or requested sleep differs")
        elapsed, mono, wall, uncertainty = (row[key] for key in
                                            ("reference_ns", "monotonic_ns", "wall_ns", "uncertainty_ns"))
        start, finish, offset, span = (row[key] for key in
                                      ("action_offset_ns", "action_completed_offset_ns",
                                       "request_offset_ns", "request_span_ns"))
        require(endpoint_floor <= uncertainty < 500_000, "wait endpoint uncertainty is unbounded")
        require(0 < start <= finish < elapsed, "clock action was not entirely inside the running wait")
        require(span == finish - start and offset == start + span // 2,
                "wait action bracket or midpoint differs")
        budget = uncertainty + span
        require(budget < 500_000, "wait action uncertainty hides clock behavior")
        require(elapsed + begin["tick_us"] * 1000 >= requested,
                "monotonic sleep returned before its scheduler tolerance")
        require(elapsed <= requested + requested // 50 + uncertainty,
                "monotonic sleep exceeded its lateness budget")
        require(mono > 0 and abs(mono - elapsed) <= uncertainty,
                "wait Instant differs from independent counter")
        pending_elapsed, pending, pending_uncertainty = (row[key] for key in
                                                        ("pending_elapsed_ns", "pending_us",
                                                         "pending_uncertainty_us"))
        require(elapsed - offset <= pending_elapsed < 60 * SECOND,
                "pending query is outside the post-wait reference interval")
        minimum_pending_uncertainty = 1 + (span + endpoint_floor + 1_999_999) // 2_000_000
        require(minimum_pending_uncertainty <= pending_uncertainty < 100,
                "wait pending uncertainty hides the correction")
        if step:
            require(pending == 0, "realtime step left a pending slew")
            expected = action
        else:
            applied = min(abs(action) * 1000, (elapsed - offset) // 2000)
            sign = 1 if action > 0 else -1
            expected = sign * applied
            expected_pending = sign * max(abs(action) - pending_elapsed // 2_000_000, 0)
            require(abs(pending - expected_pending) <= pending_uncertainty,
                    "wait pending differs from 500 ppm elapsed budget")
            require(pending * action > 0 and abs(pending) < abs(action) - 500,
                    "wait did not encounter the active signed correction")
            require(budget < applied, "wait uncertainty can conceal the requested slew")
        require(abs(wall - mono - expected) <= budget,
                "wait wall correction differs from the public clock action")
        waits.append(row)

    def status(name, state):
        row = take("controller", name)
        require(row["state"] == state and row["initialized"] and row["source"] == 0,
                "controller status/selected source differs")
        require(row["age_ns"] >= 0 and row["bound_ns"] >= -1, "invalid reference evidence")
        if state in ("Synchronized", "Holdover", "Adjusting"):
            require(row["pending_known"] and row["bound_ns"] >= 0, "controller status lacks native/evidence check")
        if state == "Synchronized":
            require(row["pending_us"] == 0 and row["bound_ns"] <= 1_000_000,
                    "synchronized before correction/accuracy was verified")
            require(row["age_ns"] < 6 * SECOND, "stale reference reported synchronized")
        if state == "Holdover":
            require(6 * SECOND <= row["age_ns"] < 12 * SECOND, "holdover reference age differs")
        states.append(row)
        return row

    require(take("begin") == begin, "wrong schema, variant, tick, resolution, or reference")
    observation("baseline", 0, SECOND // 4)
    if variant == "controller":
        require(take("hal_admission") == {"kind": "hal_admission", "slew_rate_ppm": 500,
                                         "exclusive": True, "pre_epoch": True}, "HAL admission failed")
        for name, request in (("positive", 2000), ("negative", -2000)):
            observation(name, request, 5 * SECOND // 4)
            row = take("hal_pending", name)
            require(row["request_us"] == request, "pending request differs")
            elapsed, pending, uncertainty = (row[key] for key in
                                            ("elapsed_ns", "pending_us", "uncertainty_us"))
            require(5 * SECOND // 4 <= elapsed < 2 * SECOND, "pending observation elapsed differs")
            require(1 <= uncertainty < 100, "pending uncertainty hides the correction")
            expected = ((request > 0) - (request < 0)) * max(abs(request) - elapsed // 2_000_000, 0)
            require(abs(pending - expected) <= uncertainty and pending * request > 0,
                    "query differs from 500 ppm elapsed budget")
            require(0 < abs(row["cancelled_us"]) <= abs(pending)
                    and row["cancelled_us"] * request > 0, "cancel residual differs")
        for request in (2_500_123, -2_500_123):
            row = take("hal_range")
            require(row["request_us"] == request and row["rejected_unchanged"]
                    and abs(row["pending_us"] - request) < 10, "signed/range bridge contract failed")
        row = take("hal_lifecycle")
        require(all(row[key] for key in ("reopened", "drop_preserved", "set_cleared")), "HAL lifecycle failed")
        require(0 < row["reference_elapsed_ns"] < 10 * SECOND, "HAL reference lifetime differs")
        status("seed", "Checking")
        status("seed_checked", "Synchronized")
        for name, sign, settled in (("controller_positive", 1, "positive_settled"),
                                    ("controller_negative", -1, "negative_settled")):
            if sign < 0:
                before = status("before_replacement", "Adjusting")
                require(1000 <= before["pending_us"] <= 1800, "replacement did not encounter an active correction")
            row = status(name, "Adjusting")
            request = row["pending_us"]
            require(1800 <= abs(request) <= 2200 and request * sign > 0, "controller chose wrong slew")
            require(row["bound_ns"] >= abs(request) * 1000 - 100_000, "accuracy bound excludes unapplied correction")
            observation(name, request, 9 * SECOND // 2)
            status(settled, "Synchronized")
        require(take("rejected", "reordered")["unchanged"], "reordered observation mutated time")
        status("holdover", "Holdover")
        status("refreshed", "Synchronized")
        status("resumed", "Synchronized")
        row = take("lifecycle")
        require(row["old_epoch_rejected"] and 0 < row["controller_bytes"] <= 4096,
                "continuity lifecycle or bounded controller layout differs")
        require(0 < row["reference_elapsed_ns"] < 60 * SECOND, "controller reference lifetime differs")
        controller_elapsed = row["reference_elapsed_ns"]
        if cores3:
            for name, action, step in (("positive", 2000, False), ("negative", -2000, False),
                                      ("forward", 3 * SECOND, True), ("backward", -3 * SECOND, True)):
                wait(name, action, step)
    complete = take("complete")
    require(complete["schema"] == schema and complete["variant"] == variant, "completion identity differs")
    wait_elapsed = sum(row["request_offset_ns"] + row["pending_elapsed_ns"] for row in waits)
    minimum_elapsed = sum(row["reference_ns"] for row in observations) + wait_elapsed
    if cores3:
        minimum_elapsed = max(minimum_elapsed, controller_elapsed + wait_elapsed)
    require(minimum_elapsed <= complete["reference_elapsed_ns"] < 60 * SECOND,
            "completion lifetime differs")
    result = {"qualified": True, "variant": variant, "observations": observations,
              "controller_states": states, "complete": complete,
              "limits": ["Explicit instruction-driven QEMU model; no physical RTC/sleep qualification.",
                         "Dense sample extrema and API failure checks are enforced by target Rust assertions.",
                         "Source observations are synthetic policy inputs; GNSS/NTP source quality is not measured."]}
    if cores3:
        result.update(profile=profile, waits=waits)
        result["limits"][0] = "Explicit ESP32-S3 QEMU profile; no physical board, RTC, or power-state continuity qualification."
    return result
