import CoreBluetooth
import Foundation
import Network

// Independent GATT peripheral for the wearable byte stream. TLS is provided
// by the local Python server, and offsets/ACKs follow the production contract.
final class Peer: NSObject, CBPeripheralManagerDelegate {
    let ingress = CBMutableCharacteristic(type: CBUUID(string: "0433CDAD-E2B8-4223-A779-8DFBA8528105"), properties: [.write, .writeWithoutResponse], value: nil, permissions: [.writeable])
    let egress = CBMutableCharacteristic(type: CBUUID(string: "0433CDAD-E2B8-4223-A779-8DFBA8528106"), properties: [.notify], value: nil, permissions: [])
    let service = CBMutableService(type: CBUUID(string: "0433CDAD-E2B8-4223-A779-8DFBA8528104"), primary: true)
    var manager: CBPeripheralManager!
    var central: CBCentral?
    var connection: NWConnection?
    var incoming: UInt32 = 0
    var acknowledged: UInt32 = 0
    var sent = 0
    var bytes = Data()
    var reading = false
    var retry: DispatchWorkItem?
    let port: NWEndpoint.Port

    init(port: NWEndpoint.Port) {
        self.port = port
        super.init()
        service.characteristics = [ingress, egress]
        manager = CBPeripheralManager(delegate: self, queue: .main)
    }

    func peripheralManagerDidUpdateState(_ peripheral: CBPeripheralManager) {
        print("Bluetooth state", peripheral.state.rawValue)
        if peripheral.state == .poweredOn { peripheral.add(service) }
    }
    func peripheralManager(_ peripheral: CBPeripheralManager, didAdd service: CBService, error: Error?) {
        guard error == nil else { print("add failed", error!); return }
        peripheral.startAdvertising([CBAdvertisementDataServiceUUIDsKey: [service.uuid], CBAdvertisementDataLocalNameKey: "NXRS Voice Lab"])
    }
    func peripheralManagerDidStartAdvertising(_ peripheral: CBPeripheralManager, error: Error?) {
        print("advertising", error as Any)
    }
    func peripheralManager(_ peripheral: CBPeripheralManager, central: CBCentral, didSubscribeTo characteristic: CBCharacteristic) {
        guard characteristic.uuid == egress.uuid else { return }
        reset()
        self.central = central
        print("subscribed, ATT maximum", central.maximumUpdateValueLength)
        let connection = NWConnection(host: .ipv4(.loopback), port: port, using: .tcp)
        self.connection = connection
        connection.stateUpdateHandler = { [weak self, weak connection] state in
            guard let self, self.connection === connection else { return }
            if case .ready = state { print("local TLS socket ready"); self.read() }
            if case .failed(let error) = state { print("local socket failed", error); self.reset() }
        }
        connection.start(queue: .main)
    }
    func peripheralManager(_ peripheral: CBPeripheralManager, central: CBCentral, didUnsubscribeFrom characteristic: CBCharacteristic) {
        print("unsubscribed")
        reset()
    }
    func reset() {
        retry?.cancel()
        retry = nil
        connection?.cancel()
        connection = nil
        central = nil
        incoming = 0
        acknowledged = 0
        sent = 0
        bytes = Data()
        reading = false
    }

    func peripheralManager(_ peripheral: CBPeripheralManager, didReceiveWrite requests: [CBATTRequest]) {
        guard let first = requests.first else { return }
        var error = CBATTError.Code.success
        for request in requests {
            guard request.characteristic.uuid == ingress.uuid, let data = request.value, !data.isEmpty,
                  let connection else { error = .unlikelyError; break }
            switch data.first! {
            case 0:
                connection.send(content: Data(data.dropFirst()), completion: .idempotent)
            case 1:
                guard data.count == 5 else { error = .invalidAttributeValueLength; break }
                let offset = data.dropFirst().withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) }.littleEndian
                if offset >= acknowledged, Int(offset - acknowledged) <= sent {
                    let count = Int(offset - acknowledged)
                    if count > 0 {
                        bytes.removeFirst(count)
                        sent -= count
                        acknowledged = offset
                        armRetry()
                        pump()
                        read()
                    }
                }
            case 2, 4:
                print("probe", data.first!, data.count)
            case 3:
                guard data.count > 5 else { error = .invalidAttributeValueLength; break }
                let offset = data.dropFirst().prefix(4).withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) }.littleEndian
                let payload = Data(data.dropFirst(5))
                if offset == incoming {
                    incoming += UInt32(payload.count)
                    connection.send(content: payload, completion: .idempotent)
                } else if offset > incoming || incoming - offset < payload.count {
                    error = .unlikelyError
                }
            default: error = .requestNotSupported
            }
            if error != .success { break }
        }
        peripheral.respond(to: first, withResult: error)
    }
    func read() {
        guard !reading, bytes.count < 2048, let connection else { return }
        reading = true
        connection.receive(minimumIncompleteLength: 1, maximumLength: 2048 - bytes.count) { [weak self, weak connection] data, _, done, error in
            guard let self, self.connection === connection else { return }
            self.reading = false
            if done || error != nil { print("TLS socket closed"); self.reset(); return }
            if let data { self.bytes.append(data) }
            self.pump()
            self.read()
        }
    }
    func pump() {
        guard let central else { return }
        let limit = min(240, central.maximumUpdateValueLength - 4)
        guard limit > 0 else { return }
        let before = sent
        while sent < bytes.count {
            let count = min(limit, bytes.count - sent)
            var offset = (acknowledged + UInt32(sent)).littleEndian
            let packet = withUnsafeBytes(of: &offset) { Data($0) } + Data(bytes.dropFirst(sent).prefix(count))
            guard manager.updateValue(packet, for: egress, onSubscribedCentrals: [central]) else { break }
            sent += count
        }
        if before == 0, sent > 0 { armRetry() }
    }
    func armRetry() {
        retry?.cancel()
        guard sent > 0 else { retry = nil; return }
        let item = DispatchWorkItem { [weak self] in
            guard let self, self.sent > 0 else { return }
            self.sent = 0
            self.pump()
        }
        retry = item
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(150), execute: item)
    }
    func peripheralManagerIsReady(toUpdateSubscribers peripheral: CBPeripheralManager) { pump() }
}

setbuf(stdout, nil)
let peer = Peer(port: NWEndpoint.Port(rawValue: UInt16(CommandLine.arguments[1])!)!)
withExtendedLifetime(peer) { RunLoop.main.run() }
