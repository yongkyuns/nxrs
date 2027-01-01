# Profile settings reference

Find the configuration keys you can use in an NXRS TOML profile or overlay. These tables and the editor schemas are generated from the build system's field definitions, HAL manifests, driver bindings and board resource mappings. Start with [Profiles and overlays](../website/guide/profiles.md) to learn how inheritance works.

Names such as `resources.sensor_bus` and `devices.imu_spi` are chosen by the product. The `*` in a field path below stands for such a name. Values are optional in an authored layer when another layer supplies them. The resolved configuration must still satisfy the device bindings, ownership rules, native Kconfig and application requirements.

Use `cargo nxrs profile discover --platform cores3` for board and device options, `cargo nxrs profile discover --field resources.sensor_bus.frequency` for a single field, and `cargo nxrs profile schema --platform cores3` for a board-specific JSON Schema. A driver can constrain the bus frequency, SPI mode or address further. Native `CONFIG_*` settings are discovered through `cargo nxrs config`.

## Profile fields

| Setting | Type and limits | Purpose |
| --- | --- | --- |
| `aliases` | object | Logical capability names to device IDs. A bare capability selects the primary device. |
| `aliases.*` | string | Device ID. |
| `audio` | object. Required fields device | Native audio capture endpoint. |
| `audio.device` | string | Registered audio capture device. |
| `audio.format` | string. Allowed stereo-pcm32, mono-pcm16. Default stereo-pcm32 | Native signed little-endian PCM format. |
| `audio.slot` | string. Allowed left, right | Capture slot, required for stereo-pcm32 and omitted for mono-pcm16. |
| `board` | string | NuttX BSP board and configuration in board:configuration form. |
| `board-dir` | string | Custom board source directory relative to the declaring profile. |
| `boot-watchdog-ms` | integer. Minimum 1. Maximum 300000. Default 9000 | Inherited boot watchdog timeout in milliseconds. |
| `build` | object | Compiler, ABI and diagnostic build settings. |
| `build.abi-profile` | string. Allowed active, minimal | Native ABI qualification scope. |
| `build.compact-inlining` | boolean | Select compact LLVM inlining (enabled by default for size-optimized ESP32-S3). |
| `build.diagnostics` | boolean | Enable bounded diagnostic capture. |
| `build.diagnostics-heap-backtrace-depth` | integer. Minimum 0. Maximum 16 | Saved heap allocation backtrace frames. |
| `build.diagnostics-trace-bytes` | integer. Minimum 4096. Maximum 4194304. Multiple of 4. Default 32768 | Diagnostic trace storage in bytes. |
| `build.panic-immediate-abort` | boolean | Abort immediately on panic with trace-only backtraces. |
| `build.protected-runtime` | boolean | Select supported protected NuttX runtime. |
| `build.size-optimized` | boolean | Select firmware size optimization (enabled by default for NuttX). |
| `build.trace-only-backtrace` | boolean | Use trace-only panic backtraces. |
| `button` | object. Required fields device, index | One logical momentary button on a native input device. |
| `button.device` | string | Registered NuttX button device path. |
| `button.index` | integer. Minimum 0. Maximum 31 | Zero-based hardware button index exposed as the primary button. |
| `camera` | object | Camera endpoint and bounded media resources. |
| `camera.device` | string | Registered camera device path. |
| `camera.dma-buffer-count` | integer. Minimum 1. Maximum 3 | Number of camera DMA buffers. |
| `camera.dma-buffer-memory` | string. Allowed user, internal | Location of the camera DMA buffers. |
| `camera.height` | integer. Minimum 16. Maximum 480. Default 240 | Image height in pixels. |
| `camera.jpeg-buffer-bytes` | integer. Minimum 1024. Maximum 614400 | Maximum encoded-frame bytes. Defaults to width × height × 2. |
| `camera.jpeg-encoding` | string. Allowed native, software, software-vector | JPEG encoding implementation. |
| `camera.sensor` | string. Allowed mega,py260 | Compatible ID of a Rust camera sensor registered by the BSP. Capture controller and pins are selected by native board configuration. |
| `camera.width` | integer. Minimum 16. Maximum 640. Multiple of 2. Default 320 | Image width in pixels (even). |
| `cargo` | object | Additive ordinary Cargo feature requests. |
| `cargo.default-features` | boolean | Enable application default Cargo features. |
| `cargo.features` | object | Feature names to enabled or disabled requests. |
| `cargo.features.*` | boolean | Request this Cargo feature. |
| `cellular` | object. Required fields uart | Cellular modem connection. |
| `cellular.uart` | string | Dedicated 115200-baud UART resource ID. |
| `composition` | object. Required fields version, mode | Versioned physical device or simulation composition. |
| `composition.mode` | string. Allowed hardware, qualification, simulation | Composition mode. |
| `composition.version` | integer. Allowed 1 | Composition format version. |
| `console` | object. Required fields device | Console endpoint. |
| `console.device` | string | Registered NuttX device path. |
| `cpus` | integer. Minimum 1. Maximum 2 | Number of NuttX CPU cores. |
| `crossdev` | string | Native cross-compiler executable prefix. |
| `detector` | object | Vision model and execution budget. An empty table clears inherited detector configuration. |
| `detector.compute-core` | integer. Minimum 0. Maximum 31 | PICO compute CPU index for supported NuttX targets. |
| `detector.model` | string. Allowed vww, pico | Detector model. |
| `detector.sample-ms` | integer. Minimum 1. Maximum 2147483647 | Requested detection period in milliseconds. |
| `devices` | object | Product-defined physical device IDs. Each device claims its endpoint once. |
| `devices.*` | object | Named physical device. Its ID also names the generated Rust accessor. |
| `devices.*.address` | integer. Allowed 52, 80, 104, 105, 106, 107. Minimum 0. Maximum 127 | I²C seven-bit device address. |
| `devices.*.bus` | string | ID of the resource used by this device. |
| `devices.*.chip-select` | integer. Minimum 0. Maximum 65535 | SPI chip-select ID as defined by the board binding. |
| `devices.*.compatible` | string. Allowed adi,max30208, adi,max86141, bosch,bmi270, nordic,npm1300, st,lsm6dso, u-blox,neo-m9n, x-powers,axp2101-fuel-gauge | Driver-compatible identifier declared by a device package. |
| `devices.*.navigation-period-ms` | integer. Minimum 40. Maximum 10000 | GNSS navigation period in milliseconds. |
| `devices.*.ppg` | object. Required fields led, current-code, sample-rate-hz, adc-range-ua, capacitance-pf | Optical exposure and sampling settings for the PPG device. |
| `devices.*.ppg.adc-range-ua` | integer. Allowed 4, 8, 16, 32 | Photodiode ADC full-scale range in microamps. |
| `devices.*.ppg.capacitance-pf` | integer. Allowed 65, 130, 260, 520 | Upper photodiode capacitance range in picofarads. |
| `devices.*.ppg.current-code` | integer. Minimum 1. Maximum 255 | LED drive code within the reference 31 mA range. Qualify current for the actual optics. |
| `devices.*.ppg.led` | integer. Allowed 1, 2, 3 | Selected board-wired LED output, numbered from one. |
| `devices.*.ppg.sample-rate-hz` | integer. Allowed 25, 50 | Nominal optical sample rate. |
| `devices.*.pps` | string | Optional GNSS pulse-per-second GPIO interrupt resource ID. |
| `devices.*.spi-mode` | integer. Allowed 0, 3. Minimum 0. Maximum 3 | SPI clock polarity and phase mode. |
| `devices.*.wake` | object. Required fields kind | FIFO readiness for a sampled device. Omit when the device has no wake configuration. |
| `devices.*.wake.kind` | string. Allowed periodic, interrupt | Readiness source. Periodic sampling follows the accepted ODR. |
| `devices.*.wake.resource` | string | GPIO interrupt resource ID for interrupt wake. |
| `display` | object. Required fields device | Display endpoint. |
| `display.device` | string | Registered NuttX device path. |
| `display.interface` | string. Allowed lcddev, ili9342c-spi. Default ili9342c-spi | NuttX LCD character-device interface or ILI9342C command/data SPI interface. |
| `execution` | string. Allowed any, std, nuttx, core, web | Execution environment. Defaults to nuttx for a board and any otherwise. |
| `extends` | string | Parent profile name. Child settings override inherited settings. |
| `flash` | object. Required fields device | Flash storage. |
| `flash.device` | string | Registered NuttX device path. |
| `hal` | object | Device and native support provider bindings. Available implementations come from the owning package. An overlay may add an unbound capability. |
| `hal.audio` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.battery` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.ble` | string. Allowed none, nuttx, linux, macos | Provider name. The value none leaves a capability unbound. |
| `hal.boot` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.button` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.camera` | string. Allowed none, mock, linux, macos, windows, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.cellular` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.console` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.detector` | string. Allowed none, linux, macos, windows, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.display` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.execution` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.flash` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.gnss` | string. Allowed none, mock, nuttx, simulation | Provider name. The value none leaves a capability unbound. |
| `hal.imu` | string. Allowed none, mock, nuttx, simulation | Provider name. The value none leaves a capability unbound. |
| `hal.led` | string. Allowed none, mock, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.ppg` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.pulse` | string. Allowed none, mock, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.rtc` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.settings` | string. Allowed none, nuttx, macos | Provider name. The value none leaves a capability unbound. |
| `hal.ssh` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.syslog` | string. Allowed none, linux, macos, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.temperature` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.time` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.timer` | string. Allowed none, linux, macos, windows, mock, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.tls` | string. Allowed none, linux, macos, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.touch` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.watchdog` | string. Allowed none, nuttx | Provider name. The value none leaves a capability unbound. |
| `hal.wifi` | string. Allowed none, nuttx, linux, macos | Provider name. The value none leaves a capability unbound. |
| `hardware-protection` | boolean. Default false | Enable qualified hardware secure boot and flash encryption policy. |
| `image` | string | Output firmware image filename. |
| `image-class` | string | Canonical nonzero UUID identifying compatible firmware. |
| `init` | object | Run the selected firmware entry point at NuttX startup. |
| `init.args` | array of string. Default  | Bounded entry arguments. |
| `init.console` | string. Allowed uart0 | Select startup console. |
| `init.network` | string. Allowed external, on-acquire. Default external | Network initialization ownership. |
| `init.priority` | integer. Minimum 1. Maximum 255 | Startup task priority. Defaults to application metadata. |
| `init.stack-bytes` | integer. Minimum 1 | Entry task stack in bytes. Defaults to application metadata. |
| `iram-layout` | string | Linker fragment for qualified instruction RAM placement. |
| `kconfig` | object | Native Kconfig requests. Symbols omit the CONFIG_ prefix. |
| `kconfig.values` | object | Request a native symbol value. |
| `kconfig.values.*` | boolean, integer, string | Native Kconfig literal or "default" to release the inherited setting. |
| `led` | object. Required fields device | LED set. Defaults to /dev/userleds. |
| `led.device` | string. Default /dev/userleds | Registered NuttX device path. |
| `machine` | string | Expected native ELF architecture. |
| `math` | object | Floating point toolchain and execution policy. |
| `math.f32` | string. Allowed hardware, software | Single-precision execution. |
| `math.f64` | string. Allowed hardware, software | Double-precision execution. |
| `math.library` | string. Allowed toolchain | Math library provider. |
| `math.software-reason` | string | Reason for requesting software floating point. |
| `mcuboot` | object. Required fields flash-size, primary-offset, secondary-offset, slot-size, scratch-offset, scratch-size, header-size, write-align, erase-size | Signed firmware partition geometry, in bytes. |
| `mcuboot.erase-size` | integer. Minimum 1. Maximum 4294967295 | Erase sector size. |
| `mcuboot.flash-size` | integer. Minimum 1. Maximum 4294967295 | Total flash bytes. |
| `mcuboot.header-size` | integer. Minimum 1. Maximum 4294967295 | Image header size. |
| `mcuboot.primary-offset` | integer. Minimum 0. Maximum 4294967295 | Primary slot start offset. |
| `mcuboot.scratch-offset` | integer. Minimum 0. Maximum 4294967295 | Swap scratch start offset. |
| `mcuboot.scratch-size` | integer. Minimum 1. Maximum 4294967295 | Swap scratch size. |
| `mcuboot.secondary-offset` | integer. Minimum 0. Maximum 4294967295 | Secondary slot start offset. |
| `mcuboot.slot-size` | integer. Minimum 1. Maximum 4294967295 | Firmware slot size. |
| `mcuboot.write-align` | integer. Minimum 1. Maximum 4294967295 | Flash write alignment. |
| `memory` | object. Required fields kernel, user | Qualified separation of native kernel and application heaps. |
| `memory.kernel` | string. Allowed internal | Kernel heap location. |
| `memory.user` | string. Allowed external | Application heap location. |
| `metadata` | object | Product annotations. These entries have no build behavior. |
| `name` | string | Profile name, normally determined by its filename or platform default. |
| `nuttx-config` | string | Path to a native configuration fragment relative to this profile. |
| `overlays` | array of string | Ordered overlay file paths relative to this profile. |
| `playback` | object. Required fields dataset | Recorded IMU and GNSS device inputs for firmware qualification. |
| `playback.dataset` | string | Recording file path relative to the declaring TOML file. |
| `pulse` | object. Required fields pwm, input | PWM output and GPIO input observation. |
| `pulse.input` | string | ID of the rising-edge GPIO interrupt resource. |
| `pulse.pwm` | string | ID of the PWM output resource. |
| `radio-firmware` | string. Allowed cyw43439, cyw43439-bluetooth | Radio firmware asset selection. |
| `requires-qemu` | boolean | Whether the selected configuration requires QEMU. |
| `resources` | object | Product-defined resource IDs. Multiple devices may share a controller. |
| `resources.*` | object | Named physical controller or signal. Its ID is chosen by the product. |
| `resources.*.baud` | integer. Minimum 1. Maximum 4294967295. Examples 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600 | UART line speed in bits per second. Device bindings constrain the allowed values. |
| `resources.*.binding` | string. Allowed gpio10, gpio14, gpio_irq, gpio_ppg_falling, i2c0, i2c1, pwm0, pwm7, qemu_i2c, qemu_imu_irq, qemu_spi, spi0, spi2, tracker_i2c, uart0, uart1, uart2 | Board resource binding. The BSP supplies its controller kind and registered path. |
| `resources.*.frequency` | integer. Minimum 1. Maximum 4294967295. Examples 100000, 400000, 1000000, 2000000, 4000000, 8000000 | I²C or SPI bus frequency in Hz. The connected device driver constrains allowed values. |
| `resources.*.kconfig` | object | Native pin symbol values, in the BSP pin numbering namespace. A changed table replaces the entire inherited pin assignment. |
| `resources.*.kconfig.*` | integer. Minimum 0 | Native pin number. |
| `resources.*.readback-of` | string | PWM resource ID observed by a GPIO interrupt on the same pad. The BSP must support readback. |
| `rtc` | object. Required fields device | Real-time clock. |
| `rtc.device` | string | Registered NuttX device path. |
| `scheduling` | object. Required fields background, normal | Qualified worker priority policy. |
| `scheduling.background` | integer. Minimum 1. Maximum 255 | Background priority. |
| `scheduling.normal` | integer. Minimum 1. Maximum 255 | Normal priority. It must be above background. |
| `settings` | object | Persistent settings and credential custody policy. |
| `settings.credential-custody` | string. Allowed protected, development-unprotected. Default protected | Require a qualified protected credential provider or explicitly permit unprotected development storage. |
| `settings.write-quiescence` | string. Allowed radio, none. Default radio | NuttX radio quiescence policy during flash writes. |
| `simulation` | object. Required fields seed, endpoints | Coordinated host sensor simulation. |
| `simulation.endpoints` | array of string | Active simulated capability endpoints. |
| `simulation.seed` | integer. Minimum 0 | Scenario seed. |
| `target` | string | Rust target triple used for firmware compilation. |
| `target-os` | array of string | Permitted target operating systems. |
| `tls` | object. Required fields record-bytes | TLS memory budget. |
| `tls.large-gcm-table` | boolean. Default false | Use the faster GCM multiplication table, with 3840 additional bytes per active GCM context. |
| `tls.record-bytes` | integer. Allowed 4096, 8192. Default 4096 | TLS record capacity in bytes. |
| `touch` | object. Required fields device | Touch input endpoint. |
| `touch.device` | string | Registered NuttX device path. |
| `watchdog` | object. Required fields device | Native watchdog control. |
| `watchdog.device` | string | Registered watchdog endpoint. |
| `watchdog.mode` | string. Allowed inherited, runtime. Default inherited | Watchdog ownership. |
| `wifi` | object. Required fields interface | Native Wi-Fi station settings. |
| `wifi.exclusive-station` | boolean. Default false | Declare exclusive station use. |
| `wifi.interface` | string | Network interface name. |

## Overlay fields

These top-level fields are admitted by an overlay, subject to the merge and ownership rules in the guide. Removal lists name inherited IDs.

- `aliases` — Logical capability names to device IDs. A bare capability selects the primary device.
- `camera` — Camera endpoint and bounded media resources.
- `cargo` — Additive ordinary Cargo feature requests.
- `console` — Console endpoint.
- `devices` — Product-defined physical device IDs. Each device claims its endpoint once.
- `hal` — Device and native support provider bindings. Available implementations come from the owning package. An overlay may add an unbound capability.
- `kconfig` — Native Kconfig requests. Symbols omit the CONFIG_ prefix.
- `playback` — Recorded IMU and GNSS device inputs for firmware qualification.
- `remove-aliases` — Remove inherited aliases by ID.
- `remove-devices` — Remove inherited devices by ID.
- `remove-resources` — Remove inherited resources by ID.
- `resources` — Product-defined resource IDs. Multiple devices may share a controller.

## Driver bindings

The selected product catalogue determines the available drivers. The SDK catalogue declares the following combinations. Select native Rust camera sensors with `camera.sensor`; other device bindings use `devices.*.compatible`. Frequencies are in Hz and UART speeds are in bits per second.

| Capability | Compatible | Bus | Addresses / modes | Speeds | IRQ wake |
| --- | --- | --- | --- | --- | --- |
| battery | `nordic,npm1300` | i2c | 0x6b | 100000, 400000 | false |
| battery | `x-powers,axp2101-fuel-gauge` | i2c | 0x34 | 100000, 400000 | false |
| camera | `mega,py260` | i2c | 0x1f | 100000 | false |
| gnss | `u-blox,neo-m9n` | uart |  | 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600 |  |
| imu | `bosch,bmi270` | i2c | 0x68, 0x69 | 100000, 400000 | true |
| imu | `bosch,bmi270` | spi | 0, 3 | 1000000, 4000000, 8000000 | true |
| imu | `st,lsm6dso` | i2c | 0x6a, 0x6b | 100000, 400000 | false |
| imu | `st,lsm6dso` | spi | 0, 3 | 1000000, 4000000, 8000000 | false |
| ppg | `adi,max86141` | spi | 0 | 1000000, 2000000, 4000000 | true |
| temperature | `adi,max30208` | i2c | 0x50 | 100000, 400000 | false |

## Board resource bindings

Use a binding available for the selected NuttX board. Its native pin symbols identify the pins the profile may configure. A fixed pin is part of the BSP registration. The build checks pin conflicts, fixed reservations and native configuration. PWM bindings with readback support can be discovered with `cargo nxrs profile discover`.

### esp32s3-devkit

| Binding | Kind | Native endpoint | Pins | Chip selects |
| --- | --- | --- | --- | --- |
| `gpio_irq` | gpio-interrupt | `/dev/gpio2` | ESP32S3_DEVKIT_GPIO_IRQ_PIN |  |
| `i2c0` | i2c | `/dev/i2c0` | ESP32S3_I2C0_SCLPIN, ESP32S3_I2C0_SDAPIN |  |
| `i2c1` | i2c | `/dev/i2c1` | ESP32S3_I2C1_SCLPIN, ESP32S3_I2C1_SDAPIN |  |
| `pwm0` | pwm | `/dev/pwm0` | ESPRESSIF_LEDC_CHANNEL0_PIN |  |
| `qemu_i2c` | i2c | `/dev/i2c0` |  |  |
| `qemu_imu_irq` | gpio-interrupt | `/dev/gpio-sim-imu` |  |  |
| `qemu_spi` | spi | `/dev/spi2` |  | 0 |
| `spi2` | spi | `/dev/spi2` | ESP32S3_SPI2_CLKPIN, ESP32S3_SPI2_CSPIN, ESP32S3_SPI2_MISOPIN, ESP32S3_SPI2_MOSIPIN | 0 |
| `uart1` | uart | `/dev/ttyS1` | ESP32S3_UART1_RXPIN, ESP32S3_UART1_TXPIN |  |
| `uart2` | uart | `/dev/ttyS2` | ESP32S3_UART2_RXPIN, ESP32S3_UART2_TXPIN |  |

### esp32s3-m5-cores3

| Binding | Kind | Native endpoint | Pins | Chip selects |
| --- | --- | --- | --- | --- |
| `gpio10` | gpio-interrupt | `/dev/gpio10` |  |  |
| `i2c0` | i2c | `/dev/i2c0` | ESP32S3_I2C0_SCLPIN, ESP32S3_I2C0_SDAPIN |  |
| `i2c1` | i2c | `/dev/i2c1` | ESP32S3_I2C1_SCLPIN, ESP32S3_I2C1_SDAPIN |  |
| `uart1` | uart | `/dev/ttyS1` | ESP32S3_UART1_RXPIN, ESP32S3_UART1_TXPIN |  |
| `uart2` | uart | `/dev/ttyS2` | ESP32S3_UART2_RXPIN, ESP32S3_UART2_TXPIN |  |

### nrf52840-dk

| Binding | Kind | Native endpoint | Pins | Chip selects |
| --- | --- | --- | --- | --- |
| `i2c0` | i2c | `/dev/i2c0` |  |  |

### nrf5340-dk

| Binding | Kind | Native endpoint | Pins | Chip selects |
| --- | --- | --- | --- | --- |
| `i2c1` | i2c | `/dev/i2c1` |  |  |
| `spi2` | spi | `/dev/spi2` |  | 0 |

### raspberrypi-pico-2

| Binding | Kind | Native endpoint | Pins | Chip selects |
| --- | --- | --- | --- | --- |
| `gpio14` | gpio-interrupt | `/dev/gpio14` | fixed 14 |  |
| `i2c0` | i2c | `/dev/i2c0` | RP23XX_I2C0_SCL_GPIO, RP23XX_I2C0_SDA_GPIO |  |
| `pwm7` | pwm | `/dev/pwm7` | RP23XX_PWM7A_GPIO |  |
| `uart0` | uart | `/dev/ttyS0` | RP23XX_UART0_RX_GPIO, RP23XX_UART0_TX_GPIO |  |

### sim

| Binding | Kind | Native endpoint | Pins | Chip selects |
| --- | --- | --- | --- | --- |
| `gpio_ppg_falling` | gpio-interrupt | `/dev/gpio-sim-ppg` |  |  |
| `i2c1` | i2c | `/dev/i2c1` |  |  |
| `spi0` | spi | `/dev/spi0` |  | 0 |
| `tracker_i2c` | i2c | `/dev/i2c0` |  |  |
| `uart0` | uart | `/dev/ttySIM0` |  |  |
