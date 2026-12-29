"""Bumble H4 controller, byte-stream adapter and modeled BLE link."""
import asyncio
from collections import deque
from dataclasses import replace

from bumble.controller import Controller
from bumble.core import PhysicalTransport
from bumble.hci import (
    HCI_Command_Complete_Event, HCI_Command_Status_Event,
    HCI_LE_Advertising_Report_Event, HCI_LE_Extended_Advertising_Report_Event,
    HCI_Number_Of_Completed_Packets_Event,
)
from bumble.link import LocalLink


class Stream:
    def __init__(self, writer, observe=None):
        self.writer = writer
        self.observe = observe

    def sendall(self, data):
        self.writer.write(data)
        if self.observe is not None:
            self.observe(len(data))

    on_packet = sendall


class BluetoothLink(LocalLink):
    notifications_to_drop = 0
    acknowledgements_to_drop = 0
    drop_ingress_at = None
    notification_rate = 0
    paced_notifications = 0
    notifications_sent = 0
    notification_bytes = 0
    notification_max_payload = 0
    paced_connection = None
    max_notification_delay = 0.0
    next_notification = 0.0
    notification_end = 0
    replayed_bytes = 0
    spaced_losses_remaining = 0
    next_spaced_loss = 0

    def send_acl_data(self, sender, destination, transport, data):
        # Bumble 0.0.236 otherwise uses the sender's random address for all LE ACL.
        if transport != PhysicalTransport.LE:
            return super().send_acl_data(sender, destination, transport, data)
        if data[2:7] == b'\x04\x00\x1b\x0a\x00':
            payload = len(data) - 11
            self.notifications_sent += 1
            self.notification_bytes += payload
            self.notification_max_payload = max(self.notification_max_payload, payload)
        if self.notifications_to_drop and data[2:5] == b'\x04\x00\x1b':
            self.notifications_to_drop -= 1
            return
        if self.acknowledgements_to_drop and data[2:8] == b'\x04\x00\x52\x08\x00\x01':
            self.acknowledgements_to_drop -= 1
            return
        if (self.drop_ingress_at is not None and data[2:8] == b'\x04\x00\x52\x08\x00\x03'
                and int.from_bytes(data[8:12], 'little') == self.drop_ingress_at):
            self.drop_ingress_at = None
            return
        peer = self.find_le_controller(destination)
        if peer is not None:
            connection = sender.le_connections[destination]
            source = connection.self_address
            loop = asyncio.get_running_loop()
            if self.notification_rate and data[2:5] == b'\x04\x00\x1b':
                # Pace the ciphertext payload, excluding the L2CAP, ATT and
                # replay headers. Keep emitting link credits and ACKs normally.
                if self.paced_connection is not connection:
                    self.paced_connection = connection
                    self.next_notification = 0.0
                    self.notification_end = 0
                count = len(data) - 11
                self.next_notification = max(loop.time(), self.next_notification) + count / self.notification_rate
                self.paced_notifications += 1
                start = int.from_bytes(data[7:11], 'little')
                end = start + count
                self.replayed_bytes += max(0, min(end, self.notification_end) - start)
                self.notification_end = max(self.notification_end, end)
                if self.spaced_losses_remaining and start >= self.next_spaced_loss:
                    self.next_spaced_loss = end + 5_500
                    self.spaced_losses_remaining -= 1
                    return
                loop.call_at(self.next_notification, self.deliver_notification,
                             self.next_notification, sender, destination, connection,
                             peer, source, transport, data)
            else:
                loop.call_soon(peer.on_link_acl_data, source, transport, data)

    def deliver_notification(self, deadline, sender, destination, connection, peer, source, transport, data):
        # A delayed packet belongs to the original link, even if the phone
        # reconnects using the same device address before its timer fires.
        if sender.le_connections.get(destination) is not connection:
            return
        self.max_notification_delay = max(self.max_notification_delay,
                                          asyncio.get_running_loop().time() - deadline)
        peer.on_link_acl_data(source, transport, data)


class H4Controller(Controller):
    withheld_completions = None

    def __init__(self, *args, **kwargs):
        self.boot_hci = deque(maxlen=16)
        super().__init__(*args, **kwargs)

    def on_hci_command_packet(self, command):
        if self.boot_hci is not None:
            self.boot_hci.append(f'command {command.op_code:#06x}')
        super().on_hci_command_packet(command)

    def send_hci_packet(self, packet):
        if self.boot_hci is not None and isinstance(packet, (HCI_Command_Complete_Event, HCI_Command_Status_Event)):
            result = 'complete' if isinstance(packet, HCI_Command_Complete_Event) else f'status {packet.status:#04x}'
            self.boot_hci.append(f'{result} {packet.command_opcode:#06x}')
        if self.withheld_completions is not None and isinstance(packet, HCI_Number_Of_Completed_Packets_Event):
            for handle, count in zip(packet.connection_handles, packet.num_completed_packets):
                self.withheld_completions[handle] = self.withheld_completions.get(handle, 0) + count
        else:
            super().send_hci_packet(packet)

    def hold_acl_credits(self):
        assert self.withheld_completions is None
        self.withheld_completions = {}

    def release_acl_credits(self, individual=False):
        counts = self.withheld_completions
        self.withheld_completions = None
        if counts:
            if individual:
                # A burst of independent events must fit the receiver's
                # control path even when the host I/O pool is nearly full.
                for handle, count in counts.items():
                    for _ in range(count):
                        self.send_hci_packet(HCI_Number_Of_Completed_Packets_Event(
                            connection_handles=[handle], num_completed_packets=[1]))
            else:
                self.send_hci_packet(HCI_Number_Of_Completed_Packets_Event(
                    connection_handles=list(counts), num_completed_packets=list(counts.values())))
        return sum(counts.values())

    def on_hci_host_number_of_completed_packets_command(self, _command):
        # The virtual controller queues no host-bound ACL credits. The HCI
        # acknowledgement has no response event.
        return None


class PhoneController(Controller):
    def send_hci_packet(self, packet):
        # Bumble 0.0.236 synthesizes a scan response from the advertising
        # payload. Use the actual scan response configured by the NuttX host.
        scan_types = {
            HCI_LE_Advertising_Report_Event: HCI_LE_Advertising_Report_Event.EventType.SCAN_RSP,
            HCI_LE_Extended_Advertising_Report_Event:
                HCI_LE_Extended_Advertising_Report_Event.EventType.SCAN_RESPONSE,
        }
        if (kind := scan_types.get(type(packet))) is not None:
            report, = packet.reports
            if report.event_type == kind:
                if not self.le_scan_type:
                    return
                advertiser = self.link.find_le_controller(report.address)
                response = advertiser.le_legacy_advertiser.scan_response_data
                packet = type(packet)([replace(report, data=response)])
        super().send_hci_packet(packet)


async def pump(reader, receive):
    while data := await reader.read(4096):
        receive(data)
