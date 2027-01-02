#if DEBUG
import Foundation
import SwiftUI
import UIKit
import NxrsTrackerCore

#if targetEnvironment(simulator)
/// Test input only: timed plaintext reads reconstructed from a recorded
/// tracker session. Sensor data still passes through the production parser.
struct TrackerReplaySource {
    let bytes: Data
    private var offset = 0

    init(_ file: URL) throws { bytes = try Data(contentsOf: file) }

    mutating func next() throws -> (milliseconds: UInt32, bytes: Data)? {
        guard offset < bytes.count else { return nil }
        guard bytes.count - offset >= 6 else { throw CocoaError(.fileReadCorruptFile) }
        let time = bytes.withUnsafeBytes { UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: offset, as: UInt32.self)) }
        let length = bytes.withUnsafeBytes { Int(UInt16(littleEndian: $0.loadUnaligned(fromByteOffset: offset + 4, as: UInt16.self))) }
        offset += 6
        guard (1...1024).contains(length), length <= bytes.count - offset else { throw CocoaError(.fileReadCorruptFile) }
        defer { offset += length }
        return (time, bytes.subdata(in: offset..<offset + length))
    }
}
#endif

/// Only the local development build accepts a one-use request from its app
/// container. It exercises the same BLE, TLS and recording owners as the UI.
@MainActor
final class TrackerQualification: ObservableObject {
    struct Request: Decodable {
        let runID: UUID
        let pairingKey: String
        let durationSeconds: UInt64
        let firmwareUpdate: Bool?
        let cancelFirmwareAt: Double?
    }

    struct Stream: Encodable {
        let received: UInt64
        let missed: UInt64
        let rateHz: Double?
    }

    struct Result: Encodable {
        let runID: UUID?
        let state: String
        let status: String
        let streams: [Stream]
        let interruptions: Int
        let transport: TrackerTransportProbe
        let firmwareStatus: String
        let firmwareProgress: Double?
        let recording: String?
        let complete: Bool?
    }

    @Published private(set) var state = "waiting"
    @Published private(set) var status = ""
    @Published private(set) var streams: [Stream] = []

    private let directory = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
    private lazy var connection = TrackerConnection(present: { [weak self] snapshot in
        self?.update(snapshot)
    })
    private var runID: UUID?
    private var durationSeconds: UInt64 = 0
    private var firmware: FirmwareUpload?
    private var expectedFirmwareStatus: String?
    private var cancelFirmwareAt: Double?
    private var firmwareStatus = ""
    private var firmwareProgress: Double?
    private var deadline: Task<Void, Never>?
    private var retry: Task<Void, Never>?
    private var pairingKey: String?
    private var attempts = 0
    private var attemptedConnection = false
    private var originalIdleTimer: Bool?
    private var interruptions = 0
    private var transport = TrackerTransportProbe()

    func start() {
        guard state == "waiting" else { return }
        let path = directory.appendingPathComponent("tracker-qualification-request.json")
        do {
            let data = try Data(contentsOf: path)
            try FileManager.default.removeItem(at: path)
            let request = try JSONDecoder().decode(Request.self, from: data)
            runID = request.runID
            guard request.pairingKey.utf8.count == 64,
                  request.pairingKey.utf8.allSatisfy({
                      (48...57).contains($0) || (65...70).contains($0) || (97...102).contains($0)
                  }),
                  (5...600).contains(request.durationSeconds) else {
                finish("invalid_request")
                return
            }
            durationSeconds = request.durationSeconds
            if request.firmwareUpdate == true {
                let image = directory.appendingPathComponent("tracker-qualification-firmware.bin")
                defer { try? FileManager.default.removeItem(at: image) }
                let upload = try FirmwareUpload.read(image)
                if let threshold = request.cancelFirmwareAt {
                    guard threshold > 0, threshold < 1 else {
                        finish("invalid_request")
                        return
                    }
                    cancelFirmwareAt = threshold
                    expectedFirmwareStatus = "Firmware upload cancelled"
                } else {
                    expectedFirmwareStatus = "Confirmed firmware version \(FirmwareUpload.versionText(upload.version))"
                }
                firmware = upload
            }
            originalIdleTimer = UIApplication.shared.isIdleTimerDisabled
            UIApplication.shared.isIdleTimerDisabled = true
            pairingKey = request.pairingKey
            beginPairing()
            schedule(after: 70) { [weak self] in
                guard let self, ["pairing", "retrying", "starting"].contains(self.state) else { return }
                self.connection.dispatch { $0.stop() }
                self.finish("pairing_timeout")
            }
        } catch {
            finish("request_unavailable")
        }
    }

    private func beginPairing() {
        guard let pairingKey else { return }
        attempts += 1
        attemptedConnection = false
        state = "pairing"
        report()
        connection.dispatch { $0.start(key: pairingKey, developerCapture: true) }
    }

    func setForeground(_ value: Bool) {
        guard runID != nil else { return }
        connection.dispatch { $0.setForeground(value) }
    }

    private func update(_ snapshot: TrackerPresentation) {
        let previousStatus = status
        status = snapshot.status
        streams = snapshot.history.counts.map { Stream(received: $0.received, missed: $0.dropped, rateHz: $0.rate) }
        interruptions = snapshot.interruptions
        transport = snapshot.transport
        let previousFirmwareStatus = firmwareStatus
        firmwareStatus = snapshot.firmwareStatus
        firmwareProgress = snapshot.firmwareProgress

        if state == "pairing" {
            if snapshot.active {
                attemptedConnection = true
            }
            if snapshot.exporting, snapshot.history.hasData {
                pairingKey = nil
                if let upload = firmware {
                    firmware = nil
                    state = "updating"
                    report()
                    connection.dispatch { $0.beginFirmwareUpdate(upload) }
                    schedule(after: 1220) { [weak self] in
                        guard let self, self.state == "updating" else { return }
                        self.connection.dispatch { $0.stop() }
                        self.finish("firmware_timeout")
                    }
                } else {
                    startRecording()
                }
            } else if attemptedConnection && !snapshot.active {
                if attempts >= 3 {
                    finish("pairing_failed")
                    return
                }
                state = "retrying"
                report()
                retry = Task { [weak self] in
                    do { try await Task.sleep(nanoseconds: 2_000_000_000) }
                    catch { return }
                    self?.beginPairing()
                }
            } else if status != previousStatus {
                report()
            }
        }

        if state == "updating" {
            if let threshold = cancelFirmwareAt, let progress = firmwareProgress, progress >= threshold {
                cancelFirmwareAt = nil
                connection.dispatch { $0.cancelFirmwareUpdate() }
            }
            if firmwareStatus == expectedFirmwareStatus {
                state = "resuming"
                report()
                schedule(after: 80) { [weak self] in
                    guard let self, self.state == "resuming" else { return }
                    self.finish("firmware_resume_timeout")
                }
            } else if firmwareStatus != previousFirmwareStatus {
                report()
                if firmwareStatus.hasPrefix("Firmware upload interrupted")
                    || firmwareStatus.hasPrefix("Requested update not installed")
                    || firmwareStatus.hasPrefix("Could not verify") {
                    finish("firmware_failed")
                }
            }
        }
        if state == "resuming", snapshot.exporting, snapshot.history.hasData {
            startRecording()
        }

        if state == "starting", case .recording = snapshot.recording {
            state = "recording"
            report()
            schedule(after: durationSeconds) { [weak self] in
                guard let self, self.state == "recording" else { return }
                self.state = "saving"
                self.report()
                self.connection.dispatch { $0.finishRecording(.stopped) }
                self.schedule(after: 15) { [weak self] in
                    guard let self, self.state == "saving" else { return }
                    self.finish("save_timeout")
                }
            }
        }

        guard ["starting", "recording", "saving"].contains(state) else { return }
        switch snapshot.recording {
        case .saved(let archive):
            finish("saved", recording: archive.url.lastPathComponent, complete: archive.complete)
        case .empty:
            finish("empty")
        case .failed:
            finish("recording_failed")
        default:
            break
        }
    }

    private func startRecording() {
        state = "starting"
        report()
        connection.dispatch { $0.startRecording() }
        schedule(after: 15) { [weak self] in
            guard let self, self.state == "starting" else { return }
            self.finish("recording_start_timeout")
        }
    }

    private func schedule(after seconds: UInt64, action: @escaping @MainActor () -> Void) {
        deadline?.cancel()
        deadline = Task {
            do { try await Task.sleep(nanoseconds: seconds * 1_000_000_000) }
            catch { return }
            action()
        }
    }

    private func finish(_ result: String, recording: String? = nil, complete: Bool? = nil) {
        deadline?.cancel()
        retry?.cancel()
        pairingKey = nil
        state = result
        if let originalIdleTimer {
            UIApplication.shared.isIdleTimerDisabled = originalIdleTimer
            self.originalIdleTimer = nil
        }
        report(recording: recording, complete: complete)
    }

    private func report(recording: String? = nil, complete: Bool? = nil) {
        let result = Result(runID: runID, state: state, status: status, streams: streams,
                            interruptions: interruptions, transport: transport,
                            firmwareStatus: firmwareStatus, firmwareProgress: firmwareProgress,
                            recording: recording, complete: complete)
        do {
            let bytes = try JSONEncoder().encode(result)
            try bytes.write(to: directory.appendingPathComponent("tracker-qualification-result.json"), options: [.atomic, .completeFileProtection])
        } catch {
            status = "Could not save qualification status"
        }
    }
}

struct TrackerQualificationView: View {
    @StateObject private var qualification = TrackerQualification()
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        List {
            LabeledContent("Test", value: qualification.state)
            LabeledContent("Tracker", value: qualification.status)
            ForEach(qualification.streams.indices, id: \.self) { index in
                let stream = qualification.streams[index]
                LabeledContent(["Onboard IMU", "Module IMU", "GNSS"][index],
                               value: "\(stream.received) received, \(stream.missed) missed")
            }
        }
        .task { qualification.start() }
        .onChange(of: scenePhase) { phase in
            if phase == .active {
                qualification.setForeground(true)
            } else if phase == .background {
                qualification.setForeground(false)
            }
        }
    }
}
/// A one-use lab key exercises the production voice connection on a real
/// phone without altering the user's saved pairing.
@MainActor
private final class VoiceQualification: ObservableObject {
    @Published private(set) var status = "Waiting"
    @Published private(set) var assistant = ""
    private var started = false
    private var connectionTrace: [String] = []
    private let defaults = UserDefaults(suiteName: "org.nxrs.voice.qualification")!
    private lazy var connection = TrackerConnection(voiceSession: VoiceSession(defaults: defaults), present: { [weak self] snapshot in
        guard let self else { return }
        if self.status != snapshot.status {
            self.status = snapshot.status
            let reason = snapshot.transport.lastRecovery ?? ""
            self.connectionTrace.append("\(Date().timeIntervalSince1970) \(snapshot.status) \(reason)")
            self.connectionTrace = Array(self.connectionTrace.suffix(32))
            let target = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
                .appendingPathComponent("voice-qualification-status.txt")
            try? self.connectionTrace.joined(separator: "\n").write(to: target, atomically: true, encoding: .utf8)
        }
        if self.assistant != snapshot.voiceStatus { self.assistant = snapshot.voiceStatus }
    })

    func start() {
        guard !started else { return }
        started = true
        defaults.removePersistentDomain(forName: "org.nxrs.voice.qualification")
        let path = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("voice-qualification-key")
        do {
            let key = try String(contentsOf: path, encoding: .utf8)
            try FileManager.default.removeItem(at: path)
            connection.dispatch { $0.start(key: key) }
        } catch { status = "Test pairing unavailable" }
    }

    func foreground(_ active: Bool) {
        connection.dispatch { $0.setForeground(active) }
    }

    func stop() { connection.dispatch { $0.stop() } }
}

struct VoiceQualificationView: View {
    @StateObject private var model = VoiceQualification()
    @Environment(\.scenePhase) private var phase

    var body: some View {
        VStack(spacing: 16) {
            Text("Voice qualification").font(.headline)
            Text(model.status)
            Text(model.assistant)
            Button("Disconnect") { model.stop() }
        }
        .task { model.start() }
        .onChange(of: phase) { value in
            if value == .background { model.foreground(false) }
            else if value == .active { model.foreground(true) }
        }
    }
}

#endif
