import { CompanionMap } from './companion-map.mjs';

const element = id => document.getElementById(id);
const panel = element('panel');
const paint = panel.getContext('2d');
const companionMap = new CompanionMap(element('route'), element('position-status'), element('position-coordinates'));
const status = element('status');
const transport = element('transport');
const serial = element('serial');
const command = element('serial-command');
const send = element('serial-send');
const readings = ['imu1', 'imu2', 'gnss'];
let worker;
let freshness;
let positionFreshness;
let samples;
let mapReplies;
let recording;
const scenario = element('scenario');
const speed = element('speed');
const rates = [1, 2, 5, 10, 20, 50, 100, Infinity];
const playbackRate = () => rates[Number(speed.value)];
let pointerId = null;
let lastPoint;
let serialOutput = '';

document.body.classList.toggle('embedded', window.self !== window.top);

function state(phase, message) {
    status.dataset.phase = phase;
    status.textContent = message;
    panel.dataset.interactive = ['ready', 'pairing', 'paired'].includes(phase);
    command.disabled = send.disabled = ['booting', 'complete', 'error'].includes(phase);
    if (phase === 'pairing') status.dataset.qrScanned = 'true';
}

function renderSerial(output) {
    const follow = serial.scrollHeight - serial.clientHeight - serial.scrollTop <= 2;
    serialOutput = (serialOutput + output).slice(-24576);
    // Keep the raw tail so a VT100 sequence split across batches is still removed.
    serial.textContent = serialOutput.replace(/\x1b\[[0-?]*[ -/]*[@-~]|\x1b(?:\[[0-?]*[ -/]*)?$|\r/g, '');
    if (follow) serial.scrollTop = serial.scrollHeight;
}

function sample(source, id, value) {
    element(`${id}-state`).textContent = source.state === 'live' ? 'Live' : source.state;
    element(id).textContent = source.state === 'live' ? value(source) : '—';
    if (source.state === 'live') element(id).dataset.sequence = source.seq;
    else delete element(id).dataset.sequence;
}

function formatTime(us) {
    const seconds = Math.floor(us / 1000000);
    return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}

function renderTelemetry(data) {
    samples++;
    if (element('count').dataset.sensorCounts === '0,0,0') {
        element('count').textContent = `${samples} ${samples === 1 ? 'sample' : 'samples'}`;
    }
    element('count').dataset.samples = samples;
    const acceleration = source => `${source.accel_mps2.map(number => number.toFixed(2)).join(' / ')} m/s²`;
    sample(data.imu[0], 'imu1', acceleration);
    sample(data.imu[1], 'imu2', acceleration);
    sample(data.gnss, 'gnss', source => `${source.lat_deg.toFixed(6)}°, ${source.lon_deg.toFixed(6)}°`);
    companionMap.update(data);
    if (recording && data.imu[0].state === 'live') {
        const elapsed = Math.min(recording.duration, (data.imu[0].seq - 1) * recording.period);
        element('replay').value = elapsed / recording.duration;
        element('replay-time').textContent = `${formatTime(elapsed)} / ${formatTime(recording.duration)}`;
    }
    transport.textContent = 'Authenticated · TLS 1.2 PSK over GATT';
    clearTimeout(freshness);
    freshness = setTimeout(() => {
        for (const id of readings) sample({ state: 'Stale' }, id);
        companionMap.summaryUnavailable();
        transport.textContent = 'Waiting for fresh BLE telemetry';
    }, 2500);
}

function renderSensorCounts(sensorCounts) {
    if (!sensorCounts?.some(Boolean)) return;
    const count = element('count');
    count.dataset.sensorCounts = sensorCounts.join(',');
    count.textContent = `${samples} summaries · ${sensorCounts.reduce((sum, n) => sum + n, 0)} sensor readings`;
}

function failed(message) {
    worker?.terminate();
    worker = undefined;
    clearTimeout(freshness);
    clearTimeout(positionFreshness);
    for (const id of readings) sample({ state: '' }, id);
    companionMap.unavailable();
    transport.textContent = 'Link unavailable';
    state('error', message);
}

function start() {
    worker?.terminate();
    clearTimeout(freshness);
    clearTimeout(positionFreshness);
    pointerId = null;
    delete status.dataset.qrScanned;
    paint.clearRect(0, 0, panel.width, panel.height);
    serialOutput = '';
    serial.textContent = '';
    command.value = '';
    samples = 0;
    mapReplies = 0;
    recording = undefined;
    const drive = scenario.value === 'drive';
    companionMap.reset();
    element('companion-map').hidden = !drive;
    element('sensor-readings').open = !drive;
    element('engine').textContent = drive ? 'WebAssembly · NuttX SIM' : 'ESP32-S3 · NuttX';
    element('serial-form').hidden = drive;
    for (const id of ['replay-row', 'speed-label', 'drive-help']) element(id).hidden = !drive;
    element('replay').value = 0;
    element('replay-time').textContent = '0:00 / 35:48';
    element('map-title').textContent = drive ? 'Recorded map replies' : 'Mock map replies';
    element('map-count').dataset.count = 0;
    element('map-count').textContent = '0 sent';
    element('map-tile').textContent = 'Open MAP on the device after pairing.';
    element('count').textContent = '0 samples';
    element('count').dataset.samples = 0;
    element('count').dataset.sensorCounts = '0,0,0';
    element('cores').textContent = 'Starting';
    element('cores').dataset.count = 0;
    for (const id of readings) sample({ state: '' }, id);
    transport.textContent = 'Waiting for pairing';
    state('booting', 'Booting NuttX…');

    const url = new URL(drive ? './sim-worker.mjs' : './worker.mjs', import.meta.url);
    if (drive) {
        url.searchParams.set('mode', 'drive');
        url.searchParams.set('rate', String(playbackRate()));
    }
    const active = new Worker(url, { type: 'module' });
    worker = active;
    active.onerror = event => { if (worker === active) failed(event.message); };
    active.onmessage = ({ data }) => {
        if (worker !== active) return;
        switch (data.type) {
        case 'state': {
            const message = {
                tracker: 'Starting Motion Tracker…', ready: 'Touchscreen ready',
                pairing: 'Firmware QR scanned. Pairing over BLE…', paired: 'Paired over BLE',
            }[data.phase];
            state(data.phase, message);
            break;
        }
        case 'frame':
            paint.putImageData(new ImageData(new Uint8ClampedArray(data.buffer), panel.width, panel.height), 0, 0);
            break;
        case 'device': {
            const core = element('cores');
            core.textContent = `${data.cores} ${drive ? 'simulated' : 'emulated'} ${data.cores === 1 ? 'core' : 'cores'}`;
            core.dataset.count = data.cores;
            core.dataset.h4Tx = data.h4Tx;
            core.dataset.h4Rx = data.h4Rx;
            renderSensorCounts(data.sensorCounts);
            break;
        }
        case 'console': renderSerial(data.output); break;
        case 'sample': renderTelemetry(data.sample); break;
        case 'position':
            companionMap.updatePosition(data.position);
            clearTimeout(positionFreshness);
            positionFreshness = setTimeout(() => companionMap.positionUnavailable(), 1000);
            break;
        case 'recording': recording = data; break;
        case 'map-assets': companionMap.load(data.map, data.bytes); break;
        case 'tile':
            if (!data.available) {
                element('map-tile').textContent = 'Map unavailable for this position';
                break;
            }
            mapReplies++;
            element('map-count').dataset.count = mapReplies;
            element('map-count').textContent = `${mapReplies} sent`;
            element('map-tile').textContent = `Zoom ${data.key[0]} · tile ${data.key[1]}, ${data.key[2]}`;
            break;
        case 'complete':
            clearTimeout(freshness);
            clearTimeout(positionFreshness);
            renderSensorCounts(data.sensorCounts);
            state('complete', 'Recording complete');
            companionMap.complete();
            element('replay').value = 1;
            if (recording) {
                const duration = formatTime(recording.duration);
                element('replay-time').textContent = `${duration} / ${duration}`;
            }
            for (const id of readings) element(`${id}-state`).textContent = 'Finished';
            transport.textContent = 'Recording complete · BLE session closed';
            break;
        case 'firmware-exit':
            if (status.dataset.phase !== 'complete') failed(`Firmware exited (status ${data.status})`);
            break;
        case 'error': failed(data.message); break;
        }
    };
}

function locationOnPanel(event) {
    const bounds = panel.getBoundingClientRect();
    return {
        x: Math.max(0, Math.min(panel.width - 1, Math.floor(
            (event.clientX - bounds.left - panel.clientLeft) * panel.width / panel.clientWidth))),
        y: Math.max(0, Math.min(panel.height - 1, Math.floor(
            (event.clientY - bounds.top - panel.clientTop) * panel.height / panel.clientHeight))),
    };
}

function contact(kind, point) {
    worker?.postMessage({ type: 'touch', contact: kind, ...point });
}

panel.addEventListener('pointerdown', event => {
    if (pointerId !== null || !event.isPrimary || event.button !== 0 || panel.dataset.interactive !== 'true') return;
    event.preventDefault();
    pointerId = event.pointerId;
    panel.setPointerCapture(pointerId);
    lastPoint = locationOnPanel(event);
    contact(0, lastPoint);
});
panel.addEventListener('pointermove', event => {
    if (event.pointerId !== pointerId) return;
    lastPoint = locationOnPanel(event);
    contact(2, lastPoint);
});
function release(event, point) {
    if (event.pointerId !== pointerId) return;
    pointerId = null;
    contact(1, point);
}
panel.addEventListener('pointerup', event => release(event, locationOnPanel(event)));
panel.addEventListener('pointercancel', event => release(event, lastPoint));
panel.addEventListener('lostpointercapture', event => release(event, lastPoint));

element('restart').addEventListener('click', start);
scenario.addEventListener('change', start);
speed.addEventListener('input', () => {
    const rate = playbackRate();
    const label = rate === Infinity ? 'Max' : `${rate}×`;
    element('speed-value').value = label;
    speed.setAttribute('aria-valuetext', label);
    if (scenario.value === 'drive' && status.dataset.phase !== 'complete') {
        worker?.postMessage({ type: 'pacing', rate });
    }
});
serial.closest('details').addEventListener('toggle', event => {
    if (event.currentTarget.open) serial.scrollTop = serial.scrollHeight;
});
element('serial-form').addEventListener('submit', event => {
    event.preventDefault();
    if (command.disabled || !command.value.trim()) return;
    serial.scrollTop = serial.scrollHeight;
    worker?.postMessage({ type: 'command', command: command.value });
    command.value = '';
    command.focus();
});
start();
