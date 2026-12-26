// Offline map replies using the NXM5 format in shared/map/src/wire.rs.
export const side = 170;
const rowBytes = side / 2;
const tileData = 14 + 32 + side;
const palette = [0xc6f2, 0x8d91, 0xfffe, 0x7d7f];

function tileHeader(key, size = 14) {
    if (!Array.isArray(key) || key.length !== 3 || !key.every(Number.isInteger)) {
        throw new Error('Invalid tracker tile request');
    }
    const [zoom, x, y] = key;
    if (zoom < 15 || zoom > 18 || x < 0 || y < 0 || x >= 2 ** zoom || y >= 2 ** zoom) {
        throw new Error('Tracker tile outside its zoom level');
    }
    const header = new Uint8Array(size);
    header.set([0x4e, 0x58, 0x4d, 0x35, zoom]);
    const wire = new DataView(header.buffer);
    wire.setUint32(5, x);
    wire.setUint32(9, y);
    return header;
}

export function mockTile(key) {
    const header = tileHeader(key, 14 + 32 + side);
    const [, x, y] = key;
    const wire = new DataView(header.buffer);
    // Roads meet at tile edges. Align color changes to run boundaries so
    // all four visible tiles fit the emulated board's small heap.
    const color = (column, row) => {
        if ((column >= 80 && column < 96) || (row >= 80 && row < 96)) return 2;
        if (row >= 32 && row < 48) return 3;
        const park = (x + y) % 2 === 0 ? column < 48 : column >= 128;
        return park && row >= 112 && row < 160 ? 1 : 0;
    };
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

// The recorded drive uses the same wire format, with offline tiles generated
// for every position in the recording. Unknown coordinates get an explicit
// unavailable response rather than an invented geographic feature.
export function recordedTiles(index, bytes) {
    return key => {
        const unavailable = tileHeader(key);
        unavailable[13] = 1;
        const range = index[key.join('/')];
        if (!range) return unavailable;
        const [offset, length] = range;
        if (offset < 0 || length < 14 || offset + length > bytes.length) {
            throw new Error('Invalid recorded map tile index');
        }
        return bytes.subarray(offset, offset + length);
    };
}

// Decode the same validated palette/scanline format consumed by the firmware.
// The companion uses the recorded replies directly, including packed rows.
export function decodeTile(response, key) {
    const header = tileHeader(key);
    if (response.length < tileData || response[13] !== 0
        || header.subarray(0, 13).some((byte, index) => response[index] !== byte)) {
        throw new Error('Invalid recorded map response');
    }
    const wire = new DataView(response.buffer, response.byteOffset, response.byteLength);
    const colors = Array.from({ length: 16 }, (_, i) => {
        const rgb = wire.getUint16(14 + i * 2);
        return [
            ((rgb >> 11) * 255) / 31,
            (((rgb >> 5) & 63) * 255) / 63,
            ((rgb & 31) * 255) / 31, 255,
        ];
    });
    const rgba = new Uint8ClampedArray(side * side * 4);
    let offset = tileData;
    let pixel = 0;
    for (let row = 0; row < side; row++) {
        const length = response[46 + row];
        if (!length || length > rowBytes || offset + length > response.length) {
            throw new Error('Invalid recorded map scanline');
        }
        const end = pixel + side * 4;
        for (let i = 0; i < length; i++) {
            const byte = response[offset++];
            if (length === rowBytes) {
                rgba.set(colors[byte >> 4], pixel);
                rgba.set(colors[byte & 15], pixel + 4);
                pixel += 8;
            } else {
                const run = (byte >> 4) + 1;
                if (pixel + run * 4 > end) throw new Error('Invalid recorded map run');
                for (let j = 0; j < run; j++, pixel += 4) {
                    rgba.set(colors[byte & 15], pixel);
                }
            }
        }
        if (pixel !== end) throw new Error('Incomplete recorded map scanline');
    }
    if (offset !== response.length) throw new Error('Trailing recorded map bytes');
    return rgba;
}
