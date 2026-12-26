import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { TrackerFrames } from './sensor-export.mjs';

const fixture = JSON.parse(readFileSync(new URL('../../../service/navigation-telemetry/proto/sensor-batch-fixture.json', import.meta.url)));
const summary = Buffer.from(JSON.stringify(fixture.summary) + '\n');
const bytes = name => Buffer.from(fixture[name], 'hex');

test('standard Protobuf fixture decodes across arbitrary TLS read boundaries', () => {
    const frames = new TrackerFrames();
    const readings = [];
    const data = Buffer.concat([summary, bytes('batch')]);
    for (let i = 0; i < data.length; i += 7) {
        for (const frame of frames.receive(data.subarray(i, i + 7))) {
            if (frame.measurements) readings.push(...frame.measurements);
        }
    }
    assert.deepEqual(readings.map(({ source, sequence, time }) => [source, sequence, time]),
                     [[1, 0xfffffffe, 1000n], [1, 0, 1010n], [2, 20, 1012n], [3, 40, 1015n]]);
    assert.deepEqual(readings[0].accel, [0.5, -1, 1.5]);
    assert.deepEqual(readings[0].gyro, [-1, 1.25, -1.5]);
    assert.equal(readings[0].utc, null);
    assert.equal(readings[1].utc, 1700000001010n);
    assert.deepEqual(readings[1].accel, [1.25, -2.5, 3.75]);
    assert.equal(readings[3].timestamp, 1015123n);
    assert.equal(readings[3].fix.altitudeM, 17.5);
    assert.deepEqual(readings[3].fix.velocityNedMps, [1, 2, 3]);
    assert.equal(readings[3].fix.hasOwnProperty('verticalAccuracyM'), false);
});

test('invalid batch and explicit terminal loss fail before delivery', () => {
    for (const field of ['bad', 'overflow', 'temperature_batch']) {
        const frames = new TrackerFrames();
        const measurements = [];
        assert.throws(() => {
            for (const frame of frames.receive(Buffer.concat([summary, bytes(field)]))) {
                if (frame.measurements) measurements.push(...frame.measurements);
            }
        }, field === 'overflow' ? /source 2, sequence 200/ : /Invalid Protobuf/);
        assert.deepEqual(measurements, []);
    }
});
