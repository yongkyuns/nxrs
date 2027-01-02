import AVFoundation
import SwiftUI
import VisionKit
import NxrsTrackerCore

@main @MainActor struct NxrsMotionApp: App {
    @UIApplicationDelegateAdaptor(TrackerUploadAppDelegate.self) private var uploadDelegate

    var body: some Scene {
        WindowGroup {
            #if DEBUG
            if ProcessInfo.processInfo.arguments.contains("--tracker-qualification") {
                TrackerQualificationView()
            } else if ProcessInfo.processInfo.arguments.contains("--voice-qualification") {
                VoiceQualificationView()
            } else {
                MotionRoot()
            }
            #else
            MotionRoot()
            #endif
        }
    }
}

final class TrackerUploadAppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, handleEventsForBackgroundURLSession identifier: String,
                     completionHandler: @escaping () -> Void) {
        TrackerProductionCollector.restoreBackground(identifier: identifier) {
            DispatchQueue.main.async { completionHandler() }
        }
    }
}

@MainActor struct MotionRoot: View {
    @StateObject private var tracker = TrackerBluetooth()
    @StateObject private var location = PhoneLocation()
    @Environment(\.scenePhase) private var phase
    @AppStorage("relay") private var relay = ""
    @AppStorage("collectorHost") private var collectorHost = ""
    @AppStorage("collectorPort") private var collectorPort = "8443"
    @AppStorage("collectorPin") private var collectorPin = ""
    @AppStorage("collectorInterval") private var collectorInterval = "60"
    @AppStorage("collectorEnabled") private var collectorEnabled = true
    @AppStorage("collectorProduction") private var collectorProduction = true
    @AppStorage("collectorDevice") private var collectorDevice = ""
    @State private var uploadToken = ""
    @State private var savedUploadToken: String?
    @State private var uploadTokenError = false
    @State private var restored = false
    @State private var tab = 0
    @State private var showPair = false
    @State private var showScanner = false
    @State private var key = ""
    @State private var scannerError = false
    @State private var forget = false
    @State private var libraryDirectory: URL?

    private var isPreview: Bool {
        #if DEBUG
        ProcessInfo.processInfo.arguments.contains("--motion-design-preview")
        #else
        false
        #endif
    }

    private var isReplay: Bool {
        #if DEBUG && targetEnvironment(simulator)
        ProcessInfo.processInfo.arguments.contains("--motion-recorded-replay")
        #else
        false
        #endif
    }

    private var collector: TrackerCollector.Configuration? {
        guard collectorEnabled else { return nil }
        let configuration = TrackerCollector.Configuration(host: collectorHost.trimmingCharacters(in: .whitespacesAndNewlines),
                     port: UInt16(collectorPort) ?? 0,
                     pin: collectorPin.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                     interval: collectorProduction ? 60 : Int(collectorInterval) ?? 0,
                     production: collectorProduction ? .init(device: collectorDevice.trimmingCharacters(in: .whitespacesAndNewlines),
                                                              token: savedUploadToken ?? "") : nil)
        return configuration.valid ? configuration : nil
    }

    var body: some View {
        Group {
            if (isPreview || isReplay) && libraryDirectory == nil {
                ProgressView("Preparing sample recording…")
            } else {
                TabView(selection: $tab) {
                    NavigationStack {
                        TrackerLive(tracker: tracker, location: location,
                                    pair: connectOrPair, devices: { tab = 2 }, preview: isPreview, replay: isReplay)
                    }.tabItem { Label("Live", systemImage: "location.fill") }.tag(0)
                    TrackerLibrary(recording: tracker.recording, directory: libraryDirectory)
                        .tabItem { Label("Recordings", systemImage: "waveform.path") }.tag(1)
                    NavigationStack { devices }
                        .tabItem { Label("Device", systemImage: "sensor.tag.radiowaves.forward") }.tag(2)
                    if VoiceEngine.available {
                        NavigationStack { VoiceCompanion() }
                            .tabItem { Label("Voice", systemImage: "waveform") }.tag(3)
                    }
                }
            }
        }
        .tint(Color(red: 0.03, green: 0.47, blue: 0.42))
        .task {
            guard !restored else { return }
            restored = true
            #if DEBUG
            if isPreview {
                tracker.showPreview()
                location.showPreview()
                await preparePreviewArchive()
                return
            }
            #endif
            #if DEBUG && targetEnvironment(simulator)
            if isReplay {
                let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
                let directory = documents.appendingPathComponent("Replay Results/\(UUID())", isDirectory: true)
                libraryDirectory = directory
                location.setActive(true)
                let rate = ProcessInfo.processInfo.arguments.contains("--motion-replay-accelerated") ? 4 : 1
                await tracker.replayRecording(from: documents.appendingPathComponent("tracker-replay.bin"), into: directory, rate: rate)
                return
            }
            #endif
            savedUploadToken = TrackerUploadCredential.read()
            tracker.restore(aidingRelay: relay, collector: collector)
            foreground(phase == .active)
        }
        .onChange(of: phase) { value in
            guard !isPreview, !isReplay else { return }
            if value == .background { foreground(false) }
            else if value == .active { foreground(true) }
        }
        .onChange(of: tracker.active) { _ in if !isPreview { updateIdleTimer() } }
        .onChange(of: collectorEnabled) { enabled in if !enabled { TrackerProductionCollector.pause() } }
        .onChange(of: collectorProduction) { enabled in if !enabled { TrackerProductionCollector.pause() } }
        .sheet(isPresented: $showPair) { pairing }
        .confirmationDialog("Forget this tracker?", isPresented: $forget) {
            Button("Forget tracker", role: .destructive) { tracker.forget() }
        } message: {
            Text("The saved pairing key will be removed. Scan a new code to connect again. Recordings stay on your iPhone.")
        }
    }

    #if DEBUG
    private func preparePreviewArchive() async {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("MotionDesignPreview")
        let history = tracker.history
        let fused = tracker.fusedRoute
        try? FileManager.default.removeItem(at: directory)
        let result: Result<TrackerRecording.Saved, Error> = await withCheckedContinuation { continuation in
            let recorder = TrackerRecording(directory: directory) { continuation.resume(returning: $0) }
            for index in 0..<2 {
                let samples = history.motion[index].map { sample in
                    TrackerMeasurement.imu(index: index, sequence: sample.sequence, receivedMS: sample.receivedMS,
                                           accel: sample.acceleration, gyro: sample.gyro, utcMS: sample.utcMS)
                }
                recorder.append(samples)
            }
            recorder.append(history.positions.map { .fix(sequence: $0.sequence, receivedMS: $0.receivedMS,
                                                           latitude: $0.latitude, longitude: $0.longitude, speed: $0.speed, utcMS: $0.utcMS, details: $0.details) })
            fused.forEach { recorder.append(position: $0) }
            recorder.finish()
        }
        if case .success(let file) = result {
            // The preview uses an isolated temporary library, never user archives.
            let destination = directory.appendingPathComponent("Sample journey.ndjson")
            try? FileManager.default.moveItem(at: file.url, to: destination)
        }
        // Create the tabs only after the archive exists, so their navigation stacks
        // stay intact even on a slow filesystem.
        libraryDirectory = directory
    }
    #endif

    private func foreground(_ active: Bool) {
        tracker.setForeground(active)
        location.setActive(active)
        updateIdleTimer()
    }

    private func updateIdleTimer() {
        UIApplication.shared.isIdleTimerDisabled = phase != .background && tracker.active
    }

    private func connectOrPair() {
        if tracker.savedPairing != nil { tracker.reconnect(aidingRelay: relay, collector: collector) }
        else { showPair = true }
    }

    private var devices: some View {
        Form {
            Section {
                HStack(spacing: 14) {
                    Image(systemName: "sensor.tag.radiowaves.forward")
                        .font(.system(size: 29, weight: .medium)).foregroundStyle(.tint)
                        .frame(width: 56, height: 56).background(Color.accentColor.opacity(0.10), in: RoundedRectangle(cornerRadius: 16))
                    VStack(alignment: .leading, spacing: 4) {
                        Text("CoreS3 Motion Tracker").font(.headline)
                        Text(tracker.status).font(.subheadline).foregroundStyle(.secondary)
                    }
                }.padding(.vertical, 5)
                if let error = tracker.pairingError { Text(error).foregroundStyle(.orange) }
                if tracker.active {
                    Button("Disconnect", role: .destructive) { tracker.stop() }
                } else {
                    Button(action: connectOrPair) { Label(tracker.savedPairing == nil ? "Pair tracker" : "Reconnect", systemImage: "link") }
                    if tracker.savedPairing != nil {
                        Button("Scan new pairing code") { showPair = true }
                        Button("Forget tracker", role: .destructive) { forget = true }
                    }
                }
            } header: { Text("Bluetooth") } footer: {
                Text("Successful pairing is saved securely on this iPhone. Motion reconnects when opened while the tracker retains its pairing key.")
            }
            Section {
                TextField("IPv4:port", text: $relay).keyboardType(.numbersAndPunctuation).autocorrectionDisabled()
                LabeledContent("Map tiles", value: "Via iPhone")
            } header: { Text("GNSS assistance relay") } footer: {
                Text("When the tracker is configured for phone aiding, enter its pinned relay endpoint here. Reconnect to apply changes.")
            }.disabled(tracker.active)
            Section {
                Toggle("Upload telemetry via iPhone", isOn: $collectorEnabled)
                if collectorEnabled {
                    TextField(collectorProduction ? "Gateway hostname or IPv4" : "Collector IPv4", text: $collectorHost)
                        .keyboardType(collectorProduction ? .URL : .numbersAndPunctuation).textInputAutocapitalization(.never).autocorrectionDisabled()
                    TextField("TLS port", text: $collectorPort).keyboardType(.numberPad)
                    SecureField("SHA-256 certificate fingerprint", text: $collectorPin).textInputAutocapitalization(.never).autocorrectionDisabled()
                    Picker("Upload format", selection: $collectorProduction) {
                        Text("Position and syslog").tag(true)
                        Text("Legacy summary").tag(false)
                    }
                    if collectorProduction {
                        TextField("Enrolled tracker ID", text: $collectorDevice).textInputAutocapitalization(.never).autocorrectionDisabled()
                        SecureField("Gateway upload token", text: $uploadToken).textInputAutocapitalization(.never).autocorrectionDisabled()
                        Button("Save upload token") {
                            uploadTokenError = !TrackerUploadCredential.save(uploadToken)
                            if !uploadTokenError {
                                savedUploadToken = uploadToken
                                uploadToken = ""
                            }
                        }.disabled(!TrackerCollector.Configuration.Production.validToken(uploadToken))
                        if savedUploadToken != nil { Text("Upload token saved").font(.caption) }
                        if uploadTokenError { Text("Unable to save upload token").font(.caption).foregroundStyle(.orange) }
                    } else {
                        TextField("Report interval (seconds)", text: $collectorInterval).keyboardType(.numberPad)
                    }
                    if collector?.valid != true { Text("Complete the gateway address, certificate fingerprint and collector settings.").font(.caption).foregroundStyle(.orange) }
                }
            } header: { Text("Gateway collector") } footer: {
                Text("Motion uploads 1 Hz position and syslog automatically once enrolled. Pending batches are retained until the gateway confirms storage. Enable developer capture from Live for full-rate local recording. Reconnect to apply gateway settings.")
            }.disabled(tracker.active)
            if collectorEnabled {
                Section { LabeledContent("Collector status", value: collector == nil ? "Enrollment required" : tracker.collectorStatus) }
            }
            Section {
                LabeledContent("Location", value: location.authorization == .denied || location.authorization == .restricted ? "Unavailable" : location.point == nil ? "Waiting" : "Available")
                if location.authorization == .notDetermined { Button("Enable iPhone location") { location.request() } }
                else if location.authorization == .denied {
                    Button("Open iPhone Settings") { if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) } }
                }
            } header: { Text("iPhone") }
        }.navigationTitle("Device")
    }

    private var pairing: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    Image(systemName: "qrcode.viewfinder").font(.system(size: 65, weight: .light)).foregroundStyle(.tint)
                        .frame(maxWidth: .infinity).padding(.top, 16)
                    Text("Connect your tracker").font(.largeTitle.bold())
                    Text("Open Pair on the CoreS3, then scan its QR code to establish a secure Bluetooth connection.").foregroundStyle(.secondary)
                    if DataScannerViewController.isSupported {
                        Button {
                            Task {
                                if await AVCaptureDevice.requestAccess(for: .video) { showScanner = true }
                                else { scannerError = true }
                            }
                        } label: {
                            Label("Scan pairing code", systemImage: "qrcode.viewfinder").frame(maxWidth: .infinity)
                        }.buttonStyle(.borderedProminent).controlSize(.large)
                    }
                    SecureField("64-digit pairing key", text: $key).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .padding(14).background(.thinMaterial, in: RoundedRectangle(cornerRadius: 12))
                    Button {
                        tracker.start(key: key, aidingRelay: relay, collector: collector)
                        key = ""; showPair = false; tab = 0
                    } label: { Text("Connect with key").frame(maxWidth: .infinity) }
                        .buttonStyle(.bordered).controlSize(.large).disabled(key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || collector?.valid == false)
                }.padding(24)
            }.navigationTitle("Pair tracker").navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { key = ""; showPair = false } } }
                .sheet(isPresented: $showScanner) {
                    NavigationStack {
                        PairingScanner { scanned in
                            showScanner = false
                            if let scanned {
                                tracker.start(key: scanned, aidingRelay: relay, collector: collector)
                                showPair = false; tab = 0
                            } else { scannerError = true }
                        }.navigationTitle("Scan tracker code").navigationBarTitleDisplayMode(.inline)
                            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { showScanner = false } } }
                    }
                }
                .alert("Camera unavailable", isPresented: $scannerError) {
                    Button("OK", role: .cancel) {}
                } message: { Text("Allow camera access in Settings, or enter the pairing key manually.") }
        }
    }
}
