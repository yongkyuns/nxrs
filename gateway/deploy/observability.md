# Gateway observability

How can you see that a camera stream or tracker upload is still making progress, and find when a failure began? The gateway can expose bounded metrics to an optional local Prometheus and Grafana deployment. The dashboards work across registered devices. Production tracker uploads and development stream observations share the existing telemetry monitoring path.

## Data and ownership

- The control process exposes aggregate readiness and owned-session counts on its existing private HTTP listener. A scrape uses a try-lock and returns 503 if the policy is busy.
- Each camera ingest process can expose accepted JPEG frames, sequence gaps, encoded frames, relative backlog, observed inference identities, source-reported inference times, connection admission latency and connection attempts on a private scrape listener. It reuses the existing Tokio runtime; only the scrape formats a string. Each camera owns fixed counters, and disabling metrics skips these updates.
- The telemetry receiver can expose existing NXL1 archive counts, sequence discontinuities, syslog chunk/byte counts and sample statistics decoded with the capability-owned `SensorBatch` and `CaptureInfo` schemas. The receiver still accepts unknown schemas unchanged. Monitoring observes acknowledged batches after durable write and receipt, and records the write-and-sync latency. The synchronous stdin receiver has one optional scrape thread, joined at EOF. It does not introduce another transport or log queue.
- MediaMTX provides native per-path media metrics, and Node Exporter provides host CPU, memory, disk and network metrics. Prometheus keeps only configured path metrics from MediaMTX, avoiding per-session series. Syslog content stays in the existing archive, and gateway diagnostics stay in systemd's journal.

The dashboards identify camera source FPS and encoder FPS separately from client rendering. Backlog is the extra delay relative to the best observed clock offset in a connection, not an exposure-to-screen measurement. Tracker rates count forward samples received at the gateway; buffered archive uploads can exceed live acquisition rates. The requested sensor rate comes from capture metadata. Forward sample gaps, reordered samples, record discontinuities and capture overflow have separate counters. Replayed batches in a stream are not counted as new sensor samples. A new receiver process starts new counters. Gateway reception can still count the same material across separate admitted sessions, so this is not a historical unique-sample index.

This first deployment reports measured receiver and media behavior. Fusion resets, device heap/stack and trial-boot confirmation require authoritative device diagnostic records; the dashboards do not infer them from throughput or a transfer receipt.

## Configure

Install the gateway following [strict HTTPS/WireGuard services](strict-services.md). Add `--observability` when rendering a new strict bundle. For example, append these options to the existing `strict_vpn.py render` command:

```sh
--observability --tracker-metrics tracker-01=19100
```

Repeat `--tracker-metrics ID=PORT` for each admitted tracker receiver. Camera metrics ports are assigned from 19000–19999 and recorded in `deployment.json`. The renderer checks collisions against the gateway listeners, camera bootstrap endpoints and tracker metrics ports. It enables the dedicated loopback MediaMTX metrics listener and preserves the existing public proxy routes and authorization for media. The monitoring services have their own systemd target, so the gateway remains available if monitoring is stopped. If an optional scrape port is unavailable, the receiver or ingest process reports the cause in its journal and continues serving its data path.

The telemetry archive entry point consumes an authenticated stream on stdin. Its transport owner still admits the device and owns the stream and archive. To scrape that receiver, pass the matching port when starting it, for example:

```sh
nxrs-gateway-telemetry capture.nxl 104857600 --acknowledged --metrics-port 19100
```

In acknowledged mode the transport owner must return stdout to the admitted device. This command is one receiver session, and its metrics are reachable while the session is active. Prometheus cannot scrape a session after it has exited; the existing archive and completion diagnostic retain the received material and totals. For the production HTTPS route, use tracker enrollment and the existing control scrape as described below.

## Production tracker monitoring

Render a strict bundle with `--tracker car-01 --observability`. The tracker
uploads 1 Hz position reports and rate-limited system logs via the phone's
HTTPS connection. The existing private control metrics endpoint reports
durable position count, last observed position timestamp, coordinates,
optional speed and heading, accepted system-log bytes/chunks, rejected uploads,
sequence gaps, archive bytes and batch count. Data appears under the enrolled
tracker ID. No separate tracker metrics listener is required for this route.

The Motion Tracker dashboard shows position arrival rate, age, latest
coordinates, speed and heading, archive capacity and rejected uploads. Buffered
records may arrive in bursts; age is calculated from the observation time,
so a replayed old fix does not imply a live device. Alerts report missing or stale positions, rejected uploads and archive usage
above 80% of the byte or batch file limit.
The development sensor panels remain available for a full-rate receiver.
System log text stays in the private archive; Prometheus stores bounded
diagnostic counts and byte rates.

## Install and start monitoring

Install the official Linux Prometheus, Node Exporter and Grafana OSS binaries under `/usr/local/bin/` (`prometheus`, `node_exporter`, `grafana`). Install Grafana's distribution assets at `/usr/share/grafana`. Use reviewed releases for the gateway host architecture. Refer to the [Prometheus downloads](https://prometheus.io/download/) and [Grafana downloads](https://grafana.com/grafana/download?edition=oss) for the distributions. Set `BUNDLE` to the new bundle from the previous step. Apply its media and ingest units using the existing strict deployment installation instructions, preserving any existing credentials and enrollment state during upgrades.

```sh
sudo install -d -m 0755 /etc/nxrs-observability/dashboards \
  /etc/nxrs-observability/provisioning/datasources \
  /etc/nxrs-observability/provisioning/dashboards
sudo install -m 0644 "$BUNDLE/prometheus.yml" "$BUNDLE/alerts.yml" \
  "$BUNDLE/grafana.ini" /etc/nxrs-observability/
sudo install -m 0600 "$BUNDLE/grafana-admin-password" /etc/nxrs-observability/
sudo install -m 0644 "$BUNDLE/grafana-datasource.yaml" /etc/nxrs-observability/provisioning/datasources/nxrs.yaml
sudo install -m 0644 "$BUNDLE/grafana-dashboards.yaml" /etc/nxrs-observability/provisioning/dashboards/nxrs.yaml
sudo install -m 0644 "$BUNDLE/nxrs-gateway.json" "$BUNDLE/nxrs-home-cam.json" \
  "$BUNDLE/nxrs-motion-tracker.json" /etc/nxrs-observability/dashboards/
sudo install -m 0644 "$BUNDLE/nxrs-prometheus.service" "$BUNDLE/nxrs-node-exporter.service" \
  "$BUNDLE/nxrs-grafana.service" "$BUNDLE/nxrs-observability.target" /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now nxrs-observability.target
```

The generated Grafana administrator password is used for its first database initialization. Keep it private and manage later password changes through Grafana. Do not regenerate the deployment to change an existing account. Prometheus retains at most 30 days of data and targets a 2 GB retention size. Both limits are configurable in the supplied unit. Reserve disk headroom for the active database and journal. Grafana uses the Prometheus data source and disables automatic plugin installation and the unused stock backend data sources. Enable other data sources explicitly if your deployment needs them.

From an administrator's machine, use an SSH port forward to the gateway:

```sh
ssh -L 3000:127.0.0.1:3000 -L 9090:127.0.0.1:9090 gateway
```

Open `http://127.0.0.1:3000` and sign in to Grafana. The NXRS folder contains Gateway, Home Cam and Motion Tracker dashboards. Select the device in each product dashboard. Prometheus lists scrape and alert state at `http://127.0.0.1:9090`. The included alerts cover gateway availability, camera stalls, tracker gaps/overflow and disk exhaustion. They are evaluated by Prometheus; configure alert delivery independently if needed.

Leave metrics listeners on loopback. The generated nginx proxy does not expose them or Grafana. If your gateway already uses Tailscale, a dedicated HTTPS Serve port can proxy the local Grafana listener for a phone on the same tailnet. Keep Grafana authentication enabled. The Grafana auth-proxy integration can use Tailscale’s trusted `Tailscale-User-Login` header with loopback-only proxy trust, automatic sign-up disabled and an explicitly provisioned Viewer account. Set Grafana’s `root_url` to the dedicated HTTPS URL and enable secure cookies. Preserve the existing camera routes. See [Tailscale Serve identity headers](https://tailscale.com/docs/features/tailscale-serve#identity-headers) and [Grafana auth proxy](https://grafana.com/docs/grafana/latest/setup-grafana/configure-access/configure-authentication/auth-proxy/). For existing gateway logs, use `journalctl -u nxrs-control -u nxrs-ingest`; in a multi-camera deployment specify the camera's ingest unit. For telemetry syslog, consult the existing NXL1 archive rather than duplicating the log stream.

## Host qualification

The reference qualification runs the real Rust camera stream server, gateway ingest and publisher, FFmpeg decoder, MediaMTX 1.21.4 and the acknowledged telemetry archive receiver. It supplies synthetic 17 FPS camera frames with metadata and two 100 Hz IMUs plus 2 Hz GNSS. Prometheus 3.17.0, Grafana 13.4.1 and Node Exporter 1.13.1 ran locally on an Apple Silicon Mac. Every dashboard query was validated, and all three dashboards issued range queries through Grafana every ten seconds. Node Exporter used the native macOS collectors in this test. The Linux systemd deployment and physical device performance are separate qualification steps.

| 60-second matched run | Monitoring off | Monitoring on |
| --- | ---: | ---: |
| Decoded camera FPS | 16.55 | 16.48 |
| Tracker batch receipt p95 | 4.56 ms | 4.63 ms |
| Gateway data-plane CPU (percent of one core) | 8.71% | 8.58% |
| Tracker missed samples | 0 | 0 |

Both runs received 600 durable batch receipts and produced identical archive bytes. The monitored run observed 6,000 samples from each IMU and 120 GNSS fixes, zero camera sequence gaps, and successful recovery after an injected source stall. An occupied optional scrape port was reported and did not interrupt archive admission. The monitoring processes together used 3.30% of a core and about 476 MiB RSS at the end of the measured interval. Disabling unused Grafana backends reduced the measured Grafana RSS from about 733 MiB to about 347 MiB. These host measurements show no material throughput or receipt-latency degradation in this workload.

To repeat the matched test, build the gateway release executables and the [actual camera source fixture](../tests/build_camera_source.py). Generate Python bindings with `protoc` from `service/navigation/proto/sensor.proto` and `capture-info.proto`, using a Python environment with Protobuf installed. Set the paths to the official monitoring executables and run [the reference qualification](../tests/observability_reference.py):

```sh
PYTHONPATH="$PROTO_BINDINGS" python3 gateway/tests/observability_reference.py \
  --binaries gateway/target/release --camera-source "$CAMERA_SOURCE" \
  --mediamtx "$MEDIAMTX" --prometheus "$PROMETHEUS" \
  --grafana "$GRAFANA" --node-exporter "$NODE_EXPORTER" \
  --output /tmp/nxrs-observability-check --seconds 60 --pairs 1
```
