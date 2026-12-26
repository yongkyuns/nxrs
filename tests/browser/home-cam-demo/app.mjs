const element = id => document.getElementById(id);
document.body.classList.toggle('embedded', window.self !== window.top);
const quality = element('quality'), run = element('run'), stop = element('stop');
const status = element('status'), progress = element('progress'), serial = element('console');
const canvas = element('video'), context = canvas.getContext('2d');
let manifest, worker, latest, drawing = false, generation = 0, total = 0;

function state(phase, text) {
    status.dataset.phase = phase;
    status.textContent = text;
    const active = ['downloading', 'booting', 'streaming'].includes(phase);
    quality.disabled = active;
    run.disabled = active || !manifest;
    stop.disabled = !active;
}

function end(phase, message) {
    worker?.terminate();
    worker = undefined;
    if (phase !== 'complete') {
        generation++;
        latest = undefined;
    }
    state(phase, message);
}

// Decode one frame at a time. A slow browser retains only the newest preview.
async function draw() {
    if (drawing) return;
    drawing = true;
    try {
        while (latest) {
            const frame = latest;
            latest = undefined;
            try {
                const image = await createImageBitmap(new Blob([frame.bytes], { type: 'image/jpeg' }));
                try {
                    if (image.width !== manifest.width || image.height !== manifest.height) throw new Error('Unexpected decoded image size');
                    if (frame.generation === generation) {
                        context.drawImage(image, 0, 0);
                        canvas.dataset.sequence = frame.sequence;
                        element('sequence').textContent = frame.sequence;
                        element('size').textContent = `${frame.bytes.length.toLocaleString()} B`;
                    }
                } finally { image.close(); }
            } catch (error) {
                if (frame.generation === generation) end('error', String(error));
            }
        }
    } finally { drawing = false; }
}

function start() {
    generation++;
    latest = undefined;
    context.clearRect(0, 0, canvas.width, canvas.height);
    delete canvas.dataset.sequence;
    total = 0;
    serial.textContent = '';
    element('count').textContent = `0 / ${manifest.frames} frames`;
    for (const id of ['sequence', 'size', 'mean']) element(id).textContent = '—';
    progress.max = manifest.frames;
    progress.value = 0;
    state('downloading', 'Downloading firmware…');
    const active = new Worker('./worker.mjs', { type: 'module' });
    worker = active;
    active.onmessage = ({ data }) => {
        if (worker !== active) return;
        if (data.type === 'state') {
            if (data.phase === 'complete') end('complete', 'Playback complete · camera stopped');
            else state(data.phase, data.phase === 'booting' ? 'Booting NuttX…' : 'Receiving JPEG frames…');
        } else if (data.type === 'frame') {
            total += data.bytes.length;
            progress.value = data.count;
            element('count').textContent = `${data.count} / ${manifest.frames} frames`;
            element('mean').textContent = `${Math.round(total / data.count).toLocaleString()} B`;
            latest = { ...data, generation };
            draw();
        } else if (data.type === 'console') {
            serial.textContent = (serial.textContent + data.output).slice(-12000);
            serial.scrollTop = serial.scrollHeight;
        } else if (data.type === 'error') end('error', data.message);
    };
    active.onerror = error => { if (worker === active) end('error', error.message); };
    active.postMessage({ manifest, quality: Number(quality.value) });
}

run.addEventListener('click', start);
stop.addEventListener('click', () => end('stopped', 'Stopped'));
window.addEventListener('pagehide', () => worker?.terminate());
try {
    const response = await fetch('./manifest.json');
    if (!response.ok) throw new Error(`Could not load firmware details (${response.status})`);
    manifest = await response.json();
    state('ready', 'Ready');
} catch (error) { state('error', String(error)); }
