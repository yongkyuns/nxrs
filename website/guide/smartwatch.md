# Smartwatch in the browser

How can a wearable keep its display responsive while sensors and a phone supply new data? Try the actual NXRS smartwatch display and a paired phone that receives committed health summaries, sends notifications and acknowledges their dismissal.

The browser runs the portable Rust display, gesture, health and recording code in WebAssembly. The 240 × 240 display uses the same shared UI renderer and antialiased fonts as the firmware. Deterministic sensor models supply 25 Hz wrist acceleration, angular rate and optical pulse counts, with a one-second skin temperature observation. The phone consumes the actual encoded health records. This tests application behavior at the device and authenticated peer boundaries. Nordic peripheral timing, Bluetooth and TLS execution, and health accuracy require their respective native tests.

## Try the watch

<!-- wearable-demo -->

1. Open **Start browser demo**. Tap a tab or swipe across the rendered watch display. Wait for the resting pulse to stabilize around 60 bpm.
2. Select **Walking**. The wrist model supplies three-axis acceleration, angular rate and optical motion interference. Steps increase while the health service suppresses pulse. Return to rest, select **90 bpm · elevated**, and wait for the new estimate. Clear **Skin contact** to remove optical and temperature observations while retaining motion data. Expand **Sensor and device controls** to inspect the raw traces or disconnect all sensors.
3. Open **Alerts**, tap the alarm card and advance one minute. The alarm fires offline. Pair the phone, send a notification, and dismiss it on the watch. The phone shows the actual dismissal request until you acknowledge it. Remote alarm and clock commands are in the phone's additional controls.
4. Advance a minute with health data available. Open **Activity** and tap the watch's **View History** area. Grant sync on the watch, then select **Request history** on the phone. Read the received timestamp, steps, pulse and temperature in the phone's table. Missing fields stay absent. Disconnect and reconnect, then request history before and after granting access again. Previously received records remain on the phone.
5. Use **Restart device** to reopen modeled NOR flash in a fresh WebAssembly instance. The watch recovers its committed summaries and the phone keeps its received archive. **Pause simulation** freezes the device and scenario clock for inspection.

The deterministic synthetic model uses physiological waveform shapes, selectable pulse rate and motion interference. It is appropriate for demonstrating signal processing, missing-data handling and transfer consent. The [Renode tests](../../tests/nuttx-std/renode/README.md#authenticated-wearable-ble) separately exercise the native Nordic device paths and authenticated BLE/TLS exchange. Physical sensor accuracy and sleep current remain separate measurements.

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

From the NXRS root after [host setup](getting-started.md), run the host scenario to verify actual rendered pixels, gestures and recovery.

```sh
cargo test --locked -p nxrs-native-integration --test smartwatch --release
```

To run the ordinary NuttX application with native LCD, touch and sensor models, follow the [SIM commands and expected results](../../app/smartwatch/README.md#run-the-watch-on-native-nuttx-sim) in the source repository. The Nordic reference build is:

```sh
cargo nxrs build smartwatch-nrf5340
```

The [watch README](../../app/smartwatch/README.md) describes the selected hardware, native tests and remaining physical qualification. See [device emulation](emulation.md) to choose an execution level for your own app.
