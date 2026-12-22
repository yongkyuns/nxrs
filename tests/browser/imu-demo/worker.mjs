import init, { WasmEmulator } from './esp_emu.js';

const encoder = new TextEncoder();
const prompt = /nsh> (?:\x1b\[K)?$/;
const clean = text => text.replace(/\r|\x1b\[[0-?]*[ -/]*[@-~]/g, '');

async function run(variant) {
    const response = await fetch(new URL(variant.image, import.meta.url));
    if (!response.ok) throw new Error(`Firmware download failed (${response.status})`);
    const firmware = await response.arrayBuffer();
    const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', firmware)),
        byte => byte.toString(16).padStart(2, '0')).join('');
    if (digest !== variant.sha256) throw new Error('Firmware hash differs from build record');
    await init({ module_or_path: new URL('./esp_emu_bg.wasm', import.meta.url) });
    postMessage({ type: 'state', phase: 'booting' });
    const machine = new WasmEmulator('esp32s3');
    machine.load_default_rom();
    machine.set_boot_from_rom(true);
    machine.load_firmware(new Uint8Array(firmware));

    const schedule = new MessageChannel();
    const started = performance.now();
    let phase = 'booting';
    let deadline = started + 30000;
    let pending = '';
    let identity = false;
    let route = false;
    let rate = false;
    let begun = false;
    let ended = false;
    let exit = false;
    let count = 0;

    function send(command, next, timeout) {
        pending = '';
        phase = next;
        deadline = performance.now() + timeout;
        machine.uart_input(encoder.encode(command + '\n'));
    }

    function line(raw, samples) {
        const value = clean(raw);
        if (/panic|assertion failed/i.test(value)) throw new Error(value);
        if (phase === 'identity' && value === 'NuttX') identity = true;
        if (value.startsWith('IMU_FIXTURE ')) {
            const expected = `IMU_FIXTURE sensor=${variant.sensor} bus=${variant.bus} path=${variant.endpoint}`;
            if (route || value !== expected) throw new Error('Unexpected device binding');
            route = true;
        } else if (value.startsWith('IMU_RATE ')) {
            if (rate || value !== `IMU_RATE rate_millihz=${variant.rate_millihz}`) throw new Error('Unexpected sample rate');
            rate = true;
        } else if (value.startsWith('IMU_PLAYBACK BEGIN ')) {
            if (begun || !route || !rate || value !== `IMU_PLAYBACK BEGIN samples=${variant.samples} rate_millihz=${variant.rate_millihz}`) {
                throw new Error('Unexpected recording header');
            }
            begun = true;
            postMessage({ type: 'state', phase: 'playing' });
        } else if (value.startsWith('IMU_SAMPLE ')) {
            const fields = value.slice(11).split(' ').map(Number);
            if (!begun || ended || fields.length !== 7 || !fields.every(Number.isFinite) ||
                fields[0] !== count + 1 || fields[0] > variant.samples) throw new Error('Invalid or missing sensor sample');
            count++;
            samples.push(fields);
            return;
        } else if (value.startsWith('IMU_PLAYBACK PASS ')) {
            if (ended || count !== variant.samples || value !== `IMU_PLAYBACK PASS samples=${variant.samples}`) {
                throw new Error('Incomplete sensor playback');
            }
            ended = true;
        } else if (value.startsWith('NXRS_STATUS_')) {
            if (phase !== 'exit' || exit || value !== 'NXRS_STATUS_0') throw new Error('Firmware command failed');
            exit = true;
        }
        if (value) postMessage({ type: 'console', output: value + '\n' });
    }

    function step() {
        try {
            pending += machine.run_until(1000000);
            if (machine.faulted() || machine.needs_restart()) {
                throw new Error(machine.faulted() ? machine.fault_report() : 'Firmware restarted');
            }
            const lines = pending.split('\n');
            pending = lines.pop();
            if (pending.length > 4096) throw new Error('Unexpected firmware output');
            const samples = [];
            for (const item of lines) line(item, samples);
            if (samples.length) postMessage({ type: 'samples', samples });
            if (prompt.test(pending)) {
                if (phase === 'booting') {
                    if (machine.num_harts() !== 1) throw new Error('Expected single-core qualification firmware');
                    send('uname', 'identity', 10000);
                } else if (phase === 'identity' && identity) {
                    postMessage({ type: 'state', phase: 'initializing' });
                    send('imu_qemu playback', 'workload', 120000);
                } else if (phase === 'workload' && ended) {
                    send('echo NXRS_STATUS_$?', 'exit', 10000);
                } else if (phase === 'exit' && exit) {
                    machine.free();
                    postMessage({ type: 'state', phase: 'complete' });
                    schedule.port1.close();
                    schedule.port2.close();
                    return;
                } else {
                    throw new Error(`Unexpected shell return during ${phase}`);
                }
            }
            const now = performance.now();
            if (now > deadline) throw new Error(`Firmware ${phase} timed out`);
            // Pace emulated time and yield between batches so the UI remains responsive.
            const ahead = machine.cycles() / (1000 * machine.cycles_per_us()) - (now - started);
            if (ahead >= 4) setTimeout(step, ahead);
            else schedule.port2.postMessage(0);
        } catch (error) {
            machine.free();
            schedule.port1.close();
            schedule.port2.close();
            postMessage({ type: 'error', message: String(error) });
        }
    }

    schedule.port1.onmessage = step;
    step();
}

onmessage = ({ data }) => run(data).catch(error => postMessage({ type: 'error', message: String(error) }));
