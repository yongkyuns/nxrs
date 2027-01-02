import CryptoKit
import Foundation
import Network
import NxrsTrackerCore
import Security

/// Phone-owned IP route for the existing one-way collector protocol. One
/// in-flight summary, no backlog and no dependency on BLE acknowledgment.
final class TrackerCollector: @unchecked Sendable {
    struct Configuration: Equatable, Sendable {
        let host: String
        let port: UInt16
        let pin: String
        let interval: Int
        let production: Production?

        struct Production: Equatable, Sendable {
            let device: String
            let token: String
            var valid: Bool {
                (1...64).contains(device.utf8.count) && device.utf8.allSatisfy {
                    (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 95 || $0 == 45
                } && Self.validToken(token)
            }
            static func validToken(_ token: String) -> Bool {
                token.utf8.count == 64 && token.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
            }
        }

        init(host: String, port: UInt16, pin: String, interval: Int, production: Production? = nil) {
            self.host = host
            self.port = port
            self.pin = pin
            self.interval = interval
            self.production = production
        }

        var valid: Bool {
            (IPv4Address(host) != nil || (production != nil && TrackerProductionWire.validHostname(host)))
                && port != 0 && (1...86400).contains(interval)
                && pin.utf8.count == 64 && pin.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
                && (production?.valid ?? true)
        }
    }

    private let queue: DispatchQueue
    private let configuration: Configuration
    private let update: @Sendable (String) -> Void
    private let offerSlot = DispatchSemaphore(value: 1)
    private var connection: NWConnection?
    private var next = ContinuousClock.now
    private var ready = false
    private var inFlight: UUID?
    private var stopped = false

    init(configuration: Configuration,
         queue: DispatchQueue = DispatchQueue(label: "org.nxrs.tracker.collector", qos: .utility),
         update: @escaping @Sendable (String) -> Void) {
        self.configuration = configuration
        self.queue = queue
        self.update = update
    }

    /// Never wait for the IP queue or enqueue more than one summary task.
    @discardableResult
    func offer(_ summary: TrackerTelemetry) -> Bool {
        guard offerSlot.wait(timeout: .now()) == .success else { return false }
        queue.async { [self] in
            defer { offerSlot.signal() }
            send(summary)
        }
        return true
    }

    private func send(_ summary: TrackerTelemetry) {
        guard !stopped, configuration.valid, inFlight == nil, ContinuousClock.now >= next else { return }
        if connection == nil { connect(); return }
        guard ready, let connection, let payload = try? summary.collectorSummary() else { return }
        let sendID = UUID()
        inFlight = sendID
        next = .now + .seconds(configuration.interval)
        connection.send(content: payload, completion: .contentProcessed { [weak self, weak connection] error in
            guard let self, let connection, self.connection === connection, self.inFlight == sendID else { return }
            self.inFlight = nil
            if error != nil { self.failed() }
            else { self.update("Summary sent") }
        })
        queue.asyncAfter(deadline: .now() + 3) { [weak self, weak connection] in
            guard let self, let connection, self.connection === connection, self.inFlight == sendID else { return }
            self.failed()
        }
    }

    private func connect() {
        guard let address = IPv4Address(configuration.host),
              let port = NWEndpoint.Port(rawValue: configuration.port) else { return }
        let tls = NWProtocolTLS.Options()
        let pin = configuration.pin
        sec_protocol_options_set_min_tls_protocol_version(tls.securityProtocolOptions, .TLSv13)
        sec_protocol_options_set_verify_block(tls.securityProtocolOptions, { _, trust, complete in
            let reference = sec_trust_copy_ref(trust).takeRetainedValue()
            guard let certificate = SecTrustCopyCertificateChain(reference).flatMap({ ($0 as? [SecCertificate])?.first }) else {
                complete(false)
                return
            }
            let digest = SHA256.hash(data: SecCertificateCopyData(certificate) as Data)
                .map { String(format: "%02x", $0) }.joined()
            complete(digest == pin)
        }, queue)
        let socket = NWConnection(host: .ipv4(address), port: port, using: NWParameters(tls: tls))
        connection = socket
        update("Connecting to collector")
        socket.stateUpdateHandler = { [weak self, weak socket] state in
            guard let self, let socket, self.connection === socket else { return }
            switch state {
            case .ready: self.ready = true; self.update("Collector connected")
            case .failed, .waiting: self.failed()
            default: break
            }
        }
        socket.start(queue: queue)
        queue.asyncAfter(deadline: .now() + 5) { [weak self, weak socket] in
            guard let self, let socket, self.connection === socket, !self.ready else { return }
            self.failed()
        }
    }

    private func failed() {
        close()
        next = max(next, .now + .seconds(5))
        update("Collector unavailable · retrying")
    }

    func stop() {
        queue.async { [self] in
            stopped = true
            close()
        }
    }

    private func close() {
        connection?.cancel()
        connection = nil
        ready = false
        inFlight = nil
    }
}

/// Dedicated upload credential: never save the bearer token in UserDefaults.
enum TrackerUploadCredential {
    private static var query: [String: Any] { [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "org.nxrs.motion.gateway",
        kSecAttrAccount as String: "tracker-upload",
        kSecAttrSynchronizable as String: false
    ] }

    static func read() -> String? {
        var request = query
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(request as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func save(_ token: String) -> Bool {
        guard TrackerCollector.Configuration.Production.validToken(token) else { return false }
        let changes: [String: Any] = [
            kSecValueData as String: Data(token.utf8),
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]
        let status = SecItemUpdate(query as CFDictionary, changes as CFDictionary)
        if status == errSecItemNotFound {
            return SecItemAdd(query.merging(changes) { _, new in new } as CFDictionary, nil) == errSecSuccess
        }
        return status == errSecSuccess
    }
}

/// A phone-side production collector. The BLE owner never waits for storage
/// or network I/O. One utility queue owns a bounded outbox and upload session;
/// background URLSession transfers immutable, synchronized batch files.
final class TrackerProductionCollector: NSObject, URLSessionDataDelegate, URLSessionTaskDelegate, @unchecked Sendable {
    typealias Configuration = TrackerCollector.Configuration
    private static let lock = NSLock()
    private static var current: TrackerProductionCollector?
    private let queue = DispatchQueue(label: "org.nxrs.tracker.gateway", qos: .utility)
    private let admission = DispatchSemaphore(value: 32)
    private let config: Configuration
    private let outbox: TrackerProductionOutbox
    private let identifier: String
    private var update: @Sendable (String) -> Void
    private var session: URLSession?
    private var timer: DispatchSourceTimer?
    private var activeTask: Int?
    private var receipt = Data()
    private var lookup = true
    private var stopped = false
    private var lastFlush = ContinuousClock.now
    private var nextRetry = ContinuousClock.now
    private var retrySeconds = 5
    private var positions: [TrackerProductionPosition] = []
    private var logs: [TrackerProductionRecord] = []
    private var logBytes = 0
    private var backgroundCompletion: (@Sendable () -> Void)?
    private var finishedBackgroundEvents = false

    static func open(_ config: Configuration, update: (@Sendable (String) -> Void)? = nil) throws -> TrackerProductionCollector {
        lock.lock()
        defer { lock.unlock() }
        if let current, current.config == config {
            current.queue.async {
                if let update { current.update = update }
                current.pump()
            }
            return current
        }
        if let previous = current {
            previous.queue.sync { previous.retire() }
            current = nil
        }
        let next = try TrackerProductionCollector(config, update: update ?? { _ in })
        current = next
        next.queue.async { next.startSession() }
        return next
    }

    static func pause() {
        DispatchQueue.global(qos: .utility).async {
            lock.lock()
            defer { lock.unlock() }
            if let previous = current {
                previous.queue.sync { previous.retire() }
                current = nil
            }
        }
    }

    static func restoreBackground(identifier: String, completion: @escaping @Sendable () -> Void) {
        let defaults = UserDefaults.standard
        guard defaults.object(forKey: "collectorEnabled") as? Bool ?? true,
              defaults.object(forKey: "collectorProduction") as? Bool ?? true,
              let token = TrackerUploadCredential.read() else { completion(); return }
        let config = Configuration(
            host: (defaults.string(forKey: "collectorHost") ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            port: UInt16(defaults.string(forKey: "collectorPort") ?? "") ?? 0,
            pin: (defaults.string(forKey: "collectorPin") ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
            interval: 60,
            production: .init(device: (defaults.string(forKey: "collectorDevice") ?? "").trimmingCharacters(in: .whitespacesAndNewlines), token: token))
        guard config.valid, let owner = try? open(config),
              owner.identifier == identifier else { completion(); return }
        owner.queue.async {
            if owner.finishedBackgroundEvents {
                owner.finishedBackgroundEvents = false
                DispatchQueue.main.async { completion() }
            } else {
                owner.backgroundCompletion = completion
            }
        }
    }

    private init(_ config: Configuration, update: @escaping @Sendable (String) -> Void) throws {
        guard config.valid, let production = config.production else { throw TrackerProductionError.invalid }
        self.config = config
        self.update = update
        let identity = "\(config.host):\(config.port)/\(production.device)/\(config.pin)"
        let scope = SHA256.hash(data: Data(identity.utf8)).map { String(format: "%02x", $0) }.joined()
        identifier = "org.nxrs.motion.upload." + scope
        let root = try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                                appropriateFor: nil, create: true)
        outbox = try TrackerProductionOutbox(directory: root.appendingPathComponent("Gateway/\(scope)", isDirectory: true))
        super.init()
    }

    /// Flush due batches as BLE callbacks arrive, including when iOS wakes the
    /// app for Bluetooth events. The timer also advances while it can run.
    @discardableResult
    func offer(position: TrackerProductionPosition?, logs chunks: [TrackerSyslog]) -> Bool {
        guard position != nil || !chunks.isEmpty else { return true }
        guard admission.wait(timeout: .now()) == .success else { return false }
        queue.async { [self] in
            defer { admission.signal() }
            guard !stopped else { return }
            let now = ContinuousClock.now
            if positions.count >= 10 || logBytes >= 2800 || lastFlush.duration(to: now) >= .seconds(10) {
                flush()
            }
            // Keep a failed batch intact and report capacity instead of
            // growing an in-memory backlog or blocking BLE.
            if let position {
                if positions.count < 10 { positions.append(position) }
                else { update("Gateway position buffer full") }
            }
            for chunk in chunks {
                guard let record = try? TrackerProductionRecord.syslog(chunk),
                      logBytes + record.framedBytes <= 2800 else {
                    update("Gateway log buffer full")
                    break
                }
                logs.append(record)
                logBytes += record.framedBytes
            }
            if positions.count >= 10 || logBytes >= 2800 { flush() }
            pump()
        }
        return true
    }

    func flushPending() {
        queue.async { [self] in
            guard !stopped else { return }
            flush()
            pump()
        }
    }

    private func startSession() {
        let configuration = URLSessionConfiguration.background(withIdentifier: identifier)
        configuration.isDiscretionary = false
        configuration.sessionSendsLaunchEvents = true
        configuration.allowsCellularAccess = true
        configuration.timeoutIntervalForResource = 3600
        let delegateQueue = OperationQueue()
        delegateQueue.maxConcurrentOperationCount = 1
        delegateQueue.underlyingQueue = queue
        session = URLSession(configuration: configuration, delegate: self, delegateQueue: delegateQueue)
        // Restore an OS-owned task before admitting any replacement upload.
        session?.getAllTasks { [weak self] tasks in
            guard let self else { return }
            self.queue.async {
                if let task = tasks.first(where: { $0.taskDescription == self.outbox.oldest?.url.lastPathComponent }) {
                    self.activeTask = task.taskIdentifier
                    for other in tasks where other.taskIdentifier != task.taskIdentifier { other.cancel() }
                } else {
                    tasks.forEach { $0.cancel() }
                }
                self.lookup = false
                self.pump()
            }
        }
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 2, repeating: 2)
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            if self.lastFlush.duration(to: .now) >= .seconds(10) { self.flush() }
            self.pump()
        }
        self.timer = timer
        timer.activate()
    }

    private func flush() {
        guard !positions.isEmpty || !logs.isEmpty else { lastFlush = .now; return }
        do {
            var records = logs
            if !positions.isEmpty { records.insert(try .positions(positions), at: 0) }
            try outbox.append(records)
            positions.removeAll(keepingCapacity: true)
            logs.removeAll(keepingCapacity: true)
            logBytes = 0
            lastFlush = .now
        } catch {
            update("Gateway outbox unavailable or full")
        }
    }

    private func pump() {
        guard !stopped, !lookup, activeTask == nil, ContinuousClock.now >= nextRetry,
              let session, let batch = outbox.oldest, let production = config.production,
              let url = URL(string: "https://\(config.host):\(config.port)/v1/trackers/\(production.device)/telemetry") else { return }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        request.setValue("Bearer \(production.token)", forHTTPHeaderField: "Authorization")
        request.setValue(outbox.journal, forHTTPHeaderField: "X-NXRS-Journal")
        if batch.deflated { request.setValue("deflate", forHTTPHeaderField: "X-NXRS-Compression") }
        receipt.removeAll(keepingCapacity: true)
        let task = session.uploadTask(with: request, fromFile: batch.url)
        task.taskDescription = batch.url.lastPathComponent
        activeTask = task.taskIdentifier
        update("Uploading · \(outbox.count) pending")
        task.resume()
    }

    private func retire() {
        flush()
        stopped = true
        timer?.cancel()
        timer = nil
        session?.invalidateAndCancel()
        session = nil
    }

    func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = challenge.protectionSpace.serverTrust,
              let certificate = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        let hash = SHA256.hash(data: SecCertificateCopyData(certificate) as Data)
            .map { String(format: "%02x", $0) }.joined()
        guard hash == config.pin else { completionHandler(.cancelAuthenticationChallenge, nil); return }
        completionHandler(.useCredential, URLCredential(trust: trust))
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard dataTask.taskDescription == outbox.oldest?.url.lastPathComponent else { return }
        guard receipt.count + data.count <= 12 else { dataTask.cancel(); return }
        receipt.append(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard task.taskDescription == outbox.oldest?.url.lastPathComponent, let batch = outbox.oldest else { return }
        activeTask = nil
        if !stopped, error == nil, (task.response as? HTTPURLResponse)?.statusCode == 200 {
            do {
                try outbox.acknowledge(batch, receipt: receipt)
                update("Gateway synced · \(outbox.count) pending")
                retrySeconds = 5
                receipt.removeAll(keepingCapacity: true)
                pump()
                return
            } catch {}
        }
        receipt.removeAll(keepingCapacity: true)
        let unauthorized = [401, 403].contains((task.response as? HTTPURLResponse)?.statusCode ?? 0)
        if unauthorized { retrySeconds = 300 }
        nextRetry = .now + .seconds(retrySeconds)
        retrySeconds = min(300, retrySeconds * 2)
        update(unauthorized ? "Gateway enrollment rejected · data retained" : "Gateway unavailable · \(outbox.count) retained")
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        if let completion = backgroundCompletion {
            backgroundCompletion = nil
            DispatchQueue.main.async { completion() }
        } else {
            finishedBackgroundEvents = true
        }
    }
}
