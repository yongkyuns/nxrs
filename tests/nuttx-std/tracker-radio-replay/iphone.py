"""Drive the signed Debug Motion Tracker app through its private USB container."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import struct
import sys
import tempfile
import time
import uuid


def verify_recording(path, status, *, seconds=0, minimum_imu_hz=0, allow_prior_interruptions=False):
    """Check the saved stream independently of the presentation counters."""
    if (not status.get("complete")
            or (not allow_prior_interruptions and status.get("interruptions") != 0)
            or len(status.get("streams", ())) != 3
            or any(stream.get("missed") != 0 or not stream.get("received")
                   for stream in status["streams"])):
        return False
    expected = {("imu", "imu_primary"), ("imu", "imu_secondary"), ("gnss", "gnss")}
    previous = {}
    counts = dict.fromkeys(expected, 0)
    complete = False
    with path.open() as recording:
        for line in recording:
            row = json.loads(line)
            if complete or row.get("type") in ("interruption", "resume"):
                return False
            if row.get("type") == "end":
                if row.get("complete") is not True:
                    return False
                complete = True
                continue
            source = (row.get("type"), row.get("source"))
            if source not in expected:
                continue
            if row.get("missed_before", 0):
                return False
            sequence = row["sequence"]
            if source in previous and ((sequence - previous[source]) & 0xffffffff) != 1:
                return False
            previous[source] = sequence
            counts[source] += 1
    print("Archive sensor counts:", {source: counts[(kind, source)] for kind, source in sorted(expected)}, flush=True)
    # Count against the requested wall-clock recording interval as well as
    # the device timestamps. A backed-up stream can look sequence-contiguous
    # at its nominal source rate while delivering far fewer samples per second.
    minimum = seconds * minimum_imu_hz
    rate_ok = all(counts[("imu", source)] >= minimum for source in ("imu_primary", "imu_secondary"))
    if not rate_ok:
        print(f"IMU export fell below {minimum_imu_hz:g} samples/s for {seconds}s", flush=True)
    return complete and all(counts.values()) and rate_ok


def verify_recovery(path, status, minimum_imu_hz):
    """Require two contiguous export segments, followed by a saved disconnect."""
    if status.get("complete") is not False or status.get("interruptions", 0) < 2:
        return False
    expected = {("imu", "imu_primary"), ("imu", "imu_secondary"), ("gnss", "gnss")}
    segments = []
    samples = {}
    paused = False
    ended = False
    with path.open() as recording:
        for line in recording:
            row = json.loads(line)
            kind = row["type"]
            if ended:
                return False
            if kind == "interruption":
                if paused or row.get("reason") != "reconnecting":
                    return False
                paused = True
                segments.append(samples)
                samples = {}
            elif kind == "resume":
                if not paused:
                    return False
                paused = False
            elif kind == "end":
                if not paused or row.get("reason") != "disconnected" or row.get("complete") is not False:
                    return False
                ended = True
            elif (source := (kind, row.get("source"))) in expected:
                if paused or row.get("missed_before", 0):
                    return False
                sequence, tick = row["sequence"], row["received_ms"]
                count, first, previous, _ = samples.get(source, (0, tick, sequence, tick))
                if count and ((sequence - previous) & 0xffffffff) != 1:
                    return False
                samples[source] = (count + 1, first, sequence, tick)
    if not ended or len(segments) != 2:
        return False
    for segment in segments:
        if not all(source in segment for source in expected):
            return False
        for source in expected:
            count, first, _, last = segment[source]
            span = last - first
            minimum = minimum_imu_hz if source[0] == "imu" else 1.8
            if span < 2000 or (count - 1) * 1000 < minimum * span:
                return False
        print("Contiguous export segment:", {source[1]: segment[source][0] for source in sorted(expected)}, flush=True)
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", required=True, help="CoreDevice identifier for the test iPhone")
    parser.add_argument("--bundle", required=True, help="installed Debug app bundle identifier")
    parser.add_argument("--seconds", type=int, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--expect-recovery", action="store_true",
                        help="require a resumed recording followed by a saved disconnect")
    parser.add_argument("--minimum-imu-hz", type=float, default=0,
                        help="minimum received IMU samples per wall-clock second, per source")
    parser.add_argument("--firmware", type=Path, help="signed image for the production iPhone FOTA sender")
    parser.add_argument("--cancel-firmware-at", type=float, help="cancel at this fraction of the upload")
    args = parser.parse_args()
    if args.cancel_firmware_at is not None and (args.firmware is None or not 0 < args.cancel_firmware_at < 1):
        parser.error("--cancel-firmware-at needs an image and a fraction between zero and one")
    expected_firmware = None
    if args.firmware:
        with args.firmware.open("rb") as image:
            header = image.read(32)
        if not 32 <= args.firmware.stat().st_size <= 2 * 1024 * 1024 or header[:4] != b"\x3d\xb8\xf3\x96":
            parser.error("expected a bounded signed MCUboot image")
        expected_firmware = ("Firmware upload cancelled" if args.cancel_firmware_at is not None else
                             "Confirmed firmware version %d.%d.%d+%d" % struct.unpack_from("<BBHI", header, 20))
    if not 0 <= args.minimum_imu_hz <= 10000:
        parser.error("minimum IMU rate must be nonnegative and at most 10000 Hz")
    if not 5 <= args.seconds <= 600:
        parser.error("recording duration must be 5–600 seconds")
    os.umask(0o077)
    args.out.mkdir(parents=True, exist_ok=True)
    # The pairing key arrives through a pipe. Never include it in an argument
    # vector, retained output, or app launch environment.
    key = sys.stdin.read().strip()
    if len(key) != 64 or any(c not in "0123456789abcdefABCDEF" for c in key):
        parser.error("expected a private 64-character pairing key on stdin")
    run_id = str(uuid.uuid4())
    domain = ["--device", args.device, "--domain-type", "appDataContainer", "--domain-identifier", args.bundle]
    request_path = "Documents/tracker-qualification-request.json"
    result_path = "Documents/tracker-qualification-result.json"

    def device(*arguments, check=True):
        return subprocess.run(
            ["xcrun", "devicectl", *arguments],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=20,
            check=check,
        )

    def copy_from(source, destination, check=True):
        return device("device", "copy", "from", *domain, "--source", source,
                      "--destination", str(destination), check=check)

    with tempfile.TemporaryDirectory(prefix="nxrs-tracker-pair-") as work:
        request = Path(work) / "request.json"
        request.write_text(json.dumps({"runID": run_id, "pairingKey": key, "durationSeconds": args.seconds,
                                       "firmwareUpdate": args.firmware is not None,
                                       "cancelFirmwareAt": args.cancel_firmware_at}))
        try:
            if args.firmware:
                device("device", "copy", "to", *domain, "--source", str(args.firmware),
                       "--destination", "Documents/tracker-qualification-firmware.bin")
            device("device", "copy", "to", *domain, "--source", str(request),
                   "--destination", request_path)
            device("device", "process", "launch", "--device", args.device, "--terminate-existing",
                   args.bundle, "--", "--tracker-qualification")
        except (subprocess.SubprocessError, OSError):
            # Expire the one-use request in case it was copied but the app
            # could not be activated. It must never be reused on a later run.
            request.write_text("{}")
            try:
                device("device", "copy", "to", *domain, "--source", str(request),
                       "--destination", request_path, check=False)
            except (subprocess.SubprocessError, OSError):
                pass
            raise RuntimeError("Could not deliver the test request or activate the iPhone app") from None
        request.unlink()

    print("iPhone qualification launched", flush=True)
    status_file = args.out / "phone-qualification.json"
    pending_status = args.out / "phone-qualification.incoming.json"
    prior_state = None
    prior_status = None
    deadline = time.monotonic() + args.seconds + (1400 if args.firmware else 105)
    while time.monotonic() < deadline:
        try:
            pending_status.unlink(missing_ok=True)
            result = copy_from(result_path, pending_status, check=False)
            if result.returncode != 0 or not pending_status.is_file():
                time.sleep(2)
                continue
            status = json.loads(pending_status.read_text())
        except (OSError, ValueError, subprocess.SubprocessError):
            time.sleep(2)
            continue
        if str(status.get("runID")).lower() != run_id:
            time.sleep(2)
            continue
        pending_status.replace(status_file)
        state = status["state"]
        if state != prior_state or status.get("status") != prior_status:
            print(f"iPhone test state: {state}, {status.get('status', '')}", flush=True)
            prior_state = state
            prior_status = status.get("status")
        if state == "saved":
            if expected_firmware is not None and status.get("firmwareStatus") != expected_firmware:
                raise RuntimeError("Firmware qualification did not report the expected outcome")
            if expected_firmware:
                print(expected_firmware, flush=True)
            archive = status["recording"]
            if Path(archive).name != archive or not archive.endswith(".ndjson"):
                raise RuntimeError("Unexpected recording filename")
            recording = args.out / "phone.ndjson"
            copy_from(f"Library/Application Support/Motion Tracker/{archive}", recording)
            print(f"iPhone recording retrieved, complete={status.get('complete')}", flush=True)
            if args.expect_recovery:
                return 0 if verify_recovery(recording, status, args.minimum_imu_hz) else 1
            return 0 if verify_recording(recording, status, seconds=args.seconds,
                                         minimum_imu_hz=args.minimum_imu_hz,
                                         allow_prior_interruptions=args.firmware is not None) else 1
        if state not in ("pairing", "retrying", "updating", "resuming", "starting", "recording", "saving"):
            raise RuntimeError(f"iPhone qualification ended in state {state}")
        time.sleep(2)
    raise RuntimeError("iPhone qualification did not report a terminal result before its deadline")


if __name__ == "__main__":
    sys.exit(main())
