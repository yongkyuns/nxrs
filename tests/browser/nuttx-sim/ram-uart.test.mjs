import assert from 'node:assert/strict';
import test from 'node:test';
import { RamUart } from './ram-uart.mjs';

test('RAM UART wraps both rings and retains RX bytes until firmware frees space', () => {
    const memory = new Uint8Array(32);
    const offsets = new DataView(memory.buffer);
    const uart = new RamUart(0, 8);
    memory.set([3, 4], 0);
    memory.set([1, 2], 6);
    offsets.setUint32(8, 2, true);
    offsets.setUint32(12, 6, true);
    offsets.setUint32(24, 6, true);
    offsets.setUint32(28, 4, true);
    assert(uart.exchange(memory, bytes => {
        assert.deepEqual([...bytes], [1, 2, 3, 4]);
        return Uint8Array.of(5, 6, 7, 8, 9, 10, 11);
    }));
    assert.equal(offsets.getUint32(12, true), 2);
    assert.equal(offsets.getUint32(24, true), 3);
    assert.deepEqual([...memory.subarray(16, 19), ...memory.subarray(22, 24)], [7, 8, 9, 5, 6]);
    offsets.setUint32(28, 3, true);
    assert(uart.exchange(memory, bytes => {
        assert.equal(bytes.length, 0);
        return new Uint8Array();
    }));
    assert.deepEqual([...memory.subarray(19, 21)], [10, 11]);
    assert.equal(offsets.getUint32(24, true), 5);
    assert(!uart.exchange(memory, () => new Uint8Array()));
    offsets.setUint32(8, 8, true);
    assert.throws(() => uart.exchange(memory, () => new Uint8Array()), /Invalid RAM UART offset/);
});
