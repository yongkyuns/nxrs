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
        document.head.append(css);
        const script = document.createElement('script');
        script.src = cdn + 'mapbox-gl.js';
        script.integrity = 'sha384-JtkW1phjoQQ9v/h8eJbt/HsRacReZIKqftp2C6M2mlFylVJ59nhlImpIZLjxmn59';
        script.crossOrigin = 'anonymous';
        script.onload = () => resolve(globalThis.mapboxgl);
        script.onerror = () => { script.remove(); css.remove(); library = undefined; reject(new Error('Mapbox library unavailable')); };
        document.head.append(script);
    });
    return library;
}

const coordinate = point => [point.lon, point.lat];

export function routeFeatures(points, current) {
    const features = [];
    let segment = [];
    function flush() {
        if (!segment.length) return;
        const geometry = segment.length === 1
            ? { type: 'Point', coordinates: segment[0] }
            : { type: 'LineString', coordinates: segment };
        features.push({ type: 'Feature', properties: { current: false }, geometry });
        segment = [];
    }
    for (const point of points) {
        if (point.start) flush();
        segment.push(coordinate(point));
    }
    flush();
    if (current) features.push({ type: 'Feature', properties: { current: true },
        geometry: { type: 'Point', coordinates: coordinate(current) } });
    return { type: 'FeatureCollection', features };
}

export class MapboxView {
    #map;
    #generation = 0;
    #timeout;
    #points = [];
    #center;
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
        this.#map?.remove();
        this.#map = undefined;
        this.ready = false;
        this.container.hidden = this.controls.hidden = true;
        delete this.container.dataset.ready;
        this.follow.checked = true;
        this.#points = [];
        this.#center = undefined;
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
                style: 'mapbox://styles/mapbox/streets-v12', center, zoom: 15,
                projection: 'mercator', attributionControl: true });
            map.addControl(new gl.NavigationControl(), 'top-right');
            for (const event of ['dragstart', 'zoomstart', 'rotatestart', 'pitchstart']) {
                map.on(event, e => { if (e.originalEvent) this.follow.checked = false; });
            }
            map.on('error', e => {
                const status = e.error?.status;
                // Recover the bundled map if credentials or a map source fail.
                // An individual missing tile (404) can be normal coverage.
                if (status === 401 || status === 403 || (e.sourceId && status !== 404)) fallback();
            });
            map.once('load', () => {
                if (!current()) return;
                clearTimeout(this.#timeout);
                for (const [id, color, width] of [['fused', '#086c65', 5], ['raw', '#c44a13', 3]]) {
                    map.addSource(id, { type: 'geojson', data: routeFeatures([], null) });
                    const paint = { 'line-color': color, 'line-width': width };
                    if (id === 'raw') paint['line-dasharray'] = [2, 2];
                    map.addLayer({ id: `${id}-line`, source: id, type: 'line', paint });
                }
                for (const [id, color, radius] of [['fused', '#086c65', 7], ['raw', '#c44a13', 4]]) {
                    map.addLayer({ id: `${id}-position`, source: id, type: 'circle',
                        filter: ['==', ['geometry-type'], 'Point'], paint: {
                            'circle-color': color, 'circle-radius': ['case', ['get', 'current'], radius, 2],
                            'circle-stroke-color': '#fff', 'circle-stroke-width': 1.5,
                        } });
                }
                this.ready = true;
                this.container.dataset.ready = 'true';
                this.controls.hidden = false;
                this.redraw();
            });
        } catch { fallback(); }
    }

    render(fusedPoints, rawPoints, fused, raw) {
        if (!this.ready) return;
        this.#points = [...fusedPoints, ...rawPoints];
        this.#map.getSource('fused').setData(routeFeatures(fusedPoints, fused));
        this.#map.getSource('raw').setData(routeFeatures(rawPoints, raw));
        const target = fused ?? raw;
        if (this.follow.checked && target && (target.lat !== this.#center?.lat || target.lon !== this.#center?.lon)) {
            this.#map.jumpTo({ center: coordinate(target) });
            this.#center = target;
        }
    }
}
