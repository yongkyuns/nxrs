import init, { WasmEmulator } from './esp_emu.js';
import { mockTile } from './map-tile.mjs';
import { TrackerPeer } from './tracker-peer.mjs';
import { GnssReceiver } from './gnss.mjs';
import { Touchscreen } from './touchscreen.mjs';

const encoder = new TextEncoder();
let failed = false;
function fail(error) {
    failed = true;
    postMessage({ type: 'error', message: error instanceof Error ? error.message : String(error) });
}

async function download(path) {
    const response = await fetch(path);
    if (!response.ok) throw new Error(`Download failed (${path}, ${response.status})`);
    return response;
}

async function boot() {
    await init({ module_or_path: new URL('./esp_emu_bg.wasm', import.meta.url) });
    const machine = new WasmEmulator('esp32s3');
    machine.load_default_rom();
    machine.set_boot_from_rom(true);
    const [{ default: symbols }, response] = await Promise.all([
        import('./symbols.mjs'), download('./nuttx.merged.bin'),
    ]);
    const peer = new TrackerPeer(mockTile, { onError: fail });
    machine.load_firmware(new Uint8Array(await response.arrayBuffer()));
    const gnss = new GnssReceiver(machine);
    const touch = new Touchscreen(machine, symbols);
    const schedule = new MessageChannel();
    const started = performance.now();
    let nextPanel = started;
    let nextStatus = started;
    let bootOutput = '';
    let booted = false;

    function step() {
        if (failed) return;
        try {
            touch.service();
            const output = machine.run_until(1000000);
            const reply = peer.h4.exchange(machine.uart2_output());
            if (reply.length) machine.uart2_input(reply);
            gnss.service();
            if (output) postMessage({ type: 'console', output });
            if (machine.faulted() || machine.needs_restart()) {
                throw new Error(machine.faulted() ? machine.fault_report() : 'The ESP32-S3 requested a restart');
            }

            const now = performance.now();
            if (!booted) {
                bootOutput = (bootOutput + output).slice(-4096);
                if (bootOutput.includes('nsh>')) {
                    if (machine.num_harts() !== 2) throw new Error('NuttX reached the shell without both cores');
                    booted = true;
                    peer.report('tracker');
                }
            }

            if (booted && now >= nextPanel) {
                nextPanel = now + 50;
                peer.servicePanel(machine, symbols);
            }

            if (now >= nextStatus) {
                nextStatus = now + 100;
                postMessage({ type: 'device', sensorCounts: peer.sensorCounts, cores: machine.num_harts(),
                              h4Tx: peer.h4.txBytes, h4Rx: peer.h4.rxBytes });
            }
            if ((peer.phase === 'booting' || peer.phase === 'tracker') && now - started > 20000) {
                throw new Error(booted ? 'The tracker did not draw a frame' : 'NuttX boot timed out');
            }
            const ahead = machine.cycles() / (1000 * machine.cycles_per_us()) - (now - started);
            if (ahead >= 4) setTimeout(step, ahead);
            else schedule.port2.postMessage(0);
        } catch (error) {
            fail(error);
        }
    }

    onmessage = ({ data }) => {
        if (failed || !booted) return;
        if (data.type === 'touch' && ['ready', 'pairing', 'paired'].includes(peer.phase)) {
            touch.enqueue(data);
        } else if (data.type === 'command' && typeof data.command === 'string'
                   && /^[ -~]{1,62}$/.test(data.command)) {
            // CONFIG_LINE_MAX is 64, including the newline and terminating NUL.
            machine.uart_input(encoder.encode(data.command + '\n'));
        }
    };
    schedule.port1.onmessage = step;
    schedule.port2.postMessage(0);
}

boot().catch(fail);
