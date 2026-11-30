# M9 assistance

The NEO-M9N adapter accepts opaque `MGA1` artifacts through the generic receiver
contract. Network requests, credentials, storage, and cache policy belong to the
caller. The driver owns UBX parsing, daily prediction selection, current time
initialization, and paced UART transfer. It uses the existing GNSS owner and
read path; no additional worker or message queue is created.

## Input profile

`AIDING_FORMAT` identifies the M9 assistance profile. `MAX_AIDING_BYTES` is a
64 KiB admission limit chosen for this implementation, not a bound promised by
the service. The complete allocation must contain consecutive UBX frames with
valid lengths and checksums. All supported message versions are zero.

| UBX message | Payload type | Payload bytes | Products |
| --- | --- | --- | --- |
| MGA-GPS-EPH | `01` | 68 | Live |
| MGA-GPS-ALM | `02` | 36 | Live, predicted |
| MGA-GAL-EPH / ALM | `01` / `02` | 76 / 32 | Live |
| MGA-BDS-EPH / ALM | `01` / `02` | 88 / 40 | Live |
| MGA-QZSS-EPH / ALM | `01` / `02` | 68 / 36 | Live |
| MGA-GLO-EPH / ALM | `01` / `02` | 48 / 36 | Live |
| MGA-GPS-HEALTH | `04` | 40 | Live |
| MGA-GPS-UTC | `05` | 20 | Live |
| MGA-GPS-IONO | `06` | 16 | Live |
| MGA-ANO | `00` | 76 | Predicted, GPS (`gnssId = 0`) |
| MGA-INI-TIME_UTC | `10` | 24 | Both; validated structurally and skipped |

The layouts are specified in [UBX-21022436 R02](https://content.u-blox.com/sites/default/files/u-blox-M9-SPG-4.04_InterfaceDescription_UBX-21022436.pdf),
sections 1.5.3 and 3.13. BeiDou live ephemeris uses the D1/D2 layout for
satellite IDs 1–37. ANO dates must be valid Gregorian dates, with the encoded
year relative to 2000.

Live input requires at least one ephemeris record. The driver does not derive an
absolute ephemeris epoch or expiry from download time, `toe`, `toc`, or the fit
flag. It does not evaluate satellite health, orbital coefficients, other payload
field ranges, or reserved bytes. Structural admission is not proof of usable
satellite coverage or physical acceptance. The caller must obtain appropriate
live data from its source.

Predicted input uses daily resolution. The driver selects only ANO records whose
date equals the current UTC date. This follows the daily, noon-centered records
described in [NEO-M9N integration manual UBX-19014286 R10](https://content.u-blox.com/sites/default/files/NEO-M9N_Integrationmanual_UBX-19014286.pdf),
section 3.9.3.4. A missing applicable day returns `Expired`; the driver does not
substitute a neighboring day. A time interval spanning midnight returns
`InvalidInput`. Both checks run before admission and again before each selected
frame starts, including uncertainty and its possible delivery interval. Date
selection rounds uncertainty outward to milliseconds and includes a further
millisecond for encoding; it uses checked UTC millisecond arithmetic.

This profile rejects duplicate live ephemerides per constellation and satellite,
and duplicate
predictions for a satellite on the selected day. It also rejects duplicate
almanacs per constellation and satellite and duplicate live support records per type. It sends
every admitted selected frame, in input order. Configuration, flash, unsupported message
types/versions, and malformed or truncated input are rejected before any bytes
are written.

## Time and transfer

Every artifact transfer starts with locally generated MGA-INI-TIME_UTC using the
supplied fresh `TimeAid`. A captured initialization message is never replayed.
Before the first successful write, the driver refreshes UTC and widens its
uncertainty for holdover, delivery and encoding. Once any prefix is accepted,
the rest of that frame remains immutable. Orbital frames are slices of the
original moved `Box<[u8]>`; there is no second artifact allocation or frame index.

Each frame has a one-second write budget within the caller's transaction
deadline. This allows the HAL's 30-second artifact budget without demanding that
the time hint already remain fresh for all 30 seconds. The UART transport must
have one owner and the configured baud must describe an unthrottled 8N1 stream.
After a complete frame write, the driver waits until its estimated serialization
finishes, then adds a 20 ms pause. `WaitingUntil` lets the owner wait without
polling write readiness while normal NAV, satellite and TIM-TP reports continue.
Partial or blocked writes return `WritingUntil` with the frame deadline, keeping
UART write readiness enabled and ensuring that timeout also wakes a quiet link.

The [u-blox host guide, “Flow control”](https://support.thingstream.io/hc/en-gb/articles/19691577215004-Developing-Host-software)
recommends aiding acknowledgements and describes small delays as a way to reduce
input loss. The 20 ms value is our policy; it has not been qualified on physical
hardware. This implementation does not change `CFG-NAVSPG-ACKAIDING`, retry, or
claim acceptance from ACKs. The ACK identifies only a message ID and its first
four payload bytes (interface description, section 3.13.1), which cannot prove
that a reply belongs to this transaction. Complete writes therefore return
`Unconfirmed`.

Cancellation or timeout between frames leaves a complete UBX stream. An abort
after a frame prefix returns an I/O error and quarantines the transport, so later
configuration cannot be appended to a truncated frame.

## Evidence

Run the owning host tests from the repository root:

```sh
NXRS_PLATFORM=mock cargo test --locked -p nxrs-ubx-driver --lib
```

The [artifact tests](src/tests/aiding/artifact.rs) exercise current time replacement,
exact historical GPS frame delivery, partial writes and `WouldBlock`, pacing,
all 32 synthetic daily ANO records, invalid suffix rejection, dates, duplicate
handling, timeout/cancellation and continued NAV/satellite/PPS reports. The
[historical fixture provenance](src/tests/fixtures/pyubx2-gps-20210201.provenance.json)
records its source and exact derivation; its license is retained alongside it.
Synthetic ANO contents test the transport and date rules, not orbit predictions.
These host tests do not establish a modern service response contract, NuttX UART
behavior, receiver startup readiness, RF performance, or time-to-first-fix gains.
