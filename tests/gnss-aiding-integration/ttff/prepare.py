#!/usr/bin/env python3
"""Prepare GPS and Galileo live MGA records from public broadcast products."""
import argparse
from collections import Counter
from datetime import datetime, timezone
from hashlib import sha256
from itertools import zip_longest
import json
import math
from pathlib import Path
import re
import struct
import xml.etree.ElementTree as ET

GPS_EPOCH = datetime(1980, 1, 6, tzinfo=timezone.utc).timestamp()
WEEK = 604800
LEAP_SECONDS = 18
MAX_EPHEMERIS_AGE = 5400
URA = [2.4, 3.4, 4.85, 6.85, 9.65, 13.65, 24]

def fields(line, offset, count):
    return [float(line[offset+i*19:offset+(i+1)*19].replace("D", "e")) for i in range(count)]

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

def gps_alm(path, now):
    data = path.read_text()
    for block in re.split(r'^\*+ Week.*$', data, flags=re.M):
        values = re.findall(r":\s*(\S+)", block)
        if not values:
            continue
        sv, health, e, toa, inc, omdot, sqrt_a, om0, om, m0, af0, af1, week = map(float, values)
        age = ((now % (WEEK * 1024)) - week * WEEK - toa) % (WEEK * 1024)
        if age > WEEK * 512:
            age -= WEEK * 1024
        assert abs(age) < 7 * 86400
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

def gal_alm(path):
    root = ET.parse(path)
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

def gps_ephemeris(prn, toc, clock, rows):
    af0, af1, af2 = clock
    [iode, crs, dn, m0], [cuc, e, cus, sqrt_a], [toe, cic, omega0, cis], \
        [i0, crc, omega, omega_dot], [idot, _codes, _week, _l2], [accuracy, health, tgd, iodc] = rows
    if health != 0 or not 0 < accuracy <= URA[-1] or not 0 <= iodc <= 1023 or int(iodc) & 255 != iode:
        return None
    p = bytearray(68)
    p[0], p[2] = 1, prn
    p[5] = next(i for i, upper in enumerate(URA) if accuracy <= upper)
    def put(offset, kind, value, exponent=0, semicircles=False):
        scaled = math.ldexp(value / math.pi if semicircles else value, -exponent)
        exact = round(scaled)
        if abs(exact - scaled) > 0.01:
            raise ValueError(f"Unexpected GPS quantization at byte {offset}")
        struct.pack_into("<"+kind, p, offset, exact)
    assert 5050 < sqrt_a < 5250 and 0 < e < .1 and 0 <= toe < WEEK and 0 <= toc < WEEK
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
    return wrap_frame(0, p)


def latest_ephemerides(lines, gnss, now, encode):
    best = {}
    for index, line in enumerate(lines):
        if not re.match(rf"^{gnss}\d{{2}} \d{{4}}", line):
            continue
        sv = int(line[1:3])
        if not 1 <= sv <= (32 if gnss == "G" else 36):
            continue
        values = [int(x) for x in line[4:23].split()]
        timestamp = datetime(*values, tzinfo=timezone.utc).timestamp() - GPS_EPOCH
        clock_week, toc = divmod(timestamp, WEEK)
        rows = [fields(row, 4, 4) for row in lines[index + 1:index + 7]]
        toe, week = rows[2][0], int(rows[4][2])
        age = now - (week * WEEK + toe)
        if not -120 <= age <= MAX_EPHEMERIS_AGE:
            continue
        if gnss == "G" and (clock_week != week or abs(toc - toe) > 16):
            continue
        if sv in best and best[sv][0] <= age:
            continue
        frame = encode(sv, toc, fields(line, 23, 3), rows)
        if frame is not None:
            best[sv] = (age, frame)
    return [entry[1] for entry in best.values()]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rinex", type=Path, help="BKG BCEP08BKG0 uncompressed RINEX 3.05")
    parser.add_argument("gps_almanac", type=Path, help="USCG current YUMA almanac")
    parser.add_argument("galileo_almanac", type=Path, help="current Galileo GSC almanac XML")
    parser.add_argument("output", type=Path, help="MGA payload output file")
    args = parser.parse_args()
    captured_at = datetime.now(timezone.utc).timestamp()
    now = captured_at + LEAP_SECONDS - GPS_EPOCH
    lines = args.rinex.read_text().splitlines()
    if not lines[0].startswith("     3.05") or "BCEP08BKG0" not in lines[3]:
        raise SystemExit("expected BKG BCEP08BKG0 RINEX 3.05")
    source = re.search(r"(\d{8}) (\d{6}) UTC", lines[1])
    source_date = datetime.strptime("".join(source.groups()), "%Y%m%d%H%M%S").replace(tzinfo=timezone.utc)
    if not 0 <= captured_at - source_date.timestamp() <= 1800:
        raise SystemExit("download current BKG ephemerides before assembling the payload")
    gps = latest_ephemerides(lines, "G", now, gps_ephemeris)
    gal = latest_ephemerides(lines, "E", now, galileo)
    gps_almanac = list(gps_alm(args.gps_almanac, now))
    gal_almanac = list(gal_alm(args.galileo_almanac))
    if min(len(gps), len(gal), len(gps_almanac), len(gal_almanac)) < 8:
        raise SystemExit("insufficient healthy GPS/Galileo records for the comparison")
    frames = [f for group in zip_longest(gps, gal, gps_almanac, gal_almanac) for f in group if f]
    payload = b"".join(frames)
    args.output.write_bytes(payload)
    counts = Counter(f"{frame[3]}/{frame[6]}" for frame in frames)
    print(json.dumps({"source_time": source_date.isoformat(), "frame_counts": counts,
                      "payload_sha256": sha256(payload).hexdigest(), "bytes": len(payload)}))


if __name__ == "__main__":
    main()
