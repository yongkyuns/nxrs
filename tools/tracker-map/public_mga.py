#!/usr/bin/env python3
"""Prepare live M9 MGA records from public broadcast products."""
import argparse
from collections import Counter
from datetime import datetime, timezone
from functools import partial
from hashlib import sha256
from itertools import zip_longest
import json
import math
from pathlib import Path
import re
import struct
import xml.etree.ElementTree as ET

GPS_EPOCH = datetime(1980, 1, 6, tzinfo=timezone.utc).timestamp()
BEIDOU_EPOCH = datetime(2006, 1, 1, tzinfo=timezone.utc).timestamp()
WEEK = 604800
LEAP_SECONDS = 18
MAX_EPHEMERIS_AGE = 5400
URA = [2.4, 3.4, 4.85, 6.85, 9.65, 13.65, 24]
NOMINAL_URA = (2, 2.8, 4, 5.7, 8, 11.3, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096)

def fields(line, offset, count):
    columns = [line[offset+i*19:offset+(i+1)*19].strip() for i in range(count)]
    return [float(column.replace("D", "e")) if column else None for column in columns]

def wrap_frame(mid, p):
    wire = struct.pack("<BBH", 0x13, mid, len(p)) + p
    a = b = 0
    for byte in wire:
        a = (a + byte) & 255
        b = (b + a) & 255
    return b"\xb5\x62" + wire + bytes((a, b))

def put(p, fmt, offset, value, exponent=0, semicircles=False, tolerance=0.02):
    scaled = math.ldexp(value / math.pi if semicircles else value, -exponent)
    integer = round(scaled)
    if abs(scaled - integer) > tolerance:
        raise ValueError(f"Off-grid {offset}: {scaled}")
    struct.pack_into("<" + fmt, p, offset, integer)

def galileo(prn, toc, clock, rows):
    [iod, crs, dn, m0], [cuc, e, cus, sqrt_a], [toe, cic, om0, cis], \
        [i0, crc, om, omdot], [idot, source, week, _], [sisa, health, _, bgd] = rows
    if not int(source) & 512 or not int(source) & 5 or int(health) & 455 or not 0 <= sisa <= 6:
        return None
    if sisa < 0.5:
        sisa_idx = round(sisa / .01)
    elif sisa < 1:
        sisa_idx = 50 + round((sisa - .5) / .02)
    elif sisa < 2:
        sisa_idx = 75 + round((sisa - 1) / .04)
    else:
        sisa_idx = 100 + round((sisa - 2) / .16)
    p = bytearray(76)
    p[0], p[2], p[61] = 1, prn, sisa_idx
    for fmt, offset, value, scale, semi in [
        ('H',4,iod,0,False), ('h',6,dn,-43,True), ('i',8,m0,-31,True),
        ('I',12,e,-33,False), ('I',16,sqrt_a,-19,False), ('i',20,om0,-31,True),
        ('i',24,i0,-31,True), ('i',28,om,-31,True), ('i',32,omdot,-43,True),
        ('h',36,idot,-43,True), ('h',38,cuc,-29,False), ('h',40,cus,-29,False),
        ('h',42,crc,-5,False), ('h',44,crs,-5,False), ('h',46,cic,-29,False),
        ('h',48,cis,-29,False), ('H',50,toe/60,0,False), ('i',52,clock[0],-34,False),
        ('i',56,clock[1],-46,False), ('b',60,clock[2],-59,False),
        ('H',62,toc/60,0,False), ('h',64,bgd,-32,False),
    ]:
        put(p, fmt, offset, value, scale, semi)
    return wrap_frame(2,p)

def gps_alm(data, now):
    for block in re.split(r'^\*+ Week.*$', data, flags=re.M):
        values = re.findall(r":\s*(\S+)", block)
        if not values:
            continue
        sv, health, e, toa, inc, omdot, sqrt_a, om0, om, m0, af0, af1, week = map(float, values)
        age = ((now % (WEEK * 1024)) - week * WEEK - toa) % (WEEK * 1024)
        if age > WEEK * 512:
            age -= WEEK * 1024
        if abs(age) >= 7 * 86400:
            raise ValueError("GPS almanac is outside its freshness window")
        if health != 0:
            continue
        p = bytearray(36)
        p[0], p[2], p[6] = 2, int(sv), int(week) % 256
        for fmt, offset, value, scale, semi in [
            ('H',4,e,-21,False), ('B',7,toa,12,False), ('h',8,inc-math.pi*.3,-19,True),
            ('h',10,omdot,-38,True), ('I',12,sqrt_a,-11,False), ('i',16,om0,-23,True),
            ('i',20,om,-23,True), ('i',24,m0,-23,True), ('h',28,af0,-20,False),
            ('h',30,af1,-38,False)
        ]:
            put(p,fmt,offset,value,scale,semi)
        yield wrap_frame(0,p)

def gal_alm(data, now):
    root = ET.fromstring(data)
    issued = datetime.fromisoformat(root.findtext(".//issueDate", "").strip().replace("Z", "+00:00"))
    if issued.utcoffset() is None:
        raise ValueError("Galileo almanac is missing its time zone")
    age = now - issued.timestamp()
    if not 0 <= age <= 7 * 86400:
        raise ValueError("Galileo almanac is outside its freshness window")
    for sv in root.findall(".//svAlmanac"):
        a = sv.find("almanac")
        status = sv.find("svINavSignalStatus")
        if int(status.findtext("statusE1B")) or int(status.findtext("statusE5b")):
            continue
        p = bytearray(32)
        p[0], p[2] = 2, int(sv.findtext("SVID"))
        p[4], p[5] = int(a.findtext("iod")), int(a.findtext("wna"))
        for fmt, offset, field, scale in [
            ("H",6,"t0a",0), ("h",8,"aSqRoot",-9), ("H",10,"ecc",-16),
            ("h",12,"deltai",-14), ("h",14,"omega0",-15), ("h",16,"omegaDot",-33),
            ("h",18,"w",-15), ("h",20,"m0",-15), ("h",22,"af0",-19), ("h",24,"af1",-38),
        ]:
            value = float(a.findtext(field))
            put(p,fmt,offset,value/600 if field=="t0a" else value,scale)
        yield wrap_frame(2,p)

def lnav_ephemeris(prn, toc, clock, rows, *, qzss=False):
    af0, af1, af2 = clock
    [iode, crs, dn, m0], [cuc, e, cus, sqrt_a], [toe, cic, omega0, cis], \
        [i0, crc, omega, omega_dot], [idot, _codes, _week, _l2], [accuracy, health, tgd, iodc] = rows
    if None in (accuracy, health, tgd, iodc) or not 0 <= iodc <= 1023 or int(iodc) & 255 != iode:
        return None
    if qzss:
        # IS-QZSS-PNT 4.1.2.3: L1 health and L1 C/A health are the two MSBs.
        # For L1 C/A broadcasts the L1C/B bit can be set.
        if not 0 <= health <= 63 or int(health) & 0x30:
            return None
        ura = nominal_ura(accuracy)
    else:
        if health != 0 or not 0 < accuracy <= URA[-1]:
            return None
        ura = next(i for i, upper in enumerate(URA) if accuracy <= upper)
    if ura is None:
        return None
    p = bytearray(68)
    p[0], p[2] = 1, prn
    p[5], p[6] = ura, int(health)
    def put(offset, kind, value, exponent=0, semicircles=False):
        scaled = math.ldexp(value / math.pi if semicircles else value, -exponent)
        exact = round(scaled)
        if abs(exact - scaled) > 0.01:
            raise ValueError(f"Unexpected LNAV quantization at byte {offset}")
        struct.pack_into("<"+kind, p, offset, exact)
    if not ((6400 < sqrt_a < 6600 if qzss else 5050 < sqrt_a < 5250)
            and 0 < e < .1 and 0 <= toe < WEEK and 0 <= toc < WEEK):
        raise ValueError("invalid LNAV ephemeris")
    put(7, "b", tgd, -31)
    put(8, "H", iodc)
    put(10, "H", toc, 4)
    put(13, "b", af2, -55)
    put(14, "h", af1, -43)
    put(16, "i", af0, -31)
    put(20, "h", crs, -5)
    put(22, "h", dn, -43, True)
    put(24, "i", m0, -31, True)
    put(28, "h", cuc, -29)
    put(30, "h", cus, -29)
    put(32, "I", e, -33)
    put(36, "I", sqrt_a, -19)
    put(40, "H", toe, 4)
    put(42, "h", cic, -29)
    put(44, "i", omega0, -31, True)
    put(48, "h", cis, -29)
    put(50, "h", crc, -5)
    put(52, "i", i0, -31, True)
    put(56, "i", omega, -31, True)
    put(60, "i", omega_dot, -43, True)
    put(64, "h", idot, -43, True)
    return wrap_frame(5 if qzss else 0, p)


def nominal_ura(accuracy):
    # RINEX 3.05 A12/A14 report rounded nominal metres rather than the index.
    return next((i for i, nominal in enumerate(NOMINAL_URA)
                 if abs(accuracy - nominal) < 0.05), None)


def beidou_ephemeris(prn, toc, clock, rows):
    [aode, crs, dn, m0], [cuc, e, cus, sqrt_a], [toe, cic, om0, cis], \
        [i0, crc, om, omdot], [idot, _, _week, _], [accuracy, health, tgd1, _], \
        [_, aodc, _, _] = rows
    if health != 0 or None in (accuracy, aode, aodc, tgd1):
        return None
    ura = nominal_ura(accuracy)
    if ura is None or not 0 <= aode <= 31 or not 0 <= aodc <= 31:
        return None
    p = bytearray(88)
    p[0], p[2], p[5], p[22], p[23] = 1, prn, int(aodc), ura, int(aode)
    put(p, 'h', 20, tgd1 / 1e-10)
    for fmt, offset, value, scale, semi in [
        ('h',6,clock[2],-66,False), ('i',8,clock[1],-50,False),
        ('i',12,clock[0],-33,False), ('I',16,toc,3,False), ('I',24,toe,3,False),
        ('I',28,sqrt_a,-19,False), ('I',32,e,-33,False), ('i',36,om,-31,True),
        ('h',40,dn,-43,True), ('h',42,idot,-43,True), ('i',44,m0,-31,True),
        ('i',48,om0,-31,True), ('i',52,omdot,-43,True), ('i',56,i0,-31,True),
        ('i',60,cuc,-31,False), ('i',64,cus,-31,False), ('i',68,crc,-6,False),
        ('i',72,crs,-6,False), ('i',76,cic,-31,False), ('i',80,cis,-31,False),
    ]:
        put(p, fmt, offset, value, scale, semi)
    return wrap_frame(3, p)


def glonass_ephemeris(prn, utc_seconds, clock, rows):
    x, y, z, [status, delta_tau, accuracy, health_flags] = rows
    if None in (status, delta_tau, accuracy, health_flags, y[3], z[3]):
        return None
    model = (int(status) >> 7) & 3
    flags = int(health_flags)
    # RINEX 3.05 A10 gives the MSB of Bn, plus optional string 3 and almanac health.
    if (x[3] != 0 or flags & 4 or (flags & 3) == 2
            or model != 1 or not -7 <= y[3] <= 6 or not 0 <= accuracy < 15
            or abs(delta_tau) >= 1e-7 or not 0 <= z[3] <= 31 or utc_seconds % 900):
        return None
    p = bytearray(48)
    p[0], p[2], p[4], p[6], p[38] = 1, prn, int(accuracy), model, int(z[3])
    # GLONASS broadcasts tb in 15-minute slots in UTC(SU)+3h. RINEX epochs are UTC.
    p[35] = int((utc_seconds + 3 * 3600) % 86400 // 900)
    put(p, 'b', 7, y[3])
    for axis, (position, velocity, acceleration, _) in enumerate((x, y, z)):
        put(p, 'i', 8 + 4 * axis, position, -11)
        put(p, 'i', 20 + 4 * axis, velocity, -20)
        put(p, 'b', 32 + axis, acceleration, -30)
    put(p, 'h', 36, clock[1], -40)
    put(p, 'b', 39, delta_tau, -30)
    put(p, 'i', 40, -clock[0], -30)  # RINEX stores -TauN.
    return wrap_frame(6, p)


def gps_fit_covers(now, week, toe, transmitted, fit_hours):
    # IS-GPS-200N §20.3.4.5 places the nominal midpoint on the hour.
    # A newly uploaded set can encode a Toe slightly before that midpoint.
    midpoint = week * WEEK + math.ceil(toe / 3600) * 3600
    # BKG leaves the fit blank. Limit live aiding to the nominal four-hour
    # interval represented by our MGA-GPS-EPH fit flag.
    fit_hours = fit_hours or 4
    if not math.isfinite(fit_hours) or fit_hours < 0:
        return False
    if abs(now - midpoint) > min(fit_hours, 4) * 1800:
        return False
    # BKG and RINEX use different sentinels for an unknown transmission time.
    if transmitted in (None, 999_900_000, 999_999_999.999):
        return True
    # RINEX expresses transmission time relative to the Toe week, including
    # negative seconds for a transmission in the previous week.
    return -WEEK <= transmitted < 2 * WEEK and week * WEEK + transmitted <= now


def latest_ephemerides(lines, gnss, now, encode):
    row_count, max_sv = {"G": (6, 32), "E": (6, 36), "J": (6, 5),
                         "C": (7, 37), "R": (4, 32)}[gnss]
    epoch = BEIDOU_EPOCH if gnss == "C" else GPS_EPOCH
    best = {}
    for index, line in enumerate(lines):
        if not re.match(rf"^{gnss}\d{{2}} \d{{4}}", line):
            continue
        sv = int(line[1:3])
        if not 1 <= sv <= max_sv:
            continue
        values = [int(x) for x in line[4:23].split()]
        timestamp = datetime(*values, tzinfo=timezone.utc).timestamp() - epoch
        rows = [fields(row, 4, 4) for row in lines[index + 1:index + 1 + row_count]]
        if gnss == "R":
            toc = timestamp % 86400
            age = now - (timestamp + LEAP_SECONDS)
            max_age = 1800
        else:
            clock_week, toc = divmod(timestamp, WEEK)
            toe, week = rows[2][0], rows[4][2]
            if toe is None or week is None or not 0 <= toe < WEEK:
                continue
            if gnss in ("G", "J") and (clock_week != week or abs(toc - toe) > 16):
                continue
            # BDT runs 14 seconds behind GPS and uses its own week origin.
            bdt_offset = BEIDOU_EPOCH - GPS_EPOCH + 14 if gnss == "C" else 0
            age = now - (week * WEEK + toe + bdt_offset)
            max_age = 3600 if gnss == "J" else MAX_EPHEMERIS_AGE
        if gnss == "G":
            transmitted, fit_hours = fields(lines[index + 7], 4, 2)
            if not gps_fit_covers(now, week, toe, transmitted, fit_hours):
                continue
        elif not -120 <= age <= max_age:
            continue
        if sv in best and best[sv][0] <= age:
            continue
        frame = encode(sv, toc, fields(line, 23, 3), rows)
        if frame is not None:
            best[sv] = (age, frame)
    return [entry[1] for entry in best.values()]


def assemble(lines, yuma, galileo_xml, captured_at, *, all_constellations):
    """Assemble the current public payload and its source timestamp."""
    now = captured_at + LEAP_SECONDS - GPS_EPOCH
    if len(lines) < 4 or not lines[0].startswith("     3.05") or "BCEP08BKG0" not in lines[3]:
        raise ValueError("expected BKG BCEP08BKG0 RINEX 3.05")
    source = re.search(r"(\d{8}) (\d{6}) UTC", lines[1])
    if source is None:
        raise ValueError("missing BKG snapshot time")
    source_date = datetime.strptime("".join(source.groups()), "%Y%m%d%H%M%S").replace(tzinfo=timezone.utc)
    if not 0 <= captured_at - source_date.timestamp() <= 1800:
        raise ValueError("download current BKG ephemerides before assembling the payload")
    gps = latest_ephemerides(lines, "G", now, lnav_ephemeris)
    gal = latest_ephemerides(lines, "E", now, galileo)
    gps_almanac = list(gps_alm(yuma, now))
    gal_almanac = list(gal_alm(galileo_xml, captured_at))
    if min(len(gps), len(gal), len(gps_almanac), len(gal_almanac)) < 8:
        raise ValueError("insufficient healthy GPS/Galileo records")
    groups = [gps, gal, gps_almanac, gal_almanac]
    if all_constellations:
        groups.extend([
            latest_ephemerides(lines, "C", now, beidou_ephemeris),
            latest_ephemerides(lines, "R", now, glonass_ephemeris),
            latest_ephemerides(lines, "J", now, partial(lnav_ephemeris, qzss=True)),
        ])
        if not all(groups[4:]):
            raise ValueError("expanded payload requires fresh BeiDou, GLONASS and QZSS records")
    frames = [f for group in zip_longest(*groups) for f in group if f]
    payload = b"".join(frames)
    counts = Counter(f"{frame[3]}/{frame[6]}" for frame in frames)
    return payload, source_date, counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rinex", type=Path, help="BKG BCEP08BKG0 uncompressed RINEX 3.05")
    parser.add_argument("gps_almanac", type=Path, help="USCG current YUMA almanac")
    parser.add_argument("galileo_almanac", type=Path, help="current Galileo GSC almanac XML")
    parser.add_argument("output", type=Path, help="MGA payload output file")
    parser.add_argument("--all-constellations", action="store_true",
                        help="include compatible BeiDou, GLONASS and QZSS ephemerides")
    args = parser.parse_args()
    try:
        payload, source_date, counts = assemble(
            args.rinex.read_text().splitlines(), args.gps_almanac.read_text(),
            args.galileo_almanac.read_bytes(), datetime.now(timezone.utc).timestamp(),
            all_constellations=args.all_constellations,
        )
    except ValueError as error:
        raise SystemExit(str(error)) from None
    args.output.write_bytes(payload)
    print(json.dumps({"source_time": source_date.isoformat(), "frame_counts": counts,
                      "payload_sha256": sha256(payload).hexdigest(), "bytes": len(payload)}))


if __name__ == "__main__":
    main()
