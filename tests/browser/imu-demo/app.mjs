const element = id => document.getElementById(id);
document.body.classList.toggle('embedded', window.self !== window.top);
const sensor = element('sensor');
const bus = element('bus');
const status = element('status');
const run = element('run');
const stop = element('stop');
const progress = element('progress');
const count = element('count');
const serial = element('console');
const palettes = ['--x', '--y', '--z'];
const plots = ['accel', 'gyro'];
let manifest;
let worker;
let samples = [];
let redraw = false;

function selected() {
    return manifest.variants[`${sensor.value}-${bus.value}`];
}

function state(phase, message) {
    status.dataset.phase = phase;
    status.textContent = message;
    const active = ['downloading', 'booting', 'initializing', 'playing'].includes(phase);
    sensor.disabled = bus.disabled = active;
    run.disabled = active || !manifest;
    stop.disabled = !active;
}

function reset() {
    if (!manifest) return;
    samples = [];
    serial.textContent = '';
    const variant = selected();
    element('driver').textContent = variant.driver;
    element('endpoint').textContent = variant.endpoint;
    element('wake').textContent = variant.wake === 'interrupt' ? 'GPIO interrupt' : 'Periodic FIFO';
    element('rate').textContent = `${variant.rate_millihz / 1000} Hz`;
    progress.max = variant.samples;
    progress.value = 0;
    count.textContent = `0 / ${variant.samples} samples`;
    for (const plot of plots) element(`${plot}-values`).textContent = 'X — · Y — · Z —';
    state('ready', 'Ready to boot');
    scheduleDraw();
}

function draw(plot, offset) {
    const canvas = element(plot);
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    if (!width || !height) return;
    const ratio = window.devicePixelRatio || 1;
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    const context = canvas.getContext('2d');
    context.scale(ratio, ratio);
    const css = getComputedStyle(document.documentElement);
    const color = name => css.getPropertyValue(name).trim();
    const left = 40, right = width - 9, top = 8, bottom = height - 24;
    const duration = manifest.recording.duration_s;
    let low = Infinity, high = -Infinity;
    for (const sample of samples) for (let axis = 0; axis < 3; axis++) {
        const value = sample[offset + axis];
        low = Math.min(low, value);
        high = Math.max(high, value);
    }
    if (!samples.length) { low = -1; high = 1; }
    const padding = Math.max((high - low) * .12, .005);
    low -= padding;
    high += padding;
    context.font = '11px system-ui, sans-serif';
    context.strokeStyle = color('--line');
    context.fillStyle = color('--muted');
    context.textAlign = 'right';
    for (let i = 0; i < 3; i++) {
        const y = top + i * (bottom - top) / 2;
        context.beginPath(); context.moveTo(left, y); context.lineTo(right, y); context.stroke();
        context.fillText((high - i * (high - low) / 2).toFixed(plot === 'accel' ? 1 : 2), left - 5, y + 4);
    }
    context.textAlign = 'center';
    for (let i = 0; i <= 4; i++) {
        const x = left + (right - left) * i / 4;
        context.beginPath(); context.moveTo(x, top); context.lineTo(x, bottom); context.stroke();
        context.fillText(`${duration * i / 4}`, x, bottom + 16);
    }
    if (!samples.length) return;
    const scale = selected().samples;
    for (let axis = 0; axis < 3; axis++) {
        context.strokeStyle = color(palettes[axis]);
        context.lineWidth = 1.4;
        context.beginPath();
        for (let i = 0; i < samples.length; i++) {
            const x = left + (right - left) * (samples[i][0] - 1) / scale;
            const y = bottom - (bottom - top) * (samples[i][offset + axis] - low) / (high - low);
            if (i === 0) context.moveTo(x, y);
            else context.lineTo(x, y);
        }
        context.stroke();
    }
}

function scheduleDraw() {
    if (redraw || !manifest) return;
    redraw = true;
    requestAnimationFrame(() => {
        redraw = false;
        draw('accel', 1);
        draw('gyro', 4);
    });
}

function end(phase, message) {
    worker?.terminate();
    worker = undefined;
    state(phase, message);
}

function receive(rows) {
    samples.push(...rows);
    const variant = selected();
    progress.value = samples.length;
    count.textContent = `${samples.length} / ${variant.samples} samples · ${(samples.length * 1000 / variant.rate_millihz).toFixed(1)} s`;
    const latest = samples.at(-1);
    for (const [index, plot] of plots.entries()) {
        const values = latest.slice(1 + index * 3, 4 + index * 3);
        element(`${plot}-values`).textContent = values.map((value, axis) => `${'XYZ'[axis]} ${value.toFixed(index ? 3 : 2)}`).join(' · ');
    }
    scheduleDraw();
}

function start() {
    reset();
    const variant = selected();
    state('downloading', 'Loading firmware and emulator…');
    const current = new Worker(new URL('./worker.mjs', import.meta.url), { type: 'module' });
    worker = current;
    current.onerror = event => {
        if (worker === current) end('error', event.message || 'Browser worker failed');
    };
    current.onmessage = ({ data }) => {
        if (worker !== current) return;
        if (data.type === 'state') {
            if (data.phase === 'booting') state('booting', 'Booting NuttX…');
            if (data.phase === 'initializing') state('initializing', 'Initializing IMU…');
            if (data.phase === 'playing') state('playing', 'Playing recorded measurements…');
            if (data.phase === 'complete') end('complete', 'Playback complete · firmware command succeeded');
        } else if (data.type === 'samples') {
            receive(data.samples);
        } else if (data.type === 'console') {
            serial.textContent = (serial.textContent + data.output).slice(-16000);
            serial.scrollTop = serial.scrollHeight;
        } else if (data.type === 'error') {
            end('error', data.message);
        }
    };
    current.postMessage(variant);
}

sensor.addEventListener('change', reset);
bus.addEventListener('change', reset);
run.addEventListener('click', start);
stop.addEventListener('click', () => end('stopped', 'Stopped'));
window.addEventListener('pagehide', () => worker?.terminate());
new ResizeObserver(scheduleDraw).observe(element('accel'));
new MutationObserver(scheduleDraw).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });

try {
    const response = await fetch('./manifest.json');
    if (!response.ok) throw new Error(`Could not load firmware choices (${response.status})`);
    manifest = await response.json();
    reset();
} catch (error) {
    state('error', String(error));
}
