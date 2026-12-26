// The website can supply a public Mapbox token. Offline tests keep the
// bundled geographic map, and both views consume the same route history.
const cdn = 'https://api.mapbox.com/mapbox-gl-js/v3.37.0/';
let library;

function loadLibrary() {
    if (!library) library = new Promise((resolve, reject) => {
        const css = document.createElement('link');
        css.rel = 'stylesheet';
        css.href = cdn + 'mapbox-gl.css';
        css.integrity = 'sha384-JDtzyVYFa2AzNGCcnCo74mTOJWa214VwjwvLD20IXDI47mOJdnX7C3pdOU9i45ch';
        css.crossOrigin = 'anonymous';
        const script = document.createElement('script');
        script.src = cdn + 'mapbox-gl.js';
        script.integrity = 'sha384-JtkW1phjoQQ9v/h8eJbt/HsRacReZIKqftp2C6M2mlFylVJ59nhlImpIZLjxmn59';
        script.crossOrigin = 'anonymous';
        let loaded = 0;
        css.onload = script.onload = () => { if (++loaded === 2) resolve(globalThis.mapboxgl); };
        css.onerror = script.onerror = () => {
            script.remove(); css.remove(); library = undefined;
            reject(new Error('Mapbox library unavailable'));
        };
        document.head.append(css, script);
    });
    return library;
}

const coordinate = point => [point.lon, point.lat];
const mapStyle = theme => `mapbox://styles/mapbox/${theme === 'dark' ? 'dark' : 'light'}-v11`;

export function routeFeatures(points) {
    const features = [];
    let segment = [];
    function flush() {
        if (!segment.length) return;
        const geometry = segment.length === 1
            ? { type: 'Point', coordinates: segment[0] }
            : { type: 'LineString', coordinates: segment };
        features.push({ type: 'Feature', properties: {}, geometry });
        segment = [];
    }
    for (const point of points) {
        if (point.start) flush();
        segment.push(coordinate(point));
    }
    flush();
    return { type: 'FeatureCollection', features };
}

export class MapboxView {
    #map;
    #generation = 0;
    #timeout;
    #points = [];
    #center;
    #markers = {};
    #routeEnds = {};
    #theme = document.documentElement.dataset.theme;
    ready = false;

    constructor(container, controls, follow, fit, redraw) {
        this.container = container;
        this.controls = controls;
        this.follow = follow;
        this.redraw = redraw;
        follow.addEventListener('change', () => { this.#center = undefined; redraw(); });
        fit.addEventListener('click', () => {
            if (!this.ready || !this.#points.length) return;
            follow.checked = false;
            this.#center = undefined;
            const bounds = new globalThis.mapboxgl.LngLatBounds();
            for (const point of this.#points) bounds.extend(coordinate(point));
            this.#map.fitBounds(bounds, { padding: 32, maxZoom: 16, duration: 0 });
        });
    }

    reset() {
        ++this.#generation;
        clearTimeout(this.#timeout);
        for (const marker of Object.values(this.#markers)) marker.remove();
        this.#markers = {};
        this.#map?.remove();
        this.#map = undefined;
        this.ready = false;
        this.container.hidden = this.controls.hidden = true;
        delete this.container.dataset.ready;
        this.follow.checked = true;
        this.#points = [];
        this.#center = undefined;
    }

    setTheme(theme) {
        if (theme === this.#theme) return;
        this.#theme = theme;
        if (!this.#map) return;
        this.ready = false;
        delete this.container.dataset.ready;
        this.controls.hidden = true;
        this.#center = undefined;
        clearTimeout(this.#timeout);
        this.#timeout = setTimeout(() => { this.reset(); this.redraw(); }, 15000);
        this.#map.setStyle(mapStyle(theme), { diff: false });
    }

    async open(center) {
        const generation = this.#generation;
        const current = () => generation === this.#generation;
        const fallback = () => { if (current()) { this.reset(); this.redraw(); } };
        try {
            const { token } = await fetch('./mapbox-config.json').then(response => response.json());
            if (!current() || !/^pk\.[\w-]+\.[\w-]+$/.test(token)) return;
            this.#timeout = setTimeout(fallback, 15000);
            const gl = await loadLibrary();
            if (!current()) return;
            if (!gl.supported()) { fallback(); return; }
            this.container.hidden = false;
            const map = this.#map = new gl.Map({ container: this.container, accessToken: token,
                style: mapStyle(this.#theme), center, zoom: 15,
                projection: 'mercator', attributionControl: true });
            map.addControl(new gl.NavigationControl(), 'top-right');
            map.on('dragstart', e => {
                if (e.originalEvent && (e.originalEvent.touches?.length ?? 1) === 1 && !map.isZooming()) this.follow.checked = false;
            });
            map.on('zoomend', () => {
                if (this.follow.checked && this.ready) {
                    this.#center = undefined;
                    this.redraw();
                }
            });
            map.on('error', e => {
                const status = e.error?.status;
                // Recover the bundled map if credentials or a map source fail.
                // An individual missing tile (404) can be normal coverage.
                if (status === 401 || status === 403 || (e.sourceId && status !== 404)) fallback();
            });
            map.on('style.load', () => {
                if (!current()) return;
                clearTimeout(this.#timeout);
                const colors = getComputedStyle(document.documentElement);
                const fused = colors.getPropertyValue('--fused-track').trim();
                const raw = colors.getPropertyValue('--raw-track').trim();
                for (const [id, color, width] of [['fused', fused, 3], ['raw', raw, 1.8]]) {
                    map.addSource(id, { type: 'geojson', data: routeFeatures([]) });
                    const paint = { 'line-color': color, 'line-width': width };
                    if (id === 'raw') paint['line-dasharray'] = [2, 2];
                    map.addLayer({ id: `${id}-line`, source: id, type: 'line', paint });
                }
                for (const [id, color] of [['fused', fused], ['raw', raw]]) {
                    map.addLayer({ id: `${id}-position`, source: id, type: 'circle',
                        filter: ['==', ['geometry-type'], 'Point'], paint: {
                            'circle-color': color, 'circle-radius': 2,
                            'circle-stroke-color': '#fff', 'circle-stroke-width': 1.5,
                        } });
                }
                this.#routeEnds = {};
                this.ready = true;
                this.container.dataset.ready = 'true';
                this.controls.hidden = false;
                this.redraw();
            });
        } catch { fallback(); }
    }

    render(fusedPoints, rawPoints, fused, raw) {
        if (!this.ready) return;
        let changed = false;
        for (const [kind, points] of [['fused', fusedPoints], ['raw', rawPoints]]) {
            const end = points.at(-1);
            if (this.#routeEnds[kind] !== end) {
                this.#map.getSource(kind).setData(routeFeatures(points));
                this.#routeEnds[kind] = end;
                changed = true;
            }
        }
        if (changed) this.#points = [...fusedPoints, ...rawPoints];
        const target = fused ?? raw;
        if (this.follow.checked && target && !this.#map.isZooming() && (target.lat !== this.#center?.lat || target.lon !== this.#center?.lon)) {
            this.#map.jumpTo({ center: coordinate(target) });
            this.#center = target;
        }
        this.#updateMarker('fused', fused);
        this.#updateMarker('raw', raw);
    }

    #updateMarker(kind, point) {
        let marker = this.#markers[kind];
        if (!point) {
            if (marker) marker.getElement().hidden = true;
            return;
        }
        if (!marker) {
            const element = document.createElement('div');
            element.className = `map-position ${kind}`;
            element.setAttribute('role', 'img');
            element.setAttribute('aria-label', kind === 'fused' ? 'Fused position' : 'Raw GNSS position');
            marker = this.#markers[kind] = new globalThis.mapboxgl.Marker({ element, rotationAlignment: 'map', pitchAlignment: 'map' });
            marker.setLngLat(coordinate(point)).addTo(this.#map);
        }
        const element = marker.getElement();
        element.hidden = false;
        element.dataset.heading = point.heading !== null;
        marker.setLngLat(coordinate(point)).setRotation(point.heading ?? 0);
    }
}
