"""Run repeated cold-start trials on an already flashed CoreS3."""
import argparse
import json
import re
from statistics import median
from time import monotonic, time_ns

import serial

TRIAL = re.compile(rb"TTFF (\d+) (aided|unaided) (\d+|timeout) (\d+)\r?\n")


def measure(port, blocks):
    console = serial.Serial(baudrate=115200, timeout=1, write_timeout=1, exclusive=True)
    console.port = port
    console.dtr = console.rts = False
    with console:
        console.reset_input_buffer()
        console.write(b"\r")
        observed = b""
        deadline = monotonic() + 5
        while b"nsh> " not in observed:
            observed = (observed + console.read(console.in_waiting or 1))[-512:]
            if monotonic() >= deadline:
                raise RuntimeError("CoreS3 NSH prompt unavailable")
        console.reset_input_buffer()
        now = time_ns() // 1_000_000
        console.write(f"gnss_ttff {now} {blocks}\r".encode("ascii"))
        trials = []
        pending = b""
        deadline = monotonic() + 105 * blocks * 4 + 10
        complete = False
        while not complete and monotonic() < deadline:
            pending += console.read(console.in_waiting or 1)
            lines = pending.splitlines(keepends=True)
            pending = b""
            for line in lines:
                if not line.endswith(b"\n"):
                    pending = line[-512:]
                    break
                if line.rstrip() == b"TTFF COMPLETE":
                    complete = True
                elif match := TRIAL.fullmatch(line):
                    index, mode, ms, frames = match.groups()
                    trials.append(dict(trial=int(index), mode=mode.decode(),
                        ttff_ms=None if ms == b"timeout" else int(ms), acknowledged_frames=int(frames)))
                    if (len(trials) != int(index) or
                        (mode == b"aided") != (int(index) % 4 in (2, 3)) or
                        (int(frames) > 0) != (mode == b"aided")):
                        raise RuntimeError("unexpected trial order or acknowledgment count")
                elif line.startswith((b"Error:", b"nsh: gnss_ttff", b"TTFF ERROR")):
                    raise RuntimeError(line.decode(errors="replace").strip())
        if len(trials) != blocks * 4 or not complete:
            raise RuntimeError(f"incomplete fixture run, collected {len(trials)} trials")
    return trials


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", required=True, help="CoreS3 NSH USB serial device")
    parser.add_argument("--blocks", type=int, default=2, choices=range(1, 11), metavar="1–10")
    args = parser.parse_args()
    trials = measure(args.port, args.blocks)
    groups = {}
    for mode in ("unaided", "aided"):
        samples = [trial["ttff_ms"] for trial in trials if trial["mode"] == mode]
        fixes = [value for value in samples if value is not None]
        groups[mode] = dict(timeouts=len(samples) - len(fixes),
                            median_ms=median(fixes) if len(fixes) == len(samples) else None)
    print(json.dumps(dict(trials=trials, groups=groups), indent=2))


if __name__ == "__main__":
    main()
