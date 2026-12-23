#!/usr/bin/env python3
"""Package the full recorded tracker firmware with offline tiles rendered from OSM geometry."""
import argparse
import gzip
import hashlib
import io
import json
import math
from pathlib import Path
import struct
import subprocess
import sys
import tarfile

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/tracker-map'))
from tracker_tile_packet import MAGIC, REQUEST, SIDE, pack

ZOOM = 16
WORLD = 1 << ZOOM
PALETTE = (0xE8EAE0, 0xB2CE99, 0x9EC8D9, 0xB1AAA0, 0xFFFFF5, 0xFFCB80, 0xB8A795)
HEADER = struct.Struct('<8sHH7IQQQ')
GNSS = struct.Struct('<I3d9f')
SYMBOLS = {'tracker_pixels', 'tracker_colors', 'tracker_frame_sequence', 'tracker_model_error',
           'tracker_touch_input', 'tracker_touch_reads', 'tracker_panel_center', 'tracker_center_colors'}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def project(lat, lon):
    return (lon + 180) / 360 * WORLD, (1 - math.asinh(math.tan(math.radians(lat))) / math.pi) * WORLD / 2


def tile_keys(recording):
    magic, version, header_bytes, _, _, count, _, _, gnss_size, _, _, _, offset = HEADER.unpack_from(recording)
    if (magic, version, header_bytes, gnss_size) != (b'NXRSPL01', 1, HEADER.size, GNSS.size):
        raise ValueError('unexpected playback header')
    if not count or offset + count * GNSS.size != len(recording):
        raise ValueError('missing GNSS records')
    visible = set()
    for at in range(offset, len(recording), GNSS.size):
        _, lat, lon, *_ = GNSS.unpack_from(recording, at)
        x, y = project(lat, lon)
        col, row = math.floor(x), math.floor(y)
        dx, dy = (-1 if x - col < 0.5 else 1), (-1 if y - row < 0.5 else 1)
        visible.update(((col, row), (col + dx, row), (col, row + dy), (col + dx, row + dy)))
    # Cover the complete rectangle, including different visible neighbors at a rounding boundary.
    cols, rows = zip(*visible)
    return [(x, y) for y in range(min(rows), max(rows) + 1) for x in range(min(cols), max(cols) + 1)]


def geometry(source):
    # Retain only OSM IDs, map feature categories and geometry. The bundled
    # filtered extract can be used directly to regenerate the same map.
    ways = []
    for item in source['elements']:
        tags = item.get('tags', {})
        points = item.get('geometry')
        if item.get('type') != 'way' or not points or len(points) < 2:
            continue
        feature = next((key for key in ('highway', 'waterway', 'natural', 'leisure', 'landuse') if key in tags), None)
        if feature:
            ways.append({'type': 'way', 'id': item['id'], 'tags': {feature: tags[feature]}, 'geometry': points})
    return {'osm3s': source['osm3s'], 'elements': sorted(ways, key=lambda item: item['id'])}


def features(source):
    result = []
    for item in source['elements']:
        tags = item['tags']
        points = [(x * SIDE, y * SIDE) for x, y in (project(p['lat'], p['lon']) for p in item['geometry'])]
        xs, ys = zip(*points)
        result.append((tags, points, (min(xs), min(ys), max(xs), max(ys))))
    return result


def raster_tile(x, y, ways):
    raster = Image.new('P', (SIDE, SIDE), 0)
    draw = ImageDraw.Draw(raster)
    left, top = x * SIDE, y * SIDE
    local = [(tags, [(round(px - left), round(py - top)) for px, py in points])
             for tags, points, (x0, y0, x1, y1) in ways
             if x0 <= left + SIDE + 6 and x1 >= left - 6 and y0 <= top + SIDE + 6 and y1 >= top - 6]
    for tags, points in local:
        closed = len(points) > 3 and points[0] == points[-1]
        if closed and ('leisure' in tags or 'landuse' in tags):
            draw.polygon(points, fill=1)
    for tags, points in local:
        if tags.get('natural') == 'water' and len(points) > 3 and points[0] == points[-1]:
            draw.polygon(points, fill=2)
        elif 'waterway' in tags:
            draw.line(points, fill=2, width=2)
    roads = []
    for tags, points in local:
        road = tags.get('highway')
        if road in ('proposed', 'construction', None):
            continue
        major = road in ('motorway', 'trunk', 'primary', 'secondary', 'tertiary') or road.endswith('_link')
        path = road in ('footway', 'cycleway', 'path', 'steps', 'pedestrian', 'track')
        if path:
            draw.line(points, fill=6, width=1)
        else:
            roads.append((major, points))
    # Draw casing before the road centers to keep intersections connected.
    for major, points in roads:
        draw.line(points, fill=3, width=5 if major else 3, joint='curve')
    for major, points in sorted(roads, key=lambda item: item[0]):
        draw.line(points, fill=5 if major else 4, width=3 if major else 1, joint='curve')
    colors = iter(raster.tobytes())
    rgb565 = [(value >> 8 & 0xF800) | (value >> 5 & 0x07E0) | (value >> 3 & 0x001F) for value in PALETTE]
    raw = struct.pack('>16H', *rgb565, *([0] * (16 - len(rgb565)))) + bytes(a << 4 | b for a, b in zip(colors, colors))
    return REQUEST.pack(MAGIC, ZOOM, x, y) + b'\0' + pack(raw)


def tiles(recording, source):
    data, index = bytearray(), {}
    ways = features(source)
    for x, y in tile_keys(recording):
        response = raster_tile(x, y, ways)
        index[f'{ZOOM}/{x}/{y}'] = [len(data), len(response)]
        data.extend(response)
    return bytes(data), index


def symbols(nm, elf):
    found = {}
    for line in subprocess.check_output([nm, str(elf)], text=True).splitlines():
        fields = line.split()
        if len(fields) == 3 and fields[2] in SYMBOLS:
            found[fields[2]] = int(fields[0], 16)
    if set(found) != SYMBOLS:
        raise ValueError(f'missing map display symbols: {SYMBOLS - found.keys()}')
    return ('export default ' + json.dumps(found, indent=2, sort_keys=True) + ';\n').encode()


def package(args):
    recording = args.recording.read_bytes()
    metadata = json.loads(args.recording.with_suffix('.json').read_text())
    firmware = (args.build / 'nuttx/nuttx.merged.bin').read_bytes()
    if digest(recording) != metadata['output']['sha256'] or recording not in firmware or 'source_window_us' in metadata:
        raise ValueError('firmware must contain the complete verified recording')
    source = geometry(json.loads(args.map_source.read_text()))
    tile_data, index = tiles(recording, source)
    source_data = gzip.compress(json.dumps(source, separators=(',', ':'), sort_keys=True).encode(), mtime=0)
    query = args.query.read_bytes()
    files = {'firmware.bin': firmware, 'symbols.mjs': symbols(args.nm, args.build / 'nuttx/nuttx'),
             'tiles.bin': tile_data, 'osm-data.json.gz': source_data,
             'map-query.txt': query, 'imu_gnss_fusion-LICENSE.txt': args.dataset_license.read_bytes()}
    revision = dict(line.split('=', 1) for line in (args.build / 'provenance.txt').read_text().splitlines()
                    if line.startswith(('nxrs=', 'nuttx=', 'apps=')))
    manifest = {'schema': 1, 'firmware_revision': revision['nxrs'], 'nuttx_revision': revision['nuttx'],
                'nuttx_apps_revision': revision['apps'], 'dataset': metadata['dataset_id'],
                'source_revision': metadata['source']['revision'], 'source_inputs': metadata['source']['inputs'],
                'recording': metadata['output'], 'time': metadata['time'], 'streams': metadata['streams'],
                'gnss_gaps': metadata['gnss_gaps'], 'map': {'zoom': ZOOM, 'tiles': index,
                    'source': 'OpenStreetMap contributors', 'license': 'ODbL 1.0',
                    'timestamp': source['osm3s']['timestamp_osm_base']},
                'files': {name: {'sha256': digest(data), 'bytes': len(data)} for name, data in files.items()}}
    files['manifest.json'] = (json.dumps(manifest, indent=2, sort_keys=True) + '\n').encode()
    with tarfile.open(args.archive, 'w:gz') as archive:
        for name, data in sorted(files.items()):
            info = tarfile.TarInfo(name)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
    print(f"Packaged {len(index)} route tiles, {len(tile_data)} bytes; full image {len(firmware)} bytes")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ('recording', 'map-source', 'query', 'build', 'dataset-license', 'archive'):
        parser.add_argument(f'--{flag}', type=Path, required=True)
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    package(parser.parse_args())
