@preconcurrency import CoreBluetooth
import Combine
import Foundation
import Network
import NxrsTrackerCore

struct TrackerNotificationStream {
    // The tracker holds at most 2 KiB of unacknowledged ciphertext.
    private static let window = 2048
    private var buffered: [UInt8?] = []
    private(set) var offset: UInt32
    private(set) var bufferedCount = 0

    init(offset: UInt32 = 0) {
        self.offset = offset
    }

    var acknowledgement: Data {
        var littleEndian = offset.littleEndian
        return withUnsafeBytes(of: &littleEndian) { Data([1]) + Data($0) }
    }

    mutating func accept(_ packet: Data) -> Data? {
        guard packet.count > 4 else { return nil }
        let start = packet.prefix(4).enumerated().reduce(UInt32(0)) { result, byte in
            result | (UInt32(byte.element) << (8 * byte.offset))
        }
        let payload = packet.dropFirst(4)
        let size = UInt32(payload.count)
        let skip = offset &- start
        if skip >= size {
            let lead = start &- offset
            guard lead < UInt32(Self.window), Int(lead) + payload.count <= Self.window else { return nil }
            if buffered.isEmpty { buffered = Array(repeating: nil, count: Self.window) }
            for (index, byte) in payload.enumerated() {
                let slot = Int(start &+ UInt32(index)) % Self.window
                if buffered[slot] == nil {
                    buffered[slot] = byte
                    bufferedCount += 1
                }
            }
            return nil
        }

        var contiguous = Data(payload.dropFirst(Int(skip)))
        let startOffset = offset
        offset &+= UInt32(contiguous.count)
        if bufferedCount != 0 {
            // Replays can change chunk boundaries and overlap retained bytes.
            for index in contiguous.indices {
                let slot = Int(startOffset &+ UInt32(index)) % Self.window
                if buffered[slot] != nil {
                    buffered[slot] = nil
                    bufferedCount -= 1
                }
            }
            while let byte = buffered[Int(offset) % Self.window] {
                buffered[Int(offset) % Self.window] = nil
                bufferedCount -= 1
                contiguous.append(byte)
                offset &+= 1
            }
        }
        return contiguous
    }
}

enum TrackerRecordingState: Sendable {
    case idle, recording, saving, saved(TrackerRecording.Saved), empty, failed
}

#if DEBUG
struct TrackerTransportProbe: Codable, Sendable {
    var notifications = 0
    var notificationBytes = 0
    var contiguousBytes = 0
    var aheadPackets = 0
    var duplicatePackets = 0
    var relayRejectedPackets = 0
    var acknowledgements = 0
    var acknowledgementRetries = 0
    var blockedAcknowledgementTurns = 0
    var peakBufferedBytes = 0
    var peakRelayBytes = 0
    var largestGapBytes: UInt32 = 0
    var firstGapOffset: UInt32?

    mutating func received(_ packet: Data, expected: UInt32) {
        let size = UInt32(packet.count - 4)
        let start = packet.prefix(4).enumerated().reduce(UInt32(0)) { result, byte in
            result | (UInt32(byte.element) << (8 * byte.offset))
        }
        notifications += 1
        notificationBytes += Int(size)
        let lead = start &- expected
        if lead != 0 && lead < 0x8000_0000 {
            aheadPackets += 1
            largestGapBytes = max(largestGapBytes, lead)
            if firstGapOffset == nil { firstGapOffset = expected }
        } else if lead != 0 && expected &- start >= size {
            duplicatePackets += 1
        }
    }
}
#endif

struct TrackerPresentation: Sendable {
    var status = "Disconnected"
    var reading: TrackerTelemetry?
    var active = false
    var history = TrackerHistory()
    var exporting = false
    var interruptions = 0
    var recording: TrackerRecordingState = .idle
    #if DEBUG
    var transport = TrackerTransportProbe()
    #endif
}

@MainActor final class TrackerBluetooth: ObservableObject {
    @Published private var presentation = TrackerPresentation()
    private lazy var connection = TrackerConnection { [weak self] snapshot in
        self?.presentation = snapshot
    }

    var status: String { presentation.status }
    var reading: TrackerTelemetry? { presentation.reading }
    var active: Bool { presentation.active }
    var history: TrackerHistory { presentation.history }
    var exporting: Bool { presentation.exporting }
    var interruptions: Int { presentation.interruptions }
    var recording: TrackerRecordingState { presentation.recording }

    func startRecording() { connection.dispatch { $0.startRecording() } }
    func stopRecording() { connection.dispatch { $0.finishRecording(.stopped) } }

    func start(key: String, aidingRelay: String = "") {
        connection.dispatch { $0.start(key: key, aidingRelay: aidingRelay) }
    }

    func stop() {
        connection.dispatch { $0.stop() }
    }

    func setForeground(_ foreground: Bool) {
        connection.dispatch { $0.setForeground(foreground) }
    }
}

/// A single latest snapshot crosses to the UI. A slow main queue can't retain
/// a backlog of graph histories or delay the next Bluetooth acknowledgment.
private final class TrackerUpdates: @unchecked Sendable {
    private let lock = NSLock()
    private var pending: TrackerPresentation?
    private let present: @MainActor @Sendable (TrackerPresentation) -> Void

    init(present: @escaping @MainActor @Sendable (TrackerPresentation) -> Void) {
        self.present = present
    }

    func send(_ snapshot: TrackerPresentation) {
        let schedule = lock.withLock {
            let idle = pending == nil
            pending = snapshot
            return idle
        }
        if schedule {
            DispatchQueue.main.async { [self] in
                let snapshot = lock.withLock {
                    defer { pending = nil }
                    return pending
                }
                if let snapshot { present(snapshot) }
            }
        }
    }
}

/// All transport and decoding state is confined to the same serial queue.
/// CoreBluetooth and Network framework deliver their callbacks on that queue.
final class TrackerConnection: NSObject, @unchecked Sendable {
    private let queue = DispatchQueue(label: "org.nxrs.tracker.bluetooth", qos: .userInitiated)
    private let updates: TrackerUpdates
    #if DEBUG
    private var transportProbe = TrackerTransportProbe()
    #endif
    private(set) var presentation = TrackerPresentation() {
        didSet {
            #if DEBUG
            var snapshot = presentation
            snapshot.transport = transportProbe
            updates.send(snapshot)
            #else
            updates.send(presentation)
            #endif
        }
    }

    init(present: @escaping @MainActor @Sendable (TrackerPresentation) -> Void) {
        updates = TrackerUpdates(present: present)
    }

    func dispatch(_ operation: @escaping @Sendable (TrackerConnection) -> Void) {
        queue.async { [self] in operation(self) }
    }

    private struct Service {
        let uuid: CBUUID
        let ingress: CBUUID
        let egress: CBUUID
        let notifications: Bool

        init(_ version: String, notifications: Bool) {
            let prefix = "3CB1DE6E-A955-49B7-BE4F-C4572D3F34" + version
            uuid = CBUUID(string: prefix + "0")
            ingress = CBUUID(string: prefix + "1")
            egress = CBUUID(string: prefix + "2")
            self.notifications = notifications
        }
    }
    private static let dashboardService = Service("0", notifications: false)
    private static let exportService = Service("2", notifications: true)
    private static let services = [exportService.uuid, dashboardService.uuid]
    private static let loopback = NWEndpoint.Host.ipv4(.loopback)
    private static let windowPackets = 4
    private enum Operation: Equatable { case read, write, probe(limit: Int, windowed: Bool) }

    private struct RelayEndpoint {
        let ip: IPv4Address
        let port: NWEndpoint.Port

        init?(_ text: String) {
            let parts = text.split(separator: ":", omittingEmptySubsequences: false)
            guard parts.count == 2, let ip = IPv4Address(String(parts[0])),
                  let number = UInt16(parts[1]), number != 0, let port = NWEndpoint.Port(rawValue: number) else { return nil }
            self.ip = ip
            self.port = port
        }

        var wire: Data {
            var number = port.rawValue.bigEndian
            return ip.rawValue + withUnsafeBytes(of: &number) { Data($0) }
        }
    }

    // Network callbacks and all mutations run on TrackerConnection.queue.
    private final class AidingConnection: @unchecked Sendable {
        let id: UInt32
        let socket: NWConnection
        var sending = 0
        var eof = false

        init(id: UInt32, endpoint: RelayEndpoint) {
            self.id = id
            socket = NWConnection(host: .ipv4(endpoint.ip), port: endpoint.port, using: .tcp)
        }
    }

    private var aidingEndpoint: RelayEndpoint?
    private var aiding: AidingConnection?
    private var aidingPending: TrackerRelayFrame?
    private var sendingAiding = false
    private var sendingTile = false
    private var negotiatedAiding = false

    private var manager: CBCentralManager?
    private var disconnectingPeer: CBPeripheral?
    private var connectAfterDisconnect = false
    private var peripheral: CBPeripheral?
    private var requiresExport = false
    private var ingress: CBCharacteristic?
    private var egress: CBCharacteristic?
    private var listener: NWListener?
    private var relay: NWConnection?
    private var tlsClient: NWConnection?
    private var pairingKey: [UInt8]?
    private var pairedTracker: UUID?
    private var foreground = true
    private var retries = 0
    private var frames = TrackerExportFrames()
    private var capture = TrackerHistory()
    private var recording: TrackerRecording?
    private var recordingPaused = false
    private var lastPlot: ContinuousClock.Instant?
    private var notifying = false
    private var requestedExport = false
    private var notificationStream = TrackerNotificationStream()
    private var acknowledgementPending = false
    private var acknowledgementRetryAt: ContinuousClock.Instant?
    private var relayBytes = 0
    private var pending: Data?
    private var operation: Operation?
    private var ingressPayload = 19
    private var windowedWrites = false
    private var ingressOffset: UInt32 = 0
    private var windowSent = 0
    private var writesSinceRead = 0
    private var writeRetries = 0
    private var writeDeadline: ContinuousClock.Instant?
    private var wantedTile: TrackerTile?
    private var offeredTile: TrackerTile?
    private var tileTask: Task<Void, Never>?
    private var relaySending = false
    private var generation = UUID()
    private var relayTimer: DispatchSourceTimer?
    private var lastReading: ContinuousClock.Instant?
    private var lastStreamData: ContinuousClock.Instant?
    private var lastExportData: ContinuousClock.Instant?

    func start(key: String, aidingRelay: String = "") {
        stop()
        #if DEBUG
        transportProbe = TrackerTransportProbe()
        #endif
        let address = aidingRelay.trimmingCharacters(in: .whitespacesAndNewlines)
        aidingEndpoint = RelayEndpoint(address)
        guard address.isEmpty || aidingEndpoint != nil else {
            presentation.status = "Enter the relay as IPv4:port"
            return
        }
        guard let bytes = Self.parseKey(key) else {
            presentation.status = "Enter the 64 hex digits from the tracker"
            return
        }
        pairingKey = bytes
        presentation.interruptions = 0
        presentation.active = true
        connect()
    }

    private func connect() {
        guard foreground, presentation.active, pairingKey != nil else { return }
        presentation.status = pairedTracker == nil ? "Looking for tracker" : "Reconnecting to tracker"
        if let manager {
            beginDiscovery(manager)
        } else {
            manager = CBCentralManager(delegate: self, queue: queue)
        }
        let token = generation
        queue.asyncAfter(deadline: .now() + (pairedTracker == nil ? 45 : 15)) { [weak self] in
            guard let self, self.generation == token, self.lastStreamData == nil else { return }
            self.recover("Connection timed out")
        }
    }

    private func beginDiscovery(_ central: CBCentralManager) {
        guard foreground, presentation.active, peripheral == nil, central.state == .poweredOn else { return }
        if disconnectingPeer != nil {
            connectAfterDisconnect = true
            return
        }
        if let pairedTracker, let peer = central.retrievePeripherals(withIdentifiers: [pairedTracker]).first {
            connect(central, to: peer)
        } else {
            central.scanForPeripherals(withServices: Self.services)
        }
    }

    private func connect(_ central: CBCentralManager, to peer: CBPeripheral) {
        peripheral = peer
        presentation.status = "Connecting to tracker"
        central.stopScan()
        peer.delegate = self
        central.connect(peer)
    }

    func startRecording() {
        guard presentation.active, presentation.exporting, recording == nil else { return }
        do {
            recording = TrackerRecording(directory: try TrackerRecording.directory()) { [weak self] result in
                self?.dispatch { connection in
                    connection.recording = nil
                    connection.recordingPaused = false
                    switch result {
                    case let .success(archive): connection.presentation.recording = .saved(archive)
                    case .failure(let error as TrackerRecording.WriteError) where error == .noSamples:
                        connection.presentation.recording = .empty
                    case .failure: connection.presentation.recording = .failed
                    }
                }
            }
            presentation.recording = .recording
        } catch {
            presentation.recording = .failed
        }
    }

    func finishRecording(_ reason: TrackerRecording.End) {
        guard let recording else { return }
        presentation.recording = .saving
        recording.finish(reason)
    }

    private func interruptRecording(_ reason: TrackerRecording.Interruption) {
        guard let recording, !recordingPaused else { return }
        recordingPaused = true
        recording.interrupt(reason)
    }

    func stop(_ message: String = "Disconnected", keepExport: Bool = false,
              recordingEnd: TrackerRecording.End = .disconnected) {
        let accepted = keepExport ? capture : nil
        let exporting = presentation.exporting
        finishRecording(recordingEnd)
        presentation.active = false
        pairingKey = nil
        pairedTracker = nil
        requiresExport = false
        retries = 0
        retireConnection()
        if let accepted {
            presentation.history = accepted
            presentation.exporting = exporting
        }
        presentation.status = message
    }

    func setForeground(_ value: Bool) {
        guard foreground != value else { return }
        foreground = value
        guard presentation.active else { return }
        if value {
            retries = 0
            connect()
        } else {
            interruptRecording(.backgrounded)
            retireConnection()
            presentation.status = "Paused"
        }
    }

    private func recover(_ message: String) {
        guard pairedTracker != nil, retries < 3 else {
            stop(message)
            return
        }
        presentation.interruptions += 1
        interruptRecording(.reconnecting)
        retireConnection()
        presentation.status = "Reconnecting to tracker"
        let delay = 1 << retries
        retries += 1
        let token = generation
        queue.asyncAfter(deadline: .now() + .seconds(delay)) { [weak self] in
            guard let self, self.generation == token else { return }
            self.connect()
        }
    }

    private func retireConnection() {
        generation = UUID()
        presentation.reading = nil
        lastReading = nil
        lastStreamData = nil
        lastExportData = nil
        relayTimer?.cancel()
        relayTimer = nil
        manager?.stopScan()
        let peer = peripheral
        peripheral = nil
        connectAfterDisconnect = false
        if let peer {
            peer.delegate = nil
            if peer.state != .disconnected {
                disconnectingPeer = peer
                manager?.cancelPeripheralConnection(peer)
            }
        }
        ingress = nil
        egress = nil
        listener?.cancel()
        listener = nil
        relay?.cancel()
        relay = nil
        tlsClient?.cancel()
        tlsClient = nil
        aiding?.socket.cancel()
        aiding = nil
        aidingPending = nil
        sendingAiding = false
        sendingTile = false
        negotiatedAiding = false
        tileTask?.cancel()
        tileTask = nil
        wantedTile = nil
        offeredTile = nil
        ingressPayload = 19
        windowedWrites = false
        ingressOffset = 0
        windowSent = 0
        writesSinceRead = 0
        writeRetries = 0
        writeDeadline = nil
        pending = nil
        operation = nil
        relaySending = false
        notifying = false
        requestedExport = false
        notificationStream = TrackerNotificationStream()
        acknowledgementPending = false
        acknowledgementRetryAt = nil
        relayBytes = 0
        frames = TrackerExportFrames()
        capture = TrackerHistory()
        presentation.history = TrackerHistory()
        lastPlot = nil
        presentation.exporting = false
    }

    private static func parseKey(_ value: String) -> [UInt8]? {
        let chars = Array(value.utf8.filter { ![UInt8(32), 10, 13, 9].contains($0) })
        guard chars.count == 64 else { return nil }
        var output: [UInt8] = []
        for index in stride(from: 0, to: chars.count, by: 2) {
            guard let byte = UInt8(String(decoding: chars[index..<index+2], as: UTF8.self), radix: 16) else {
                return nil
            }
            output.append(byte)
        }
        return output.contains(where: { $0 != 0 }) ? output : nil
    }

    private func establishRelay() {
        let token = generation
        let settings = NWParameters.tcp
        settings.requiredLocalEndpoint = .hostPort(host: Self.loopback, port: .any)
        do {
            let listener = try NWListener(using: settings)
            self.listener = listener
            listener.newConnectionHandler = { [weak self] conn in
                guard let self, self.generation == token, self.relay == nil else {
                    conn.cancel()
                    return
                }
                self.relay = conn
                conn.start(queue: self.queue)
                self.receiveCiphertext(conn, token: token)
            }
            listener.stateUpdateHandler = { [weak self, weak listener] state in
                guard let self, self.generation == token else { return }
                switch state {
                case .ready:
                    guard let port = listener?.port, let key = self.pairingKey else {
                        self.stop("Could not start secure connection")
                        return
                    }
                    let options = NWProtocolTLS.Options()
                    key.withUnsafeBufferPointer {
                        tracker_tls_pairing(options.securityProtocolOptions, $0.baseAddress!)
                    }
                    self.connectTLS(port: port, options: options, token: token)
                    self.startRelayTimer(token: token)
                case .failed: self.stop("Could not start secure connection")
                default: break
                }
            }
            listener.start(queue: queue)
        } catch {
            stop("Could not start secure connection")
        }
    }

    private func startRelayTimer(token: UUID) {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now(), repeating: .milliseconds(15), leeway: .milliseconds(2))
        timer.setEventHandler { [weak self] in
            guard let self, self.generation == token else { return }
            let now = ContinuousClock.now
            if let deadline = self.writeDeadline, now >= deadline {
                // The write may have reached the tracker. Reconnect instead
                // of replaying ciphertext whose delivery is unknown.
                self.recover("Bluetooth write timed out")
                return
            }
            if !self.refreshTelemetry(at: now) {
                if self.requestedExport {
                    self.stop("Sensor export incomplete. Sensor samples stopped.", keepExport: true)
                } else {
                    self.recover("Tracker data stopped")
                }
                return
            }
            self.pump()
        }
        relayTimer = timer
        timer.activate()
    }

    /// Returns false after the authenticated stream stops delivering data.
    func refreshTelemetry(at now: ContinuousClock.Instant) -> Bool {
        if let last = lastExportData ?? lastStreamData, last.duration(to: now) > .seconds(12) {
            return false
        }
        if let last = lastReading, last.duration(to: now) > .seconds(4), presentation.reading != nil {
            presentation.reading = nil
            if !notifying { presentation.status = "Waiting for tracker data" }
        }
        return true
    }

    private func connectTLS(port: NWEndpoint.Port, options: NWProtocolTLS.Options, token: UUID) {
        presentation.status = "Authenticating tracker"
        let client = NWConnection(host: Self.loopback, port: port, using: NWParameters(tls: options))
        tlsClient = client
        client.stateUpdateHandler = { [weak self, weak client] state in
            guard let self, let client, self.generation == token else { return }
            switch state {
            case .ready:
                guard let metadata = client.metadata(definition: NWProtocolTLS.definition) as? NWProtocolTLS.Metadata,
                      tracker_tls_authenticated(metadata.securityProtocolMetadata)
                else {
                    self.stop("Tracker authentication failed")
                    return
                }
                self.pairedTracker = self.peripheral?.identifier
                self.presentation.status = self.notifying ? "Secure connection" : "Dashboard only"
                if self.notifying {
                    self.presentation.exporting = true
                }
                self.receiveTelemetry(client, token: token)
            case .failed: self.recover("Tracker authentication or connection failed")
            default: break
            }
        }
        client.start(queue: queue)
    }

    private func receiveTelemetry(_ client: NWConnection, token: UUID) {
        client.receive(minimumIncompleteLength: 1, maximumLength: 1024) { [weak self, weak client] data, _, done, error in
            guard let self, let client, self.generation == token else { return }
            if let data, !self.receiveAuthenticatedData(data, at: .now) { return }
            if done || error != nil { self.recover("Secure connection closed"); return }
            self.receiveTelemetry(client, token: token)
        }
    }

    /// Applies the plaintext read from the authenticated tracker connection.
    func receiveAuthenticatedData(_ data: Data, at now: ContinuousClock.Instant) -> Bool {
        var newest: TrackerTelemetry?
        var measurements: [TrackerMeasurement] = []
        var chunks: [TrackerSyslog] = []
        let recorder = recording
        var relayFrames: [TrackerRelayFrame] = []
        let terminal: String?
        do {
            try frames.receive(data, snapshot: { newest = $0 },
                               measurement: { measurements.append($0) },
                               relay: { relayFrames.append($0) },
                               syslog: { if recorder != nil { chunks.append($0) } })
            terminal = nil
        } catch TrackerFrames.FrameError.captureOverflow {
            terminal = "Sensor export incomplete. Tracker buffer filled."
        } catch let TrackerFrames.FrameError.captureOverflowAt(source, sequence) {
            let name = ["Onboard IMU", "Module IMU", "GNSS"][Int(source) - 1]
            terminal = "Sensor export incomplete. First missing: \(name) #\(sequence)."
        } catch {
            terminal = "Invalid tracker telemetry"
        }
        if !measurements.isEmpty || newest != nil {
            lastStreamData = now
            retries = 0
        }
        if !measurements.isEmpty {
            lastExportData = now
            if let recording {
                if recordingPaused {
                    recordingPaused = false
                    recording.resume()
                }
                recording.append(measurements)
            }
            for item in measurements { capture.append(item) }
            capture.trim()
            if lastPlot.map({ $0.duration(to: now) >= .milliseconds(100) }) ?? true {
                lastPlot = now
                presentation.history = capture
            }
        }
        // Admit this read's sensor rows and any resume marker first. Optional
        // diagnostics must not take their remaining archive queue capacity.
        if let recorder {
            for chunk in chunks { recorder.append(syslog: chunk) }
        }
        if let terminal {
            stop(terminal, keepExport: true, recordingEnd: .invalidStream)
            return false
        }
        if let newest {
            presentation.reading = newest
            lastReading = now
            requestExport(telemetry: newest, at: now)
            if let tlsClient { updateTile(newest.tile, client: tlsClient, token: generation) }
        }
        for frame in relayFrames where negotiatedAiding { receiveAiding(frame) }
        if capture.hasGaps {
            presentation.status = "Sensor export incomplete. Samples missing."
        } else if newest != nil {
            presentation.status = notifying ? "Secure connection" : "Dashboard only"
        }
        return true
    }

    private func requestExport(telemetry: TrackerTelemetry, at now: ContinuousClock.Instant) {
        guard notifying, !requestedExport, let tlsClient else { return }
        requestedExport = true
        lastExportData = now
        let request: Data
        if telemetry.relay == 1 && aidingEndpoint != nil {
            negotiatedAiding = true
            request = TrackerExportFrames.relayRequest
        } else if telemetry.imuScaleBits?.count == 2 {
            request = TrackerExportFrames.timedRequest
        } else {
            request = telemetry.exportVersion == 2 ? TrackerExportFrames.compactRequest : TrackerExportFrames.request
        }
        let token = generation
        let negotiated = telemetry.syslogVersion == 1 ? TrackerExportFrames.includingSyslog(request) : request
        tlsClient.send(content: negotiated, completion: .contentProcessed { [weak self] error in
            guard let self, self.generation == token, error != nil else { return }
            self.recover("Could not request sensor export")
        })
    }

    private func updateTile(_ wanted: TrackerTile?, client: NWConnection, token: UUID) {
        wantedTile = wanted
        if wanted == nil { offeredTile = nil }
        guard let wanted, wanted != offeredTile, tileTask == nil else { return }
        offeredTile = wanted
        tileTask = Task { [weak self, weak client] in
            let reply = await wanted.download()
            guard let self, let client, !Task.isCancelled else { return }
            self.queue.async {
                guard self.generation == token else { return }
                if self.wantedTile == wanted {
                    self.sendTile(reply, from: 0, client: client, token: token)
                } else {
                    self.tileTask = nil
                    self.updateTile(self.wantedTile, client: client, token: token)
                }
            }
        }
    }

    // Keep TLS writes smaller than the tracker record buffer. Once started,
    // finish the response even if the viewport changes so framing stays intact.
    private func sendTile(_ reply: Data, from offset: Int, client: NWConnection, token: UUID) {
        if offset == reply.count {
            sendingTile = false
            sendAiding()
            tileTask = nil
            updateTile(wantedTile, client: client, token: token)
            return
        }
        sendingTile = true
        let end = min(offset + 512, reply.count)
        client.send(content: reply.subdata(in: offset..<end), completion: .contentProcessed { [weak self, weak client] error in
            guard let self, let client, self.generation == token else { return }
            if error != nil { self.recover("Secure connection closed"); return }
            self.sendTile(reply, from: end, client: client, token: token)
        })
    }

    private func receiveAiding(_ frame: TrackerRelayFrame) {
        switch frame.kind {
        case .open:
            guard aiding == nil, aidingPending == nil else { return }
            guard let endpoint = aidingEndpoint, endpoint.wire == frame.data else {
                aidingPending = TrackerRelayFrame(kind: .close, id: frame.id)
                sendAiding()
                return
            }
            let connection = AidingConnection(id: frame.id, endpoint: endpoint)
            aiding = connection
            connection.socket.stateUpdateHandler = { [weak self, weak connection] state in
                guard let self, let connection, self.aiding === connection else { return }
                switch state {
                case .ready: self.readAiding(connection)
                case .failed: self.closeAiding(connection, reply: true)
                default: break
                }
            }
            connection.socket.start(queue: queue)
        case .data:
            guard let connection = aiding, connection.id == frame.id else { return }
            guard connection.sending < 4 else {
                closeAiding(connection, reply: true)
                return
            }
            connection.sending += 1
            connection.socket.send(content: frame.data, completion: .contentProcessed { [weak self, weak connection] error in
                guard let self, let connection, self.aiding === connection else { return }
                connection.sending -= 1
                if error != nil { self.closeAiding(connection, reply: true) }
            })
        case .close:
            if let connection = aiding, connection.id == frame.id {
                closeAiding(connection, reply: false)
            }
        }
    }

    private func readAiding(_ connection: AidingConnection) {
        connection.socket.receive(minimumIncompleteLength: 1, maximumLength: TrackerRelayFrame.maximumData) {
            [weak self, weak connection] data, _, done, error in
            guard let self, let connection, self.aiding === connection else { return }
            guard error == nil, let data, !data.isEmpty else {
                self.closeAiding(connection, reply: true)
                return
            }
            connection.eof = done
            self.aidingPending = TrackerRelayFrame(kind: .data, id: connection.id, data: data)
            self.sendAiding()
        }
    }

    private func sendAiding() {
        guard !sendingTile, !sendingAiding, let frame = aidingPending, let client = tlsClient else { return }
        aidingPending = nil
        guard let content = frame.encode() else { recover("Invalid GNSS relay frame"); return }
        sendingAiding = true
        let token = generation
        client.send(content: content, completion: .contentProcessed { [weak self] error in
            guard let self, self.generation == token else { return }
            self.sendingAiding = false
            if error != nil { self.recover("Secure connection closed"); return }
            if frame.kind == .data, let connection = self.aiding, frame.id == connection.id {
                if connection.eof {
                    self.closeAiding(connection, reply: true)
                } else {
                    self.readAiding(connection)
                }
            }
            self.sendAiding()
        })
    }

    private func closeAiding(_ connection: AidingConnection, reply: Bool) {
        aiding = nil
        aidingPending = reply ? TrackerRelayFrame(kind: .close, id: connection.id) : nil
        connection.socket.cancel()
        sendAiding()
    }

    private func receiveCiphertext(_ conn: NWConnection, token: UUID) {
        let limit = notifying ? ingressPayload * (windowedWrites ? Self.windowPackets : 1) : 20
        conn.receive(minimumIncompleteLength: 1, maximumLength: limit) { [weak self] data, _, done, error in
            guard let self, self.generation == token else { return }
            guard !done, error == nil, let data, !data.isEmpty else {
                self.recover("Secure connection closed")
                return
            }
            self.pending = data
            self.pump()
        }
    }

    private func pump() {
        guard let peripheral, let ingress, let egress, relay != nil else { return }
        let retryAcknowledgement = requestedExport &&
            acknowledgementRetryAt.map { ContinuousClock.now >= $0 } == true
        if notifying, acknowledgementPending || retryAcknowledgement {
            if peripheral.canSendWriteWithoutResponse {
                #if DEBUG
                if !acknowledgementPending { transportProbe.acknowledgementRetries += 1 }
                transportProbe.acknowledgements += 1
                #endif
                acknowledgementPending = false
                acknowledgementRetryAt = .now + .milliseconds(60)
                peripheral.writeValue(notificationStream.acknowledgement, for: ingress, type: .withoutResponse)
            } else {
                #if DEBUG
                transportProbe.blockedAcknowledgementTurns += 1
                #endif
            }
        }
        guard operation == nil, !relaySending else { return }
        if let pending, notifying || writesSinceRead < 4 {
            if !notifying { writesSinceRead += 1 }
            if writeDeadline == nil { writeDeadline = .now + .seconds(2) }
            if windowedWrites {
                pumpWindow(pending, to: peripheral, ingress: ingress)
            } else {
                operation = .write
                peripheral.writeValue(notifying ? Data([0]) + pending : pending, for: ingress, type: .withResponse)
            }
        } else if !notifying {
            writesSinceRead = 0
            operation = .read
            peripheral.readValue(for: egress)
        }
    }

    private func pumpWindow(_ bytes: Data, to peer: CBPeripheral, ingress: CBCharacteristic) {
        // An acknowledged tail confirms every byte through the end of the window.
        while windowSent < bytes.count, peer.canSendWriteWithoutResponse {
            let end = min(windowSent + ingressPayload, bytes.count)
            var offset = (ingressOffset &+ UInt32(windowSent)).littleEndian
            var packet = Data([3])
            withUnsafeBytes(of: &offset) { packet.append(contentsOf: $0) }
            packet.append(bytes[(bytes.startIndex + windowSent)..<(bytes.startIndex + end)])
            windowSent = end
            let tail = end == bytes.count
            if tail { operation = .write }
            peer.writeValue(packet, for: ingress, type: tail ? .withResponse : .withoutResponse)
        }
    }

    private func probeIngress(_ peer: CBPeripheral, ingress: CBCharacteristic, limit: Int, windowed: Bool) {
        var probe = Data(repeating: 0, count: limit)
        probe[0] = windowed ? 4 : 2
        operation = .probe(limit: limit, windowed: windowed)
        peer.writeValue(probe, for: ingress, type: .withResponse)
    }
}

extension TrackerConnection: CBCentralManagerDelegate, CBPeripheralDelegate {
    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        guard central === manager else { return }
        switch central.state {
        case .poweredOn: beginDiscovery(central)
        case .unknown, .resetting: break
        case .poweredOff:
            disconnectingPeer = nil
            if presentation.active { recover("Bluetooth is unavailable") }
        default: stop("Bluetooth is unavailable")
        }
    }

    func centralManager(_ central: CBCentralManager, didDiscover peripheral: CBPeripheral,
                        advertisementData: [String: Any], rssi RSSI: NSNumber) {
        guard central === manager, foreground, presentation.active, self.peripheral == nil, disconnectingPeer == nil,
              pairedTracker == nil || peripheral.identifier == pairedTracker else { return }
        if (advertisementData[CBAdvertisementDataServiceUUIDsKey] as? [CBUUID])?.contains(Self.exportService.uuid) == true {
            requiresExport = true
        }
        connect(central, to: peripheral)
    }

    func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        guard central === manager, peripheral === self.peripheral else { return }
        presentation.status = "Reading tracker services"
        peripheral.discoverServices(Self.services)
    }

    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: Error?) {
        connectionEnded(central, peripheral, message: "Tracker disconnected")
    }

    func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
        connectionEnded(central, peripheral, message: "Could not reach tracker")
    }

    private func connectionEnded(_ central: CBCentralManager, _ peer: CBPeripheral, message: String) {
        guard central === manager else { return }
        if peer === disconnectingPeer {
            disconnectingPeer = nil
            if connectAfterDisconnect {
                connectAfterDisconnect = false
                beginDiscovery(central)
            }
        } else if peer === peripheral {
            recover(message)
        }
    }

    func peripheral(_ peer: CBPeripheral, didDiscoverServices error: Error?) {
        guard peer === peripheral else { return }
        guard error == nil, let offered = peer.services else {
            stop("Tracker service unavailable")
            return
        }
        if let service = offered.first(where: { $0.uuid == Self.exportService.uuid }) {
            requiresExport = true
            peer.discoverCharacteristics([Self.exportService.ingress, Self.exportService.egress], for: service)
        } else if !requiresExport, let service = offered.first(where: { $0.uuid == Self.dashboardService.uuid }) {
            peer.discoverCharacteristics([Self.dashboardService.ingress, Self.dashboardService.egress], for: service)
        } else {
            stop("Tracker service unavailable")
        }
    }

    func peripheral(_ peer: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard peer === peripheral, listener == nil else { return }
        let profile = service.uuid == Self.exportService.uuid ? Self.exportService : Self.dashboardService
        ingress = service.characteristics?.first {
            $0.uuid == profile.ingress && $0.properties.contains(.write)
                && (!profile.notifications || $0.properties.contains(.writeWithoutResponse))
        }
        egress = service.characteristics?.first {
            $0.uuid == profile.egress && $0.properties.contains(profile.notifications ? .notify : .read)
        }
        guard error == nil, ingress != nil, egress != nil,
              peer.maximumWriteValueLength(for: .withResponse) >= 20 else {
            stop("Tracker transport unavailable")
            return
        }
        if let egress, profile.notifications {
            peer.setNotifyValue(true, for: egress)
        } else {
            establishRelay()
        }
    }

    func peripheral(_ peer: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic, error: Error?) {
        guard peer === peripheral, characteristic === egress else { return }
        if listener == nil {
            guard error == nil && characteristic.isNotifying else {
                recover("Could not subscribe to sensor export")
                return
            }
            guard !notifying else { return }
            notifying = true
            // CoreBluetooth may cache the service layout across firmware updates.
            // Test the direct ATT size using the existing write characteristic.
            let limit = min(244, peer.maximumWriteValueLength(for: .withoutResponse),
                            peer.maximumWriteValueLength(for: .withResponse))
            if let ingress, limit > 20 {
                probeIngress(peer, ingress: ingress, limit: limit, windowed: true)
            } else {
                establishRelay()
            }
        } else if notifying && (error != nil || !characteristic.isNotifying) {
            recover("Tracker notifications stopped")
        }
    }

    func peripheral(_ peer: CBPeripheral, didWriteValueFor characteristic: CBCharacteristic, error: Error?) {
        guard peer === peripheral, characteristic === ingress else { return }
        if case .probe(let limit, let windowed) = operation {
            operation = nil
            if error == nil {
                windowedWrites = windowed
                ingressPayload = limit - (windowed ? 5 : 1)
            } else if windowed {
                probeIngress(peer, ingress: characteristic, limit: limit, windowed: false)
                return
            }
            establishRelay()
            return
        }
        guard operation == .write else { return }
        operation = nil
        // A full queue or missing earlier chunk rejects the tail. Resend the
        // same bytes from the window start so the tracker can skip duplicates.
        if (error as? CBATTError)?.code == .unlikelyError, writeRetries < 32 {
            writeRetries += 1
            windowSent = 0
            writesSinceRead = 4
            return
        }
        guard error == nil, let relay else { recover("Bluetooth write failed"); return }
        writeRetries = 0
        writeDeadline = nil
        if windowedWrites { ingressOffset &+= UInt32(windowSent) }
        windowSent = 0
        pending = nil
        receiveCiphertext(relay, token: generation)
        // The periodic read gives the tracker a chance to drain outgoing ciphertext.
    }

    func peripheralIsReady(toSendWriteWithoutResponse peer: CBPeripheral) {
        guard peer === peripheral else { return }
        pump()
    }

    func peripheral(_ peer: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: Error?) {
        guard peer === peripheral, characteristic === egress, notifying || operation == .read else { return }
        guard error == nil, let packet = characteristic.value,
              packet.count <= (notifying ? 244 : 20), let relay else {
            recover("Bluetooth data failed")
            return
        }
        let data: Data
        if notifying {
            guard packet.count > 4 else { recover("Invalid Bluetooth notification"); return }
            #if DEBUG
            transportProbe.received(packet, expected: notificationStream.offset)
            #endif
            // Keep this offset unacknowledged if local relay storage is full.
            guard relayBytes + notificationStream.bufferedCount + packet.count - 4 <= 8192 else {
                #if DEBUG
                transportProbe.relayRejectedPackets += 1
                #endif
                return
            }
            acknowledgementPending = true
            let accepted = notificationStream.accept(packet)
            #if DEBUG
            transportProbe.peakBufferedBytes = max(transportProbe.peakBufferedBytes, notificationStream.bufferedCount)
            #endif
            guard let accepted else { return }
            #if DEBUG
            transportProbe.contiguousBytes += accepted.count
            #endif
            data = accepted
        } else {
            operation = nil
            guard !packet.isEmpty else { return }
            data = packet
        }
        relayBytes += data.count
        #if DEBUG
        transportProbe.peakRelayBytes = max(transportProbe.peakRelayBytes, relayBytes)
        #endif
        relaySending = !notifying
        let token = generation
        relay.send(content: data, completion: .contentProcessed { [weak self] error in
            guard let self, self.generation == token else { return }
            self.relayBytes -= data.count
            self.relaySending = false
            if error != nil { self.recover("Secure connection closed") }
        })
    }
}
