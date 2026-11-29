# GNSS assistance capture and inspection

Use this host tool to inspect a UBX assistance file or capture one GPS Live Orbits
response from an already provisioned AssistNow device. It uses Python 3.10 or later
and only the standard library. It does not inject data into a receiver.

The tool makes response size, record coverage and provenance reviewable before
firmware transfer limits are chosen. It adds no embedded code, buffer, task,
logging or dependency. The generic aiding design and delivery work remain tracked
in [issue #491](https://github.com/yongkyuns/nxrs/issues/491).

## Inspect a saved response

From the repository root:

```sh
python3 tools/gnss-aiding/assistnow.py inspect \
  tools/gnss-aiding/fixtures/pyubx2-assistnow-20210201.ubx \
  --max-bytes 16384
```

The JSON inventory reports the byte count and SHA-256, each frame's offset and
length, class/ID and payload prefix, decoded GPS ephemeris and initial UTC fields,
unique satellite IDs, duplicate IDs and structural profile issues. Scanning starts
at byte zero and checks every frame length and checksum without resynchronizing
past damaged bytes.

The committed historical fixture has 8,072 bytes, 153 valid UBX frames and ten GPS
ephemeris records. It also contains other assistance types, so the inventory
succeeds but its `gps_live_profile.matches` is false. Its provenance and license
are beside the fixture. It is not a documented capture of the current restricted
Live Orbits query, and its 2021 time record is not current assistance.

To require the narrow structural profile:

```sh
python3 tools/gnss-aiding/assistnow.py inspect response.ubx \
  --max-bytes 16384 --require-gps-live
```

The profile requires one initial MGA-INI-TIME_UTC record first, followed by GPS
ephemeris records with no repeated satellite ID. Only the documented version-zero
24-byte time and 68-byte ephemeris payloads are recognized. Unknown records,
versions and lengths remain visible in the inventory and fail this profile.
This is an NXRS inspection policy, not a service guarantee about duplicate records.

A matching profile establishes structure only. It requires satellite IDs in
1..32 but does not validate calendar fields, other numeric ranges, reserved bits
or physical orbital values. The fit interval is a raw flag, not a duration in
hours. Satellite coverage is an inventory of records, not usable satellites.

The report leaves `orbit_validity` as `unknown`; it does not establish a GPS week,
orbital epoch, expiry, service completeness, receiver acceptance or useful
navigation. `toe`
and `toc` are reported in seconds within a GPS week. The raw time and uncertainty
fields in the initial time record remain source claims, separate from host
capture timestamps.

## Capture one provisioned response

Supply the JSON response from existing device provisioning. It must contain
`chipcode`, the documented HTTPS `serviceUrl`, and an `allowedData` list
containing `ulorb_l1`. Keep that credential file outside the repository.

Choose a new output directory whose parent already exists:

```sh
python3 tools/gnss-aiding/assistnow.py capture \
  --credentials /path/to/provisioned-device.json \
  --output /path/to/new-capture \
  --max-bytes 16384 --timeout 20
```

The command performs one authenticated request for `gnss=gps&data=ulorb_l1`.
It uses normal HTTPS certificate verification and refuses redirects. It does not
provision a device or retry a failed request. Running it consumes the provisioned
service's normal request allowance; Live Orbits requires the corresponding
entitlement.

The output directory contains the unchanged body in `response.ubx` and its JSON
manifest in `capture.json`.
The manifest records the credential-free endpoint and parameters, host UTC
observations before and after the request, monotonic elapsed time, selected
HTTP metadata, byte count, SHA-256 and inspection result. Host clock accuracy is
unknown. An HTTP date or the capture time does not become the orbital epoch.
The chipcode and authenticated query URL are omitted from reports and errors.

`--max-bytes` is a required operator limit. It is enforced before and during
reads and is not a firmware allocation or a claimed service maximum. The
16,384-byte examples are an inspection allowance. The service specification's
nominal GPS total is 2,464 bytes, but its counts and sizes can vary; use actual
captures and target memory evidence to choose a future embedded limit.

The timeout bounds individual blocking socket operations, not the entire
request's wall-clock duration. The command requires an HTTP 200 response with
`application/octet-stream` and identity content encoding. It checks
Content-Length when supplied. HTTP errors, oversize data and detected transport
truncation fail without a successful capture. A complete binary HTTP response
whose UBX inspection or structural profile fails is retained with that failure
in the manifest, and the command returns nonzero. This preserves unexpected
service evidence without silently filtering it. An existing output directory is
rejected before the request.

UBX framing cannot reveal that an otherwise complete sequence was shortened
between frames. A declared HTTP length catches that transport mismatch; absent
an independently expected length or coverage contract, completeness remains
unknown. Ten or 32 satellite records alone do not prove completeness.

## Offline tests

```sh
python3 -m unittest discover -s tools/gnss-aiding -p 'test_*.py' -v
```

The tests use the unchanged historical fixture, exact-byte subsets and controlled
HTTP responses. They do not contact AssistNow or need credentials. The Portable
services workflow runs them with the architecture checks.

## References and next delivery step

- [AssistNow API 1.0.4](https://assistnowapi.services.u-blox.com/): request and binary response.
- [Provisioning guide](https://support.thingstream.io/hc/en-gb/articles/20837860069788-AssistNow-Getting-Started-Guide): credential JSON and service entitlement.
- [Service specifications](https://support.thingstream.io/hc/en-gb/articles/19691890148892-AssistNow-service-specifications): nominal sizes and their limits.
- [M9 SPG 4.04 interface, UBX-21022436 R02](https://content.u-blox.com/sites/default/files/u-blox-M9-SPG-4.04_InterfaceDescription_UBX-21022436.pdf), sections 3.13.8.1 and 3.13.9.3: decoded message layouts.

The next input is an original current GPS Live Orbits capture with its manifest.
Use its actual records and provenance to finish the bounded artifact contract.
Assistance download and cache policy stays above the GNSS HAL; receiver framing
and flow control stay in the driver, using the existing GNSS owner. A later hardware run must establish
receiver acceptance, pacing and acquisition benefit.
