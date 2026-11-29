#!/usr/bin/env python3
"""Check actual pinned QEMU counter functions with a deterministic clock stub.

The source checkout must already contain only patch 0003's changes to the model.
This check never edits that checkout. It retains the extracted C, executables,
compiler diagnostics and a checksum-bound JSON result. It qualifies arithmetic
and disabled FLUSH behavior, not enable/disable transitions, IRQs or reset.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[4]
REVISION = "7411393a2f61e6f0b05af00276d30780769e0839"
MODEL = "hw/timer/esp_systimer.c"
PREIMAGE = "d50ce0cec0d2fb727dffae7f5adf307e7f010b56119e8984da2c310b14d9da5a"
PATCH = ROOT / "upstream/qemu/patches/0003-esp-systimer-preserve-fractional-ticks.patch"
FUNCTIONS = ("esp_systimer_update_counter", "esp_systimer_flush_counter", "esp_systimer_load_counter")

STUB = r"""
#include <stdbool.h>
#include <stdint.h>
#include <inttypes.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define QEMU_CLOCK_VIRTUAL 1
static int64_t mock_ns;
static int64_t qemu_clock_get_ns(int clock)
{ if (clock != QEMU_CLOCK_VIRTUAL) abort(); return mock_ns; }
"""
STATE = r"""
/* LOAD has no enabled comparators in this focused counter witness. */
typedef struct { bool enabled; uint32_t counter; } ESPSysTimerComp;
typedef struct {
    ESPSysTimerCounter counter[ESP_SYSTIMER_COUNTER_COUNT];
    ESPSysTimerComp comparators[ESP_SYSTIMER_COMP_COUNT];
} ESPSysTimerState;
static void esp_systimer_comparator_reprogram(ESPSysTimerComp *unused)
{ (void)unused; abort(); }
"""
HARNESS = r"""
#define CHECK(test) do { if (!(test)) { \
    fprintf(stderr, "check failed at line %d: %s\n", __LINE__, #test); return 1; \
} } while (0)
/* Independent quotient/remainder oracle: two counter edges per 125 ns. */
static uint64_t edges(int64_t ns)
{ return ((uint64_t)ns / 125) * 2 + (((uint64_t)ns % 125) * 2) / 125; }
int main(int argc, char **argv)
{
    if (argc != 2) return 2;
    ESPSysTimerCounter c = { .enabled = true };
    if (!strcmp(argv[1], "partition")) {
        const int64_t end = 1000003;
        const int64_t steps[] = { 8, 1, 31, 63, 97, 125, 1000, 1024 };
        c.value = 41;
        mock_ns = end;
        esp_systimer_flush_counter(&c);
        uint64_t single = c.value;
        CHECK(single == 41 + edges(end));
        for (unsigned i = 0; i < sizeof(steps) / sizeof(steps[0]); ++i) {
            c = (ESPSysTimerCounter){ .enabled = true, .value = 41 };
            for (mock_ns = steps[i]; mock_ns < end; mock_ns += steps[i])
                esp_systimer_flush_counter(&c);
            mock_ns = end;
            esp_systimer_flush_counter(&c);
            printf("step_ns=%" PRId64 " single=%" PRIu64 " frequent=%" PRIu64 "\n",
                   steps[i], single, c.value);
            CHECK(c.value == single && c.flushed == single && c.base == end);
        }
    } else if (!strcmp(argv[1], "half-nanosecond-phase")) {
        const int64_t times[] = { 0, 62, 63, 63, 124, 125, 187, 188, 249, 250 };
        const uint64_t expected[] = { 0, 0, 1, 1, 1, 2, 2, 3, 3, 4 };
        for (unsigned i = 0; i < sizeof(times) / sizeof(times[0]); ++i) {
            mock_ns = times[i];
            esp_systimer_flush_counter(&c);
            CHECK(c.value == expected[i] && c.flushed == expected[i]);
        }
    } else if (!strcmp(argv[1], "nonzero-base-and-load")) {
        ESPSysTimerState s = { 0 };
        s.counter[0] = (ESPSysTimerCounter){
            .enabled = true, .base = 97, .value = 91, .toload = 17 };
        mock_ns = 124;
        esp_systimer_flush_counter(&s.counter[0]);
        CHECK(s.counter[0].value == 91);
        mock_ns = 125;
        esp_systimer_flush_counter(&s.counter[0]);
        CHECK(s.counter[0].value == 92);
        mock_ns = 188;
        esp_systimer_load_counter(&s, 0);
        CHECK(s.counter[0].value == 17 && s.counter[0].base == 188);
        mock_ns = 249;
        esp_systimer_flush_counter(&s.counter[0]);
        CHECK(s.counter[0].value == 17);
        mock_ns = 250;
        esp_systimer_flush_counter(&s.counter[0]);
        CHECK(s.counter[0].value == 18);
    } else if (!strcmp(argv[1], "wrap-52bit")) {
        c.value = ESP_SYSTIMER_52BIT_MASK - 2;
        mock_ns = 187;
        esp_systimer_flush_counter(&c);
        CHECK(c.value == ESP_SYSTIMER_52BIT_MASK);
        mock_ns = 188;
        esp_systimer_flush_counter(&c);
        CHECK(c.value == 0);
        mock_ns = 250;
        esp_systimer_flush_counter(&c);
        CHECK(c.value == 1);
    } else if (!strcmp(argv[1], "large-clock")) {
        mock_ns = INT64_MAX - 127;
        esp_systimer_flush_counter(&c);
        CHECK(c.value == (edges(mock_ns) & ESP_SYSTIMER_52BIT_MASK));
        mock_ns = INT64_MAX;
        esp_systimer_flush_counter(&c);
        CHECK(c.value == (edges(mock_ns) & ESP_SYSTIMER_52BIT_MASK));
    } else if (!strcmp(argv[1], "disabled-flush")) {
        c = (ESPSysTimerCounter){ .enabled = false, .base = 37, .value = 987 };
        mock_ns = 2000000000;
        esp_systimer_flush_counter(&c);
        CHECK(c.value == 987 && c.flushed == 987 && c.base == 37);
        mock_ns = 30000000000LL;
        esp_systimer_flush_counter(&c);
        CHECK(c.value == 987 && c.flushed == 987 && c.base == 37);
    } else return 2;
    printf("PASS %s\n", argv[1]);
    return 0;
}
"""


def digest(data):
    return hashlib.sha256(data).hexdigest()


def function(text, name):
    match = re.search(r"^static (?:inline )?(?:void|uint64_t) " + name + r"\([^;]+?\{", text, re.M)
    if not match:
        raise ValueError(f"complete upstream function missing: {name}")
    depth = 1
    end = match.end()
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    return text[match.start():end] + "\n"


def run(args):
    source, output = args.source.resolve(), args.output.resolve()
    compiler = shutil.which("cc")
    if compiler is None:
        raise ValueError("native C compiler with UBSan is required")
    if subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=source, text=True).strip() != REVISION:
        raise ValueError("QEMU checkout is not the pinned revision")

    source_inputs = {}

    def original(path):
        data = subprocess.check_output(["git", "show", f"{REVISION}:{path}"], cwd=source)
        source_inputs[path] = {"bytes": len(data), "sha256": digest(data)}
        return data

    preimage, working = original(MODEL), (source / MODEL).read_bytes()
    if digest(preimage) != PREIMAGE:
        raise ValueError("pinned QEMU model preimage changed")
    with tempfile.TemporaryDirectory(prefix="qemu-systimer-check-") as temporary:
        prepared = Path(temporary) / MODEL
        prepared.parent.mkdir(parents=True)
        prepared.write_bytes(preimage)
        subprocess.run(["git", "apply", "--whitespace=error", str(PATCH)], cwd=temporary,
                       env={**os.environ, "GIT_CEILING_DIRECTORIES": temporary},
                       check=True, capture_output=True)
        if prepared.read_bytes() != working:
            raise ValueError("working model must equal exactly the pinned source plus patch 0003")
    header = original("include/hw/timer/esp_systimer.h").decode()
    counter = re.search(r"typedef struct \{[^}]+\} ESPSysTimerCounter;", header).group()
    names = ("ESP_SYSTIMER_52BIT_MASK", "ESP_SYSTIMER_CNT_CLK", "ESP_SYSTIMER_COMP_COUNT", "ESP_SYSTIMER_COUNTER_COUNT")
    defines = "\n".join(re.search(r"^#define " + name + r"\s+.+$", header, re.M).group() for name in names)
    ns = re.search(r"^#define NANOSECONDS_PER_SECOND .+$", original("include/qemu/timer.h").decode(), re.M).group()
    multiply = function(original("include/qemu/host-utils.h").decode(), "muldiv64")
    output.mkdir(parents=True, exist_ok=False)
    report = {"schema": 1, "qualified": False, "revision": REVISION,
              "source": str(source), "source_inputs": source_inputs,
              "model_bytes": {"original": len(preimage), "working": len(working)},
              "preimage_sha256": digest(preimage), "working_sha256": digest(working),
              "patch_sha256": digest(PATCH.read_bytes()), "driver_sha256": digest(Path(__file__).read_bytes()),
              "compiler_version": subprocess.check_output([compiler, "--version"], text=True),
              "checks": [], "artifacts": {},
              "scope": "Actual extracted counter/flush/load functions and int128 muldiv64; stub virtual clock; no enable transitions, reset, IRQ, or physical timing claim."}
    cases = ("partition", "half-nanosecond-phase", "nonzero-base-and-load", "wrap-52bit", "large-clock", "disabled-flush")
    try:
        for variant, text in (("original", preimage.decode()), ("patched", working.decode())):
            generated = output / f"{variant}.c"
            generated.write_text(STUB + defines + "\n" + ns + "\n" + counter + "\n" + STATE + multiply
                                 + "\n".join(function(text, name) for name in FUNCTIONS) + HARNESS)
            executable = output / variant
            command = [compiler, "-std=c11", "-O1", "-g", "-Wall", "-Wextra", "-Werror",
                       "-fsanitize=undefined", "-fno-sanitize-recover=undefined", str(generated), "-o", str(executable)]
            compiled = subprocess.run(command, text=True, capture_output=True)
            (output / f"{variant}-compile.log").write_text(json.dumps(command) + "\n" + compiled.stdout + compiled.stderr)
            compiled.check_returncode()
            for case in (cases if variant == "patched" else ("partition", "large-clock", "disabled-flush")):
                result = subprocess.run([str(executable), case], text=True, capture_output=True)
                (output / f"{variant}-{case}.log").write_text(result.stdout + result.stderr)
                negative = variant == "original" and case != "disabled-flush"
                passed = result.returncode == (1 if negative else 0)
                if negative and case == "large-clock":
                    passed &= "runtime error: signed integer overflow" in result.stderr
                report["checks"].append(dict(variant=variant, case=case, returncode=result.returncode,
                                              expected_failure=negative, passed=passed))
                if not passed:
                    raise ValueError(f"unexpected model result: {variant}/{case}")
        report["qualified"] = True
    finally:
        report["artifacts"] = {p.name: digest(p.read_bytes()) for p in sorted(output.iterdir()) if p.is_file()}
        (output / "result.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    print(f"QEMU counter arithmetic qualified={report['qualified']}: {output / 'result.json'}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    run(parser.parse_args())
