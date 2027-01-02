#!/usr/bin/env python3
"""Production tracker batch admission with a real gateway process.

The optional phone batch comes from the independent Swift encoder/outbox test.
The default independently constructs a Protobuf message for portable CI.
"""
import argparse
import hashlib
import json
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from urllib.parse import urlencode
import zlib

from sys import path
path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from init_reference import initialize


def varint(value):
    output = bytearray()
    while value >= 128:
        output.append(value & 127 | 128)
        value >>= 7
    output.append(value)
    return bytes(output)


def field(tag, value):
    return varint(tag << 3) + varint(value)


def blob(tag, value):
    return varint(tag << 3 | 2) + varint(len(value)) + value


def signed(value):
    return value << 1 if value >= 0 else (-value << 1) - 1


POSITION = b"nxrs.telemetry.v1.PositionBatch"
SYSLOG = b"nxrs.logging.v1.LogChunk"


def frame(schema, sequence, payload):
    return struct.pack("<4sBBHQ", b"NXL1", 1, len(schema), len(payload), sequence) + schema + payload


def batch(first=0, count=10, log_count=5, latitude=430_000_000):
    fixes = b""
    for index in range(count):
        fix = (field(1, 1_800_000_000_000 + index * 1000) + field(2, signed(latitude))
               + field(3, signed(-790_000_000)) + field(4, 3) + field(6, 12000))
        fixes += blob(1, fix)
    records = [frame(POSITION, first, fixes)]
    for i in range(log_count):
        records.append(frame(SYSLOG, first + i + 1, field(1, i) + blob(2, b"A" * 96)))
    payload = b"".join(records)
    return struct.pack("<4sIQ", b"NXP1", len(payload), first + len(records) - 1) + payload


def compress(data):
    compressor = zlib.compressobj(wbits=-15)
    return compressor.compress(data) + compressor.flush()


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def verify_dashboard(prometheus, root, metrics, exposition):
    deploy = Path(__file__).resolve().parents[1] / "deploy" / "observability"
    lint = subprocess.run([str(prometheus.with_name("promtool")), "check", "metrics"],
                          input=exposition, text=True, capture_output=True)
    diagnostics = (lint.stdout + lint.stderr).splitlines()
    # The existing gateway exporter omits optional HELP lines. Enforce
    # every other exposition rule and validate actual scraping below.
    if lint.returncode and (lint.returncode != 3 or not diagnostics
                            or any(not line.endswith(" no help text") for line in diagnostics)):
        raise RuntimeError(lint.stdout + lint.stderr)
    subprocess.run([str(prometheus.with_name("promtool")), "check", "rules", str(deploy / "alerts.yml")],
                   check=True, stdout=subprocess.DEVNULL)
    listen = port()
    config = root / "prometheus.yml"
    config.write_text(json.dumps({"global": {"scrape_interval": "1s", "scrape_timeout": "900ms"},
                                  "scrape_configs": [{"job_name": "nxrs-control",
                                    "static_configs": [{"targets": [f"127.0.0.1:{metrics}"]}]}]}))
    with (root / "prometheus.log").open("wb") as log:
        process = subprocess.Popen([str(prometheus), f"--config.file={config}",
            f"--storage.tsdb.path={root / 'prom-data'}", f"--web.listen-address=127.0.0.1:{listen}"],
            stdout=log, stderr=log)
        def query(expr):
            url = f"http://127.0.0.1:{listen}/api/v1/query?" + urlencode({"query": expr})
            with urllib.request.urlopen(url, timeout=5) as response:
                result = json.loads(response.read())
            assert result["status"] == "success", expr
            return result["data"]["result"]
        try:
            for _ in range(50):
                try:
                    if query('nxrs_tracker_positions_total{device="car"}'): break
                except OSError:
                    pass
                time.sleep(.2)
            else: raise RuntimeError("Prometheus did not scrape production metrics")
            time.sleep(2.2)
            dashboard = json.loads((deploy / "nxrs-motion-tracker.json").read_text())
            count = 0
            for panel in dashboard["panels"]:
                for target in panel["targets"]:
                    query(target["expr"].replace("$device", "car"))
                    count += 1
            assert query('nxrs_tracker_positions_total{device="car"}')[0]["value"][1] == "10"
            assert query('nxrs_telemetry_syslog_bytes_total{device="car"}')[0]["value"][1] == "480"
            print(f"Validated {count} Grafana panel queries against Prometheus.")
        finally:
            process.terminate()
            process.wait(timeout=10)


def run(gateway, phone_batch=None, prometheus=None):
    with tempfile.TemporaryDirectory(prefix="nxrs-production-tracker-") as tmp:
        root = Path(tmp)
        config_path = initialize(root / "config", "https://localhost:8443")
        cfg = json.loads(config_path.read_text())
        api, metrics = port(), port()
        while api == metrics:
            metrics = port()
        cfg.update(listen=f"127.0.0.1:{api}", auth_listen=f"127.0.0.1:{metrics}")
        tokens = {id: secrets.token_hex(32) for id in ("car", "other")}
        directories = {id: root / id for id in tokens}
        cfg["trackers"] = [{
            "tracker_id": id, "token_sha256": hashlib.sha256(token.encode()).hexdigest(),
            "archive_directory": str(directories[id]), "max_archive_bytes": 4096,
        } for id, token in tokens.items()]
        config_path.write_text(json.dumps(cfg))
        journal = "0123456789abcdef0123456789abcdef"
        raw = batch() if phone_batch is None else zlib.decompress(phone_batch.read_bytes(), wbits=-15)
        compressed = compress(raw) if phone_batch is None else phone_batch.read_bytes()
        last = struct.unpack_from("<Q", raw, 8)[0]
        assert last == 5
        target = directories["car"] / f"{journal}-{last:020}.nxl"
        receipt = b"NXA1" + struct.pack("<Q", last)

        def request(id, token, data, deflate=False, **extra):
            headers = {"Authorization": "Bearer " + token, "X-NXRS-Journal": journal,
                       "Content-Type": "application/octet-stream"}
            if deflate:
                headers["X-NXRS-Compression"] = "deflate"
            headers.update(extra)
            req = urllib.request.Request(f"http://127.0.0.1:{api}/v1/trackers/{id}/telemetry", data=data, headers=headers)
            try:
                with urllib.request.urlopen(req, timeout=10) as response:
                    return response.status, response.read()
            except urllib.error.HTTPError as err:
                return err.code, err.read()

        def scrape():
            with urllib.request.urlopen(f"http://127.0.0.1:{metrics}/metrics", timeout=5) as response:
                return response.read().decode()

        def start():
            process = subprocess.Popen([str(gateway), str(config_path)], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            for _ in range(100):
                if process.poll() is not None:
                    raise RuntimeError(process.stderr.read().decode())
                try:
                    scrape()
                    return process
                except OSError:
                    time.sleep(.05)
            process.terminate()
            raise RuntimeError("gateway did not start")

        process = start()
        try:
            assert request("car", tokens["other"], compressed, True)[0] == 401
            assert request("other", tokens["car"], compressed, True)[0] == 401
            assert request("car", tokens["car"], compressed[:-1], True)[0] == 400
            assert request("car", tokens["car"], raw + b"extra")[0] == 400
            assert request("car", tokens["car"], compress(b"x" * 4097), True)[0] == 400
            assert request("car", tokens["car"], compressed, True) == (200, receipt)
            assert target.read_bytes() == raw[16:]
            assert request("car", tokens["car"], compressed, True) == (200, receipt)
            assert len(list(directories["car"].glob("*.nxl"))) == 1
            changed = batch(latitude=430_000_010)
            assert request("car", tokens["car"], changed)[0] == 409
            assert request("car", tokens["car"], batch(first=3))[0] == 409
            observed = scrape()
            for name, value in [("nxrs_tracker_positions_total", "10"), ("nxrs_telemetry_syslog_chunks_total", "5"),
                                ("nxrs_telemetry_syslog_bytes_total", "480"), ("nxrs_tracker_latitude_degrees", "43"),
                                ("nxrs_tracker_longitude_degrees", "-79"), ("nxrs_tracker_replayed_uploads_total", "1")]:
                assert f'{name}{{device="car"}} {value}\n' in observed, name
            assert observed.count("# TYPE nxrs_tracker_positions_total ") == 1
            assert 'nxrs_tracker_positions_total{device="other"} 0\n' in observed
            if prometheus:
                verify_dashboard(prometheus, root, metrics, observed)
        finally:
            process.terminate()
            process.wait(timeout=10)
            process.stderr.close()

        process = start()
        try:
            # Lost receipt across a gateway restart: byte-identical retry.
            assert request("car", tokens["car"], raw) == (200, receipt)
            assert len(list(directories["car"].glob("*.nxl"))) == 1
            assert request("other", tokens["other"], raw) == (200, receipt)
            next_seq = last + 1
            accepted = 1
            while True:
                candidate = batch(first=next_seq)
                status, _ = request("car", tokens["car"], candidate)
                if status == 503:
                    break
                assert status == 200
                accepted += 1
                next_seq += 6
                assert accepted < 10, "archive bound was not enforced"
            assert sum(p.stat().st_size for p in directories["car"].glob("*.nxl")) <= 4096
            assert not list(directories["car"].glob("*.part"))
            assert 'nxrs_tracker_replayed_uploads_total{device="car"} 1\n' in scrape()
            print(json.dumps({"position_points": 10, "syslog_chunks": 5, "raw_batch_bytes": len(raw),
                              "compressed_batch_bytes": len(compressed), "archive_limit_bytes": 4096,
                              "accepted_unique_batches": accepted, "replay_after_restart": True,
                              "unauthorized_and_malformed_rejected": True,
                              "phone_generated": phone_batch is not None, "device_metrics": True}, indent=2))
        finally:
            process.terminate()
            process.wait(timeout=10)
            process.stderr.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gateway", required=True, type=Path)
    parser.add_argument("--phone-batch", type=Path)
    parser.add_argument("--prometheus", type=Path)
    args = parser.parse_args()
    run(args.gateway.resolve(), args.phone_batch, args.prometheus)
