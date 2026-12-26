import SwiftUI
import UniformTypeIdentifiers
import NxrsTrackerCore

struct TrackerLibrary: View {
    let recording: TrackerRecordingState
    var directory: URL? = nil
    var preparing = false
    @State private var files: [URL] = []
    @State private var error: String?
    @State private var importing = false
    @State private var importBusy = false
    @State private var pendingDeletion: URL?
    @State private var search = ""

    var body: some View {
        NavigationStack {
            List {
                if preparing {
                    ProgressView("Preparing sample recording…")
                        .frame(maxWidth: .infinity).padding(.vertical, 38)
                } else if files.isEmpty {
                    VStack(spacing: 14) {
                        Image(systemName: "waveform.path").font(.system(size: 48, weight: .light)).foregroundStyle(.tint)
                        Text("Your journeys start here").font(.title3.bold())
                        Text("Record a session from Live or import a tracker archive to review it on the map.")
                            .foregroundStyle(.secondary).multilineTextAlignment(.center)
                    }.frame(maxWidth: .infinity).padding(.vertical, 38)
                }
                ForEach(files.filter { search.isEmpty || displayName($0).localizedCaseInsensitiveContains(search) }, id: \.self) { file in
                    NavigationLink {
                        TrackerPlaybackView(file: file)
                    } label: {
                        HStack(spacing: 14) {
                            Image(systemName: "waveform.path").font(.title2)
                                .foregroundStyle(.tint).frame(width: 48, height: 48)
                                .background(Color.accentColor.opacity(0.10), in: RoundedRectangle(cornerRadius: 12))
                            VStack(alignment: .leading, spacing: 5) {
                                Text(displayName(file)).font(.headline)
                                Text(size(file)).font(.caption).foregroundStyle(.secondary)
                            }
                        }.padding(.vertical, 6)
                    }
                    .swipeActions(edge: .leading) {
                        ShareLink(item: file) { Label("Share", systemImage: "square.and.arrow.up") }.tint(.teal)
                    }
                    .swipeActions {
                        Button(role: .destructive) { pendingDeletion = file } label: { Label("Delete", systemImage: "trash") }
                    }
                }
            }
            .navigationTitle("Recordings")
            .searchable(text: $search, prompt: "Find a recording")
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button { importing = true } label: { Label("Import archive", systemImage: "square.and.arrow.down") }
                        .disabled(importBusy || preparing)
                }
            }
            .overlay { if importBusy { ProgressView("Importing…").padding(24).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16)) } }
            .onAppear(perform: reload)
            .onChange(of: recording.descriptionKey) { _ in reload() }
            .fileImporter(isPresented: $importing, allowedContentTypes: [.data]) { result in
                guard case let .success(source) = result else { return }
                importBusy = true
                let libraryDirectory = directory
                Task {
                    do {
                        try await Task.detached(priority: .utility) {
                            let access = source.startAccessingSecurityScopedResource()
                            defer { if access { source.stopAccessingSecurityScopedResource() } }
                            var directory = try libraryDirectory ?? TrackerRecording.directory()
                            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                            var attributes = URLResourceValues()
                            attributes.isExcludedFromBackup = true
                            try directory.setResourceValues(attributes)
                            let temp = directory.appendingPathComponent(".\(UUID()).partial")
                            defer { try? FileManager.default.removeItem(at: temp) }
                            try FileManager.default.copyItem(at: source, to: temp)
                            _ = try TrackerPlayback.read(temp)
                            try FileManager.default.setAttributes([.protectionKey: FileProtectionType.complete], ofItemAtPath: temp.path)
                            var destination = directory.appendingPathComponent(source.deletingPathExtension().lastPathComponent + ".ndjson")
                            if FileManager.default.fileExists(atPath: destination.path) {
                                destination = directory.appendingPathComponent("import-\(UUID()).ndjson")
                            }
                            try FileManager.default.moveItem(at: temp, to: destination)
                        }.value
                        reload()
                    } catch { self.error = "Could not import this Motion Tracker archive." }
                    importBusy = false
                }
            }
            .confirmationDialog("Delete recording?", isPresented: Binding(get: { pendingDeletion != nil }, set: { if !$0 { pendingDeletion = nil } })) {
                Button("Delete recording", role: .destructive) {
                    if let file = pendingDeletion {
                        do { try FileManager.default.removeItem(at: file); reload() }
                        catch { self.error = "Could not delete the recording." }
                    }
                    pendingDeletion = nil
                }
            } message: { Text("The recording will be removed from this iPhone.") }
            .alert("Recordings", isPresented: Binding(get: { error != nil }, set: { if !$0 { error = nil } })) {
                Button("OK", role: .cancel) { error = nil }
            } message: { Text(error ?? "") }
        }
    }

    private func reload() {
        guard !preparing else { files = []; return }
        do { files = try TrackerRecording.files(in: directory ?? TrackerRecording.directory()) }
        catch let error as CocoaError where error.code == .fileReadNoSuchFile { files = [] }
        catch { self.error = "Could not open the recording library." }
    }

    private func displayName(_ url: URL) -> String {
        let stamp = url.lastPathComponent
        if stamp.hasPrefix("tracker-"), stamp.count >= 28 {
            let value = String(stamp.dropFirst(8).prefix(20))
            let parts = value.split(separator: "T")
            if parts.count == 2 {
                let iso = parts[0] + "T" + parts[1].replacingOccurrences(of: "-", with: ":")
                if let date = ISO8601DateFormatter().date(from: String(iso)) { return date.formatted(date: .abbreviated, time: .shortened) }
            }
        }
        return url.deletingPathExtension().lastPathComponent
    }

    private func size(_ url: URL) -> String {
        let bytes = (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
        return ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
    }
}

extension TrackerRecordingState {
    var descriptionKey: String {
        switch self {
        case .idle: "idle"
        case .recording: "recording"
        case .saving: "saving"
        case .saved(let value): value.url.absoluteString
        case .empty: "empty"
        case .failed: "failed"
        }
    }
}

struct TrackerPlaybackView: View {
    let file: URL
    @State private var playback: TrackerPlayback?
    @State private var error = false
    @State private var elapsed = 0.0
    @State private var playing = false
    @State private var speed = 1.0
    @State private var recenter = 0
    @State private var history = TrackerHistory()
    @State private var quantity = MotionGraph.Quantity.acceleration
    @State private var graphError = false

    var body: some View {
        ScrollView {
            if let playback {
                let mapTracks = tracks(playback)
                VStack(alignment: .leading, spacing: 20) {
                    TrackerMap(tracks: mapTracks, recenter: recenter, follows: true)
                        .frame(height: 290).clipShape(RoundedRectangle(cornerRadius: 20))
                        .overlay(alignment: .topTrailing) {
                            Button { recenter += 1 } label: { Image(systemName: "scope").padding(12).background(.regularMaterial, in: Circle()) }
                                .padding(10).accessibilityLabel("Center map")
                        }
                    HStack {
                        ForEach([MapSource.fused, .gnss], id: \.self) { source in
                            Circle().fill(Color(uiColor: source.color)).frame(width: 8, height: 8)
                            Text(source == .fused ? "Fused" : "Raw GNSS").foregroundStyle(.primary)
                            if mapTracks[source]?.point == nil {
                                Text("Unavailable").foregroundStyle(.secondary)
                                    .accessibilityIdentifier("\(source.rawValue) unavailable")
                            }
                        }
                    }.font(.caption.weight(.medium))
                    if playback.raw.isEmpty && playback.fused.isEmpty {
                        Text("This recording has no position fixes. The sensor data is available in the shared archive.").foregroundStyle(.secondary)
                    }
                    Slider(value: $elapsed, in: 0...max(0.001, playback.duration)) {
                        Text("Playback time")
                    }.disabled(playback.duration == 0)
                    HStack {
                        Text(Duration.seconds(elapsed).formatted(.time(pattern: .minuteSecond)))
                        Spacer()
                        Text(Duration.seconds(playback.duration).formatted(.time(pattern: .minuteSecond)))
                    }.font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    HStack {
                        Button {
                            if elapsed >= playback.duration { elapsed = 0 }
                            playing.toggle()
                        } label: {
                            Label(playing ? "Pause" : "Play", systemImage: playing ? "pause.fill" : "play.fill")
                                .frame(maxWidth: .infinity)
                        }.buttonStyle(.borderedProminent).disabled(playback.duration == 0)
                        Picker("Speed", selection: $speed) {
                            ForEach([1.0, 2, 5, 10], id: \.self) { Text("\(Int($0))×").tag($0) }
                        }.pickerStyle(.menu)
                    }
                    VStack(alignment: .leading, spacing: 12) {
                        Label(playback.complete ? "Complete capture" : "Incomplete capture",
                              systemImage: playback.complete ? "checkmark.seal.fill" : "exclamationmark.triangle.fill")
                            .foregroundStyle(playback.complete ? Color.accentColor : Color.orange).font(.headline)
                        ForEach(0..<3) { index in
                            LabeledContent(["Onboard IMU", "Module IMU", "GNSS"][index], value: "\(playback.counts[index].formatted()) samples")
                                .accessibilityElement(children: .combine)
                                .accessibilityIdentifier("playback-count-\(index)")
                        }
                    }.padding(20).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18))
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Sensor playback").font(.headline)
                        Picker("Measurement", selection: $quantity) {
                            ForEach(MotionGraph.Quantity.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                        }.pickerStyle(.segmented)
                        ForEach(0..<2) { index in
                            Text(index == 0 ? "Onboard IMU" : "Module IMU").font(.subheadline.bold())
                            MotionGraph(samples: history.motion[index], quantity: quantity)
                        }
                        if graphError { Text("Could not read this sensor window.").foregroundStyle(.orange) }
                    }.padding(18).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18))
                }.padding(18)
            } else if error {
                Text("This recording could not be read.").foregroundStyle(.secondary).padding()
            } else {
                ProgressView("Opening recording…").padding(40)
            }
        }
        .navigationTitle("Playback").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                ShareLink(item: file) { Label("Share raw recording", systemImage: "square.and.arrow.up") }
            }
        }
        .task {
            let reader = Task.detached(priority: .utility) { try TrackerPlayback.read(file) }
            do { playback = try await withTaskCancellationHandler(operation: { try await reader.value }, onCancel: { reader.cancel() }) }
            catch { if !Task.isCancelled { self.error = true } }
        }
        .task(id: playback == nil ? -1 : Int(elapsed)) {
            guard let playback else { return }
            let time = elapsed
            let reader = Task.detached(priority: .utility) { try playback.motion(in: file, at: time) }
            do {
                let samples = try await withTaskCancellationHandler(operation: { try await reader.value }, onCancel: { reader.cancel() })
                guard !Task.isCancelled else { return }
                var window = TrackerHistory()
                for sample in samples { window.append(sample) }
                window.trim()
                history = window
                graphError = false
            } catch { if !Task.isCancelled { graphError = true; history = TrackerHistory() } }
        }
        .task(id: playing) {
            guard playing, let playback else { return }
            let clock = ContinuousClock()
            var last = clock.now
            while !Task.isCancelled && playing {
                do { try await Task.sleep(nanoseconds: 100_000_000) } catch { return }
                let now = clock.now
                let delta = last.duration(to: now).components
                last = now
                elapsed = min(playback.duration, elapsed + (Double(delta.seconds) + Double(delta.attoseconds) / 1e18) * speed)
                if elapsed >= playback.duration { playing = false }
            }
        }
    }

    private func tracks(_ playback: TrackerPlayback) -> [MapSource: MapTrack] {
        [.gnss: .playback(playback.raw, in: playback, at: elapsed),
         .fused: .playback(playback.fused, in: playback, at: elapsed)]
    }
}
