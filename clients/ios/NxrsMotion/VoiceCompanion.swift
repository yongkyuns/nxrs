import SwiftUI
import UserNotifications

struct VoiceCompanion: View {
    @StateObject private var link = TrackerBluetooth(voice: true)
    @Environment(\.scenePhase) private var phase
    @State private var key = ""
    @State private var restored = false

    var body: some View {
        let entries = VoiceSession.entries
        Form {
            Section("Wearable") {
                Text(link.status)
                if link.active {
                    Button("Disconnect") { link.stop() }
                } else {
                    if link.savedPairing != nil {
                        Button("Reconnect") { link.reconnect(aidingRelay: "", collector: nil) }
                        Button("Forget pairing", role: .destructive) { link.forget() }
                    }
                    SecureField("Commissioned pairing key", text: $key)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                    Button("Connect") {
                        link.start(key: key)
                        key = ""
                    }.disabled(key.count != 64)
                }
                if let error = link.pairingError { Text(error).foregroundStyle(.secondary) }
            }
            Section("Assistant") {
                Text(link.voiceStatus)
                if !link.voiceText.isEmpty { Text(link.voiceText) }
                Button("Enable timer notifications") {
                    Task {
                        _ = try? await UNUserNotificationCenter.current()
                            .requestAuthorization(options: [.alert, .sound])
                    }
                }
            }
            Section("Saved notes and reminders") {
                ForEach(entries) { item in
                    Label(item.text, systemImage: item.reminder ? "checklist" : "note.text")
                }.onDelete { offsets in
                    for index in offsets { link.removeVoiceEntry(entries[index].id) }
                }
            }
        }
        .navigationTitle("Voice")
        .task {
            guard !restored else { return }
            restored = true
            link.restore(aidingRelay: "", collector: nil)
        }
        .onChange(of: phase) { value in
            if value == .background { link.setForeground(false) }
            else if value == .active { link.setForeground(true) }
        }
    }
}
