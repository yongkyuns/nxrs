# Smartwatch in the browser

How can a wearable keep its display responsive while sensors and a phone supply new data? Try the NXRS smartwatch with a real 240 × 240 RGB565 application display, touch gestures, activity and optical health processing. You can also set an alarm, save summaries and interact with a modeled phone.

The browser executes the portable Rust application presentation, alert policy, health algorithms and recording service in WebAssembly. The panel, sensor observations, clock, NOR flash and authenticated peer are modeled. Native NuttX SIM tests exercise the actual device and acquisition paths. The demo illustrates product behavior; it cannot measure Nordic interrupt timing, radio performance, sleep current or health accuracy.

## Try the watch

<!-- wearable-demo -->

1. Open **Start browser demo**. Tap a tab or swipe up or down across the screen. The same gesture recognizer drives the actual strip-rendered display.
2. Wait for the resting pulse to stabilize at 60 bpm. Select **Walking** and observe the step count rise while pulse becomes unavailable. Return to rest to recover pulse. Disconnect the sensors to see missing estimates instead of fabricated measurements.
3. Open **Alerts**. Tap the alarm card to arm a one-minute alarm. Advance the clock by one minute and acknowledge the fired alarm on the watch. This works offline.
4. Connect the modeled phone and send a notification. Tap it on the watch to request dismissal. The peer acknowledges the request. The phone can also set the watch clock and arm or clear an alarm. Disconnecting clears the phone's notification state, while local alarms remain active.
5. Advance a minute with health data available. Open **Activity**, tap **View History**, and inspect the retained points. Return to the activity page and tap the sync control to grant history access. Select **Request history** on the phone. Disconnect and reconnect, then repeat the request to check that the old grant has expired. Select **Restart device** to reopen the modeled flash with a fresh watch instance and recover the stored summaries.

The battery slider supplies a modeled gauge reading. **Pause clock** holds simulated time for inspection. Expand **Display transfers** to see how unchanged regions avoid writes during steady operation. A clock advance demonstrates deadline and wake behavior at the application boundary. The Nordic firmware uses a native tickless RTC and idle wait-for-interrupt path. The browser does not run that power-management hardware or implement sleep-stage monitoring.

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
