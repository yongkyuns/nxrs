import createTls from './tls-client.mjs';
import { TrackerFrames } from './sensor-export.mjs';

const delay = ms => new Promise(resolve => setTimeout(resolve, ms));

export async function streamTracker(att, key, onAuthenticated, onSample, onPosition, onTile, tileReply, onExport, wait = delay) {
    let incoming = [];
    let outgoing = [];
    const tls = await createTls({
        writeEncrypted(bytes) {
            if (outgoing.length + bytes.length > 16384) throw new Error('TLS send buffer exhausted');
            outgoing.push(...bytes);
            return bytes.length;
        },
        readEncrypted(out) {
            const count = Math.min(out.length, incoming.length);
            out.set(incoming.splice(0, count));
            return count;
        },
    });
    const result = (value, operation) => {
        if (value < 0) throw new Error(`TLS ${operation} failed (-0x${(-value).toString(16)})`);
        return value;
    };
    try {
        tls.HEAPU8.set(key, tls._peer_key());
        result(tls._peer_start(), 'setup');
        key.fill(0);
        const flush = async () => {
            if (!outgoing.length) return;
            const bytes = Uint8Array.from(outgoing);
            outgoing = [];
            await att.write(bytes, async () => {
                await drain();
                await wait(12);
            });
        };
        const receive = async () => {
            const data = await att.read();
            if (incoming.length + data.length > 16384) throw new Error('TLS receive buffer exhausted');
            incoming.push(...data);
            if (!data.length) await wait(12);
            return data.length !== 0;
        };
        // The legacy firmware consumes incoming map bytes only after queued
        // telemetry is drained. Empty its egress between TLS records so large
        // tiles cannot fill the ingress while the firmware waits on output.
        const drain = async () => {
            while (await receive()) { /* bounded by the TLS receive buffer */ }
        };

        const deadline = performance.now() + 10000;
        for (;;) {
            const done = result(tls._peer_handshake(), 'handshake');
            await flush();
            if (done === 1) break;
            if (performance.now() >= deadline) throw new Error('TLS handshake timed out');
            await receive();
        }

        // The same TLS connection carries outbound map responses. Keep one
        // bounded transfer, and retry a blocked write with the same bytes.
        const send = async bytes => {
            const deadline = performance.now() + 20000;
            for (let offset = 0; offset < bytes.length;) {
                const chunk = bytes.subarray(offset, offset + 512);
                tls.HEAPU8.set(chunk, tls._peer_plaintext());
                const count = result(tls._peer_write(chunk.length), 'write');
                await flush();
                offset += count;
                if (performance.now() >= deadline) throw new Error('Map response timed out');
                if (!count || offset < bytes.length) await drain();
            }
        };

        onAuthenticated();
        const frames = new TrackerFrames();
        let exportRequested = false;
        let requestedTile;
        let positionRequested = false;
        for (;;) {
            const size = result(tls._peer_read(), 'read');
            await flush();
            if (!size) {
                await receive();
                continue;
            }
            const start = tls._peer_plaintext();
            // A tile write reuses the TLS plaintext scratch buffer. Retain
            // only the received chunk while dispatching the completed frames.
            for (const frame of frames.receive(tls.HEAPU8.slice(start, start + size))) {
                if (frame.measurements) {
                    onExport(frame.measurements);
                    continue;
                }
                if ('position' in frame) {
                    if (positionRequested) onPosition(frame.position);
                    continue;
                }
                const sample = frame.sample;
                if (sample.v === 1 && sample.kind === 'position' && positionRequested) {
                    onPosition(sample.position);
                    continue;
                }
                if (sample.v !== 1 || !Array.isArray(sample.imu) || sample.imu.length !== 2 || !sample.gnss) {
                    throw new Error('Invalid tracker telemetry');
                }
                onSample(sample);
                if (att.notifying && !exportRequested) {
                    exportRequested = true;
                    const version = sample.export_version ?? 1;
                    let request = version >= 5 ? 5 : version >= 3 ? 3 : version;
                    if (sample.position_version === 1) {
                        request |= 0x40;
                        positionRequested = true;
                    }
                    await send(Uint8Array.of(0x4e, 0x58, 0x52, 0x53, request));
                } else if (!att.notifying && !positionRequested && sample.position_stream === 10) {
                    positionRequested = true;
                    await send(Uint8Array.of(0xa7));
                }
                if (!sample.tile) requestedTile = undefined;
                else {
                    const tile = sample.tile.join('/');
                    if (tile !== requestedTile) {
                        const reply = tileReply(sample.tile);
                        await send(reply);
                        requestedTile = tile;
                        onTile(sample.tile, reply[13] === 0);
                    }
                }
            }
        }
    } finally {
        key.fill(0);
        tls._peer_close();
        incoming = outgoing = [];
    }
}
