import schema from './sensor.pb.mjs';
import { word } from './wire-bytes.mjs';

const { SensorBatch } = schema.nxrs.telemetry.v1;
const invalid = () => new Error('Invalid Protobuf sensor batch');
const own = (message, field) => Object.hasOwn(message, field);
const big = value => BigInt(value.toString());
const finite = values => values.every(Number.isFinite);

export function decodeSensorBatch(payload, scales) {
    const batch = SensorBatch.decode(payload);
    // This peer does not request die temperature records.
    if (batch.temperature.length) throw invalid();
    if (batch.overflow) {
        const { source, sequence } = batch.overflow;
        if (source < 1 || source > 3 || batch.imu1.length || batch.imu2.length || batch.gnss.length || batch.clock) throw invalid();
        throw new Error(`Sensor export overflow: source ${source}, sequence ${sequence}`);
    }
    const utc = time => {
        if (!batch.clock || time < big(batch.clock.sinceMs)) return null;
        const value = time + big(batch.clock.utcOffsetMs);
        if (time > 0x7fffffffffffffffn || BigInt.asIntN(64, value) !== value) throw invalid();
        return value;
    };
    const samples = [];
    for (const [index, blocks] of [batch.imu1, batch.imu2].entries()) {
        for (const block of blocks) {
            const count = block.elapsedMs.length + 1;
            const mask = block.floatMask;
            if (count > 16 - samples.length || mask >>> count
                || (block.sequenceDeltas.length && block.sequenceDeltas.length !== count - 1)) throw invalid();
            let sequence = block.firstSequence;
            let time = big(block.firstTimeMs);
            let countOffset = 0, floatOffset = 0;
            for (let row = 0; row < count; row++) {
                if (row) {
                    sequence = (sequence + (block.sequenceDeltas.length ? block.sequenceDeltas[row - 1] : 1)) >>> 0;
                    time = BigInt.asUintN(64, time + big(block.elapsedMs[row - 1]));
                }
                let axes;
                if (mask & (1 << row)) {
                    axes = block.values.slice(floatOffset, floatOffset + 6);
                    floatOffset += 6;
                } else {
                    const scale = scales[index];
                    const raw = block.counts.slice(countOffset, countOffset + 6);
                    countOffset += 6;
                    if (!scale || !raw.every(value => value >= -32768 && value <= 32767)) throw invalid();
                    axes = raw.map((value, axis) => Math.fround(value * scale[Math.floor(axis / 3)]));
                }
                if (axes.length !== 6 || !finite(axes)) throw invalid();
                samples.push({ source: index + 1, sequence, time, utc: utc(time), accel: axes.slice(0, 3), gyro: axes.slice(3) });
            }
            if (countOffset !== block.counts.length || floatOffset !== block.values.length) throw invalid();
        }
    }
    if (samples.length + 2 * batch.gnss.length > 16) throw invalid();
    for (const fix of batch.gnss) {
        const { latitudeDeg, longitudeDeg, speedMps, velocityNedMps, submillisecondUs } = fix;
        if (!finite([latitudeDeg, longitudeDeg, speedMps]) || Math.abs(latitudeDeg) > 90
            || Math.abs(longitudeDeg) > 180 || speedMps < 0 || submillisecondUs >= 1000
            || (velocityNedMps.length && (velocityNedMps.length !== 3 || !finite(velocityNedMps)))) throw invalid();
        if (own(fix, 'altitudeM') && !Number.isFinite(fix.altitudeM)) throw invalid();
        for (const field of ['horizontalAccuracyM', 'verticalAccuracyM', 'speedAccuracyMps']) {
            if (own(fix, field) && (!Number.isFinite(fix[field]) || fix[field] < 0)) throw invalid();
        }
        const time = big(fix.timeMs);
        const timestamp = time * 1000n + BigInt(submillisecondUs);
        if (timestamp > 0xffffffffffffffffn) throw invalid();
        samples.push({ source: 3, sequence: fix.sequence, time, utc: utc(time), timestamp,
                       latitudeDeg, longitudeDeg, speedMps, fix });
    }
    if (!samples.length) throw invalid();
    return samples;
}

function decodePosition(bytes) {
    if (bytes[1] !== 1) throw new Error('Invalid tracker position version');
    const imu = bytes[2];
    if (imu === 0 && bytes.subarray(3).every(value => value === 0)) return null;
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
    const timestamp_us = Number(view.getBigUint64(3, true));
    const lat_deg = view.getFloat64(11, true);
    const lon_deg = view.getFloat64(19, true);
    const heading = view.getUint16(27, true);
    if (![1, 2].includes(imu) || !Number.isSafeInteger(timestamp_us) || !finite([lat_deg, lon_deg])
        || Math.abs(lat_deg) > 90 || Math.abs(lon_deg) > 180 || (heading !== 65535 && heading >= 360)) {
        throw new Error('Invalid tracker position');
    }
    return { imu, timestamp_us, lat_deg, lon_deg, heading_deg: heading === 65535 ? null : heading };
}

/// Mix the existing dashboard JSON, versioned export frames, and positions on
/// the same authenticated byte stream. Keep at most one incomplete frame.
export class TrackerFrames {
    #pending = new Uint8Array(768);
    #length = 0;
    #decoder = new TextDecoder('utf-8', { fatal: true });
    #scales = [null, null];

    *receive(bytes) {
        for (const byte of bytes) {
            if (this.#length === this.#pending.length) throw new Error('Tracker frame exceeded its limit');
            this.#pending[this.#length++] = byte;
            const pending = this.#pending.subarray(0, this.#length);
            if (pending[0] === 0x7b) {
                if (byte !== 10) continue;
                const sample = JSON.parse(this.#decoder.decode(pending));
                if (sample.imu_scale_bits?.length === 2) {
                    this.#scales = sample.imu_scale_bits.map(bits => {
                        if (!Array.isArray(bits) || bits.length !== 2
                            || !bits.every(value => Number.isInteger(value) && value >= 0 && value <= 0xffffffff)) return null;
                        const values = Array.from(new Float32Array(Uint32Array.from(bits).buffer));
                        return values.every(value => Number.isFinite(value) && value > 0) ? values : null;
                    });
                }
                this.#length = 0;
                yield { sample };
            } else if (pending[0] === 0xa7) {
                if (pending.length !== 29) continue;
                const position = decodePosition(pending);
                this.#length = 0;
                yield { position };
            } else if (pending[0] === 0xa5) {
                if (pending.length < 4) continue;
                const version = pending[1], length = word(pending, 2);
                if (version < 1 || version > 5 || length > 600) throw new Error('Invalid export frame header');
                if (version === 1 && length === 0 || version >= 2 && version <= 4 && length === 5) {
                    throw new Error('Sensor export overflow');
                }
                if (!length) throw new Error('Empty export frame');
                if (pending.length !== 4 + length) continue;
                this.#length = 0;
                // Existing dashboard-only demos can still run with the old
                // firmware. Raw sample delivery uses the shared v5 schema.
                if (version === 5) yield { measurements: decodeSensorBatch(pending.subarray(4), this.#scales) };
            } else {
                throw new Error('Unknown tracker frame');
            }
        }
    }
}
