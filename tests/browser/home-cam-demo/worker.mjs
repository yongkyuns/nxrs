import init, { WasmEmulator } from '../imu/esp_emu.js';

const encoder = new TextEncoder();
const prompt = /nsh> (?:\x1b\[K)?$/;
const clean = text => text.replace(/\r|\x1b\[[0-?]*[ -/]*[@-~]/g, '');

async function run({ manifest, quality }) {
    if (![60, 81, 95].includes(quality)) throw new Error('Unsupported JPEG quality');
    const response = await fetch('./firmware.bin');
    if (!response.ok) throw new Error(`Firmware download failed (${response.status})`);
    const firmware = await response.arrayBuffer();
    const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', firmware)),
        byte => byte.toString(16).padStart(2, '0')).join('');
    if (digest !== manifest.firmware_sha256) throw new Error('Firmware hash differs from build record');
    await init({ module_or_path: new URL('../imu/esp_emu_bg.wasm', import.meta.url) });
    postMessage({ type: 'state', phase: 'booting' });
    const machine = new WasmEmulator('esp32s3');
    machine.load_default_rom();
    machine.set_boot_from_rom(true);
    machine.load_firmware(new Uint8Array(firmware));
    const schedule = new MessageChannel();
    const started = performance.now();
    const maxLine = 2 * manifest.jpeg_bytes + 128;
    let phase = 'booting';
    let deadline = started + 30000;
    let pending = '';
    let count = 0, previous = 0, capture = -1;
    let identity = false, begun = false, connected = false, passed = false, stopped = false, exited = false;

    function send(command, next, timeout) {
        pending = '';
        phase = next;
        deadline = performance.now() + timeout;
        machine.uart_input(encoder.encode(command + '\n'));
    }

    function line(raw) {
        const value = clean(raw);
        if (/panic|assertion failed|PIL_QEMU_FAIL/i.test(value)) throw new Error(value);
        if (phase === 'identity' && value === 'NuttX') identity = true;
        if (value.startsWith('PIL_QEMU_BEGIN ')) {
            if (phase !== 'workload' || begun || value !== `PIL_QEMU_BEGIN width=${manifest.width} height=${manifest.height} jpeg_bytes=${manifest.jpeg_bytes}`) throw new Error('Unexpected camera configuration');
            begun = true;
        } else if (value === 'PIL_QEMU_CONNECTED') {
            if (!begun || connected) throw new Error('Unexpected loopback connection');
            connected = true;
            postMessage({ type: 'state', phase: 'streaming' });
        } else if (value.startsWith('PIL_JPEG ')) {
            const match = /^PIL_JPEG sequence=(\d+) capture_ms=(\d+) data=([0-9a-f]+)$/.exec(value);
            if (!match || !connected || passed || count >= manifest.frames) throw new Error('Unexpected JPEG record');
            const sequence = Number(match[1]), timestamp = Number(match[2]), hex = match[3];
            if (!Number.isSafeInteger(sequence) || sequence <= previous || !Number.isSafeInteger(timestamp) || timestamp <= capture || hex.length % 2 || hex.length > 2 * manifest.jpeg_bytes || !hex.startsWith('ffd8') || !hex.endsWith('ffd9')) throw new Error('Invalid or unordered JPEG frame');
            const bytes = new Uint8Array(hex.length / 2);
            for (let i = 0; i < bytes.length; i++) bytes[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
            previous = sequence;
            capture = timestamp;
            count++;
            postMessage({ type: 'frame', count, sequence, timestamp, bytes }, [bytes.buffer]);
            return;
        } else if (value.startsWith('PIL_QEMU_PASS ')) {
            const match = /^PIL_QEMU_PASS delivered=(\d+) captured=(\d+) elapsed_ms=(\d+)$/.exec(value);
            if (!match || passed || count !== manifest.frames || Number(match[1]) !== count || Number(match[2]) < count) throw new Error('Incomplete camera delivery');
            passed = true;
        } else if (value === 'PIL_QEMU_STOPPED') {
            if (!passed || stopped) throw new Error('Unexpected camera shutdown');
            stopped = true;
        } else if (value.startsWith('NXRS_STATUS_')) {
            if (phase !== 'exit' || exited || value !== 'NXRS_STATUS_0') throw new Error('Firmware command failed');
            exited = true;
        }
        if (value) postMessage({ type: 'console', output: value + '\n' });
    }

    function dispose() {
        machine.free();
        schedule.port1.close();
        schedule.port2.close();
    }

    function step() {
        try {
            pending += machine.run_until(1000000);
            if (machine.faulted() || machine.needs_restart()) throw new Error(machine.faulted() ? machine.fault_report() : 'Firmware restarted');
            const lines = pending.split('\n');
            pending = lines.pop();
            if (pending.length > maxLine) throw new Error('Unexpected firmware output');
            for (const item of lines) line(item);
            if (prompt.test(pending)) {
                if (phase === 'booting') {
                    if (machine.num_harts() !== 1) throw new Error('Expected single-core qualification firmware');
                    send('uname', 'identity', 10000);
                } else if (phase === 'identity' && identity) {
                    send(`cam_pil_qemu preview ${quality}`, 'workload', 120000);
                } else if (phase === 'workload' && stopped) {
                    send('echo NXRS_STATUS_$?', 'exit', 10000);
                } else if (phase === 'exit' && exited) {
                    dispose();
                    postMessage({ type: 'state', phase: 'complete' });
                    return;
                } else throw new Error(`Unexpected shell return during ${phase}`);
            }
            const now = performance.now();
            if (now > deadline) throw new Error(`Firmware ${phase} timed out`);
            const ahead = machine.cycles() / (1000 * machine.cycles_per_us()) - (now - started);
            if (ahead >= 4) setTimeout(step, ahead);
            else schedule.port2.postMessage(0);
        } catch (error) {
            dispose();
            postMessage({ type: 'error', message: String(error) });
        }
    }
    schedule.port1.onmessage = step;
    step();
}

onmessage = ({ data }) => run(data).catch(error => postMessage({ type: 'error', message: String(error) }));
