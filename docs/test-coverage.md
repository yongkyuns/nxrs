# Firmware test coverage

Where should a regression be caught before deploying firmware to a board? This
matrix maps each driver, HAL, service and application in the workspace to its
main test path. Use it when reviewing a change or choosing a new fixture.

The matrix describes test admission and the behaviors exercised. GitHub Actions
records the results for each revision. Passing host tests establishes the
portable contract, and an emulated NuttX run adds native ABI, scheduling and
device-lifecycle evidence. Electrical behavior, radio performance, physical
reset and real-time budgets still require testing on the corresponding board.

## Workflows

| Name in the matrix | CI workflow and test environment |
| --- | --- |
| Portable | [Portable services](../.github/workflows/portable.yml): host Rust, native SDK stubs, architecture checks |
| SIM | [NuttX simulator](../.github/workflows/nuttx-sim.yml): native kernel and modeled devices |
| QEMU | [NuttX QEMU](../.github/workflows/nuttx-qemu.yml): Xtensa firmware, recorded sensors, UART, display, HCI and network peers |
| M33 | [Pico 2 ABI and Cortex-M33](../.github/workflows/nuttx-pico2.yml): ARM build, driver ABI and QEMU recorded camera/navigation |
| Nordic | [Nordic Renode](../.github/workflows/nuttx-renode.yml): Nordic device models, wearable runtime and signed boot build |
| ESP build | [ESP32-S3 std](../.github/workflows/nuttx-esp32s3-std.yml): target ABI, native SDK links and signed loader |
| Camera | [Camera HAL](../.github/workflows/camera-hal.yml) and [detection](../.github/workflows/camera-detection.yml): input formats, models and delivery |
| Controller | [First firmware](../.github/workflows/first-firmware.yml) and [USERLED](../.github/workflows/userled-esp32s3.yml): PWM, GPIO, LED and pulse behavior |
| Robot | [Microduck](../.github/workflows/microduck.yml): host and QEMU serial motor peer, controller and failure handling |
| Browser | [Browser threads](../.github/workflows/browser-threads.yml): NuttX WebAssembly and recorded playback |
| Monitoring | [Gateway](../.github/workflows/monitoring-gateway.yml), [combined](../.github/workflows/monitoring-combined.yml), [iOS](../.github/workflows/monitoring-ios.yml) and [Android](../.github/workflows/monitoring-android.yml): independent media and protocol peers |

The [native peripheral fixture](../tests/nuttx-std/peripherals/README.md),
[tracker fixtures](../tests/nuttx-std/tracker-sim/README.md) and
[Nordic fixture suite](../tests/nuttx-std/renode/qualify.sh) are reusable entry
points. The workflow files are the authority for job triggers and exact commands.

## Drivers

| Directory | Automated coverage | Physical or additional provider qualification |
| --- | --- | --- |
| `adc` | SIM: multichannel trigger, FIFO replacement, sample values and reopen | Calibrated voltage, conversion timing |
| `axp2101` | Portable: register decoding and bus errors. SIM: voice power transitions through I²C | Charge/discharge thresholds, brownout |
| `bmi270` | Portable: configuration and FIFO. QEMU: tracker bus and acquisition | Electrical/timing and temperature qualification per board |
| `dynamixel` | Robot: serial framing, feedback, timeout, CRC and closed-loop control | Motor load, mechanical limit and timing |
| `feetech` | Robot: protocol and the same control cases | Motor load and timing |
| `gpio` | Portable: registration and lifecycle. SIM: output/readback and IRQ reopen. QEMU: sensor IRQ; Controller: pulse | Pin routing, signal levels, edge latency |
| `i2c` | Portable: bus and FFI tests. QEMU and SIM: real bus API, sensor/PMIC peers | Bus timing, recovery and electrical noise |
| `ili9342c` | Portable: display command/transfer tests. QEMU: tracker display fixture | Actual panel and bus contention |
| `linux/gio` | Portable: Linux Wi-Fi and BLE over private D-Bus peers | OS daemon and radio interoperability |
| `lsm6dso` | Portable: settings/FIFO. QEMU and Browser: sensor and bus variations | Sensor-specific IRQ and calibration |
| `max30208` | Portable: register and error tests. Nordic: modeled temperature | Thermal response and accuracy |
| `max86141` | Portable: optical protocol. SIM: PPG FIFO/IRQ and activity history | Optical signal and power |
| `npm1300` | Portable: charger status and bus errors. Nordic: wearable power path | Cell presence, charging and brownout |
| `peripheral` | Portable: shared synchronous contracts; QEMU/SIM: real consumers | Inherits the individual device test scope |
| `py260` | Portable: sensor identification, format and quality control, and session ownership | CamS3-5MP capture and physical sensor timing |
| `pwm` | Controller: configure and stop. SIM: real ioctl and duty values | Frequency, duty and physical feedback |
| `sim7080` | Portable: modem protocol. QEMU: modem/UART PPP loss and recovery | Active SIM, carrier, RF and power peaks |
| `spi` | Portable: transaction, ABI and cleanup. QEMU and Nordic: device transfers | DMA timing, electrical setup and shared bus load |
| `ubx` | Portable: parser, configuration and aiding. QEMU: real UART driver and GNSS outage | Receiver acquisition and RF conditions |

## HALs

| Directory | Automated coverage | Physical or additional provider qualification |
| --- | --- | --- |
| `audio` | Portable: admission, ordered blocks and stop. SIM/Nordic: capture and retirement | PDM/I²S DMA, microphone signal and sustained load |
| `battery` | SIM: real gauge/HAL depletion, charger admission, bus fault and restoration | Real charger, battery and brownout |
| `ble` | Portable: lifecycle, GATT, bounds. QEMU: full-rate streams and reconnect. SIM: RPMsg restarts. Nordic: paired wearable | RF coexistence, phone backgrounding and long sessions |
| `boot` | Portable: startup policy. ESP build/Nordic: loader and signed image, modeled recovery | Real boot handoff, physical resets and update interruption |
| `button` | Portable: input and cancellation. SIM/Nordic: actual button-driven apps | Electrical bounce, wake and latency |
| `camera` | Camera: formats and lifecycle. M33: decoded JPEG identity and TCP reconnect | Actual sensor, DMA, exposure and sustained video |
| `cellular` | Portable: protocol/control. QEMU: PPP and TLS recovery during other workloads | Carrier coverage and modem power |
| `console` | Portable/Robot: output and errors. QEMU/SIM: native console | USB/UART behavior during resets |
| `detector` | Camera: model output and allocation. M33: controlled detector outputs through actual worker and video | Actual model runtime with camera/radio load |
| `display` | Portable: drawing and transfer failures. QEMU/Nordic/SIM: native display/dashboard | Display timing, tearing and bus contention |
| `flash` | SIM: real MTD/BCH partition boundary, cache and reopen. QEMU: storage fault/recovery | Power removal during program/erase, endurance |
| `gnss` | Portable: acquisition and lifecycle. QEMU: recorded GNSS, outage and aiding | RF accuracy and board-specific UART timing |
| `imu` | Portable: lifecycle/FIFO/errors. QEMU/SIM/Browser: 100 Hz streams and failure/replay | Jitter, real IRQ, calibration and thermal behavior |
| `time` | Portable: exclusive control and native clock error translation. QEMU: step and gradual correction | Physical clock behavior and retention |
| `execution` | Portable: heap ownership and resource value translation. CoreS3: native resource and coprocessor qualification | Target scheduling and memory costs |
| `storage` | Portable: mounted filesystem capacity through persistent telemetry journal | Physical media capacity and full-volume behavior |
| `syslog` | Portable: bounded publication and exclusive reading. Linux: native journal delivery. QEMU: native RAMLOG and telemetry | Target formatting and contention costs |
| `timer` | Native Linux, macOS and Windows dispatcher tests, WROOM QEMU Blinky and cross-core timer cancellation/notification stress | Physical timing and worker stack high-water |
| `led` | Controller: native USERLED. SIM/Nordic: product status indication | Electrical output |
| `ppg` | Portable: acquisition. SIM: optical interrupt and history | Optical accuracy and motion artifacts |
| `pulse` | Controller: PWM/feedback and fault teardown | Physical load and actual period/duty |
| `rtc` | SIM: real RTC and OS clock set/read. Nordic: scheduler wake and timer wrap | Time retention across power removal |
| `settings` | Portable: record contract. QEMU: NVS interruption/full/corrupt cases | Actual flash power interruption |
| `temperature` | Portable: normalization. SIM/Nordic: wearable readings | Sensor accuracy and response |
| `touch` | Portable: events. SIM/Nordic/QEMU: UI and modeled touch | Touchscreen calibration and real gestures |
| `watchdog` | Portable/ESP build: boot policy. SIM: arm/feed/disarm, exclusive ownership | Reset timing, reset cause and watchdog hardware |
| `wifi` | Portable: native control shims, 100 repeated reconnects and radio fixture contracts | AP loss, DHCP, RF coexistence and long sessions |

## Services

| Directory | Automated coverage | Remaining qualification focus |
| --- | --- | --- |
| `connectivity` | Portable: control/recovery. QEMU: PPP/TLS and BLE coexistence | Physical radio and modem |
| `health` | Portable: activity/physiology. SIM/Nordic: activity and optical history | Physiological accuracy |
| `logging` | Portable: records/framing. QEMU: RAM syslog, telemetry and persistent history | Target latency under concurrent load |
| `media-recording` | Portable: files, saturation and stop. Monitoring: recordings and capture | Sustained device/client storage |
| `media-stream` | Portable/Camera: buffers and failures. M33: native TCP and reconnect | Physical network throughput |
| `navigation` | Portable: estimator contracts. QEMU/SIM/Browser: recorded drives, GNSS outage and recovery | Vehicle testing, new sensor/calibration |
| `person-detection` | Portable/Camera: worker, policy, model and wire output. M33: offline/model-failure recovery | Physical model/camera throughput |
| `recording` | Portable: journal and errors. SIM/Nordic/QEMU: wearable and tracker persistence | Actual power-cut and flash wear testing |
| `telemetry` | Portable: bounded serialization/queue. QEMU: archive, upload and retry | Radio throughput and physical endurance |
| `ui` | Portable: rendering/events. QEMU/SIM/Nordic: dashboard and wearable interactions | Actual display/touch and latency |

## Applications

| Directory | Automated coverage | Remaining qualification focus |
| --- | --- | --- |
| `ao-stress` | Portable and NuttX std app stress qualification | Board-specific scheduler/resource budgets |
| `dual-imu-demo` | Portable and QEMU: sensor composition/stream delivery | Actual dual-sensor wiring |
| `event-demo` | Portable and QEMU: events and acquisition | Target-specific resource limits |
| `home-cam` | Camera/Monitoring plus M33: replay, native stream disconnect/recovery, detection failure and joined shutdown | Combined actual detector, camera, TLS and Wi-Fi endurance |
| `microduck` | Robot: real controller in guest and independent actuator model | Mechanical load and physical motor safety |
| `motion-tracker` | SIM/QEMU/Browser: recordings, zero-gap BLE, display, PPP loss, disk faults and repeated drives | Simultaneous physical BLE, cellular, sensor and storage duration |
| `smartwatch` | SIM/Nordic: activity, PPG, history/full storage, touch and paired exchange | Battery/optical accuracy and wearable endurance |
| `std-demo` | Portable, SIM, M33, Nordic and ESP build: native standard-library contracts | Board-specific kernel ABI and runtime limits |
| `voice-wearable` | SIM/Nordic: exact PCM, PTT/memo, extended recording, power and BLE reconnect | Real audio, charging, brownout and long capture |

## Release qualification on hardware

Use the existing board-specific fixture guides for physical evidence. A target
build or modeled power transition cannot establish a physical brownout threshold,
nor can an HCI/PPP peer establish RF reliability.

| Check | Method and pass criteria |
| --- | --- |
| Peripheral I/O | [Peripheral qualification](../tests/nuttx-std/peripherals/README.md). Measure ADC references, GPIO edge latency and PWM duty, verify watchdog cause and RTC retention across the specified reset and power cycle. |
| Power and storage | Use a dedicated test board and controlled supply. Test charged, depleted and charging states, then interrupted writes at defined points. Verify boot/recovery, completion of committed records and hardware indicator state. Measure supply and reset cause independently. |
| Radio | [Radio qualification](../tests/nuttx-std/radio/README.md). Run repeated exact GATT plus TCP/UDP exchanges, and the board's association/reconnect test. Preserve every failed session. Pico 2 W has documented delivery and discovery limitations. |
| Firmware updates | [Nordic signed boot fixture](../tests/nuttx-std/nordic-boot/README.md) and [firmware updates](firmware-updates.md). Exercise verified images, interrupted updates, reset and rollback on the actual board with recovery available. |
| Product endurance | Use the normal production workload with the [resource measurement guide](nuttx-memory-qualification.md). Record source rate, sequence gaps, disconnects, terminal faults, heap high-water and worker stack headroom. Match representative video/inference, BLE/display/cellular, or recording/optical load. |

The routine QEMU tracker run covers two minutes of full-rate export with repeated
PPP loss. Native RPMsg tests exercise 100 open/close cycles and controller
restart. The browser runs full recorded drives. Longer physical campaigns remain
necessary for release decisions, with duration and performance budgets set by
the product's operating requirements.
