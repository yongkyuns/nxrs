"""QEMU memory transport and the host end of native NuttX RAM UART."""
import asyncio
import base64
import struct


class QTestMemory:
    def __init__(self, reader, writer, addresses):
        self.reader = reader
        self.writer = writer
        self.addresses = addresses
        self.command_lock = asyncio.Lock()

    @classmethod
    async def connect(cls, path, addresses, max_read_bytes):
        # QTest replies contain one Base64 payload, the OK prefix and newline.
        # Bound the stream to a complete reply for the largest requested read.
        reply_limit = 4 * ((max_read_bytes + 2) // 3) + len(b'OK \n')
        reader, writer = await asyncio.open_unix_connection(path, limit=reply_limit)
        return cls(reader, writer, addresses)

    async def query(self, command):
        async with self.command_lock:
            self.writer.write((command + '\n').encode())
            response = await asyncio.wait_for(self.reader.readline(), 2)
        assert response.startswith(b'OK'), response[:128]
        return response[2:].strip()

    async def word(self, symbol):
        return await self.read_word_at(self.addresses[symbol])

    async def read_word_at(self, address):
        return int(await self.query(f'readl {address:#x}'), 16)

    async def read(self, symbol, count):
        return await self.read_at(self.addresses[symbol], count)

    async def read_at(self, address, count):
        response = await self.query(f'b64read {address:#x} {count}')
        data = base64.b64decode(response, validate=True)
        assert len(data) == count, (len(data), count)
        return data

    async def write_at(self, address, data):
        encoded = base64.b64encode(data).decode()
        await self.query(f'b64write {address:#x} {len(data)} {encoded}')

    async def write_word_at(self, address, value):
        await self.query(f'writel {address:#x} {value:#x}')


class RamUart:
    """Exchange bytes using the two rings described by h4_uart.h."""

    def __init__(self, memory, address, size):
        self.memory = memory
        self.size = size
        self.tx = address
        self.rx = address + size + 8
        self.inbound = bytearray()

    def on_packet(self, packet):
        assert len(self.inbound) + len(packet) <= 2 * self.size, (
            'controller overran its staging buffer')
        self.inbound.extend(packet)

    async def offsets(self, ring):
        write, read = struct.unpack('<II', await self.memory.read_at(ring + self.size, 8))
        assert write < self.size and read < self.size, (write, read)
        return write, read

    async def describe_rings(self):
        tx, rx = await self.offsets(self.tx), await self.offsets(self.rx)
        return f'RAM UART offsets (write, read): guest TX {tx}, guest RX {rx}'

    async def exchange(self, receive):
        write, read = await self.offsets(self.tx)
        count = min((write - read) % self.size, self.size - read)
        if count:
            packet = await self.memory.read_at(self.tx + read, count)
            await self.memory.write_word_at(self.tx + self.size + 4, (read + count) % self.size)
            receive(packet)
        if self.inbound:
            write, read = await self.offsets(self.rx)
            if write == read:
                length = min(len(self.inbound), self.size - 1, self.size - write)
                # The guest may start reading immediately after publishing
                # the write offset. Finish the data write first.
                await self.memory.write_at(self.rx + write, self.inbound[:length])
                await self.memory.write_word_at(self.rx + self.size, (write + length) % self.size)
                del self.inbound[:length]
        return count

    async def serve(self, receive):
        while True:
            if not await self.exchange(receive):
                await asyncio.sleep(0.0005)
