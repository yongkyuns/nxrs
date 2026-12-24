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

        var valid: Bool {
            IPv4Address(host) != nil && port != 0 && (1...86400).contains(interval)
                && pin.utf8.count == 64 && pin.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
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
