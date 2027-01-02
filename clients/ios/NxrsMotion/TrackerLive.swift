import SwiftUI
import UniformTypeIdentifiers
import NxrsTrackerCore

struct TrackerLive: View {
    @ObservedObject var tracker: TrackerBluetooth
    @ObservedObject var location: PhoneLocation
    let pair: () -> Void
    let devices: () -> Void
    let preview: Bool
    var replay = false
    @State private var recenter = 0
    @State private var quantity = MotionGraph.Quantity.acceleration
    @State private var showSensors = false
    @State private var follows = true
    @State private var hiddenSources: Set<MapSource> = []
    @State private var recordingStarted: Date?
    @State private var chooseFirmware = false

    private var raw: MapTrack {
        let positions = tracker.history.positions
        let points = positions.enumerated().map { index, point in
            let gap = index > 0 && (point.sequence &- positions[index - 1].sequence != 1
                || point.receivedMS &- positions[index - 1].receivedMS > 3_000)
            return MapPoint(latitude: point.latitude, longitude: point.longitude, startsSegment: gap)
        }
        let valid = tracker.active && (tracker.rawFixFresh || tracker.reading?.gnss.state == .live)
        if !tracker.rawFixFresh, valid, let fix = tracker.reading?.gnss, let lat = fix.latitude, let lon = fix.longitude {
            return .init(point: MapPoint(latitude: lat, longitude: lon), route: points)
        }
        var track = MapTrack(route: points, showCurrent: valid)
        if let speed = tracker.history.positions.last?.speed, speed < 0.5 { track.point?.heading = nil }
        return track
    }

    private var fused: MapTrack {
        let route = tracker.fusedRoute
        let points = route.enumerated().map { index, point in
            let gap = index > 0 && point.timestampUS &- route[index - 1].timestampUS > 3_000_000
            return MapPoint(latitude: point.latitude, longitude: point.longitude,
                            heading: point.headingDegrees.map(Double.init), startsSegment: gap)
        }
        guard tracker.active, let position = tracker.position else {
            return MapTrack(route: points, showCurrent: false)
        }
        let marker = MapPoint(latitude: position.latitude, longitude: position.longitude,
                              heading: position.headingDegrees.map(Double.init),
                              startsSegment: route.last.map { position.timestampUS &- $0.timestampUS > 3_000_000 } ?? true)
        var track = MapTrack(route: route.last?.timestampUS == position.timestampUS ? points : points + [marker], showCurrent: true)
        track.route = points
        return track
    }

    private var live: Bool {
        tracker.active && tracker.status == "Secure connection"
            && (tracker.production ? (tracker.position != nil || tracker.reading?.gnss.state == .live)
                                   : tracker.exporting && tracker.history.hasData)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 19) {
                header
                mapCard
                if !preview && !replay && tracker.active {
                    Button {
                        tracker.setDeveloperCapture(tracker.production)
                    } label: {
                        Label(tracker.production ? "Enable developer capture" : "Return to production tracking",
                              systemImage: "waveform.path")
                            .frame(maxWidth: .infinity)
                    }.buttonStyle(.bordered).disabled(recordingBusy || tracker.firmwareProgress != nil)
                }
                if !tracker.production {
                    recordingCard
                    sensorCard
                }
                if !preview && !replay { firmwareCard }
            }.padding(.horizontal, 16).padding(.bottom, 24)
        }
        .fileImporter(isPresented: $chooseFirmware, allowedContentTypes: [.data]) { result in
            if case let .success(url) = result { tracker.updateFirmware(url) }
        }
        .background(Color(uiColor: .systemGroupedBackground))
        .navigationTitle("Nxrs Motion").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button(action: devices) {
                    Image(systemName: "sensor.tag.radiowaves.forward").font(.title3)
                }.accessibilityLabel("Tracker settings")
            }
        }
         .onChange(of: live) { value in if value { recenter += 1 } }
        .onChange(of: tracker.recording.descriptionKey) { value in
            if value == "recording" { recordingStarted = .now }
            else { recordingStarted = nil }
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 7) {
                    Circle().fill(live ? Color.teal : tracker.active ? .orange : .secondary).frame(width: 9, height: 9)
                    Text(live ? "Live tracking" : tracker.active ? (tracker.history.hasGaps ? "Data gaps detected" : tracker.exporting ? "Receiving tracker" : "Connecting") : "Tracker offline").font(.headline)
                }
                Text(preview ? "Design preview · sample data" : replay ? "Recorded CoreS3 · \(live ? "Replay in progress" : tracker.status)" : tracker.status)
                    .font(.subheadline).foregroundStyle(.secondary)
            }
            Spacer(minLength: 4)
            if !tracker.active {
                Button(action: pair) { Label(tracker.savedPairing == nil ? "Pair" : "Connect", systemImage: "link") }
                    .buttonStyle(.borderedProminent)
            }
        }.padding(.vertical, 4)
    }

    private var mapCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(spacing: 0) {
                TrackerMap(tracks: [.phone: MapTrack(point: location.point), .fused: fused, .gnss: raw],
                           recenter: recenter, follows: follows, hiddenSources: hiddenSources)
                    .frame(height: 300)
                    .overlay(alignment: .topTrailing) {
                        Button { follows.toggle(); if follows { recenter += 1 } } label: {
                            Image(systemName: follows ? "location.fill" : "location").font(.title3).padding(12).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
                        }.padding(12).accessibilityLabel(follows ? "Stop following positions" : "Follow positions")
                    }
                    .overlay(alignment: .bottomLeading) {
                        if location.authorization == .notDetermined {
                            Button { location.request() } label: { Label("Show my location", systemImage: "location") }
                                .buttonStyle(.borderedProminent).padding(12)
                        }
                    }
                HStack(spacing: 0) {
                    positionStatus(.phone, point: location.point, title: "iPhone", directionLabel: "Direction")
                    Divider().frame(height: 30)
                    positionStatus(.fused, point: fused.point, title: "Fused",
                                   directionLabel: tracker.position?.headingDegrees != nil ? "Heading" : "Course")
                    Divider().frame(height: 30)
                    positionStatus(.gnss, point: raw.point, title: "Raw GNSS", directionLabel: "Course")
                }.padding(.vertical, 14)
            }.background(Color(uiColor: .secondarySystemGroupedBackground)).clipShape(RoundedRectangle(cornerRadius: 20))
            HStack {
                Label("Ground speed", systemImage: "speedometer").foregroundStyle(.secondary)
                Spacer()
                if let speed = tracker.rawFixFresh ? tracker.history.positions.last.map({ Double($0.speed) }) : tracker.reading?.gnss.speed {
                    Text((speed * 3.6).formatted(.number.precision(.fractionLength(1)))).font(.title2.bold().monospacedDigit())
                    Text("km/h").foregroundStyle(.secondary)
                } else { Text("—").font(.title2.bold()).foregroundStyle(.secondary) }
            }.font(.subheadline)
        }
    }

    private func positionStatus(_ source: MapSource, point: MapPoint?, title: String, directionLabel: String) -> some View {
        let visible = !hiddenSources.contains(source)
        let color = Color(uiColor: source.color)
        let status = point?.heading.map { "\(directionLabel) \(Int($0.rounded()) % 360)°" }
            ?? (point != nil ? "Available" : "No fix")
        return Button {
            if visible { hiddenSources.insert(source) } else { hiddenSources.remove(source) }
        } label: {
            VStack(spacing: 5) {
                HStack(spacing: 5) {
                    Circle().fill(visible ? color : .clear)
                        .overlay { Circle().strokeBorder(color, lineWidth: 1.5) }
                        .frame(width: 7, height: 7)
                    Text(title).font(.caption.weight(.semibold))
                }
                Text(status).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(Rectangle())
            .opacity(visible ? 1 : 0.5)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityValue("\(visible ? "Shown" : "Hidden"), \(status)")
        .accessibilityIdentifier("map-source-\(source.rawValue)")
    }

    private var recordingCard: some View {
        VStack(alignment: .leading, spacing: 13) {
            HStack {
                Label("Sensor recording", systemImage: "waveform.path").font(.headline)
                Spacer()
                if case .recording = tracker.recording {
                    Label("REC", systemImage: "circle.fill").font(.caption.bold()).foregroundStyle(.red)
                    if let recordingStarted { Text(recordingStarted, style: .timer).font(.caption.monospacedDigit()) }
                }
            }
            Text("Two 100 Hz IMUs · 2 Hz GNSS").font(.subheadline).foregroundStyle(.secondary)
            switch tracker.recording {
            case .recording:
                Button { tracker.stopRecording() } label: {
                    Label("Stop recording", systemImage: "stop.circle.fill").frame(maxWidth: .infinity)
                }.buttonStyle(.borderedProminent).tint(.red).controlSize(.large)
            case .saving:
                ProgressView("Saving recording…").frame(maxWidth: .infinity)
            default:
                Button { tracker.startRecording() } label: {
                    Label("Start recording", systemImage: "record.circle").frame(maxWidth: .infinity)
                }.buttonStyle(.borderedProminent).controlSize(.large).disabled(!live || preview)
                if case .saved(let archive) = tracker.recording {
                    ShareLink(item: archive.url) { Label(archive.complete ? "Share last recording" : "Share incomplete recording", systemImage: "square.and.arrow.up") }
                        .font(.subheadline)
                }
                if case .failed = tracker.recording { Text("Could not save recording").foregroundStyle(.orange) }
                if case .empty = tracker.recording { Text("No samples were recorded").foregroundStyle(.secondary) }
            }
        }.padding(18).background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 20))
    }

    private var firmwareCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("Firmware update", systemImage: "arrow.down.circle").font(.headline)
            if !tracker.firmwareStatus.isEmpty {
                Text(tracker.firmwareStatus).font(.subheadline).foregroundStyle(.secondary)
            }
            if let progress = tracker.firmwareProgress {
                ProgressView(value: progress)
                Button("Cancel update", role: .cancel) { tracker.cancelFirmwareUpdate() }
            } else {
                Button("Choose signed firmware…") { chooseFirmware = true }
                    .buttonStyle(.bordered)
                    .disabled(!tracker.active || tracker.status != "Secure connection" || recordingBusy)
                Text("Keep the tracker powered and the iPhone nearby until it restarts.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 20))
    }

    private var recordingBusy: Bool {
        switch tracker.recording {
        case .recording, .saving: return true
        default: return false
        }
    }

    private var sensorCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Sensor streams").font(.headline)
                Spacer()
                if tracker.history.hasData {
                    Label(tracker.history.hasGaps ? "Gaps detected" : "No gaps", systemImage: tracker.history.hasGaps ? "exclamationmark.triangle" : "checkmark.circle.fill")
                        .font(.caption.weight(.medium)).foregroundStyle(tracker.history.hasGaps ? Color.orange : Color.teal)
                }
            }
            ForEach(0..<3) { i in
                let count = tracker.history.counts[i]
                HStack {
                    Image(systemName: i == 2 ? "location" : "waveform").foregroundStyle(.tint).frame(width: 22)
                    Text(["Onboard IMU", "Module IMU", "GNSS"][i]).font(.subheadline.weight(.medium))
                    Spacer()
                    VStack(alignment: .trailing, spacing: 3) {
                        Text(count.rate.map { "\($0.formatted(.number.precision(.fractionLength(1)))) Hz" } ?? "— Hz").font(.subheadline.bold().monospacedDigit())
                        Text("\(count.received.formatted()) received · \(count.dropped.formatted()) missed")
                            .font(.caption2.monospacedDigit()).foregroundStyle(count.dropped == 0 ? Color.secondary : .orange)
                    }
                }
                if i != 2 { Divider() }
            }
            if tracker.interruptions != 0 {
                LabeledContent("Reconnects", value: tracker.interruptions.formatted()).font(.caption)
            }
            DisclosureGroup("Live graphs", isExpanded: $showSensors) {
                Picker("Measurement", selection: $quantity) {
                    ForEach(MotionGraph.Quantity.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }.pickerStyle(.segmented).padding(.vertical, 8)
                ForEach(0..<2) { index in
                    Text(index == 0 ? "Onboard IMU" : "Module IMU").font(.subheadline.bold())
                    MotionGraph(samples: tracker.history.motion[index], quantity: quantity)
                }
            }.font(.subheadline.weight(.medium))
        }.padding(18).background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 20))
    }
}
