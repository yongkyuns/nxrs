import './jsQR.js';
import { H4Controller } from './h4.mjs';
import { readPanel, wordAt, width, height } from './panel.mjs';
import { streamTracker } from './secure-stream.mjs';

// The product's companion and panel reader are transport independent. Each
// execution engine provides memory access, an H4 byte stream and a clock wait.
export class TrackerPeer {
    h4 = new H4Controller();
    phase = 'booting';
    samples = 0;
    tiles = 0;
    sensorCounts = [0, 0, 0];
    #sensorSequences = [null, null, null];
    #lastFrame = 0;
    #lastScan = 0;
    #tileReply;
    #wait;
    #onPaired;
    #onError;

    constructor(tileReply, { wait, onPaired, onError }) {
        this.#tileReply = tileReply;
        this.#wait = wait;
        this.#onPaired = onPaired;
        this.#onError = onError;
    }

    report(state) {
        this.phase = state;
        postMessage({ type: 'state', phase: state });
    }

    async #pair(key) {
        this.report('pairing');
        try {
            const central = this.h4.connect();
            await central.discover();
            await streamTracker(central, key, () => {
                this.#onPaired?.();
                this.report('paired');
            }, sample => {
                this.samples++;
                postMessage({ type: 'sample', sample });
            }, position => postMessage({ type: 'position', position }), (key, available) => {
                if (available) this.tiles++;
                postMessage({ type: 'tile', key, available });
            }, this.#tileReply, measurements => {
                for (const { source, sequence } of measurements) {
                    const index = source - 1;
                    const previous = this.#sensorSequences[index];
                    if (previous !== null && ((sequence - previous) >>> 0) !== 1) {
                        throw new Error(`Sensor export sequence gap: source ${source}, sequence ${sequence}`);
                    }
                    this.#sensorSequences[index] = sequence;
                    this.sensorCounts[index]++;
                }
            }, this.#wait);
        } finally {
            key.fill(0);
        }
    }

    // Preserve the actual RGB565 output and scan only completed panel frames.
    // Advertising may arrive after the initial paint, so rescan that frame.
    servicePanel(machine, symbols) {
        if (wordAt(machine, symbols.tracker_model_error)) throw new Error('LCD model reported an error');
        const sequence = wordAt(machine, symbols.tracker_frame_sequence);
        const newFrame = sequence > this.#lastFrame;
        const scan = this.h4.trackerAdvertising && sequence > this.#lastScan;
        if (sequence % 2 !== 0 || (!newFrame && !(this.phase === 'ready' && scan))) return false;
        const frame = readPanel(machine, symbols);
        if (this.phase === 'tracker') this.report('ready');
        let pairing = false;
        if (this.phase === 'ready' && scan) {
            this.#lastScan = sequence;
            const code = globalThis.jsQR(frame, width, height, { inversionAttempts: 'dontInvert' });
            if (code && /^NXRS1:[0-9A-F]{64}$/.test(code.data)) {
                const key = Uint8Array.from(code.data.slice(6).match(/../g), byte => parseInt(byte, 16));
                this.#pair(key).catch(this.#onError);
                pairing = true;
            }
        }
        if (newFrame) {
            this.#lastFrame = sequence;
            postMessage({ type: 'frame', buffer: frame.buffer }, [frame.buffer]);
        }
        return pairing;
    }
}
