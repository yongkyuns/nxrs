# Nordic wearable firmware qualification

The Nordic reference products extend the ordinary NXRS Rust/NuttX build to a
watch and a button-controlled voice recorder. This evaluation establishes
which device paths run in native fixtures and which cross-link for the
nRF5340 and nRF52840. It measures compiled image and static memory costs,
checks outputs and failure behavior, and isolates one equivalent Zephyr
workload. Physical device execution, radio throughput and battery life remain
for [the bench qualification follow-up](https://github.com/yongkyuns/nxrs/issues/718).

## Build and ownership

Both applications use the normal `cargo nxrs build` entry point and portable
capability APIs. Profiles select concrete sensors, buses, native board
configuration and resources. Native NuttX owns registration and interrupts;
Rust drivers own chip protocols; HALs own acquisition and retirement. The
health service coordinates the IMU and optical streams on their existing
HAL acquisition owners, publishes bounded latest health observations and
advances cooperative temperature work on the caller's wait point. The watch
consumes normalized readings and renders damaged strips through the UI
service. Its product-specific health history uses an independent bounded
storage owner. Voice uses
one ordered acquisition session and one product owner with a shared bounded
inbox. Both use the same recording service and authenticated connectivity
operation. The controlled peer runs independently, with no new runtime or
cloud service.

From the repository root, the ordinary firmware builds are:

```sh
cargo nxrs build smartwatch-nrf5340
cargo nxrs build voice_wearable-nrf5340
cargo nxrs build std_demo-nrf5340
cargo nxrs build std_demo-nrf52840
```

The [watch](../../app/smartwatch/README.md) and [voice](../../app/voice-wearable/README.md)
readmes specify provisioning, the named profiles `nrf5340-dk-smartwatch` and
`nrf5340-dk-voice-offline`, and matching host and NuttX SIM tests. The DK
profiles use real selected providers. The voice profile is local recording;
watch touch and authenticated wireless remain unbound in the ordinary DK
profiles until their native prerequisites are qualified. The named connected
profiles below select the native BLE and TLS providers for link and transport
qualification. The native tests use explicit fixture
profiles with emulated devices. Voice launches the ordinary `voice_wearable`
command; the watch fixture calls the same `nxrs_smartwatch::run()` on a test
owner thread. NuttX SIM exercises the OS/device path; the independent
host TLS peer exercises the actual authentication and application protocol
with a fragmented loopback transport in place of RF. Both are separate from
cross-link qualification.

## Nordic image sizes

The native links use the pinned NuttX revision `4268617f28ad`, NuttX Apps
`3c772ea35b92`, prepared NXRS Rust 1.102.0-nightly (`6c709eb42`) and Arm GNU
14.3.Rel1. Each image uses its declared profile and corresponding source
revision. Values are bytes of linked flash payload and static SRAM through
BSS. They include native DMA storage where selected. Allocated worker stacks,
heap, peak usage and physical cycles are separate from these figures.

| Artifact | Flash (B) | Static SRAM (B) | Evidence |
| --- | ---: | ---: | --- |
| nRF5340 std (SysTick) | 168,236 | 7,144 | [#687](https://github.com/yongkyuns/nxrs/pull/687) |
| nRF5340 std (RTC) | 167,556 | 7,212 | [#703](https://github.com/yongkyuns/nxrs/pull/703) |
| nRF52840 std | 166,700 | 6,988 | [#694](https://github.com/yongkyuns/nxrs/pull/694) (`96dcf289`, clean) |
| nRF5340 PDM ordered audio | 170,748 | 8,116 | [#697](https://github.com/yongkyuns/nxrs/pull/697) |
| nRF5340 external NOR recording | 137,172 | 7,704 | [#711](https://github.com/yongkyuns/nxrs/pull/711) |
| nRF5340 app-core GATT fixture | 274,952 | 18,604 | [#694](https://github.com/yongkyuns/nxrs/pull/694) |
| nRF5340 app-core BLE/TLS fixture | 482,420 | 22,220 | [#694](https://github.com/yongkyuns/nxrs/pull/694) |
| nRF5340 network-core native controller | 223,392 | 18,152 | [#694](https://github.com/yongkyuns/nxrs/pull/694) |
| nRF5340 MCUboot loader | 62,112 | 10,244 | [#715](https://github.com/yongkyuns/nxrs/pull/715) |
| Smartwatch with panel, IMU, PPG, temperature, PMIC and history | 232,840 | 10,124 | [#730](https://github.com/yongkyuns/nxrs/pull/730) (`f11ece12`, clean) |
| Offline voice recorder | 204,960 | 9,936 | [#724](https://github.com/yongkyuns/nxrs/pull/724) (`4ccff75c`, clean) |

The ordinary product binary SHA-256 hashes are
`071514d00faf46e52dcd629997565b7864a80c7da5d6938d593c5669558c37ff` (watch) and
`6dd1f0b5c5c9f1799affeeb93fc3f7c81355c115896aa51fd5013536d3ccc3ff` (voice).
Both DK products and the nRF52840 std image were rebuilt with the current OS
capability and libc changes (#699), passing all 142 ABI and target math
checks. The watch health-service extraction and configured-source fault
handling adds 1,404 bytes of flash compared with `4ccff75c` (231,436 B),
with identical effective Kconfig and unchanged static SRAM. The watch uses
22.21% of flash and 1.93% of SRAM at link time; the voice uses 19.55% and
1.90%. The linked
watch image includes 512 B DMA buffer storage for each native SPI master and
128 B for the I²C master, plus 512 B for QSPI. The native link figures do
not include dynamic stack/heap use.

The app core has 1 MiB internal flash and 512 KiB SRAM. The network core has
256 KiB flash and 64 KiB SRAM. The native GATT and BLE/TLS fixtures also reserve
32 KiB of application-core SRAM for RPTUN (272 linked bytes used). This is a
separate controller image with its own RAM budget. The nRF52840 has 1 MiB flash
and 256 KiB RAM. The paired radio build and native TLS link establish footprint;
actual entropy and protected credentials remain unavailable in the selected
Nordic configuration. See [radio qualification](../nuttx-std/nordic-rptun/README.md).

The [signed boot fixture](../nuttx-std/nordic-boot/README.md) verifies a test
ECDSA root, rejects a wrong root and a modified image, and uses two 456 KiB
slots, a 96 KiB loader and 16 KiB scratch. The native example application links
at 102,716 B and its signed update is 103,391 B. Both pinned nRF52840 MCUboot
simulator flash models pass interrupted swap and recovery tests. The
482,420-byte connected link already exceeds the internal-only slot size.
Production layout, external storage and application/network-core update
compatibility require further qualification. The test boot image and keys are
isolated from application builds.

## Connected product link cost

To compare wearables with the connected Motion Tracker, both ordinary product
entries were linked at `0ea3347d` with the native Nordic BLE host/RPMsg and
Mbed TLS 4.3.0. The shared [BLE qualification overlay](../../platform/nrf5340/profiles/ble.overlay.toml)
selects the 480 KiB private app-core RAM region and 32 KiB RPMsg window. The
[link-only TLS overlay](../../platform/nrf5340/profiles/ble-tls.overlay.toml)
adds the existing TLS provider. The SDK and toolchain pins match the Nordic
links above. All 142 ABI witnesses and target math checks passed on both links.

| Product | Offline app core (B, earlier measured revision) | Radio + TLS app-core link (B) | Private static SRAM (B) | Both core images (B) |
| --- | ---: | ---: | ---: | ---: |
| Smartwatch | 232,840 | 420,920 | 29,380 | 644,312 |
| Voice wearable | 204,960 | 389,080 | 29,012 | 612,472 |

The totals use the previous separately linked 223,392 B network-core controller
(18,152 B private static SRAM), with identical Nordic source/toolchain pins.
The network image does not occupy application-core flash. The app-core static
figures include linker alignment and exclude the shared 32 KiB region, runtime
heap, BLE/TLS buffers and worker stacks. The two 4 KiB BLE TX stack reservations
and the 4 KiB LPWORK reservation are configuration costs, not stack high-water
measurements.

The real credential store cannot yet admit a protected key on Nordic. A normal
watch link using both overlays was 412,560 B flash / 29,052 B private static
SRAM. The final ELF retained the TLS handshake and transfer paths, but omitted
the identity initialization path. To measure the full prospective connected
product code, apply the small [link-retention patch](wearable-connectivity-link.patch)
in a disposable checkout. It uses `std::hint::black_box` on the actual credential
result and protection value so the optimizer cannot remove the protected-key
admission branch at build time. The values, admission checks and failure behavior
are the same. No synthetic key or entropy provider is installed. Both measured
ELFs retain `tls_rng_admitted`, `psa_crypto_init`, `mbedtls_ssl_handshake`,
`mbedtls_ssl_read`, `mbedtls_ssl_write`, `bt_gatt_register`, `rpmsghci_register`
and `nrf53_rptun_init`. The Nordic entropy gate still rejects startup. These are
link-only estimates for target sizing, not running connected products.

Reproduce in a separate checkout at the measured revision, with the two overlays
and patch from this report available and the ordinary Nordic native build tools:

```sh
git apply --unidiff-zero tests/rtos-characterization/wearable-connectivity-link.patch
cargo nxrs build smartwatch-nrf5340 \
  --overlay platform/nrf5340/profiles/ble.overlay.toml \
  --overlay platform/nrf5340/profiles/ble-tls.overlay.toml \
  --out target/nrf5340-watch-connected-link
cargo nxrs build voice_wearable-nrf5340 \
  --overlay platform/nrf5340/profiles/ble.overlay.toml \
  --overlay platform/nrf5340/profiles/ble-tls.overlay.toml \
  --out target/nrf5340-voice-connected-link
# Discard the link-retention edits before ordinary product builds.
git apply --reverse --unidiff-zero tests/rtos-characterization/wearable-connectivity-link.patch
```

Both measured app-core binaries fit the raw 456 KiB slot size from the earlier
MCUboot fixture. Signed production layout, network-core image compatibility,
real credential/entropy providers, native wireless behavior and combined-load
runtime budgets remain in [#718](https://github.com/yongkyuns/nxrs/issues/718).

### Named connected profile builds

At `aba1d7b5` ([#738](https://github.com/yongkyuns/nxrs/pull/738)), both
connected profiles link through the ordinary builder without the earlier
link-retention patch. The build also produces the native network-core BLE
controller. From the repository root with the pinned SDK and native tools:

```sh
cargo nxrs build --app smartwatch --profile nrf5340-dk-smartwatch-connected
cargo nxrs build --app voice-wearable --profile nrf5340-dk-voice-connected
```

| Product | App flash (B) | App private static SRAM (B) | Controller flash (B) | Controller private static SRAM (B) |
| --- | ---: | ---: | ---: | ---: |
| Smartwatch | 415,680 | 29,084 | 226,124 | 18,168 |
| Voice wearable | 392,068 | 29,044 | 226,124 | 18,168 |

These are linked flash and private SRAM region sizes, including alignment
and the controller RAM vectors. Dynamic stacks and heap are excluded. The 32 KiB shared RPTUN
window remains reserved separately (272 linked bytes). Both Rust app cores
passed 142 ABI checks and their target math check. The C-only controller images
passed their native links. The builder records both image hashes in
`binaries.sha256` and the controller load address and digest in
`network-core.json`. Both app binaries fit the raw 456 KiB slot size.

The [native RPTUN startup and reconnect fixture](../nuttx-std/nordic-rptun/README.md#native-rptun-startup-and-reconnect-test)
passed three final two-process SIM runs with 300 HCI close/open cycles and six
controller restarts during outstanding credit and acknowledgment waits. The
interrupted requests return `-ENOTCONN` and a command succeeds after rebinding.
The native-source models check resource publication and callback retirement,
including timeout and retry. This uses the actual HCI proxies and VirtIO with
an emulated controller. Physical IPC and RF timing, full Bluetooth host and
GATT recovery, protected credentials, entropy and production signed-image
layout remain in [#718](https://github.com/yongkyuns/nxrs/issues/718). The
ordinary wearable profiles remain offline while these providers are qualified.

## Runtime evidence and cost

- Voice captures 16 kHz mono, 320 samples per 20 ms block, 32 kB/s PCM or
  8.2 kB/s in 164-byte IMA blocks. The native PDM lower-half model passes
  over 214,000 frame transitions, including timer wrap, starvation and
  retirement. The 1.28 MHz PDM clock with ratio 80 matches a possible
  IM72D128V01 reference microphone; the original T5838's specified modes
  exclude that frequency. See the [audio guide](../../hal/audio/README.md).
  Actual NuttX SIM voice runs verify ordered bytes/CRCs and terminal counts
  for PTT, memo and extended recording. The two extended clips contain
  50,240/49,920 samples at 49.745–49.751 blocks/s. Mean block intervals
  between adjacent durable batch starts are 20,099.5–20,118.5 µs. The old
  10 ms fixture tick rounded a 20 ms relative sleep to 30 ms (33.37 blocks/s);
  the new test profile validates tickless 100 µs resolution. These timestamps
  observe completed source blocks before encoding or storage.
- The SIM voice entry/button/microphone/fake-audio stack high-water is
  13,840/1,824/3,600/1,216 B with host-padded reservations. Both audio tasks
  disappear during retirement. Whole SIM heap use is 1,570,800 B initially,
  1,783,088 B active and 1,852,360 B at peak, returning to 1,571,480 B after
  every clip. The 12-event inbox reserves up to 7.5 KiB of PCM plus metadata;
  it added 2,688 B to the matched old-clock SIM heap. Ten blocks cover 200 ms
  and leave two control slots in the test. A 22-block batch covers 440 ms
  and contains 3,608 encoded bytes. Sixteen NOR page programs can take 160 ms
  at the reference part's low-power maximum; erase can take 240 ms. History
  verifies the whole unused sector before skipping erase. A delayed dirty
  sector can still cause an explicit terminal gap. The existing 1,482
  modeled byte-cut prefixes and additional dirty-sector/read-failure cases
  preserve the known committed records; ambiguous identity denies writes.
  The reusable History state measures 56 B on the host, with zero allocator
  calls on first and repeated recording operations. The 8 MiB DK NOR has
  8 KiB NVS and 2,046 raw 4 KiB sectors, about 15 minutes of full-batch
  voice recording or 34 hours of one-minute watch summaries before overhead.
  The parent reference 32/64 MiB storage sizes remain planning targets.
  Raw local records use CRCs for corruption detection and have no encryption
  at rest; storage protection and protected key custody are tracked in #718.
- The actual native host TLS peer independently verifies 200 encoded blocks,
  exact sample offsets and a 64,000-sample local commit and reply after
  lease renewal. Accelerated delivery at 10 ms finishes in 2.002 s, or
  16.38 kB/s encoded audio versus 8.2 kB/s at the intended capture rate.
  The native test also covers disconnect, stale generations, slow partial
  frames, denied archive access, explicit resume and cancellation. The
  fixed transfer state is 944 B on the host with 680 B frame storage and no
  per-frame allocation. These host results exclude the physical BLE stack.
- The watch's 240×240 RGB565 frame is 115,200 B, while its reusable eight-row
  buffer is 3,840 B. Host allocation instrumentation verifies no allocation
  during presentation or after a partial display fault. Minute updates draw
  46,080 B; unchanged scenes send zero bytes. At the real profile's 8 MHz
  SPI setting, the wire floor for the full frame is 115.2 ms and for an
  eight-row strip 3.84 ms. NuttX SIM checks real LCDDEV/UINPUT and IMU/PPG
  register-model paths, pulse glyph and motion invalidation, touch progress
  and joined retirement. The cooperative MAX30208 fixture verifies signed
  Celsius, independent conversion timestamp interval, no earlier bus access
  and sticky timeout, with reported uncertainty 15,883–16,001 µs. Refer to the owning app and sensor docs for exact
  commands, observed timing and region checks. The host UI oracle reports
  535,680 B transferred across a modeled 60 s scene.
  The native SIM history runs (`96dcf289` and `f11ece12`) independently check
  both minute summaries (steps 0/pulse 60/36.25 °C, then steps 1/pulse
  unavailable/36.25 °C), their record CRCs and distinct stream IDs, full
  reopen and the saved activity rows. The history subview uses a fixed
  four-position window (48 host bytes) and the same single NOR worker.
  Entering and leaving it took 480 and 472 µs on `f11ece12` (489 and 471 µs
  before the refactor), from native UINPUT tap to the expected in-memory
  LCDDEV pixels. These times exclude physical panel wire
  transfer. The storage task used 2,680 B of its host-padded stack; its
  requested embedded reservation is 4 KiB. Whole SIM heap use was 1,397,536 B
  initially and 1,892,136 B peak, returning to 1,398,048 B after each of
  the three runs with all workers joined. The history fixture generates optical
  conversions from elapsed device time through periodic FIFO acquisition; the
  separate native PPG test verifies ordered GPIO IRQ delivery, overflow and
  cancellation. This removes the synthetic injector task and its scheduling
  jitter from the history fixture. The refactor repeats both one-minute
  summaries, full-storage recovery, the same warm/peak heap and storage stack
  high-water, with no added worker. The actual host TLS watch peer
  verifies authenticated notifications, time/alarm and history grant/resume,
  including revoked access on replacement (0.99 s on `f11ece12`).
- The [PPG-DaLiA replay](../../service/health/README.md) evaluates one recorded
  subject (S10) with 681,472 optical and 340,736 acceleration samples. Of
  5,321 eight-second ECG-reference windows, 1,114 (20.94%) have valid pulse
  estimates, with 1.24 bpm mean absolute error in those admitted windows.
  Sitting availability is 79.39% with 0.94 bpm error; stairs/cycling are
  unavailable. Movement and invalid capture produce explicit unavailable
  state. These numbers are conditional on the dataset and quality gates.
- The native RTC configuration uses RTC0 on the 32.768 kHz LFXO (30.518 µs
  ticks), and its idle path executes WFI. A matched register model checks
  compare, pending interrupts and wake behavior. The voice owner has no idle
  battery polling. The watch wakes for actual input or known deadlines;
  temporary device configuration and active sensor timers are explicit.
  At 80% usable capacity for seven days, the planning-only average current
  budgets for 200/150/20 mAh cells are 0.952/0.714/0.095 mA respectively.
  The selected nPM1300 reports unknown battery presence and charge estimate;
  local DK voice recording requires valid external power. Measured Nordic
  current, timing, charge and wake behavior remain for physical testing.

## Equal-work Zephyr comparison

The [wearable codec fixture](wearable-codec/README.md) compiles identical
size-optimized IMA Rust computation with the exact same output test on nRF5340.
It pins Zephyr `41d10b5973`, uses the same Rust and GNU Arm toolchains, checks
one second of source data (50 blocks, 8,200 encoded bytes, independently derived
FNV-1a `c5523ff48f73901d`), and excludes the radio and microphone. The checked
host digest passes and both target images cross-link.

| | NuttX + Rust std | Zephyr + bare Rust |
| --- | ---: | ---: |
| Linked flash | 74,324 B | 28,124 B |
| Static SRAM | 6,980 B | 7,592 B |
| Known SRAM including explicit main, idle and interrupt stack reservations | ≥12,100 B | 7,592 B |
| Normal quantizer instruction slots per code | 55 | 58 |

The retained Rust/std and native execution environment dominates the flash
comparison. NuttX includes additional startup allocations outside the known
SRAM subtotal. Zephyr in this fixture has no general heap. The compiled
quantizer accounts for approximately 0.88/0.93 million instruction slots per
second of source audio respectively, excluding other encoder work and RTOS
activity. Neither count measures Nordic cycles or establishes latency.

## Combined source verification

The integrated source review `535320d3` includes the exact reviewed PR heads.
It passes the architecture check (126 packages), 35 profile/frontend tests,
82 architecture and HAL regression controls, 120 portable package tests and
all 67 native patch/model tests. The three explicit replay/native TLS tests
were run separately on the same source and passed. The pinned MCUboot source,
imgtool and ROM-signing checks passed 19 tests with three Espressif vendor
SDK-specific tests skipped. The native I²C/SPI ABI regression checks passed as
well. The combined health replay reproduces the same 1,114 admitted windows
and 1.24 bpm conditional MAE. The combined actual TLS peer repeats the checked
voice transfer in 2.002 s.

The integration was refreshed against #699 and current main. The watch uses
`imu::stream::start_with_config` and `os::clock`; both apps use `shared/tls`.
The exact common source (`4ccff75c`) passed 114 build-support unit tests,
35 profile tests, all 33 HAL boundary checks, the same-output IMU/GNSS
profile switch, focused wearable host tests and the 121-package architecture
check. The host peer tests passed with the actual TLS library, and the native
voice run at `96dcf289` repeated all three clips, 49.745 blocks/s extended
cadence and the same observed heap usage. The existing Linux native test step
installs required GIO headers before compiling BLE. The clocked watch and
standalone PPG native tests passed at the same source revision.

The merged firmware source `b5ded7e1` was verified against the measured
builds and tests. The combined checks passed the 121-package architecture
audit, 33 HAL boundary and 35 profile/frontend tests, 246 Rust tests
(including 16 detached graph tests), all 67 native patch/model tests and
both actual host TLS peers again. The voice peer transferred 200 blocks in
2.001 s. The subsequent health-service refactor `f11ece12`, merged as
`348ef9ee`, passed 29 focused health/watch/sensor-driver tests, Clippy,
repeated architecture, HAL, profile and detached graph checks, and the
matched 142-witness native links. It preserves the same native watch history
outputs, worker count and observed heap/stack costs.

The independent fixtures, profile inspection and normal builds establish
portable application behavior and target resource placement. Hardware
validation priorities are the production wireless/boot providers and measured
acquisition, communication, storage and idle resource costs under combined
load. Follow [#718](https://github.com/yongkyuns/nxrs/issues/718) for that work.
