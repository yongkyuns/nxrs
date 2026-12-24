import createTls from './tls-client.mjs';

const delay = ms => new Promise(resolve => setTimeout(resolve, ms));

export async function streamTracker(att, key, onAuthenticated, onSample, onPosition, onTile, tileReply, wait = delay) {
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
        const decoder = new TextDecoder('utf-8', { fatal: true });
        let line = '';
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
            line += decoder.decode(tls.HEAPU8.subarray(start, start + size), { stream: true });
            let end;
            while ((end = line.indexOf('\n')) !== -1) {
                const sample = JSON.parse(line.slice(0, end));
                line = line.slice(end + 1);
                if (sample.v === 1 && sample.kind === 'position' && positionRequested) {
                    onPosition(sample.position);
                    continue;
                }
                if (sample.v !== 1 || !Array.isArray(sample.imu) || sample.imu.length !== 2 || !sample.gnss) {
                    throw new Error('Invalid tracker telemetry');
                }
                onSample(sample);
                if (!positionRequested && sample.position_stream === 10) {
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
            if (line.length > 768) throw new Error('Tracker telemetry line exceeded its limit');
        }
    } finally {
        key.fill(0);
        tls._peer_close();
        incoming = outgoing = [];
    }
}
