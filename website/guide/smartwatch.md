# Smartwatch in the browser

Explore the NXRS smartwatch interface with recorded health measurements, alarms and a simulated paired phone. The phone receives committed health summaries, sends notifications and acknowledges their dismissal.

The browser runs the portable Rust display, gesture, health and recording code in WebAssembly. The 240 × 240 display uses the same shared UI renderer and antialiased fonts as the firmware. Recorded wrist acceleration, optical blood volume pulse and skin temperature are aligned on the watch clock. The browser replays 25 Hz acceleration and pulse samples and supplies a temperature observation once a second. The phone consumes the actual encoded health records. The demo runs the application at the device and authenticated peer boundaries using simulated devices and transport. Physical sensor accuracy, radio behavior and power consumption require hardware.

## Try the watch

<!-- wearable-demo -->

1. Open **Start browser demo**. Tap a tab or swipe across the rendered watch display. Wait for the resting pulse estimate to appear.
2. Select **Walking** to replay measured wrist movement. Steps increase while the health service suppresses pulse during motion. Select **Recovery after jogging** to see the initially elevated pulse and intermittent unavailable estimates from the recorded signal. Clear **Skin contact** to simulate missing optical and temperature observations while retaining motion data. Expand **Sensor and device controls** to inspect the traces or disconnect all sensors.
3. Open **Alerts**, tap the alarm card and advance one minute. The alarm fires offline. Pair the phone, send a notification, and dismiss it on the watch. The phone shows the actual dismissal request until you acknowledge it. Remote alarm and clock commands are in the phone's additional controls.
4. Advance a minute with health data available. Open **Activity** and tap the watch's **View History** area. Grant sync on the watch, then select **Request history** on the phone. Read the received timestamp, steps, pulse and temperature in the phone's table. Missing fields stay absent. Disconnect and reconnect, then request history before and after granting access again. Previously received records remain on the phone.
5. Use **Restart device** to reopen modeled NOR flash in a fresh WebAssembly instance. The watch recovers its committed summaries and the phone keeps its received archive. **Pause simulation** freezes the device and scenario clock for inspection.

The three one-minute excerpts are from the same participant in [GalaxyPPG](https://doi.org/10.5281/zenodo.14635823) (Park, Zheng and Lee, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)). The excerpts loop with an explicit acquisition discontinuity. Pulse estimates come from the recorded optical signal and can disappear when it becomes irregular. The health estimator uses the recorded acceleration.

## How the application is composed

| Responsibility | Component |
| --- | --- |
| Watch face, tabs, alarms, local interaction | [Smartwatch application](../../app/smartwatch/src/lib.rs), [alert policy](../../app/smartwatch/src/alerts.rs) |
| Draw a strip and recognize touch gestures | [UI service](../../service/ui/) |
| Steps, motion, optical pulse and freshness | [Health service](../../service/health/) |
| Committed health summaries | [Recording service](../../service/recording/) and [watch history format](../../app/smartwatch/src/history.rs) |
| Authenticated control and transfer | [Connectivity service](../../service/connectivity/) |
| Physical screen, touch, IMU, PPG, temperature and battery | [HALs](hardware.md) selected by the profile |

The hardware profile selects actual devices and their resources. The application receives portable capabilities and owns the user interaction. The [browser fixture](../../tests/browser/wearable-demo/) supplies deterministic inputs to the same portable objects. It does not add a browser platform to any production application or service.

## Run the firmware example

<figure class="board-figure">
  <img src="../../docs/assets/platforms/nrf5340-dk.webp" width="711" height="711" alt="Nordic nRF5340 development kit with its exposed pin headers" loading="lazy">
  <figcaption><a href="status.md#nordic-nrf5340-dk">Nordic nRF5340 DK</a>.</figcaption>
</figure>

From the NXRS root after [host setup](getting-started.md), run the host scenario to exercise rendered pixels, gestures and recovery.

```sh
cargo test -p nxrs-native-integration --test smartwatch --release
```

To run the ordinary NuttX application with native LCD, touch and sensor models, follow the [SIM commands and expected results](../../app/smartwatch/README.md#run-the-watch-on-native-nuttx-sim) in the source repository. With the [Nordic target tools](../../tests/nuttx-std/renode/README.md) prepared, build the reference firmware:

```sh
cargo nxrs build smartwatch-nrf5340
```

The [watch README](../../app/smartwatch/README.md) describes hardware setup, device behavior and platform support. See [device emulation](emulation.md) to choose an execution level for your own app.
