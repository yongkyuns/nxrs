import assert from 'node:assert/strict';
import { test } from 'node:test';
import { RouteTrace, fusedPoint, gnssPoint } from './companion-map.mjs';
import { decodeTile, mockTile, side } from './map-tile.mjs';
import { routeFeatures } from './mapbox-view.mjs';

test('decode NXM5 run-length and packed scanlines', () => {
    const key = [16, 18259, 23960];
    const packet = mockTile(key);
    const rgba = decodeTile(packet, key);
    assert.equal(rgba.length, side * side * 4);
    // The mock road at column 80 is palette index 2, unlike its neighbor.
    assert.notDeepEqual(rgba.slice(79 * 4, 80 * 4), rgba.slice(80 * 4, 81 * 4));
    assert.equal(rgba[80 * 4 + 3], 255);

    const header = 46 + side;
    const original = packet[46];
    const packed = new Uint8Array(packet.length - original + side / 2);
    packed.set(packet.subarray(0, header));
    packed[46] = side / 2;
    packed.fill(0x02, header, header + side / 2);
    packed.set(packet.subarray(header + original), header + side / 2);
    const decoded = decodeTile(packed, key);
    assert.deepEqual(decoded.slice(0, 4), rgba.slice(79 * 4, 80 * 4));
    assert.deepEqual(decoded.slice(4, 8), rgba.slice(80 * 4, 81 * 4));
    assert.deepEqual(decoded.slice(side * 4), rgba.slice(side * 4));
    assert.throws(() => decodeTile(packet.subarray(0, packet.length - 1), key));
    assert.throws(() => decodeTile(packet, [16, 18259, 23961]));
    const invalid = packet.slice();
    invalid[46] = 0;
    assert.throws(() => decodeTile(invalid, key));
});

const summary = (time, imu = 1, raw = 'live') => ({
    position: { timestamp_us: time, lat_deg: 43.4, lon_deg: -79.7, imu },
    gnss: { state: raw, received_ms: time / 1000, lat_deg: 43.5, lon_deg: -79.8 },
});

test('fused and raw traces preserve independent availability and source gaps', () => {
    const fused = new RouteTrace();
    const raw = new RouteTrace();
    // Legacy firmware: receiver position alone is never a fused point.
    const legacy = summary(1_000_000);
    delete legacy.position;
    assert.equal(fusedPoint(legacy), null);
    raw.push(gnssPoint(legacy), 16);

    const add = sample => {
        fused.push(fusedPoint(sample), 16);
        raw.push(gnssPoint(sample), 16);
    };
    add(summary(2_000_000));
    add(summary(2_000_000)); // repeated summary
    add(summary(3_000_000, 1, 'stale'));
    assert.equal(raw.latest, null);
    assert.equal(fused.latest.imu, 1);
    add(summary(4_000_000));
    assert.equal(raw.segments, 2);
    assert.equal(fused.segments, 1);
    add(summary(4_000_000, 2)); // selection can change at the same epoch
    assert.equal(fused.latest.imu, 2);
    assert.equal(fused.segments, 2);
    add(summary(3_000_000, 2)); // backwards
    assert.equal(fused.latest, null);
    add(summary(6_000_000, 2));
    assert.equal(fused.segments, 3);
    add(summary(12_000_000, 2));
    assert.equal(fused.segments, 4);
    assert.equal(fused.points.at(-1).start, true);
    assert.equal(fused.points[0].lat, 43.4);
    assert.equal(raw.points[0].lat, 43.5);
    assert.equal(fusedPoint({ position: { ...summary(0).position, imu: 0 } }), null);
    assert.equal(fusedPoint({ position: { ...summary(0).position, lat_deg: NaN } }), null);
});

test('long replay retains a bounded history with a valid segment start', () => {
    const trace = new RouteTrace();
    for (let i = 0; i < 5000; i++) trace.push(fusedPoint(summary(i * 1000)), 16);
    assert.ok(trace.points.length <= 4096);
    assert.equal(trace.points[0].start, true);
    assert.equal(trace.points[0].time, 0);
    assert.equal(trace.latest.time, 4999000);
});

test('a same-epoch correction replaces the point without opening a gap', () => {
    const trace = new RouteTrace();
    const first = fusedPoint(summary(1_000_000));
    const next = fusedPoint(summary(2_000_000));
    trace.push(first, 16);
    trace.push(next, 16);
    trace.push({ ...next, lat: 43.41 }, 16);
    assert.equal(trace.points.length, 2);
    assert.equal(trace.latest.lat, 43.41);
    assert.equal(trace.segments, 1);
    trace.push(null, 16);
    trace.push(next, 16);
    assert.equal(trace.latest, null);
    trace.push(fusedPoint(summary(3_000_000)), 16);
    assert.equal(trace.segments, 2);
});

test('Mapbox geometry preserves separate segments and current availability', () => {
    const trace = new RouteTrace();
    for (const time of [1_000_000, 2_000_000, 6_000_000]) {
        trace.push(fusedPoint(summary(time)), 16);
    }
    const data = routeFeatures(trace.points);
    assert.deepEqual(data.features.map(f => f.geometry.type), ['LineString', 'Point']);
    assert.deepEqual(data.features[0].geometry.coordinates, [[-79.7, 43.4], [-79.7, 43.4]]);
    trace.push(null, 16);
    assert.deepEqual(routeFeatures(trace.points), data);
});

test('course follows accumulated displacement and resets across a gap', () => {
    const trace = new RouteTrace();
    const add = (time, lat, lon) => trace.push({time, lat, lon, imu: 1}, 16);
    add(100_000, 43.4, -79.7);
    assert.equal(trace.latest.heading, null);
    add(200_000, 43.400001, -79.7);
    assert.equal(trace.latest.heading, null);
    add(300_000, 43.40002, -79.7);
    assert.ok(Math.abs(trace.latest.heading) < 0.1);
    add(400_000, 43.40002, -79.69997);
    assert.ok(Math.abs(trace.latest.heading - 90) < 0.1);
    add(500_000, 43.40002, -79.69997);
    assert.ok(Math.abs(trace.latest.heading - 90) < 0.1);
    trace.push(null, 16);
    add(600_000, 43.4, -79.7);
    assert.equal(trace.latest.heading, null);
});
