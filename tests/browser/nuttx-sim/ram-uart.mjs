// Host side of NuttX's pair of RAM UART rings. Firmware owns TX write and
// RX read offsets; the host owns the complementary offsets. Call at a
// suspended firmware boundary, with the current memory view after growth.
export class RamUart {
    #base;
    #size;
    #pending = new Uint8Array();

    constructor(base, size) {
        if (!Number.isInteger(base) || base < 0 || !Number.isInteger(size) || size < 2) {
            throw new Error('Invalid RAM UART layout');
        }
        this.#base = base;
        this.#size = size;
    }

    exchange(heap, peer) {
        const size = this.#size;
        const tx = this.#base;
        const rx = tx + size + 8;
        const view = new DataView(heap.buffer, heap.byteOffset, heap.byteLength);
        const offset = address => {
            const value = view.getUint32(address, true);
            if (value >= size) throw new Error('Invalid RAM UART offset');
            return value;
        };
        const txWrite = offset(tx + size);
        const txRead = offset(tx + size + 4);
        const length = (txWrite - txRead + size) % size;
        const bytes = new Uint8Array(length);
        const first = Math.min(length, size - txRead);
        bytes.set(heap.subarray(tx + txRead, tx + txRead + first));
        bytes.set(heap.subarray(tx, tx + length - first), first);
        view.setUint32(tx + size + 4, txWrite, true);
        const reply = peer(bytes);
        if (this.#pending.length + reply.length > 8192) throw new Error('RAM UART receive overflow');
        if (reply.length) {
            const joined = new Uint8Array(this.#pending.length + reply.length);
            joined.set(this.#pending);
            joined.set(reply, this.#pending.length);
            this.#pending = joined;
        }
        const write = offset(rx + size);
        const read = offset(rx + size + 4);
        const count = Math.min(this.#pending.length, (read - write - 1 + size) % size);
        const chunk = Math.min(count, size - write);
        heap.set(this.#pending.subarray(0, chunk), rx + write);
        heap.set(this.#pending.subarray(chunk, count), rx);
        // Publish only after the bytes are written.
        view.setUint32(rx + size, (write + count) % size, true);
        this.#pending = this.#pending.subarray(count);
        return length !== 0 || count !== 0;
    }
}
