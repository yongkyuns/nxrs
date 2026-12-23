// Offline mock map tiles using the NXM5 reply specified in shared/map/src/wire.rs.
// Tile colors and roads are illustrative; there is no external map request.
const side = 170;
const palette = [0xc6f2, 0x8d91, 0xfffe, 0x7d7f];

export function mockTile(key) {
    if (!Array.isArray(key) || key.length !== 3 || !key.every(Number.isInteger)) {
        throw new Error('Invalid tracker tile request');
    }
    const [zoom, x, y] = key;
    if (zoom < 15 || zoom > 18 || x < 0 || y < 0 || x >= 2 ** zoom || y >= 2 ** zoom) {
        throw new Error('Tracker tile outside its zoom level');
    }
    // Roads meet at tile edges. Align color changes to run boundaries so
    // all four visible tiles fit the emulated board's small heap.
    const color = (column, row) => {
        if ((column >= 80 && column < 96) || (row >= 80 && row < 96)) return 2;
        if (row >= 32 && row < 48) return 3;
        const park = (x + y) % 2 === 0 ? column < 48 : column >= 128;
        return park && row >= 112 && row < 160 ? 1 : 0;
    };
    const header = new Uint8Array(14 + 32 + side);
    header.set([0x4e, 0x58, 0x4d, 0x35, zoom]);
    const wire = new DataView(header.buffer);
    wire.setUint32(5, x);
    wire.setUint32(9, y);
    palette.forEach((rgb, i) => wire.setUint16(14 + i * 2, rgb));
    const rows = [];
    for (let y = 0; y < side; y++) {
        const runs = [];
        const packed = [];
        let previous = color(0, y), count = 0;
        for (let x = 0; x < side; x++) {
            const next = color(x, y);
            if (next !== previous || count === 16) {
                runs.push(((count - 1) << 4) | previous);
                previous = next;
                count = 0;
            }
            count++;
            if (x % 2 === 0) packed.push((next << 4) | color(x + 1, y));
        }
        runs.push(((count - 1) << 4) | previous);
        const row = runs.length < packed.length ? runs : packed;
        header[46 + y] = row.length;
        rows.push(...row);
    }
    const response = new Uint8Array(header.length + rows.length);
    response.set(header);
    response.set(rows, header.length);
    return response;
}
