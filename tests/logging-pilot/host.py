#!/usr/bin/env python3
"""Qualify real compact producer envelopes with the exact final-ELF decoder.

Run with the repository's host Rust toolchain available. Reuses the current
Cargo target directory; --decoder can reuse an already built nxrs-log-decode.
No target firmware, native runtime, or physical transport is exercised here.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess


ROOT = Path(__file__).resolve().parents[2]
PACKAGE = "nxrs-logging-pilot-producer"
HOST = "x86_64-unknown-linux-gnu"
ZERO = "0" * 64
EXPECTED = [
    "[Info] motion tracker logging pilot",
    "[Info] link online",
    "[Info] seq=42 sat=12 rssi=-73 uptime=10000000001",
    "[Warn] lat=43.6426 hdop=0.85",
    "[Info] state=Online { attempts: 3, registered: true }",
    "[Error] tag=net-ready",
    "[Warn] opaque=operation would block",
]


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--decoder", type=Path)
    parser.add_argument("--target-dir", type=Path,
                        default=Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")))
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    # Preserve an existing Cargo target-directory symlink: changing its spelling
    # invalidates build-script paths and can needlessly duplicate host artifacts.
    target = args.target_dir.absolute()
    env = os.environ.copy()
    for name in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET",
                 "NXRS_LOG_DICTIONARY_ID"):
        env.pop(name, None)
    results = {"passed": False,
               "scope": "Host producer, bounded store, telemetry envelope and exact-ELF decoder",
               "host_target": HOST, "target_dir": str(target), "commands": [], "variants": {}}

    def run(label, command, *, build_env=env, error=None):
        prefix = out / label
        prefix.parent.mkdir(parents=True, exist_ok=True)
        process = subprocess.run([str(value) for value in command], cwd=ROOT, env=build_env,
                                 text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                 timeout=600)
        prefix.with_suffix(".stdout").write_text(process.stdout)
        prefix.with_suffix(".stderr").write_text(process.stderr)
        results["commands"].append({"name": label, "command": [str(v) for v in command],
                                    "exit_code": process.returncode, "expected_error": error})
        if error is None:
            if process.returncode:
                raise RuntimeError(f"{label} failed:\n{process.stderr[-4000:]}")
        else:
            if process.returncode == 0 or error not in process.stderr:
                raise RuntimeError(f"{label}: expected rejection containing {error!r}, "
                                   f"got exit {process.returncode}: {process.stderr}")
            if process.stdout:
                raise RuntimeError(f"{label}: rejected batch leaked partial decoded output")
        print(f"PASS {label}", flush=True)
        return process.stdout

    def executable(messages, name):
        artifacts = [json.loads(line) for line in messages.splitlines() if line.startswith("{")]
        paths = [item["executable"] for item in artifacts
                 if item.get("reason") == "compiler-artifact" and item.get("executable")
                 and item["target"]["name"] == name]
        if len(paths) != 1:
            raise RuntimeError(f"expected one executable artifact for {name}, got {paths}")
        return Path(paths[0])

    try:
        decoder = args.decoder.resolve() if args.decoder else executable(run(
            "decoder-build", ["cargo", "build", "--locked", "--jobs", "1", "-p", "nxrs-log-decode",
                              "--target-dir", target, "--message-format=json"]), "nxrs-log-decode")
        results["decoder"] = {"path": str(decoder), "sha256": sha(decoder)}
        flags = ["-C", "relocation-model=static", "-C", "link-arg=-no-pie", "-C",
                 f"link-arg=-T{ROOT / 'tests/logging-pilot/host-defmt.x'}"]
        producer_env = env | {"DEFMT_LOG": "info", "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}
        results["producer_flags"] = flags
        results["producer_filter"] = "info"

        def qualify(name, wrong=False):
            directory = out / name
            directory.mkdir(exist_ok=True)
            command = ["cargo", "build", "--locked", "--jobs", "1", "--target", HOST, "--target-dir", target,
                       "-p", PACKAGE, "--message-format=json", "--features",
                       "compact,wrong-dictionary" if wrong else "compact"]
            binary = executable(run(f"{name}/provisional-build", command,
                                    build_env=producer_env), PACKAGE)
            provisional = directory / "provisional.elf"
            shutil.copy2(binary, provisional)
            provisional_capture = run(f"{name}/provisional-capture", [provisional])
            assert json.loads(provisional_capture)["firmware"] == ZERO
            run(f"{name}/reject-provisional", [decoder, "verify", provisional],
                error="ELF dictionary does not match its embedded identity")
            identity = run(f"{name}/dictionary", [decoder, "identity", provisional]).strip()
            assert re.fullmatch(r"[0-9a-f]{64}", identity) and identity != ZERO
            final_env = producer_env | {"NXRS_LOG_DICTIONARY_ID": identity}
            binary = executable(run(f"{name}/qualified-build", command,
                                    build_env=final_env), PACKAGE)
            elf = directory / "producer.elf"
            shutil.copy2(binary, elf)
            assert run(f"{name}/verify", [decoder, "verify", elf]).strip() == identity
            assert run(f"{name}/final-dictionary", [decoder, "identity", elf]).strip() == identity
            capture = directory / "capture.jsonl"
            capture.write_text(run(f"{name}/capture", [elf]))
            batch = json.loads(capture.read_text())
            assert batch["firmware"] == identity and batch["dropped"] == 0
            assert len(batch["lengths"]) == 7
            assert sum(batch["lengths"]) == len(bytes.fromhex(batch["data"])) <= 256
            decoded = run(f"{name}/decoded", [decoder, elf, capture])
            expected = list(EXPECTED)
            if wrong:
                expected[0] = "[Info] different firmware dictionary"
            assert decoded.splitlines() == ["[logs] dropped=0 records=7", *expected], decoded
            results["variants"][name] = {"identity": identity, "elf": str(elf),
                                        "elf_sha256": sha(elf), "capture_sha256": sha(capture),
                                        "encoded_bytes": sum(batch["lengths"]),
                                        "records": 7, "expected_messages": expected}
            return elf, capture, batch

        elf, capture, batch = qualify("valid")
        other_elf, other_capture, other_batch = qualify("wrong-dictionary", wrong=True)
        assert batch["firmware"] != other_batch["firmware"]
        run("reject-wrong-valid-elf", [decoder, other_elf, capture], error="log dictionary mismatch")
        run("reject-wrong-valid-capture", [decoder, elf, other_capture], error="log dictionary mismatch")

        # Remove only identity metadata; the actual dictionary remains valid.
        missing = out / "missing-identity.elf"
        run("remove-identity", ["objcopy", "--remove-section=.nxrs_log_identity", elf, missing])
        assert run("missing-identity-dictionary", [decoder, "identity", missing]).strip() == batch["firmware"]
        run("reject-missing-identity", [decoder, "verify", missing],
            error="ELF has no embedded log dictionary identity")

        def reject(name, value, error):
            path = out / "controls" / f"{name}.jsonl"
            path.parent.mkdir(exist_ok=True)
            path.write_text(value if isinstance(value, str) else json.dumps(value, separators=(",", ":")) + "\n")
            run(f"controls/{name}", [decoder, elf, path], error=error)

        reject("missing-newline", capture.read_text().rstrip("\n"), "incomplete or oversized collector frame")
        reject("malformed-json", '{"v":\n', "EOF while parsing")
        reject("oversized-line", " " * 769 + "\n", "incomplete or oversized collector frame")
        reject("provisional-envelope-id", batch | {"firmware": ZERO}, "log dictionary mismatch")
        reject("missing-envelope-id", {k: v for k, v in batch.items() if k != "firmware"}, "missing field")
        reject("unsupported-version", batch | {"v": 2}, "unsupported log envelope")
        reject("invalid-hex", batch | {"data": "gg" + batch["data"][2:]}, "expected lowercase hexadecimal")
        reject("zero-record-length", batch | {"lengths": [0, *batch["lengths"]]}, "exceeds its protocol bound")
        reject("incomplete-lengths", batch | {"lengths": batch["lengths"][:-1]}, "lengths do not cover")
        reject("oversized-payload", batch | {"lengths": [257], "data": "01" * 257}, "exceeds its protocol bound")
        reject("too-many-records", batch | {"lengths": [1] * 17, "data": "00" * 17}, "exceeds its protocol bound")

        payload = bytes.fromhex(batch["data"])
        records, offset = [], 0
        for length in batch["lengths"]:
            records.append(payload[offset:offset + length])
            offset += length

        def corrupt_records(name, changed, error):
            value = batch | {"lengths": [len(record) for record in changed],
                             "data": b"".join(changed).hex()}
            reject(name, value, error)

        # Corrupt the last record to check that valid earlier messages are not
        # printed before validation of the complete batch has succeeded.
        corrupt_records("truncated-record", [*records[:-1], records[-1][:-1]], "truncated defmt record")
        corrupt_records("malformed-rzcobs", [*records[:-1], b"\xff\0"], "malformed rzCOBS record")
        corrupt_records("merged-records", [records[0] + records[1], *records[2:]], "malformed rzCOBS record")
        # A complete extra rzCOBS run is syntactically valid framing, but data
        # after the decoded defmt payload must still be rejected. These are
        # fixed corruptions, not an alternative encoder implementation.
        for name, suffix in [("trailing-data", b"\xa5\x7e"), ("excess-zero-padding", b"\x7f")]:
            corrupt_records(name, [records[0][:-1] + suffix + b"\0", *records[1:]],
                            "trailing data or noncanonical padding")

        empty = out / "loss-only.jsonl"
        empty.write_text(json.dumps(batch | {"dropped": 9, "lengths": [], "data": ""}) + "\n")
        assert run("loss-only", [decoder, elf, empty]) == "[logs] dropped=9 records=0\n"
        results["passed"] = True
        print(f"PASS host envelope qualification: {len(results['commands'])} commands; "
              "two verified dictionaries; exact seven-record replay", flush=True)
    finally:
        paths = [Path(__file__).resolve(), ROOT / "Cargo.lock", ROOT / "tests/logging-pilot/host-defmt.x",
                 ROOT / "tests/logging-pilot/producer/Cargo.toml",
                 ROOT / "tests/logging-pilot/producer/src/main.rs", ROOT / "tools/log-decode/src/main.rs",
                 ROOT / "service/logging/src/compact.rs", ROOT / "service/logging/src/compact/adapter.rs",
                 ROOT / "service/telemetry/src/wire/logs.rs"]
        results["source_sha256"] = {str(path.relative_to(ROOT)): sha(path) for path in paths}
        (out / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
