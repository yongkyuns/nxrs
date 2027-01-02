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

/// A saved CoreBluetooth identifier is a discovery hint. The TLS pairing key
/// is the identity proof and can authenticate a tracker with a new address.
struct TrackerDiscovery {
    enum Action: Equatable { case connect, deferCandidate, ignore }
    var preferred: UUID?
    private(set) var alternate: UUID?
    private var rejected: [UUID] = []

    mutating func beginScan(preferred: UUID?) {
        self.preferred = preferred
        alternate = nil
    }

    mutating func offer(_ id: UUID) -> Action {
        guard !rejected.contains(id) else { return .ignore }
        if preferred == nil || preferred == id { return .connect }
        guard alternate == nil else { return .ignore }
        alternate = id
        return .deferCandidate
    }

    mutating func reject(_ id: UUID) {
        guard !rejected.contains(id) else { return }
        if rejected.count == 4 { rejected.removeFirst() }
        rejected.append(id)
    }

    mutating func authenticated() {
        alternate = nil
        rejected = []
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
    var lastRecovery: String?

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
    var position: TrackerTelemetry.Position?
    var active = false
    var history = TrackerHistory()
    var exporting = false
    var production = false
    var interruptions = 0
    var recording: TrackerRecordingState = .idle
    var collectorStatus = "Off"
    var fusedRoute: [TrackerTelemetry.Position] = []
    var rawFixFresh = false
    var voiceStatus = "Ready"
    var voiceText = ""
    var firmwareStatus = ""
    var firmwareProgress: Double?
    #if DEBUG
    var transport = TrackerTransportProbe()
    #endif
}

@MainActor final class TrackerBluetooth: ObservableObject {
    @Published private var presentation = TrackerPresentation()
    @Published private(set) var savedPairing: TrackerPairing?
    @Published private(set) var pairingError: String?
    private let store: TrackerPairingStore
    private let voice: Bool

    init(voice: Bool = false) {
        self.voice = voice
        store = TrackerPairingStore(service: voice ? "org.nxrs.voice.pairing" : "org.nxrs.motion.pairing")
    }

    var voiceStatus: String { presentation.voiceStatus }
    var voiceText: String { presentation.voiceText }

    func removeVoiceEntry(_ id: UInt64) {
        connection.dispatch { $0.removeVoiceEntry(id) }
    }

    private var attempt = UUID()
    private lazy var connection = TrackerConnection(voiceSession: voice ? VoiceSession() : nil, present: { [weak self] snapshot in
        self?.presentation = snapshot
    }, authenticated: { [weak self] pairing, attempt in
        guard let self, self.attempt == attempt else { return }
        guard self.savedPairing?.peer != pairing.peer || self.savedPairing?.key != pairing.key else { return }
        do {
            try self.store.save(pairing)
            self.savedPairing = pairing
            self.pairingError = nil
        } catch {
            self.pairingError = "Could not save the pairing on this iPhone"
        }
    })

    func restore(aidingRelay: String, collector: TrackerCollector.Configuration?) {
        do {
            savedPairing = try store.read()
            if let pairing = savedPairing {
                start(key: pairing.key, peer: pairing.peer, aidingRelay: aidingRelay, collector: collector)
            }
        } catch {
            pairingError = "Could not read the saved pairing"
        }
    }

    func reconnect(aidingRelay: String, collector: TrackerCollector.Configuration?) {
        guard let pairing = savedPairing else { return }
        start(key: pairing.key, peer: pairing.peer, aidingRelay: aidingRelay, collector: collector)
    }

    func forget() {
        TrackerProductionCollector.pause()
        stop()
        do {
            try store.remove()
            savedPairing = nil
            pairingError = nil
        } catch {
            pairingError = "Could not remove the saved pairing"
        }
    }

    #if DEBUG
    func showPreview() {
        var snapshot = TrackerPresentation()
        snapshot.status = "Secure connection"
        snapshot.active = true
        snapshot.exporting = true
        snapshot.rawFixFresh = true
        let data = Data((#"{"v":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"live","lat_deg":37.5664,"lon_deg":126.9769,"speed_mps":4.8},"position":{"timestamp_us":5000000,"lat_deg":37.5666,"lon_deg":126.9775,"imu":1,"heading_deg":25}}"# + "\n").utf8)
        var frames = TrackerExportFrames()
        try? frames.receive(data, snapshot: { snapshot.reading = $0 }, measurement: { _ in })
        snapshot.position = snapshot.reading?.position
        for i in 0..<500 {
            for source in 0..<2 {
                let phase = Float(i) * 0.11 + Float(source)
                snapshot.history.append(.imu(index: source, sequence: UInt32(i), receivedMS: UInt64(i * 10),
                                             accel: [sin(phase) * 2, cos(phase) * 3, 9.8 + sin(phase) * 0.8],
                                             gyro: [sin(phase), cos(phase), 0]))
            }
        }
        for i in 0..<12 {
            snapshot.history.append(.fix(sequence: UInt32(i), receivedMS: UInt64(i * 500),
                                         latitude: 37.5653 + Double(i) * 0.0001,
                                         longitude: 126.9769, speed: 4.8))
            if let position = try? JSONDecoder().decode(TrackerTelemetry.Position.self, from: Data(
                "{\"timestamp_us\":\(i * 500_000),\"lat_deg\":\(37.5655 + Double(i) * 0.0001),\"lon_deg\":126.9775,\"imu\":1,\"heading_deg\":25}".utf8)) {
                snapshot.fusedRoute.append(position)
            }
        }
        presentation = snapshot
    }
    #endif

    var status: String { presentation.status }
    var reading: TrackerTelemetry? { presentation.reading }
    var position: TrackerTelemetry.Position? { presentation.position }
    var active: Bool { presentation.active }
    var history: TrackerHistory { presentation.history }
    var exporting: Bool { presentation.exporting }
    var production: Bool { presentation.production }
    var interruptions: Int { presentation.interruptions }
    var recording: TrackerRecordingState { presentation.recording }
    var fusedRoute: [TrackerTelemetry.Position] { presentation.fusedRoute }
    var rawFixFresh: Bool { presentation.rawFixFresh }
    var collectorStatus: String { presentation.collectorStatus }

    var firmwareStatus: String { presentation.firmwareStatus }
    var firmwareProgress: Double? { presentation.firmwareProgress }

    func updateFirmware(_ url: URL) {
        let targetAttempt = attempt
        Task {
            do {
                let upload = try await Task.detached {
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    return try FirmwareUpload.read(url)
                }.value
                guard attempt == targetAttempt else { return }
                connection.dispatch { $0.beginFirmwareUpdate(upload) }
            } catch {
                guard attempt == targetAttempt else { return }
                presentation.firmwareStatus = "Could not read a signed firmware image"
            }
        }
    }

    func cancelFirmwareUpdate() { connection.dispatch { $0.cancelFirmwareUpdate() } }

    func setDeveloperCapture(_ enabled: Bool) { connection.dispatch { $0.setDeveloperCapture(enabled) } }
    func startRecording() { connection.dispatch { $0.startRecording() } }
    func stopRecording() { connection.dispatch { $0.finishRecording(.stopped) } }

    #if DEBUG && targetEnvironment(simulator)
    func replayRecording(from source: URL, into directory: URL, rate: Int) async {
        guard FileManager.default.fileExists(atPath: source.path) else {
            await replayTurn { $0.stop("No recorded replay fixture") }
            return
        }
        do {
            var replay = try TrackerReplaySource(source)
            await replayTurn { $0.beginRecordedReplay(directory: directory) }
            let clock = ContinuousClock()
            let start = clock.now
            while let chunk = try replay.next() {
                let elapsed = Int64(chunk.milliseconds)
                try await clock.sleep(until: start + .milliseconds(elapsed / Int64(rate)))
                let accepted = await withCheckedContinuation { continuation in
                    connection.dispatch { owner in
                        let now = start + .milliseconds(elapsed)
                        continuation.resume(returning: owner.refreshTelemetry(at: now)
                            && owner.receiveAuthenticatedData(chunk.bytes, at: now))
                    }
                }
                guard accepted else { throw CocoaError(.fileReadCorruptFile) }
            }
            await replayTurn { $0.completeRecordedReplay() }
        } catch {
            await replayTurn { $0.stop("Recorded replay failed", keepExport: true, recordingEnd: .invalidStream) }
        }
    }

    private func replayTurn(_ operation: @escaping @Sendable (TrackerConnection) -> Void) async {
        await withCheckedContinuation { continuation in
            connection.dispatch { owner in
                operation(owner)
                continuation.resume()
            }
        }
    }
    #endif

    func start(key: String, peer: UUID? = nil, aidingRelay: String = "",
               collector: TrackerCollector.Configuration? = nil) {
        attempt = UUID()
        let id = attempt
        connection.dispatch { $0.start(key: key, aidingRelay: aidingRelay, peer: peer, collector: collector, attempt: id) }
    }

    func stop() {
        attempt = UUID()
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

/// BLE transport and decoding share one serial queue. The optional IP
/// collector owns its own queue and accepts a bounded summary handoff.
final class TrackerConnection: NSObject, @unchecked Sendable {
    private let queue = DispatchQueue(label: "org.nxrs.tracker.bluetooth", qos: .userInitiated)
    private let updates: TrackerUpdates
    private let voiceSession: VoiceSession?
    private var deviceName: String { voiceSession == nil ? "tracker" : "wearable" }
    private var deviceTitle: String { deviceName.capitalized }
    private let authenticated: @MainActor @Sendable (TrackerPairing, UUID) -> Void
    private var attempt = UUID()
    private var collectorConfiguration: TrackerCollector.Configuration?
    private var collector: TrackerCollector?
    private var productionCollector: TrackerProductionCollector?
    private var productionOpening = false
    private var lastProductionSample: (source: UInt32, timestamp: UInt64)?
    private var productionUpload: Bool { collectorConfiguration?.production != nil }
    private var developerCapture = false
    private var productionSubscription: Bool {
        voiceSession == nil && (!developerCapture || (!foreground && productionUpload))
    }
    private var productionCadence = TrackerProductionCadence()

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

    init(voiceSession: VoiceSession? = nil, present: @escaping @MainActor @Sendable (TrackerPresentation) -> Void,
         authenticated: @escaping @MainActor @Sendable (TrackerPairing, UUID) -> Void = { _, _ in }) {
        updates = TrackerUpdates(present: present)
        self.voiceSession = voiceSession
        self.authenticated = authenticated
    }

    func dispatch(_ operation: @escaping @Sendable (TrackerConnection) -> Void) {
        queue.async { [self] in operation(self) }
    }

    private struct Service {
        let uuid: CBUUID
        let ingress: CBUUID
        let egress: CBUUID
        let notifications: Bool

        init(_ prefix: String, first: Int, notifications: Bool) {
            uuid = CBUUID(string: prefix + String(first))
            ingress = CBUUID(string: prefix + String(first + 1))
            egress = CBUUID(string: prefix + String(first + 2))
            self.notifications = notifications
        }
    }
    private var dashboardService: Service {
        voiceSession == nil
            ? Service("3CB1DE6E-A955-49B7-BE4F-C4572D3F340", first: 0, notifications: false)
            : Service("0433CDAD-E2B8-4223-A779-8DFBA852810", first: 1, notifications: false)
    }
    private var exportService: Service {
        voiceSession == nil
            ? Service("3CB1DE6E-A955-49B7-BE4F-C4572D3F342", first: 0, notifications: true)
            : Service("0433CDAD-E2B8-4223-A779-8DFBA852810", first: 4, notifications: true)
    }
    private var services: [CBUUID] { [exportService.uuid, dashboardService.uuid] }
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
    private var discovery = TrackerDiscovery()
    private var foreground = true
    private var canConnect: Bool { foreground || voiceSession != nil || productionUpload }
    private var retries = 0
    private var frames = TrackerExportFrames()
    private var capture = TrackerHistory()
    private var recording: TrackerRecording?
    private var recordingPaused = false
    private var recordingRecoveryDeadline: ContinuousClock.Instant?
    private static let recordingRecoverySeconds = 30
    private var lastPlot: ContinuousClock.Instant?
    private var notifying = false
    private var requestedExport = false
    private var positionsRequested = false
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
    private var lastPosition: ContinuousClock.Instant?
    private var lastPositionTimestamp: UInt64?
    private var lastStreamData: ContinuousClock.Instant?
    private var lastExportData: ContinuousClock.Instant?
    private var lastRawFix: ContinuousClock.Instant?
    private var firmware: FirmwareUpload?
    private var firmwareDeadline: ContinuousClock.Instant?
    private var firmwareRestart = false
    private var firmwareExpectedVersion: Data?
    private var firmwareVersionReply = Data()

    func start(key: String, aidingRelay: String = "", peer: UUID? = nil,
               collector configuration: TrackerCollector.Configuration? = nil, developerCapture: Bool = false,
               attempt: UUID = UUID()) {
        stop()
        self.attempt = attempt
        presentation.collectorStatus = "Off"
        self.developerCapture = developerCapture
        if let configuration {
            guard configuration.valid else { presentation.status = "Invalid collector settings"; return }
            collectorConfiguration = configuration
            presentation.collectorStatus = "Waiting for tracker"
        }
        presentation.production = productionSubscription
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
            presentation.status = "Enter the 64 hex digits from the \(deviceName)"
            return
        }
        pairingKey = bytes
        pairedTracker = peer
        voiceSession?.prepare()
        presentation.interruptions = 0
        presentation.active = true
        connect()
    }

    func removeVoiceEntry(_ id: UInt64) {
        if voiceSession?.removeEntry(id) == true { presentation.voiceStatus = "Entry removed" }
    }

    private func connect() {
        guard canConnect, presentation.active, pairingKey != nil else { return }
        if let deadline = firmwareDeadline, ContinuousClock.now >= deadline {
            firmware = nil
            firmwareExpectedVersion = nil
            firmwareRestart = false
            firmwareDeadline = nil
            presentation.firmwareProgress = nil
            presentation.firmwareStatus = "Could not verify the firmware update before the deadline"
        }
        presentation.status = pairedTracker == nil ? "Looking for \(deviceName)" : "Reconnecting to \(deviceName)"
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
        guard canConnect, presentation.active, peripheral == nil, central.state == .poweredOn else { return }
        if disconnectingPeer != nil {
            connectAfterDisconnect = true
            return
        }
        discovery.beginScan(preferred: pairedTracker)
        central.scanForPeripherals(withServices: services)
    }

    private func connect(_ central: CBCentralManager, to peer: CBPeripheral) {
        peripheral = peer
        presentation.status = "Connecting to \(deviceName)"
        central.stopScan()
        peer.delegate = self
        central.connect(peer)
    }

    func beginFirmwareUpdate(_ upload: FirmwareUpload) {
        guard voiceSession == nil, notifying, pairedTracker != nil, presentation.active,
              recording == nil, firmware == nil, firmwareExpectedVersion == nil, !firmwareRestart else {
            presentation.firmwareStatus = "Connect to the tracker and stop recording first"
            return
        }
        firmware = upload
        firmwareDeadline = .now + .seconds(900)
        presentation.firmwareStatus = "Connecting for firmware update"
        presentation.firmwareProgress = 0
        // The command is admitted before telemetry negotiation on a fresh
        // authenticated session, avoiding mixed sensor and firmware frames.
        retireConnection()
        connect()
    }

    func cancelFirmwareUpdate() {
        guard firmware != nil else { return }
        firmware = nil
        firmwareDeadline = nil
        presentation.firmwareProgress = nil
        presentation.firmwareStatus = "Firmware upload cancelled"
        retireConnection()
        connect()
    }

    func startRecording() {
        guard firmware == nil, !firmwareRestart, presentation.active, presentation.exporting, capture.hasData, recording == nil else { return }
        do {
            openRecording(directory: try TrackerRecording.directory())
        } catch {
            presentation.recording = .failed
        }
    }

    private func openRecording(directory: URL) {
        recording = TrackerRecording(directory: directory) { [weak self] result in
            self?.dispatch { connection in
                connection.recording = nil
                connection.recordingPaused = false
                connection.recordingRecoveryDeadline = nil
                switch result {
                case let .success(archive): connection.presentation.recording = .saved(archive)
                case .failure(let error as TrackerRecording.WriteError) where error == .noSamples:
                    connection.presentation.recording = .empty
                case .failure: connection.presentation.recording = .failed
                }
            }
        }
        presentation.recording = .recording
    }

    #if DEBUG && targetEnvironment(simulator)
    func beginRecordedReplay(directory: URL) {
        stop()
        notifying = true
        presentation.active = true
        presentation.exporting = true
        openRecording(directory: directory)
    }

    func completeRecordedReplay() {
        presentation.history = capture
        presentation.status = "Replay finished"
        finishRecording(.stopped)
    }
    #endif

    func finishRecording(_ reason: TrackerRecording.End) {
        guard let recording, case .recording = presentation.recording else { return }
        recordingRecoveryDeadline = nil
        recordingPaused = false
        presentation.recording = .saving
        recording.finish(reason)
    }

    func interruptRecording(_ reason: TrackerRecording.Interruption, at now: ContinuousClock.Instant = .now) {
        guard let recording, case .recording = presentation.recording else { return }
        if !recordingPaused {
            recordingPaused = true
            recording.interrupt(reason)
        }
        if reason == .backgrounded {
            recordingRecoveryDeadline = nil
        } else {
            startRecordingRecovery(at: now)
        }
    }

    private func startRecordingRecovery(at now: ContinuousClock.Instant) {
        guard foreground, recordingPaused, recordingRecoveryDeadline == nil else { return }
        recordingRecoveryDeadline = now.advanced(by: .seconds(Self.recordingRecoverySeconds))
        queue.asyncAfter(deadline: .now() + .seconds(Self.recordingRecoverySeconds)) { [weak self] in
            self?.expireRecordingRecovery(at: .now)
        }
    }

    func expireRecordingRecovery(at now: ContinuousClock.Instant) {
        if let deadline = recordingRecoveryDeadline, now >= deadline {
            finishRecording(.disconnected)
        }
    }

    func stop(_ message: String = "Disconnected", keepExport: Bool = false,
              recordingEnd: TrackerRecording.End = .disconnected) {
        let accepted = keepExport ? capture : nil
        let exporting = presentation.exporting
        if firmware != nil { presentation.firmwareStatus = "Firmware upload interrupted" }
        firmware = nil
        firmwareRestart = false
        firmwareExpectedVersion = nil
        firmwareDeadline = nil
        presentation.firmwareProgress = nil
        finishRecording(recordingEnd)
        presentation.active = false
        presentation.production = false
        developerCapture = false
        productionCadence = TrackerProductionCadence()
        pairingKey = nil
        pairedTracker = nil
        discovery = TrackerDiscovery()
        requiresExport = false
        retries = 0
        retireConnection()
        collectorConfiguration = nil
        productionCollector?.flushPending()
        productionCollector = nil
        productionOpening = false
        presentation.collectorStatus = "Off"
        if let accepted {
            presentation.history = accepted
            presentation.exporting = exporting
        }
        presentation.status = message
    }

    func setForeground(_ value: Bool) {
        guard foreground != value else { return }
        let wasProduction = productionSubscription
        foreground = value
        guard presentation.active else { return }
        // Production telemetry and voice handle CoreBluetooth notifications
        // in the background. Development capture retains its foreground policy.
        if productionUpload && firmware == nil && firmwareExpectedVersion == nil {
            if !value { productionCollector?.flushPending() }
            if wasProduction != productionSubscription {
                if value { startRecordingRecovery(at: .now) }
                else { interruptRecording(.backgrounded) }
                changeSubscription()
            }
            return
        }
        if voiceSession != nil { return }
        if value {
            retries = 0
            startRecordingRecovery(at: .now)
            connect()
        } else {
            if firmware != nil {
                firmware = nil
                firmwareDeadline = nil
                presentation.firmwareProgress = nil
                presentation.firmwareStatus = "Firmware upload interrupted"
            }
            interruptRecording(.backgrounded)
            retireConnection()
            presentation.status = "Paused"
        }
    }

    func setDeveloperCapture(_ enabled: Bool) {
        guard voiceSession == nil, presentation.active, firmware == nil,
              firmwareExpectedVersion == nil, !firmwareRestart, recording == nil,
              developerCapture != enabled else { return }
        developerCapture = enabled
        changeSubscription()
    }

    private func changeSubscription() {
        presentation.production = productionSubscription
        retireConnection()
        retries = 0
        connect()
    }

    private func recover(_ message: String) {
        #if DEBUG
        transportProbe.lastRecovery = message
        #endif
        if firmware != nil {
            firmware = nil
            firmwareDeadline = nil
            presentation.firmwareProgress = nil
            presentation.firmwareStatus = "Firmware upload interrupted: \(message)"
        }
        firmwareRestart = false
        firmwareVersionReply.removeAll(keepingCapacity: true)
        guard pairedTracker != nil || retries < 3 else {
            stop(message)
            return
        }
        presentation.interruptions += 1
        interruptRecording(.reconnecting)
        retireConnection()
        presentation.status = "Reconnecting to \(deviceName)"
        let delay = min(30, 1 << min(retries, 5))
        retries = min(retries + 1, 5)
        let token = generation
        queue.asyncAfter(deadline: .now() + .seconds(delay)) { [weak self] in
            guard let self, self.generation == token else { return }
            self.connect()
        }
    }

    private func retireConnection() {
        voiceSession?.retire()
        presentation.voiceStatus = "Ready"
        generation = UUID()
        presentation.reading = nil
        presentation.position = nil
        presentation.fusedRoute = []
        collector?.stop()
        collector = nil
        if collectorConfiguration != nil { presentation.collectorStatus = "Waiting for tracker" }
        lastReading = nil
        lastPosition = nil
        lastPositionTimestamp = nil
        lastStreamData = nil
        lastExportData = nil
        lastRawFix = nil
        presentation.rawFixFresh = false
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
        positionsRequested = false
        lastProductionSample = nil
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
            if let deadline = self.firmwareDeadline, now >= deadline {
                if self.firmwareExpectedVersion != nil {
                    self.firmwareExpectedVersion = nil
                    self.firmwareDeadline = nil
                    self.presentation.firmwareStatus = "Could not verify the installed firmware version"
                }
                self.recover("Firmware update timed out")
                return
            }
            if self.firmware == nil && self.firmwareExpectedVersion == nil && !self.firmwareRestart && !self.refreshTelemetry(at: now) {
                if self.requestedExport {
                    self.recover("Sensor samples stopped")
                } else {
                    self.recover("\(self.deviceTitle) data stopped")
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
        if let voiceSession {
            return !voiceSession.recording || lastStreamData.map { $0.duration(to: now) < .seconds(2) } == true
        }
        if let last = (productionSubscription ? lastStreamData : lastExportData ?? lastStreamData), last.duration(to: now) > .seconds(12) {
            return false
        }
        if let last = lastRawFix, last.duration(to: now) > .seconds(3), presentation.rawFixFresh {
            presentation.rawFixFresh = false
        }
        if let last = lastPosition, last.duration(to: now) > .seconds(3), presentation.position != nil {
            presentation.position = nil
        }
        if let last = lastReading, last.duration(to: now) > .seconds(4), presentation.reading != nil {
            presentation.reading = nil
            if !notifying { presentation.status = "Waiting for tracker data" }
        }
        return true
    }

    private func connectTLS(port: NWEndpoint.Port, options: NWProtocolTLS.Options, token: UUID) {
        presentation.status = "Authenticating \(deviceName)"
        let client = NWConnection(host: Self.loopback, port: port, using: NWParameters(tls: options))
        tlsClient = client
        client.stateUpdateHandler = { [weak self, weak client] state in
            guard let self, let client, self.generation == token else { return }
            switch state {
            case .ready:
                guard let metadata = client.metadata(definition: NWProtocolTLS.definition) as? NWProtocolTLS.Metadata,
                      tracker_tls_authenticated(metadata.securityProtocolMetadata)
                else {
                    self.stop("\(self.deviceTitle) authentication failed")
                    return
                }
                self.pairedTracker = self.peripheral?.identifier
                self.discovery.authenticated()
                if let peer = self.pairedTracker, let key = self.pairingKey {
                    let pairing = TrackerPairing(key: key.map { String(format: "%02x", $0) }.joined(), peer: peer)
                    let notify = self.authenticated
                    let id = self.attempt
                    DispatchQueue.main.async { notify(pairing, id) }
                }
                self.presentation.status = self.notifying || self.voiceSession != nil ? "Secure connection" : "Dashboard only"
                if self.voiceSession != nil {
                    self.lastStreamData = .now
                    self.retries = 0
                }
                if self.notifying {
                    self.presentation.exporting = !self.productionSubscription
                }
                if self.firmware != nil {
                    guard self.notifying else { self.recover("Firmware update requires BLE export support"); return }
                    self.presentation.exporting = false
                    self.lastStreamData = .now
                    self.presentation.firmwareStatus = "Waiting for tracker to accept update"
                    client.send(content: FirmwareUpload.request, completion: .contentProcessed { [weak self] error in
                        guard let self, self.generation == token else { return }
                        if error != nil { self.recover("Firmware request failed") }
                    })
                    self.receiveFirmware(client, token: token)
                } else if self.firmwareExpectedVersion != nil {
                    self.lastStreamData = .now
                    self.presentation.exporting = false
                    self.presentation.firmwareStatus = "Checking installed firmware version"
                    self.firmwareVersionReply.removeAll(keepingCapacity: true)
                    client.send(content: FirmwareUpload.infoRequest, completion: .contentProcessed { [weak self] error in
                        guard let self, self.generation == token else { return }
                        if error != nil { self.recover("Firmware version request failed") }
                    })
                    self.receiveFirmwareVersion(client, token: token)
                } else {
                    self.receiveTelemetry(client, token: token)
                }
            case .failed(let error):
                if case .tls = error,
                   let candidate = self.peripheral?.identifier {
                    if candidate == self.pairedTracker, self.retries >= 3 {
                        self.stop(self.voiceSession == nil ? "Tracker authentication failed. Scan a new pairing code." : "Wearable authentication failed. Check the pairing key.")
                        return
                    }
                    // A wrong-address peer cannot block discovery of a
                    // genuine tracker that changed its Bluetooth identifier.
                    if candidate != self.pairedTracker {
                        self.discovery.reject(candidate)
                        self.requiresExport = false
                    }
                }
                self.recover("\(self.deviceTitle) authentication or connection failed")
            default: break
            }
        }
        client.start(queue: queue)
    }

    private func receiveFirmware(_ client: NWConnection, token: UUID) {
        client.receive(minimumIncompleteLength: 1, maximumLength: 1024) { [weak self, weak client] data, _, done, error in
            guard let self, let client, self.generation == token else { return }
            if let data, !data.isEmpty, self.firmware != nil {
                do {
                    switch try self.firmware?.receive(data) {
                    case .ready:
                        self.presentation.firmwareStatus = "Sending firmware"
                        self.sendFirmware(client, token: token)
                    case .received:
                        self.firmwareExpectedVersion = self.firmware?.version
                        self.firmware = nil
                        self.firmwareRestart = true
                        self.firmwareDeadline = .now + .seconds(300)
                        self.presentation.firmwareProgress = nil
                        self.presentation.firmwareStatus = "Image sent; waiting for tracker restart"
                        client.send(content: FirmwareUpload.commit, completion: .contentProcessed { [weak self] error in
                            guard let self, self.generation == token else { return }
                            if error != nil { self.recover("Firmware commit delivery uncertain") }
                        })
                    case nil: break
                    }
                } catch {
                    self.recover("Tracker rejected the firmware upload")
                    return
                }
            }
            if done || error != nil { self.recover("Update connection closed"); return }
            self.receiveFirmware(client, token: token)
        }
    }

    private func receiveFirmwareVersion(_ client: NWConnection, token: UUID) {
        client.receive(minimumIncompleteLength: 1, maximumLength: 1024) { [weak self, weak client] data, _, done, error in
            guard let self, let client, self.generation == token else { return }
            if let data, let expected = self.firmwareExpectedVersion {
                do {
                    if let version = try FirmwareUpload.receiveVersion(data, buffer: &self.firmwareVersionReply) {
                        let number = FirmwareUpload.versionText(version)
                        self.presentation.firmwareStatus = version == expected
                            ? "Confirmed firmware version \(number)"
                            : "Requested update not installed; tracker is running \(number)"
                        self.firmwareExpectedVersion = nil
                        self.firmwareDeadline = nil
                        self.firmwareRestart = false
                        self.retireConnection()
                        self.connect()
                        return
                    }
                } catch {
                    self.recover("Invalid firmware version reply")
                    return
                }
            }
            if done || error != nil { self.recover("Waiting for confirmed firmware"); return }
            self.receiveFirmwareVersion(client, token: token)
        }
    }

    private func sendFirmware(_ client: NWConnection, token: UUID) {
        guard let bytes = firmware?.next() else { return }
        if let upload = firmware {
            presentation.firmwareProgress = Double(upload.sent) / Double(upload.count)
        }
        client.send(content: bytes, completion: .contentProcessed { [weak self, weak client] error in
            guard let self, let client, self.generation == token else { return }
            guard error == nil else { self.recover("Firmware write failed"); return }
            self.sendFirmware(client, token: token)
        })
    }

    private func receiveTelemetry(_ client: NWConnection, token: UUID) {
        client.receive(minimumIncompleteLength: 1, maximumLength: 1024) { [weak self, weak client] data, _, done, error in
            guard let self, let client, self.generation == token else { return }
            if let data {
                if let voice = self.voiceSession {
                    self.lastStreamData = .now
                    do {
                        try voice.receive(data, owner: self.queue, status: { [weak self] status, text in
                            guard let self, self.generation == token else { return }
                            self.presentation.voiceStatus = status
                            if let text { self.presentation.voiceText = text }
                        }, send: { [weak self, weak client] bytes in
                            guard let self, let client, self.generation == token else { return }
                            client.send(content: bytes, completion: .contentProcessed { [weak self] error in
                                guard let self, self.generation == token else { return }
                                if error != nil { self.recover("Voice reply failed") }
                            })
                        })
                    } catch {
                        self.recover("Incomplete voice recording")
                        return
                    }
                } else if !self.receiveAuthenticatedData(data, at: .now) { return }
            }
            if done || error != nil { self.recover("Secure connection closed"); return }
            self.receiveTelemetry(client, token: token)
        }
    }

    /// Applies the plaintext read from the authenticated tracker connection.
    func receiveAuthenticatedData(_ data: Data, at now: ContinuousClock.Instant) -> Bool {
        var newest: TrackerTelemetry?
        var measurements: [TrackerMeasurement] = []
        var positions: [TrackerTelemetry.Position?] = []
        var chunks: [TrackerSyslog] = []
        let recorder = recording
        var relayFrames: [TrackerRelayFrame] = []
        let terminal: String?
        do {
            try frames.receive(data, snapshot: { newest = $0 },
                               measurement: { measurements.append($0) },
                               relay: { relayFrames.append($0) },
                               syslog: { if recorder != nil || productionUpload { chunks.append($0) } },
                               position: { positions.append($0) })
            terminal = nil
        } catch TrackerFrames.FrameError.captureOverflow {
            terminal = "Sensor export incomplete. Tracker buffer filled."
        } catch let TrackerFrames.FrameError.captureOverflowAt(source, sequence) {
            let name = ["Onboard IMU", "Module IMU", "GNSS"][Int(source) - 1]
            terminal = "Sensor export incomplete. First missing: \(name) #\(sequence)."
        } catch {
            terminal = "Invalid tracker telemetry"
        }
        if !measurements.isEmpty || newest != nil || (productionSubscription && (!positions.isEmpty || !chunks.isEmpty)) {
            lastStreamData = now
            // A summary received before a development capture opens does not
            // prove acquisition recovered. Keep its reconnect backoff.
            if productionSubscription || !notifying || !measurements.isEmpty { retries = 0 }
        }
        if !measurements.isEmpty {
            lastExportData = now
            expireRecordingRecovery(at: now)
            if let recording, case .recording = presentation.recording {
                if recordingPaused {
                    recordingPaused = false
                    recordingRecoveryDeadline = nil
                    recording.resume()
                }
                recording.append(measurements)
            }
            for item in measurements {
                let before = capture.counts[2].received
                capture.append(item)
                if capture.counts[2].received != before {
                    lastRawFix = now
                    if !presentation.rawFixFresh { presentation.rawFixFresh = true }
                }
            }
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
            if productionUpload && developerCapture {
                finishRecording(.invalidStream)
                developerCapture = false
                changeSubscription()
            } else {
                stop(terminal, keepExport: true, recordingEnd: .invalidStream)
            }
            return false
        }
        if let newest {
            presentation.reading = newest
            if !positionsRequested { acceptPosition(newest.position, at: now) }
            if let configuration = collectorConfiguration, !productionUpload {
                if collector == nil {
                    let token = generation
                    collector = TrackerCollector(configuration: configuration) { [weak self] status in
                        self?.dispatch { connection in
                            guard connection.generation == token else { return }
                            connection.presentation.collectorStatus = status
                        }
                    }
                }
                collector?.offer(newest)
            }
            lastReading = now
            if productionUpload && productionCollector == nil { prepareProductionCollector() }
            requestExport(telemetry: newest, at: now)
            if let tlsClient { updateTile(newest.tile, client: tlsClient, token: generation) }
        }
        if let owner = productionCollector, productionUpload {
            // Production frames are paced by firmware. The developer stream
            // is faster, so admit at most one valid position each second here.
            for position in positions {
                let summary = lastReading.map { $0.duration(to: now) <= .seconds(3) } == true
                    ? presentation.reading : nil
                guard let report = TrackerProductionPosition(position: position, summary: summary, observedAt: Date()) else { continue }
                if let timestamp = report.deviceTimeUS,
                   lastProductionSample?.source == report.source && lastProductionSample?.timestamp == timestamp { continue }
                if !productionSubscription && !productionCadence.position(at: now) { continue }
                if let timestamp = report.deviceTimeUS { lastProductionSample = (report.source, timestamp) }
                if !owner.offer(position: report, logs: []) { presentation.collectorStatus = "Gateway handoff full" }
            }
            let admitted = productionSubscription ? chunks : productionCadence.logs(chunks, at: now)
            if !admitted.isEmpty, !owner.offer(position: nil, logs: admitted) { presentation.collectorStatus = "Gateway handoff full" }
        }
        for position in positions { acceptPosition(position, at: now) }
        for frame in relayFrames where negotiatedAiding { receiveAiding(frame) }
        if capture.hasGaps {
            presentation.status = "Sensor export incomplete. Samples missing."
        } else if newest != nil {
            presentation.status = notifying ? "Secure connection" : "Dashboard only"
        }
        return true
    }

    private func acceptPosition(_ position: TrackerTelemetry.Position?, at now: ContinuousClock.Instant) {
        lastPosition = position == nil ? nil : now
        if presentation.position != position { presentation.position = position }
        guard let position, position.timestampUS != lastPositionTimestamp else { return }
        lastPositionTimestamp = position.timestampUS
        // The marker and archive retain every distinct estimate. Keep the
        // on-map trail at two points per second for a bounded five-minute view.
        if presentation.fusedRoute.last.map({ position.timestampUS &- $0.timestampUS >= 500_000 }) ?? true {
            presentation.fusedRoute.append(position)
            if presentation.fusedRoute.count > 600 { presentation.fusedRoute.removeFirst() }
        }
        if !recordingPaused { recording?.append(position: position) }
    }

    private func prepareProductionCollector() {
        guard !productionOpening, let configuration = collectorConfiguration, configuration.production != nil else { return }
        productionOpening = true
        let token = attempt
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let result = Result {
                try TrackerProductionCollector.open(configuration) { [weak self] status in
                    self?.dispatch { connection in
                        guard connection.attempt == token, connection.productionUpload else { return }
                        connection.presentation.collectorStatus = status
                    }
                }
            }
            self?.dispatch { connection in
                guard connection.attempt == token, connection.productionUpload else { return }
                connection.productionOpening = false
                switch result {
                case .success(let owner):
                    connection.productionCollector = owner
                    if let reading = connection.presentation.reading {
                        connection.requestExport(telemetry: reading, at: .now)
                    }
                case .failure:
                    connection.presentation.collectorStatus = "Gateway outbox unavailable"
                }
            }
        }
    }

    private func requestExport(telemetry: TrackerTelemetry, at now: ContinuousClock.Instant) {
        guard notifying, !requestedExport, let tlsClient else { return }
        negotiatedAiding = telemetry.relay == 1 && aidingEndpoint != nil
        let negotiated: Data
        if productionSubscription {
            guard let request = TrackerExportFrames.productionRequest(telemetry: telemetry, relay: negotiatedAiding) else {
                presentation.collectorStatus = "Update tracker firmware for production telemetry"
                return
            }
            negotiated = request
            positionsRequested = true
            presentation.exporting = false
        } else {
            negotiated = TrackerExportFrames.negotiatedRequest(telemetry: telemetry, relay: negotiatedAiding)
            positionsRequested = telemetry.positionVersion == 1
            lastExportData = now
        }
        requestedExport = true
        let token = generation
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
        let voiceRecentlyActive = voiceSession != nil && lastStreamData.map { $0.duration(to: .now) < .seconds(5) } == true
        let retryAcknowledgement = (requestedExport || voiceRecentlyActive) &&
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
        guard central === manager, canConnect, presentation.active, self.peripheral == nil, disconnectingPeer == nil else { return }
        let exportOffered = (advertisementData[CBAdvertisementDataServiceUUIDsKey] as? [CBUUID])?
            .contains(exportService.uuid) == true
        switch discovery.offer(peripheral.identifier) {
        case .connect:
            if exportOffered { requiresExport = true }
            connect(central, to: peripheral)
        case .deferCandidate:
            let token = generation
            // Let the last authenticated peer advertise first. If its
            // address changed on reboot, authenticate another candidate
            // with the saved key instead of waiting on a stale identifier.
            queue.asyncAfter(deadline: .now() + .seconds(2)) { [weak self, weak central, peripheral] in
                guard let self, let central, self.generation == token, self.canConnect,
                      self.presentation.active, self.peripheral == nil,
                      self.disconnectingPeer == nil, central === self.manager else { return }
                self.requiresExport = exportOffered
                self.connect(central, to: peripheral)
            }
        case .ignore: break
        }
    }

    func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        guard central === manager, peripheral === self.peripheral else { return }
        presentation.status = "Reading \(deviceName) services"
        peripheral.discoverServices(services)
    }

    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: Error?) {
        connectionEnded(central, peripheral, message: "\(deviceTitle) disconnected")
    }

    func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
        connectionEnded(central, peripheral, message: "Could not reach \(deviceName)")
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
            stop("\(deviceTitle) service unavailable")
            return
        }
        if let service = offered.first(where: { $0.uuid == exportService.uuid }) {
            requiresExport = true
            peer.discoverCharacteristics([exportService.ingress, exportService.egress], for: service)
        } else if !requiresExport, let service = offered.first(where: { $0.uuid == dashboardService.uuid }) {
            peer.discoverCharacteristics([dashboardService.ingress, dashboardService.egress], for: service)
        } else {
            stop("\(deviceTitle) service unavailable")
        }
    }

    func peripheral(_ peer: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard peer === peripheral, listener == nil else { return }
        let profile = service.uuid == exportService.uuid ? exportService : dashboardService
        ingress = service.characteristics?.first {
            $0.uuid == profile.ingress && $0.properties.contains(.write)
                && (!profile.notifications || $0.properties.contains(.writeWithoutResponse))
        }
        egress = service.characteristics?.first {
            $0.uuid == profile.egress && $0.properties.contains(profile.notifications ? .notify : .read)
        }
        guard error == nil, ingress != nil, egress != nil,
              peer.maximumWriteValueLength(for: .withResponse) >= 20 else {
            stop("\(deviceTitle) transport unavailable")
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
            recover("\(deviceTitle) notifications stopped")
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
            guard let accepted else {
                if voiceSession != nil { pump() }
                return
            }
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
            else if self.voiceSession != nil { self.pump() }
        })
        if voiceSession != nil { pump() }
    }
}
