import { decodeTile, recordedTiles, side } from './map-tile.mjs';
import { MapboxView } from './mapbox-view.mjs';

const historyLimit = 4096;
const maxGapUs = 2_500_000;
const mapLatitude = 85.05112878;
const emptyColor = '#293943';

function position(source, timestamp, imu) {
    if (!Number.isSafeInteger(timestamp) || timestamp < 0
        || !Number.isFinite(source?.lat_deg) || Math.abs(source.lat_deg) > mapLatitude
        || !Number.isFinite(source?.lon_deg) || Math.abs(source.lon_deg) > 180) return null;
    return { time: timestamp, lat: source.lat_deg, lon: source.lon_deg, imu };
}

export function fusedPoint(sample) {
    const selected = sample.position;
    if (selected?.imu !== 1 && selected?.imu !== 2) return null;
    return position(selected, selected.timestamp_us, selected.imu);
}

export function gnssPoint(sample) {
    const fix = sample.gnss;
    if (fix?.state !== 'live' || !Number.isSafeInteger(fix.received_ms)) return null;
    // Legacy summaries carry milliseconds on the same device clock.
    return position(fix, fix.received_ms * 1000, null);
}

function project(point, zoom) {
    const world = 2 ** zoom;
    return {
        ...point,
        x: (point.lon + 180) / 360 * world,
        y: (1 - Math.asinh(Math.tan(point.lat * Math.PI / 180)) / Math.PI) * world / 2,
    };
}

// One point per advancing device timestamp. Missing data, a source change or
// a time discontinuity ends the segment, and old repeated summaries cannot
// resurrect a position after its availability has expired.
export class RouteTrace {
    points = [];
    latest = null;
    #gap = true;
    #courseAnchor;
    #heading = null;

    push(point, zoom) {
        if (!point) {
            this.#gap = true;
            this.latest = null;
            return;
        }
        const previous = this.points.at(-1);
        if (previous && (point.time < previous.time || (point.time === previous.time && point.imu === previous.imu))) {
            if (point.time === previous.time && point.imu === previous.imu && !this.#gap) {
                if (point.lat === previous.lat && point.lon === previous.lon) return;
                // GNSS can correct the estimate at the current IMU epoch.
                const corrected = project(point, zoom);
                corrected.start = previous.start;
                corrected.heading = previous.heading;
                if (this.#courseAnchor?.time === corrected.time) this.#courseAnchor = corrected;
                this.points[this.points.length - 1] = corrected;
                this.latest = corrected;
                return;
            }
            this.#gap = true;
            this.latest = null;
            return;
        }
        if (this.points.length === historyLimit) {
            // Retain the full route at higher navigation rates. Preserve both
            // ends of discontinuities while reducing older detail.
            const compact = this.points.filter((point, index, points) =>
                point.start || points[index + 1]?.start || index % 2 === 0 || index === points.length - 1);
            this.points = compact.length < historyLimit ? compact : compact.slice(historyLimit / 4);
            this.points[0].start = true;
        }
        const next = project(point, zoom);
        next.start = this.#gap || next.imu !== previous?.imu
            || next.time - previous?.time > maxGapUs
            || Math.abs(next.x - previous?.x) > 2 ** (zoom - 1);
        if (next.start) {
            this.#courseAnchor = next;
            this.#heading = null;
        } else {
            const dx = next.x - this.#courseAnchor.x;
            const north = this.#courseAnchor.y - next.y;
            const metresPerTile = 40075016.7 * Math.cos(next.lat * Math.PI / 180) / 2 ** zoom;
            // Accumulate small displacements instead of rotating on receiver jitter.
            if (Math.hypot(dx, north) * metresPerTile >= 0.75) {
                this.#heading = (Math.atan2(dx, north) * 180 / Math.PI + 360) % 360;
                this.#courseAnchor = next;
            }
        }
        next.heading = this.#heading;
        this.points.push(next);
        this.latest = next;
        this.#gap = false;
    }

    get segments() { return this.points.reduce((count, point) => count + Number(point.start), 0); }
}

// Rasterize the finite bundled tile region once. Draw a neutral background
// outside its coverage; never invent roads or request external map services.
function buildAtlas(map, buffer) {
    const zoom = map.zoom;
    const keys = Object.keys(map.tiles).map(key => key.split('/').map(Number));
    if (!Number.isInteger(zoom) || zoom < 15 || zoom > 18 || !keys.length
        || keys.length > 256 || keys.some(key => key.length !== 3 || key[0] !== zoom
            || !Number.isInteger(key[1]) || !Number.isInteger(key[2])
            || key[1] < 0 || key[2] < 0 || key[1] >= 2 ** zoom || key[2] >= 2 ** zoom)) {
        throw new Error('Invalid recorded map index');
    }
    const minX = Math.min(...keys.map(key => key[1]));
    const minY = Math.min(...keys.map(key => key[2]));
    const maxX = Math.max(...keys.map(key => key[1])) + 1;
    const maxY = Math.max(...keys.map(key => key[2])) + 1;
    if ((maxX - minX) * (maxY - minY) > 256 || Math.max(maxX - minX, maxY - minY) > 32) {
        throw new Error('Recorded map exceeds atlas limit');
    }
    const canvas = document.createElement('canvas');
    canvas.width = (maxX - minX) * side;
    canvas.height = (maxY - minY) * side;
    const context = canvas.getContext('2d');
    context.fillStyle = emptyColor;
    context.fillRect(0, 0, canvas.width, canvas.height);
    const reply = recordedTiles(map.tiles, new Uint8Array(buffer));
    for (const key of keys) {
        const rgba = decodeTile(reply(key), key);
        context.putImageData(new ImageData(rgba, side, side), (key[1] - minX) * side, (key[2] - minY) * side);
    }
    return { zoom, canvas, minX, minY, maxX, maxY, tiles: map.tiles };
}

function viewport(atlas, canvas, points) {
    let { minX, minY, maxX, maxY } = atlas;
    if (points.length) {
        minX = maxX = points[0].x;
        minY = maxY = points[0].y;
        for (const { x, y } of points) {
            minX = Math.min(minX, x);
            minY = Math.min(minY, y);
            maxX = Math.max(maxX, x);
            maxY = Math.max(maxY, y);
        }
    }
    // Fit both tracks with a little context, retaining at least two tiles
    // across either dimension when the tracker is stationary.
    const scale = Math.min(canvas.width / Math.max(2, maxX - minX + 0.6),
                           canvas.height / Math.max(2, maxY - minY + 0.6));
    const left = (minX + maxX) / 2 - canvas.width / scale / 2;
    const top = (minY + maxY) / 2 - canvas.height / scale / 2;
    return { scale, x: value => (value - left) * scale, y: value => (value - top) * scale };
}

function drawTrace(context, points, view, color, dashed) {
    context.beginPath();
    for (const point of points) {
        const x = view.x(point.x);
        const y = view.y(point.y);
        if (point.start) context.moveTo(x, y);
        else context.lineTo(x, y);
    }
    context.lineJoin = 'round';
    context.lineCap = dashed ? 'butt' : 'round';
    context.setLineDash(dashed ? [6, 7] : []);
    context.strokeStyle = '#ffffff';
    context.lineWidth = dashed ? 2.5 : 3.5;
    context.stroke();
    context.strokeStyle = color;
    context.lineWidth = dashed ? 1.5 : 2.5;
    context.stroke();
    context.setLineDash([]);
    // A segment may contain only one fix. Keep that point visible, too.
    for (let i = 0; i < points.length; i++) {
        if (points[i].start && (!points[i + 1] || points[i + 1].start)) {
            drawMarker(context, points[i], view, color, 2);
        }
    }
}

function drawMarker(context, point, view, color, radius, heading = null) {
    if (!point) return;
    context.save();
    context.translate(view.x(point.x), view.y(point.y));
    context.beginPath();
    if (heading === null) {
        context.arc(0, 0, radius, 0, 2 * Math.PI);
    } else {
        context.rotate(heading * Math.PI / 180);
        context.moveTo(0, -radius * 1.4);
        context.lineTo(radius, radius);
        context.lineTo(0, radius * 0.55);
        context.lineTo(-radius, radius);
        context.closePath();
    }
    context.fillStyle = color;
    context.fill();
    context.strokeStyle = '#ffffff';
    context.lineWidth = 1.5;
    context.stroke();
    context.restore();
}

export class CompanionMap {
    #canvas;
    #position;
    #coordinates;
    #mapbox;
    #atlas;
    #fused = new RouteTrace();
    #raw = new RouteTrace();
    #timer;
    #streaming = false;
    #finished = false;

    constructor(canvas, status, coordinates) {
        this.#canvas = canvas;
        this.#position = status;
        this.#coordinates = coordinates;
        const element = id => document.getElementById(id);
        this.#mapbox = new MapboxView(element('mapbox-route'), element('map-controls'),
            element('follow-position'), element('fit-route'), () => this.#draw());
        const root = document.documentElement;
        new MutationObserver(() => {
            this.#mapbox.setTheme(root.dataset.theme);
            this.#draw();
        }).observe(root, { attributes: true, attributeFilter: ['data-theme'] });
    }

    reset() {
        if (this.#timer !== undefined) cancelAnimationFrame(this.#timer);
        this.#timer = undefined;
        this.#mapbox.reset();
        this.#atlas = undefined;
        this.#fused = new RouteTrace();
        this.#raw = new RouteTrace();
        this.#finished = false;
        this.#streaming = false;
        this.#canvas.getContext('2d').clearRect(0, 0, this.#canvas.width, this.#canvas.height);
        for (const key of Object.keys(this.#canvas.dataset)) delete this.#canvas.dataset[key];
        this.#position.textContent = 'Waiting for map and position';
        this.#coordinates.textContent = '—';
    }

    load(map, bytes) {
        try {
            this.#atlas = buildAtlas(map, bytes);
            this.#draw();
            const { zoom, minX, minY, maxX, maxY } = this.#atlas;
            const world = 2 ** zoom;
            this.#mapbox.open([(minX + maxX) / 2 / world * 360 - 180,
                Math.atan(Math.sinh(Math.PI * (1 - (minY + maxY) / world))) * 180 / Math.PI]);
        } catch (error) {
            console.warn('Companion map unavailable', error);
            this.#position.textContent = 'Recorded map unavailable';
        }
    }

    update(sample) {
        if (!this.#atlas || this.#finished) return;
        const fused = fusedPoint(sample);
        if (!this.#streaming || fused) this.#fused.push(fused, this.#atlas.zoom);
        this.#raw.push(gnssPoint(sample), this.#atlas.zoom);
        this.#scheduleDraw();
    }

    updatePosition(position) {
        if (!this.#atlas || this.#finished) return;
        this.#streaming = true;
        this.#fused.push(fusedPoint({ position }), this.#atlas.zoom);
        this.#scheduleDraw();
    }

    #scheduleDraw() {
        // Coalesce only when multiple real positions arrive within one browser refresh.
        if (this.#timer === undefined) this.#timer = requestAnimationFrame(() => this.#draw());
    }

    summaryUnavailable() {
        if (!this.#streaming) this.#fused.push(null);
        this.#raw.push(null);
        this.#scheduleDraw();
    }

    positionUnavailable() {
        this.#fused.push(null);
        this.#scheduleDraw();
    }

    unavailable() {
        this.#fused.push(null);
        this.#raw.push(null);
        this.#draw();
    }

    complete() {
        this.#finished = true;
        this.#draw();
    }

    #draw() {
        if (this.#timer !== undefined) cancelAnimationFrame(this.#timer);
        this.#timer = undefined;
        if (!this.#atlas) return;
        const atlas = this.#atlas;
        const canvas = this.#canvas;
        const raw = this.#finished ? this.#raw.points.at(-1) : this.#raw.latest;
        const fused = this.#finished ? this.#fused.points.at(-1) : this.#fused.latest;
        if (this.#mapbox.ready) {
            this.#mapbox.render(this.#fused.points, this.#raw.points, fused, raw);
        } else {
            const context = canvas.getContext('2d');
            const view = viewport(atlas, canvas, [...this.#raw.points, ...this.#fused.points]);
            const root = document.documentElement;
            const dark = root.dataset.theme === 'dark';
            const colors = getComputedStyle(root);
            const fusedColor = colors.getPropertyValue('--fused-track').trim();
            const rawColor = colors.getPropertyValue('--raw-track').trim();
            context.fillStyle = dark ? emptyColor : '#e4e9ee';
            context.fillRect(0, 0, canvas.width, canvas.height);
            // Reuse the same offline geographic tiles in the selected scheme.
            context.drawImage(atlas.canvas, view.x(atlas.minX), view.y(atlas.minY),
                              (atlas.maxX - atlas.minX) * view.scale, (atlas.maxY - atlas.minY) * view.scale);
            if (dark) {
                context.fillStyle = 'rgba(0, 0, 0, 0.62)';
                context.fillRect(0, 0, canvas.width, canvas.height);
            }
            // Leave the fused line visible in the gaps of the narrower dashed raw line.
            drawTrace(context, this.#fused.points, view, fusedColor, false);
            drawTrace(context, this.#raw.points, view, rawColor, true);
            drawMarker(context, fused, view, fusedColor, 7, fused?.heading ?? null);
            drawMarker(context, raw, view, rawColor, 4, raw?.heading ?? null);
        }
        canvas.dataset.rawPoints = this.#raw.points.length;
        canvas.dataset.fusedPoints = this.#fused.points.length;
        canvas.dataset.rawSegments = this.#raw.segments;
        canvas.dataset.fusedSegments = this.#fused.segments;
        canvas.dataset.fusedMarker = !!fused;
        canvas.dataset.rawMarker = !!raw;
        if (fused) {
            const key = [atlas.zoom, Math.floor(fused.x), Math.floor(fused.y)].join('/');
            this.#position.textContent = (this.#finished ? 'Last fused position' : 'Fused position')
                + ` · IMU ${fused.imu}` + (this.#mapbox.ready || atlas.tiles[key] ? '' : ' · Outside map coverage');
            this.#coordinates.textContent = `${fused.lat.toFixed(6)}°, ${fused.lon.toFixed(6)}°`;
        } else {
            this.#position.textContent = this.#fused.points.length || this.#finished
                ? 'Fused position unavailable' : 'Waiting for fused position';
            this.#coordinates.textContent = '—';
        }
    }
}
