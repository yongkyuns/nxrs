# CoreS3 GNSS cold starts

This manual fixture measures time from a NEO-M9N GNSS-only cold reset to the
first valid 3D fix. It runs unaided, aided, aided, unaided twice by default
under the same antenna and firmware. Aided runs supply host UTC and preloaded
live ephemeris and almanac to the normal NXRS UBX driver. The fixture checks the
receiver's ACK for every supplied record and reports any 95-second timeout.
Keep the antenna and surrounding conditions fixed across the run.

## Prepare and run

From the repository root, use the
[normal ESP32-S3 toolchain](../../../docs/build-system.md), Python with pyserial,
and a CoreS3 fitted with the M135 receiver. Download fresh
[BKG broadcast RINEX](https://igs.bkg.bund.de/root_ftp/NTRIP/BRDC/),
the [current USCG GPS YUMA almanac](https://navcen.uscg.gov/gps-nanus-almanacs-opsadvisories-sof),
and the [current Galileo GSC XML almanac](https://www.gsc-europa.eu/gsc-products/almanac).
Decompress `brdc_last.rnx.Z` before running the preparation command. The
converter uses healthy GPS LNAV and Galileo I/NAV records by default and prints
the payload hash and record counts. Add `--all-constellations` to the
`prepare.py` command for a second payload that also includes fresh GLONASS-M/K
FDMA, BeiDou D1/D2 (IDs 1–37) and QZSS L1 C/A LNAV (IDs 1–5) ephemerides.
The expanded option requires records for all five constellations and uses the
same GPS/Galileo almanacs and host UTC seed as the default. For a matched
comparison, prepare both payloads from the same broadcast snapshot.

The converter's source fields and wire layouts follow
[RINEX 3.05 tables A10, A12 and A14](https://files.igs.org/pub/data/format/rinex305.pdf)
and the [M9 MGA interface description, section 3.13](https://content.u-blox.com/sites/default/files/u-blox-M9-SPG-4.04_InterfaceDescription_UBX-21022436.pdf).

```sh
fixture=tests/gnss-aiding-integration/ttff
out="$PWD/target/gnss-ttff"
mkdir -p "$out"
python3 "$fixture/prepare.py" brdc.rnx gps.alm galileo.xml "$out/live.ubx"
NXRS_TTFF_PAYLOAD="$out/live.ubx" cargo nxrs build \
  --manifest-path "$fixture/Cargo.toml" --profile m5stack-cores3-stamp-catm \
  --target-c-source hal/gnss/src/platform/nuttx/ffi/serial.c --out "$out/firmware"
```

Use a dedicated lab board running the ordinary flat NuttX layout with secure
boot and flash encryption disabled. Verify a backup of the original firmware
region before temporarily flashing `$out/firmware/nuttx/nuttx.bin` at offset 0.
Use the board's NSH USB console. The host clock supplies the UTC reference, so
verify that it is synchronized before running the test.

```sh
python3 "$fixture/run.py" --port /dev/cu.usbmodem101 --blocks 2 > "$out/results.json"
```

Keep the payload receipt, firmware build provenance and trial JSON together.
A timeout is recorded as a censored sample. A missing cold-start observation,
negative or missing acknowledgment, or UART error fails the run. The fixture
restores receiver configuration in RAM and the original UART attributes on exit.
After the test, restore and verify the flashed backup, then check that the
original firmware boots.

## November 30, 2026 witness

The original fixture at `04fc6e16` used 32 GPS and 27 Galileo ephemerides,
32 GPS and 28 Galileo almanacs, and a fresh UTC seed. The M9 acknowledged all
120 messages in each of four aided runs.

| Condition | Valid 3D fixes | Median | Individual times (s) |
| --- | ---: | ---: | --- |
| Unaided | 4/4 | 47.4 s | 34.731, 47.551, 47.232, 63.067 |
| Aided | 4/4 | 10.4 s | 8.065, 8.558, 12.227, 12.148 |

The test isolates receiver acquisition and UART delivery. Separate runs are
needed to measure the effect of individual aid types and network acquisition
time. The [integration report](../RESULTS.md) tracks the other product checks.
