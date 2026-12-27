"""Shared independent TLS-PSK peer over the modeled GATT byte stream."""
import asyncio
import ssl

from bumble.att import ATT_Error, ErrorCode


class BleTlsStream:
    def __init__(self, rx, tx, key, *, retain_out_of_order=True, ack_interval=0.015):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_2
        context.set_ciphers('PSK-AES128-GCM-SHA256')
        context.set_psk_client_callback(lambda _: ('nxrs-tracker-v1', key))
        self.incoming = ssl.MemoryBIO()
        self.outgoing = ssl.MemoryBIO()
        self.tls = context.wrap_bio(self.incoming, self.outgoing, server_hostname=None)
        self.rx = rx
        self.tx = tx
        self.buffer = bytearray()
        self.notifications = None
        self.notification_overflow = False
        self.offset = 0
        self.last_acknowledged = 0
        self.out_of_order = 0
        self.retain_out_of_order = retain_out_of_order
        self.buffered = {}
        self.acknowledgement_pending = False
        self.acknowledge_at = 0.0
        self.ack_interval = ack_interval
        self.ingress_payload = 19
        self.windowed_writes = False
        self.ingress_offset = 0
        self.acknowledged_writes = 0
        self.write_retries = 0

    async def subscribe(self):
        self.notifications = asyncio.Event()

        def receive(packet):
            if not 4 < len(packet) <= 244 or self.incoming.pending + len(self.buffered) + len(packet) - 4 > 8192:
                self.notification_overflow = True
                self.notifications.set()
                return
            offset = int.from_bytes(packet[:4], 'little')
            skip = (self.offset - offset) & 0xffffffff
            if skip < len(packet) - 4:
                data = bytearray(packet[4 + skip:])
                if self.buffered:
                    for index in range(len(data)):
                        self.buffered.pop((self.offset + index) & 0xffffffff, None)
                self.offset = (self.offset + len(data)) & 0xffffffff
                while self.offset in self.buffered:
                    data.append(self.buffered.pop(self.offset))
                    self.offset = (self.offset + 1) & 0xffffffff
                self.incoming.write(data)
            elif skip > 0x7fffffff:
                self.out_of_order += 1
                lead = (offset - self.offset) & 0xffffffff
                if self.retain_out_of_order and lead + len(packet) - 4 <= 2048:
                    for index, byte in enumerate(packet[4:]):
                        self.buffered.setdefault((offset + index) & 0xffffffff, byte)
            self.acknowledgement_pending = True
            self.notifications.set()

        await self.tx.subscribe(receive)

    async def flush(self):
        framed = self.notifications is not None
        while self.outgoing.pending:
            limit = self.ingress_payload * (4 if self.windowed_writes else 1) if framed else 20
            chunk = self.outgoing.read(limit)
            packets = [b'\0' + chunk if framed else chunk]
            if self.windowed_writes:
                size = self.ingress_payload
                packets = [b'\x03' + ((self.ingress_offset + offset) & 0xffffffff).to_bytes(4, 'little')
                           + chunk[offset:offset + size] for offset in range(0, len(chunk), size)]
            for attempt in range(33):
                try:
                    for packet in packets[:-1]:
                        await self.rx.write_value(packet, with_response=False)
                    await self.rx.write_value(packets[-1], with_response=True)
                    self.acknowledged_writes += 1
                    self.ingress_offset = (self.ingress_offset + len(chunk)) & 0xffffffff
                    break
                except ATT_Error as error:
                    if error.error_code != ErrorCode.UNLIKELY_ERROR or attempt == 32:
                        raise
                    self.write_retries += 1
                    if framed:
                        await self.acknowledge()
                    else:
                        self.incoming.write(await self.tx.read_value(no_long_read=True))
                    await asyncio.sleep(0.015)
            if framed:
                await self.acknowledge()

    async def acknowledge(self):
        now = asyncio.get_running_loop().time()
        if self.acknowledgement_pending and now >= self.acknowledge_at:
            self.acknowledgement_pending = False
            self.acknowledge_at = now + self.ack_interval
            offset = self.offset
            await self.rx.write_value(b'\x01' + offset.to_bytes(4, 'little'), with_response=False)
            self.last_acknowledged = offset

    async def poll(self):
        await self.flush()
        if self.notifications is None:
            data = await self.tx.read_value(no_long_read=True)
            if data:
                self.incoming.write(data)
            else:
                await asyncio.sleep(0.003)
            return
        # Use the same cumulative acknowledgment interval as the iPhone.
        while True:
            assert not self.notification_overflow, 'test peer notification storage overflowed or received an invalid frame'
            await self.acknowledge()
            if self.notifications.is_set():
                self.notifications.clear()
                return
            if not self.acknowledgement_pending:
                await self.notifications.wait()
                continue
            try:
                async with asyncio.timeout_at(self.acknowledge_at):
                    await self.notifications.wait()
            except TimeoutError:
                pass

    async def handshake(self):
        while True:
            try:
                self.tls.do_handshake()
                assert self.tls.version() == 'TLSv1.2'
                assert self.tls.cipher()[0] == 'PSK-AES128-GCM-SHA256'
                return
            except ssl.SSLWantReadError:
                await self.poll()

    async def sendall(self, data):
        self.tls.write(data)
        await self.flush()

    async def read_exact(self, count):
        output = bytearray()
        while len(output) < count:
            try:
                chunk = self.tls.read(count - len(output))
                if not chunk:
                    raise EOFError("TLS peer closed")
                output.extend(chunk)
            except ssl.SSLWantReadError:
                await self.poll()
        return bytes(output)

    async def idle(self, seconds):
        """Keep cumulative notification ACKs moving while the client is idle."""
        loop = asyncio.get_running_loop()
        until = loop.time() + seconds
        if self.notifications is None:
            await asyncio.sleep(seconds)
            return
        while loop.time() < until:
            await self.acknowledge()
            self.notifications.clear()
            deadline = min(until, self.acknowledge_at) if self.acknowledgement_pending else until
            try:
                async with asyncio.timeout_at(deadline):
                    await self.notifications.wait()
            except TimeoutError:
                pass
        await self.acknowledge()
