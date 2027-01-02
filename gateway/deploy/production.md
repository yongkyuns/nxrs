# Run a gateway with automatic recovery

A gateway can answer an HTTP health check while every camera is offline. For an
unattended installation, the gateway must also restore its services after a
crash, retain device identities, and distinguish a failed device from a failed
gateway. A viewer outside the gateway's network must independently verify that
it can receive video.

This profile adds systemd supervision to an existing
[strict Linux deployment](strict-services.md) with
[persistent per-camera enrollment](ingest-services.md#deploy-multiple-cameras).
It retains the existing control and media boundary, per-camera ingest owners,
private management API, and deny list. It uses the Linux service manager and
Python standard library. It adds no dependencies or work to firmware.

## Install supervision

Render the strict deployment for your cameras and complete first enrollment
using the existing instructions. Keep the private bundle and installed state.
To upgrade an existing installation, use the bundle corresponding to its
installed configuration. The following command creates only new monitoring
files. It does not generate enrollment material or modify the original bundle.

```sh
python3 gateway/deploy/production.py /private/strict-bundle /private/NEW-production
```

The production renderer requires each camera to have its own authenticated,
persistent bootstrap authority. Use `--ca-file /etc/nxrs-monitor/tls/ca.pem` if the
gateway's HTTPS certificate uses a private CA. Install that CA before enabling
monitoring. The HTTPS probe validates the enrolled DNS name and connects to
the local tunnel address.

On the dedicated Linux host, after installing and verifying the strict group:

```sh
sudo install -D -m 0644 gateway/deploy/watchdog.py /usr/local/lib/nxrs-monitor/deploy/watchdog.py
sudo install -m 0600 /private/NEW-production/monitor.json /etc/nxrs-monitor/monitor.json
sudo install -m 0644 /private/NEW-production/nxrs-watchdog.service /etc/systemd/system/
sudo install -m 0644 /private/NEW-production/nxrs-watchdog.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now nxrs-monitor.target nxrs-watchdog.timer
```

The timer starts at boot and runs again five seconds after each bounded pass.
It remains independent of the monitored group so it can recover a stopped
group. The one-shot service runs as root with systemd filesystem and capability restrictions. Its recovery commands accept only the known group or enrolled ingest units. Service state and network requests use bounded responses and
deadlines. The service manager terminates a pass exceeding 45 seconds.

For planned maintenance, stop the timer first, then stop the group. Start the
group and enable monitoring again when ready. An active timer treats an
unexpectedly stopped group as a fault.

## Health and recovery

| Signal | Observation | Recovery |
| --- | --- | --- |
| Gateway process | systemd active state and private control readiness | Restart the strict group after three failed passes |
| HTTPS | Trusted TLS, certificate expiry and expected health response | Recover a failed proxy/group, report invalid certificates for certificate maintenance |
| Media control | Current WebRTC and RTSP management reconciliation | Recover a failed group |
| Camera publication | Source identity and advancing media byte count | Recover only that ingest when inactive, offline or stalled |
| Detection | Fresh admitted observation from existing metadata owner | Report unavailable; camera/detection owners retain recovery policy |
| Telemetry archive | Advancing bytes in an admitted device archive within its configured deadline | Report stale or offline; collector owns its connection and storage recovery |
| Host resources | Available/total memory, load average, available state-volume bytes | Report for external alerting |

A source marked ready is initially starting. It must advance before being reported healthy. Camera progress uses a 20-second deadline and is checked independently of the other cameras. A powered-off or rebooting camera gets a 60-second grace period to reconnect before the watchdog considers restarting its ingest. Each recovery target has at most three
attempts per five minutes, separated by at least 30 seconds. A service transition gets up to 30 seconds to complete before counting as a failure. Failed recovery
attempts count against the same budget. At most two individual device restarts are queued per pass. The timer retains its volatile history
between passes; restarting the OS starts a fresh observation window.

Camera faults never request a group restart. The strict service group still
retires its media/proxy services on controller death, preserving the access
boundary. Core recovery starts the same persisted authority and settings files,
never the first-enrollment initializer. Clients obtain fresh playback grants.

Storage errors must not silently restore a revoked identity. A confirmed
failed revocation write suppresses automatic group recovery while control
continues to deny viewing. The controller also writes and synchronizes a private
pending revoke snapshot before replacing the saved deny list. An interrupted write leaves `.nxrs-revocations.pending` beside the snapshot. On startup the controller completes a valid pending snapshot that retains all prior denials. Missing, corrupt or contradictory state refuses startup. If an invalid pending snapshot prevents startup, stop monitoring and the gateway, preserve both private files, inspect the requested denials, reconcile them with the last valid snapshot, and synchronize it before removing the pending file. Never delete the
marker as a routine restart action. If the pending file itself could not be
written, the revocation request failed and needs an explicit retry. Only
acknowledged revocations are guaranteed durable.

## Observe additional device categories

The status record identifies a device, its capability kind, and the state of
its admitted data path. It does not combine device-specific schemas into a
gateway-wide protocol. For a Motion Tracker or another telemetry producer, the
authenticated collector must retain records in an owned per-device archive.
Use the existing [telemetry archive receiver](../README.md#structured-telemetry-archives)
and configure its progress deadline; the watchdog inspects file metadata only.

For example, save the following to a private JSON file and supply it using
`production.py --telemetry FILE`.

```json
[
  {
    "id": "tracker-1",
    "archive": "/var/lib/nxrs-telemetry/tracker-1.nxl",
    "deadline_seconds": 300
  }
]
```

Choose a deadline that accounts for the device's reporting and reconnect policy.
A cellular device may update much less often than a streaming camera. This
monitors accepted archive progress. Give the monitor search access to archive directories without granting access to record contents. A production authenticated network listener
and device enrollment for the tracker remain the responsibility of its
collector deployment.

## Monitor from outside the gateway

The local watchdog writes `/run/nxrs-watchdog/status.json` and a Prometheus textfile `status.prom` with a timestamp,
service readiness, device progress, resource counters and attempted recovery.
These files are private to the administrator. Export only the status files through the site's trusted monitoring system (for example, a node exporter's textfile collector with explicitly granted access). No metrics port is opened. Alert on missing or stale reports, repeated
recovery attempts, offline or stalled devices, resource pressure, unavailable
HTTPS, and certificate failures. A process-health response alone is insufficient.

From a separate viewer network, use the existing pinned gateway media
dependencies in a Python 3.12 environment:

```sh
python3 -m venv .venv
.venv/bin/pip install -r gateway/tests/media-requirements.txt
.venv/bin/python gateway/tools/probe_video.py /private/observer.json
```

The private settings file must have mode 0600. Supply a dedicated, ordinary
viewer credential with the camera scope the monitor should inspect.

```json
{
  "gateway": "https://camera.example.test:8443",
  "viewer_token": "REPLACE_WITH_THE_PRIVATE_VIEWER_TOKEN"
}
```

Configure `media_origins` when WHEP uses a different trusted HTTPS origin, and
`ca_file` when using an explicitly trusted private CA. The probe obtains fresh
authenticated grants, negotiates actual WHEP sessions, decodes five advancing
video frames per camera, closes sessions, and returns JSON plus a nonzero
exit status for failure. Its five-frame rate is a liveness sample rather than a streaming performance benchmark. It inspects cameras sequentially to bound the load,
and needs no administrative credential. Schedule it from the external monitoring
system with an interval appropriate for the number of cameras.

## Validation scope

The repository tests cover recovery budgets, device isolation, missing and
stalled data, storage and TLS failure, authenticated video, and interrupted
revocation. The existing hosted systemd test exercises real service termination
and a stopped controller with the watchdog's actual health checks and restart
decision. It uses unique fixture units and synthetic video. A physical gateway
cold reboot, long-running deployment under realistic load, certificate renewal
automation for the chosen HTTPS operator, alert delivery integration, and
authenticated Motion Tracker collector installation require deployment-specific
qualification.
