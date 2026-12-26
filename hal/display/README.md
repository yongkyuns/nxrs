# Display

The `Display` capability owns synchronous RGB565 drawing and reports the display's dimensions. `device::display::primary_display().open()` and `display::open()` share one exclusive lease. Dropping the handle closes its descriptor and leaves the last image visible.

On NuttX, `[display]` selects an endpoint and its interface. The default `ili9342c-spi` preserves the ILI9342C command/data SPI provider used on CoreS3. Set `interface = "lcddev"` and provide a registered `/dev/lcdN` to use the native LCD character driver. `LCD` and `LCD_DEV` must be enabled, and the board must register the appropriate hardware. Each selected provider has the same portable API.

The LCDDEV provider discovers dimensions and checks single-plane RGB565 support at open, sets full power, and sends the caller's packed native-word rectangle through one synchronous `LCDDEVIO_PUTAREA` ioctl. It validates bounds, pixel count and the native 16-bit stride before the call. It needs no additional worker, queue, framebuffer, or transfer allocation. Native controller/DMA alignment and pixel byte order must satisfy the LCDDEV contract for any physical binding. The generic provider does not change device-specific wire bytes.

## Native qualification

The headless SIM fixture supplies only the native LCD lower half. NuttX registers its actual `/dev/lcd0` character device, and its LCDDEV ioctls exercise the production Rust provider. A test-only 240×240 pixel array checks the exact RGB565 output, including boundaries, strip transfer, a partial I/O error and repair, unsupported format, and reopen. The test framebuffer is not product memory.

On Apple Silicon, run with the normal prepared NuttX SIM tools:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/display/Cargo.toml \
  --bin lcddev --profile nuttx-sim-lcddev \
  --target-c-source tests/nuttx-std/display/lcddev_lab.c \
  --out target/nuttx-sim-lcddev
./target/nuttx-sim-lcddev/nuttx/nuttx
```

At the NuttX console, run `display_qualification`. On success it reports `LCDDEV PASS 240x240 RGB565 independent pixel and ownership checks`. This is the native interface test, separate from the existing ILI9342C qualification. External LCD controller behavior and SPI wire byte order remain physical qualification steps.

The Apple Silicon native SIM build passed all 134 ABI witnesses and ran the qualification command successfully twice. Each run checked the complete pixel array after full-width and edge draws, a partial failed draw and repair, invalid inputs, unsupported format, exclusive ownership, and reopen. The simulator used the production LCDDEV provider and the test-only lower half.


## nRF5340 DK physical panel qualification

The `nrf5340-dk-lcd` profile registers a write-only 240×240 GC9A01 as
`/dev/lcd0` using dedicated interrupt-driven SPIM3 at 8 MHz. Connect SCK P1.04,
MOSI P1.05, CS P1.06, DC P1.07 and reset P1.08 to a compatible 4-wire SPI
module, with common ground and compatible I/O voltage. The backlight power
circuit is outside this reference binding. SPIM2 remains available for the
PPG or other raw SPI resources. A full RGB565 frame requires at least
115.2 ms on the wire, and an eight-row strip requires at least 3.84 ms.

```sh
cargo nxrs build \
  --manifest-path tests/nuttx-std/display/Cargo.toml \
  --profile nrf5340-dk-lcd --out target/nrf5340-lcd
```

On a physically connected, flashed DK, run `display_qualification 240` to
check the selected dimensions and display color stripes. The earlier native
SysTick qualification image linked using 131,628 bytes of flash and 8,220
bytes of static SRAM, with all 134 ABI witnesses and math validation passing.
The GC9A01 object contains 1,560 bytes of code and 536 bytes of static data;
SPIM3 reserves 512 bytes for DMA. Physical panel output, timing and current
remain unqualified. The current profile extends the reusable tickless RTC
configuration used by the [reference watch](../../app/smartwatch/README.md#build-the-nrf5340-dk-reference-watch).

The Nordic watch reference leaves physical touch unbound. The pinned NuttX
tree does not provide CST816. Its FT5x06 IRQ driver needs first/last-consumer
lifetime and joined worker retirement (`drivers/input/ft5x06.c`), callback
registration rollback, and explicit sample loss and failed-open cleanup in
`drivers/input/touchscreen_upper.c`. The nRF53 GPIOTE implementation
(`arch/arm/src/nrf53/nrf53_gpiote.c`) must retain a claimed channel while
masked and acknowledge sticky events before callback delivery. Closing and
reopening under pending interrupts, work admission failure and input overflow
need native source-model regression tests before this capability is admitted.
Native SIM still exercises the watch's touch contract using the normal
NuttX touchscreen endpoint.
