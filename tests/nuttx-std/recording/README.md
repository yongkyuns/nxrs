# nRF5340 DK recording qualification

This fixture checks the recording service through the existing NuttX raw NOR
HAL on a dedicated range of the DK's external QSPI flash. It builds separately
from the product and leaves the main board profile unchanged.

The [Nordic DK has 64 Mbit (8 MiB) of external memory](https://docs.nordicsemi.com/r/bundle/ug_nrf5340_dk/page/ug/dk/hw_external_memory.html).
The pinned MX25R6435F driver reports 256-byte program blocks, 4 KiB erase
sectors and 2048 sectors. Reserve the last 64 KiB, from `0x7f0000` through
`0x7fffff`, exclusively for this fixture on a lab DK. Existing firmware update
or filesystem data may occupy that range; use a dedicated board with the
range set aside. The profile disables the BSP's LittleFS mount and automatic
format, selects 8 MHz QSPI and enables the direct writable BCH/MTD path.

The BSP registers the parent `/dev/mtdqspi0`. The MX25RXX driver does not
implement the range-erase ioctl on that parent. The fixture calls the existing
NuttX `register_mtdpartition` API once per boot to register
`/dev/nxrs-recording-lab` for 256 program blocks at the reserved offset.
Only a node registered by the fixture during this boot can be reused; an
unexpected preexisting node aborts before formatting. The native partition handles the range-erase ioctl and the HAL opens only
that child. The fixture checks its exact geometry before modifying it. DMA
buffers are word-aligned, and the profile aligns the BCH cache to four bytes.
No product runtime, driver, or recording format changes are required.

## Build and run

```sh
cargo nxrs build --manifest-path tests/nuttx-std/recording/Cargo.toml \
  --profile nrf5340-recording-lab --out target/firmware/recording/nrf5340-dk
```

After installing the fixture firmware on a dedicated lab DK, at the NSH
prompt run one command at a time:

```sh
recording_qualification format-lab
recording_qualification check-lab
```

The explicit `format-lab` command erases only the lab partition, writes one
768-byte batch with a known source gap and metadata, checks the bytes,
closes the descriptor, reopens and checks the same record and remaining
capacity. `check-lab` only opens and verifies the saved record. Reboot or
power-cycle, then repeat `check-lab` without formatting. Every successful run
prints `RECORDING LAB PASS bytes=768 records=1`. Reformatting starts a new
isolated fixture run using its fixed test identity.

The fixture reserves an 8 KiB entry stack and uses no extra workers.
The 768-byte aligned scratch and read buffers exercise page-spanning data
through the normal recorder and HAL, including partial-sector reads through
the BCH cache. One record still uses one 4 KiB erase sector. The 16-slot lab
range is a functional test, not a product capacity or throughput measurement.

## Qualification limits

The nRF5340 application-core build linked successfully with all 134 ABI
witnesses and target math/provider checks passing. The image is 136,036 bytes;
static data and BSS total 7,192 bytes (7,200 bytes including linker padding).
Neither the firmware nor the lab commands have run on physical hardware.

The pinned QSPI driver waits on its completion semaphore without a timeout.
The MX25RXX driver polls write-in-progress after programming, and its sector
erase checks at 50 ms intervals without an expiry. These paths need bounded
timeout/recovery and measured CPU, latency and power-loss behavior before
continuous product recording is qualified. General HAL caller buffer
alignment and DMA memory reachability also need qualification on this target.
The firmware link and host record-format tests do not establish physical
durability or DMA behavior.
