import Foundation
import UserNotifications
import NxrsTrackerCore

/// The connection queue owns admission, retirement and replies. Only the
/// model worker uses Cactus. At most one inference can be outstanding.
final class VoiceSession: @unchecked Sendable {
    private static let worker = DispatchQueue(label: "org.nxrs.voice.inference", qos: .userInitiated)
    private static let engine = VoiceEngine()
    private let defaults: UserDefaults
    private var wire = VoiceWire()
    private var turn = UUID()
    private var busy = false
    private var preparationRequested = false

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    typealias Status = (String, String?) -> Void

    var recording: Bool { wire.recording }

    func prepare() {
        guard !preparationRequested else { return }
        preparationRequested = true
        Self.worker.async { try? Self.engine.prepare() }
    }

    func retire() {
        turn = UUID()
        wire = VoiceWire()
    }

    func receive(_ data: Data, owner: DispatchQueue, status: @escaping Status,
                 send: @escaping (Data) -> Void) throws {
        var events: [VoiceWire.Event] = []
        try wire.receive(data) { events.append($0) }
        for event in events {
            switch event {
            case .began:
                turn = UUID()
                status("Listening", "")
            case .aborted:
                turn = UUID()
                status("Recording cancelled", nil)
            case .finished(let clip):
                guard !busy else { status("Assistant busy; recording saved on device", nil); continue }
                busy = true
                let identity = clip.identity
                let samples = clip.samples
                let token = turn
                let deadline = ContinuousClock.now + .seconds(4)
                status("Processing", nil)
                Self.worker.async { [self] in
                    let result = Result { try Self.engine.process(samples) }
                    owner.async { [self] in
                        busy = false
                        guard turn == token else { return }
                        guard .now < deadline else { status("Assistant timed out", nil); return }
                        switch result {
                        case .failure:
                            status("Voice recognition unavailable", nil)
                        case .success(let result):
                            guard let action = result.action else {
                                status("No supported action recognized", result.text)
                                return
                            }
                            execute(action, owner: owner, token: token, deadline: deadline) { [weak self] reply in
                                owner.async {
                                    guard let self, self.turn == token, .now < deadline else { return }
                                    guard let reply, let bytes = self.wire.reply(to: identity, kind: reply.0, value: reply.1)
                                    else { status("Could not complete action", result.text); return }
                                    send(bytes)
                                    status(reply.2, result.text)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    struct Entry: Codable, Identifiable {
        let id: UInt64
        let text: String
        let reminder: Bool
    }

    static var entries: [Entry] { readEntries(in: .standard) }

    private static func readEntries(in defaults: UserDefaults) -> [Entry] {
        guard let data = defaults.data(forKey: "voice.entries"),
              let entries = try? JSONDecoder().decode([Entry].self, from: data)
        else { return [] }
        return entries
    }

    func removeEntry(_ id: UInt64) -> Bool {
        let entries = Self.readEntries(in: defaults).filter { $0.id != id }
        guard let bytes = try? JSONEncoder().encode(entries) else { return false }
        defaults.set(bytes, forKey: "voice.entries")
        return true
    }

    /// Save notes and unscheduled reminders locally. Timer completion uses a
    /// phone notification; permission is requested explicitly in the UI.
    private func execute(_ action: VoiceAction, owner: DispatchQueue, token: UUID,
                         deadline: ContinuousClock.Instant,
                         complete: @escaping ((UInt8, UInt64, String)?) -> Void) {
        switch action {
        case .timer(let seconds):
            let center = UNUserNotificationCenter.current()
            center.getNotificationSettings { [weak self] settings in
                owner.async { [weak self] in
                    guard let self, self.turn == token, .now < deadline else { return }
                    guard settings.authorizationStatus == .authorized || settings.authorizationStatus == .provisional
                    else { complete(nil); return }
                    let content = UNMutableNotificationContent()
                    content.title = "Timer complete"
                    content.sound = .default
                    let trigger = UNTimeIntervalNotificationTrigger(timeInterval: TimeInterval(seconds), repeats: false)
                    center.add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: trigger)) { error in
                        complete(error == nil ? (2, seconds, "Timer started") : nil)
                    }
                }
            }
        case .note(let text), .reminder(let text):
            var entries = Self.readEntries(in: defaults)
            let last = defaults.integer(forKey: "voice.last-entry")
            let highest = max(UInt64(max(0, last)), entries.last?.id ?? 0)
            guard entries.count < 100, highest < UInt64(Int.max) else { complete(nil); return }
            let id = highest + 1
            let reminder = action == .reminder(text)
            entries.append(.init(id: id, text: text, reminder: reminder))
            guard let data = try? JSONEncoder().encode(entries) else { complete(nil); return }
            defaults.set(Int(id), forKey: "voice.last-entry")
            defaults.set(data, forKey: "voice.entries")
            complete((reminder ? 3 : 1, id, reminder ? "Reminder saved" : "Note saved"))
        }
    }
}
