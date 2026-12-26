import createNuttX from './sim/nuttx.mjs';
import { TrackerPeer } from './tracker-peer.mjs';
import { BleDisconnected } from './h4.mjs';
import { RamUart } from './ram-uart.mjs';
import { Touchscreen } from './touchscreen.mjs';
import { wordAt } from './panel.mjs';
import { recordedTiles } from './map-tile.mjs';

let requestedRate = Number(new URL(import.meta.url).searchParams.get('rate') ?? 1);
let activeRate = 1;
const schedule = new MessageChannel();
let heap, symbols, touch, peer, uart;
let virtualMs = 0;
let origin, pacedFrom, wallOrigin, pairedAt, duration, expectedInputs;
let fusionComplete = false;
let nextPanel = 0, nextStatus = 0;
let timer;
let complete = false;
let started;
const machine = {
    read_memory(address, size) { return heap.subarray(address, address + size); },
    write_touch_word(address, word) {
        new DataView(heap.buffer).setUint32(address, word, true);
        return true;
    },
};

function fail(error) {
    if (complete) return;
    // The finite sensor fixture closes BLE at end-of-input, before the app
    // joins its remaining workers and prints its checked completion result.
    if (error instanceof BleDisconnected && origin !== undefined && virtualMs - origin >= duration / 1000) return;
    postMessage({ type: 'error', message: String(error) });
}

function wait(ms) {
    return new Promise(resolve => { timer = { until: virtualMs + ms, resolve }; });
}

function service(millis, memory) {
    virtualMs = millis;
    heap = memory;
    if (!symbols) return -1;
    let wake = uart.exchange(memory, bytes => peer.h4.exchange(bytes));
    touch.service();
    if (timer && millis >= timer.until) {
        const { resolve } = timer;
        timer = undefined;
        resolve();
        wake = true;
    }
    const now = performance.now();
    if (now >= nextPanel) {
        nextPanel = now + 33;
        if (peer.servicePanel(machine, symbols)) wake = true;
    }
    if (now >= nextStatus) {
        nextStatus = now + 100;
        postMessage({ type: 'device', sensorCounts: peer.sensorCounts, cores: 1, h4Tx: peer.h4.txBytes, h4Rx: peer.h4.rxBytes, touchReads: wordAt(machine, symbols.tracker_touch_reads), sequence: wordAt(machine, symbols.tracker_frame_sequence) });
    }
    // Keep pairing interactive. Changing rate only changes host pacing, so
    // the kernel continues to advance through every original sensor deadline.
    if (origin !== undefined) {
        const rate = pairedAt === undefined || millis < pairedAt + 3000 ? 1 : requestedRate;
        if (rate !== activeRate) {
            activeRate = rate;
            pacedFrom = millis;
            wallOrigin = now;
        }
        const ahead = (millis - pacedFrom) / activeRate - (now - wallOrigin);
        if (ahead >= 4) return Math.ceil(ahead);
    }
    return wake ? 0 : -1;
}

function trace(line) {
    postMessage({ type: 'console', output: line + '\n' });
    if (line.includes('Assertion failed')) {
        fail(new Error(line));
        return;
    }
    if (line === 'MOTION_TRACKER start') {
        started = performance.now();
        origin = pacedFrom = virtualMs;
        wallOrigin = started;
        peer.report('tracker');
    }
    const fusion = line.match(/motion-tracker::fusion\] stopped inputs=(\d+) outputs=\d+ continuity_resets=(\d+)/);
    if (fusion) fusionComplete = Number(fusion[1]) === expectedInputs && Number(fusion[2]) === 0;
    if (line.startsWith('MOTION_TRACKER complete')) {
        if (virtualMs - origin < duration / 1000 || !fusionComplete) {
            fail(new Error('Motion Tracker exited without processing the complete recording'));
            return;
        }
        // The final native frame may arrive between periodic panel reads.
        // Publish it before announcing completion to the browser.
        peer.servicePanel(machine, symbols);
        complete = true;
        postMessage({ type: 'complete', wallMs: performance.now() - started,
                      virtualMs: virtualMs - origin, samples: peer.samples, sensorCounts: peer.sensorCounts, tiles: peer.tiles, h4Tx: peer.h4.txBytes,
                      h4Rx: peer.h4.rxBytes, touchReads: wordAt(machine, symbols.tracker_touch_reads) });
    }
}

onmessage = ({ data }) => {
    if (touch && data.type === 'touch') touch.enqueue(data);
    else if (data.type === 'pacing' && data.rate >= 1) requestedRate = data.rate;
};

async function boot() {
    const [manifest, tiles] = await Promise.all([
        fetch('./drive/manifest.json').then(response => response.json()),
        fetch('./drive/tiles.bin').then(response => response.arrayBuffer()),
    ]);
    duration = manifest.time.duration_us;
    expectedInputs = 2 * manifest.streams.imu.rows + manifest.streams.gnss.rows;
    peer = new TrackerPeer(recordedTiles(manifest.map.tiles, new Uint8Array(tiles)), {
        wait, onPaired: () => { pairedAt = virtualMs; }, onError: fail,
    });
    postMessage({ type: 'recording', duration: manifest.time.duration_us, period: manifest.time.imu_period_us });
    // Share the same local tile corpus with the companion map. The worker
    // retains its original bytes for firmware replies.
    postMessage({ type: 'map-assets', map: manifest.map, bytes: tiles });
    await createNuttX({
        print: trace, printErr: trace,
        trackerDevices(addresses) {
            symbols = addresses;
            touch = new Touchscreen(machine, symbols);
            uart = new RamUart(symbols.hci, symbols.size);
        },
        simService: service,
        simYield(delay) {
            if (delay > 0) return new Promise(resolve => setTimeout(resolve, delay));
            return new Promise(resolve => {
                schedule.port1.onmessage = resolve;
                schedule.port2.postMessage(0);
            });
        },
    });
}
boot().catch(fail);
