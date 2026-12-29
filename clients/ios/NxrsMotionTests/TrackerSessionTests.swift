import AVFoundation
import Foundation
import MapKit
import NxrsTrackerCore
import UIKit
import XCTest
@testable import NxrsMotion

@MainActor final class TrackerSessionTests: XCTestCase {
    private let dashboard = Data(("""
        {"v":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"live","lat_deg":45,"lon_deg":-76,"speed_mps":2}}
        """ + "\n").utf8)

    func testPreparedVoiceModel() throws {
        guard VoiceEngine.available else { throw XCTSkip("Voice model package is not prepared") }
        guard let path = ProcessInfo.processInfo.environment["NXRS_VOICE_TEST_AUDIO"] else {
            throw XCTSkip("Provide a 16 kHz mono recording of 'Set a timer for five minutes'")
        }
        let file = try AVAudioFile(forReading: URL(fileURLWithPath: path))
        XCTAssertEqual(file.processingFormat.sampleRate, 16_000)
        XCTAssertEqual(file.processingFormat.channelCount, 1)
        let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: file.processingFormat,
                                                   frameCapacity: AVAudioFrameCount(file.length)))
        try file.read(into: buffer)
        let samples = Array(UnsafeBufferPointer(start: try XCTUnwrap(buffer.floatChannelData?[0]),
                                                count: Int(buffer.frameLength)))
        let engine = VoiceEngine()
        let started = ContinuousClock.now
        let result = try engine.process(samples)
        XCTAssertEqual(result.action, .timer(300), result.text)
        print("VOICE_COLD \(started.duration(to: .now))")
        let warm = ContinuousClock.now
        XCTAssertEqual(try engine.process(samples).action, .timer(300))
        print("VOICE_WARM \(warm.duration(to: .now))")
        XCTAssertNil(try engine.process([Float](repeating: 0, count: 16_000)).action)
    }

    func testRememberedPeerIsPreferredAndRejectedAlternateDoesNotBlockChangedAddress() {
        let old = UUID(), new = UUID(), unrelated = UUID()
        var discovery = TrackerDiscovery()
        discovery.beginScan(preferred: old)
        XCTAssertEqual(discovery.offer(unrelated), .deferCandidate)
        XCTAssertEqual(discovery.offer(old), .connect)
        discovery.reject(unrelated)
        discovery.beginScan(preferred: old)
        XCTAssertEqual(discovery.offer(unrelated), .ignore)
        XCTAssertEqual(discovery.offer(new), .deferCandidate)
        discovery.authenticated()
        discovery.beginScan(preferred: new)
        XCTAssertEqual(discovery.offer(new), .connect)
    }

    func testPairingSurvivesNewStoreAndForgetRemovesIt() throws {
        let service = "org.nxrs.motion.tests.\(UUID())"
        let store = TrackerPairingStore(service: service)
        defer { try? store.remove() }
        XCTAssertNil(try store.read())
        let peer = UUID()
        let key = String(repeating: "a", count: 64)
        try store.save(TrackerPairing(key: key, peer: peer))
        let restored = try XCTUnwrap(TrackerPairingStore(service: service).read())
        XCTAssertEqual(restored.peer, peer)
        XCTAssertEqual(restored.key, key)
        try store.remove()
        XCTAssertNil(try TrackerPairingStore(service: service).read())
    }

    func testCollectorOffersNeverQueueBehindASlowIPWorker() throws {
        let summary = try JSONDecoder().decode(TrackerTelemetry.self, from: dashboard)
        let worker = DispatchQueue(label: "org.nxrs.tracker.tests.collector")
        worker.suspend()
        let collector = TrackerCollector(configuration: .init(
            host: "127.0.0.1", port: 1, pin: String(repeating: "a", count: 64), interval: 1
        ), queue: worker, update: { _ in })
        XCTAssertTrue(collector.offer(summary))
        for _ in 0..<100 {
            XCTAssertFalse(collector.offer(summary))
        }
        collector.stop()
        worker.resume()
        worker.sync {}
    }

    func testMapBearingUsesNorthAndRejectsStationaryPoints() throws {
        let origin = MapPoint(latitude: 45, longitude: -76)
        let north = MapPoint(latitude: 45.001, longitude: -76)
        let east = MapPoint(latitude: 45, longitude: -75.999)
        XCTAssertNil(origin.course(from: origin))
        XCTAssertEqual(try XCTUnwrap(north.course(from: origin)), 0, accuracy: 0.01)
        XCTAssertEqual(try XCTUnwrap(east.course(from: origin)), 90, accuracy: 0.01)
        let fused = MapPoint(latitude: east.latitude, longitude: east.longitude, heading: 270)
        XCTAssertEqual(MapTrack(route: [origin, fused], showCurrent: true).point?.heading, 270)
    }

    func testMapArrowKeepsItsSizeAndUsesMapRelativeHeading() throws {
        let pin = TrackerMap.Pin(source: .fused)
        let view = TrackerMap.PinView(annotation: pin, reuseIdentifier: "test")
        let symbol = try XCTUnwrap(view.subviews.compactMap { $0 as? UIImageView }.first)
        for angle in stride(from: 0, to: 360, by: 7) {
            pin.heading = Double(angle)
            view.configure(pin, mapHeading: 45)
            XCTAssertEqual(symbol.bounds.width, 14, accuracy: 0.001)
            XCTAssertEqual(symbol.bounds.height, 14, accuracy: 0.001)
        }
        pin.heading = 120
        view.configure(pin, mapHeading: 120)
        XCTAssertEqual(symbol.transform.b, 0, accuracy: 0.001)
        XCTAssertEqual(symbol.transform.a, 1, accuracy: 0.001)
        view.updateBearing(pin.heading, mapHeading: 30)
        XCTAssertEqual(symbol.transform.b, 1, accuracy: 0.001)
        XCTAssertEqual(symbol.transform.a, 0, accuracy: 0.001)
        view.updateBearing(10, mapHeading: 350)
        XCTAssertEqual(symbol.transform.b, sin(20 * .pi / 180), accuracy: 0.001)
    }

    func testFollowCameraTurnsWithSourceAndPreservesZoom() {
        let map = MKMapView(frame: CGRect(x: 0, y: 0, width: 320, height: 300))
        let owner = TrackerMap.Coordinator()
        map.delegate = owner
        var point = MapPoint(latitude: 45, longitude: -76, heading: 90)
        owner.follow(.phone, point: point, on: map, recenter: 0, follows: true)
        XCTAssertEqual(map.camera.heading, 90, accuracy: 0.1)
        let distance = map.camera.centerCoordinateDistance

        point.heading = 180
        owner.follow(.phone, point: point, on: map, recenter: 0, follows: true)
        XCTAssertEqual(map.camera.heading, 180, accuracy: 0.1)
        XCTAssertEqual(map.camera.centerCoordinateDistance, distance, accuracy: 1)

        point.heading = 270
        owner.follow(.phone, point: point, on: map, recenter: 0, follows: false)
        XCTAssertEqual(map.camera.heading, 180, accuracy: 0.1)
        owner.follow(.fused, point: point, on: map, recenter: 0, follows: true)
        XCTAssertEqual(map.camera.heading, 270, accuracy: 0.1)

        point.heading = nil
        owner.follow(.gnss, point: point, on: map, recenter: 0, follows: true)
        XCTAssertEqual(map.camera.heading, 0, accuracy: 0.1)
    }

    func testFollowPrefersPhoneThenFallsBackToTrackerPositions() {
        let point = MapPoint(latitude: 45, longitude: -76)
        let phone = MapPoint(latitude: 37.5, longitude: 127)
        var tracks: [MapSource: MapTrack] = [.phone: .init(point: phone), .fused: .init(point: point), .gnss: .init(point: point)]
        XCTAssertEqual(TrackerMap.followedSource(in: tracks), .phone)
        tracks[.phone] = .init()
        XCTAssertEqual(TrackerMap.followedSource(in: tracks), .fused)
        tracks[.fused] = .init()
        XCTAssertEqual(TrackerMap.followedSource(in: tracks), .gnss)
        tracks[.phone] = .init(point: phone)
        XCTAssertEqual(TrackerMap.followedSource(in: tracks), .phone)
    }

    func testHiddenMapSourcesAreExcludedFromFollowingAndRendering() {
        let point = MapPoint(latitude: 45, longitude: -76)
        let track = MapTrack(point: point, route: [point])
        var map = TrackerMap(tracks: [.phone: track, .fused: track, .gnss: track], recenter: 0, follows: true)
        map.hiddenSources.insert(.phone)
        XCTAssertNil(map.visibleTracks[.phone])
        XCTAssertEqual(TrackerMap.followedSource(in: map.visibleTracks), .fused)
        map.hiddenSources.insert(.fused)
        XCTAssertNil(map.visibleTracks[.fused])
        XCTAssertEqual(TrackerMap.followedSource(in: map.visibleTracks), .gnss)
        map.hiddenSources.insert(.gnss)
        XCTAssertTrue(map.visibleTracks.isEmpty)
        XCTAssertNil(TrackerMap.followedSource(in: map.visibleTracks))
        map.hiddenSources.remove(.phone)
        XCTAssertEqual(map.visibleTracks[.phone], track)
        XCTAssertEqual(TrackerMap.followedSource(in: map.visibleTracks), .phone)
    }

    func testRouteRendererUpdatesTheSameOverlay() throws {
        let origin = MapPoint(latitude: 45, longitude: -76)
        let first = MapPoint(latitude: 45.001, longitude: -76)
        let second = MapPoint(latitude: 45.002, longitude: -75.999)
        let route = TrackerMap.RouteOverlay(source: .fused, route: [origin, first])
        let renderer = TrackerMap.RouteRenderer(overlay: route)
        renderer.createPath()
        let previous = try XCTUnwrap(renderer.path).boundingBox
        route.replace([origin, first, second])
        renderer.invalidatePath()
        renderer.createPath()
        XCTAssertTrue(renderer.overlay === route)
        XCTAssertNotEqual(try XCTUnwrap(renderer.path).boundingBox, previous)
        XCTAssertEqual(route.snapshot().count, 3)
    }

    func testPlaybackClearsStaleGNSSAndRestartsTheRouteAfterAnOutage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let fused = try JSONDecoder().decode(TrackerTelemetry.Position.self, from: Data(
            #"{"timestamp_us":61000000,"lat_deg":45.004,"lon_deg":-76,"imu":1,"heading_deg":90}"#.utf8))
        let result: Result<TrackerRecording.Saved, Error> = await withCheckedContinuation { continuation in
            let recorder = TrackerRecording(directory: directory) { continuation.resume(returning: $0) }
            recorder.append([
                .fix(sequence: 1, receivedMS: 1000, latitude: 45, longitude: -76, speed: 2),
                .fix(sequence: 2, receivedMS: 2000, latitude: 45.001, longitude: -76, speed: 2),
                .fix(sequence: 3, receivedMS: 130_000, latitude: 45.01, longitude: -76, speed: 2)
            ])
            recorder.append(position: fused)
            recorder.finish()
        }
        let playback = try TrackerPlayback.read(result.get().url)
        let during = MapTrack.playback(playback.raw, in: playback, at: 60)
        XCTAssertNil(during.point)
        XCTAssertEqual(during.route.count, 2)
        XCTAssertEqual(MapTrack.playback(playback.fused, in: playback, at: 60).point?.heading, 90)
        let recovered = MapTrack.playback(playback.raw, in: playback, at: 129)
        XCTAssertEqual(recovered.point?.latitude, 45.01)
        XCTAssertTrue(recovered.route.last?.startsSegment == true)
        XCTAssertNil(recovered.point?.heading, "The course must not bridge the outage")
    }

    func testFusedTrackClearsWhenDashboardExpires() throws {
        let tracker = TrackerConnection(present: { _ in })
        let start = ContinuousClock.now
        let summary = Data((#"{"v":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"stale"},"position":{"timestamp_us":1000,"lat_deg":45,"lon_deg":-76,"imu":1}}"# + "\n").utf8)
        XCTAssertTrue(tracker.receiveAuthenticatedData(summary, at: start))
        XCTAssertEqual(tracker.presentation.fusedRoute.count, 1)
        XCTAssertTrue(tracker.receiveAuthenticatedData(summary, at: start.advanced(by: .seconds(1))))
        XCTAssertEqual(tracker.presentation.fusedRoute.count, 1)
        XCTAssertTrue(tracker.refreshTelemetry(at: start.advanced(by: .seconds(6))))
        XCTAssertNil(tracker.presentation.reading)
        XCTAssertNil(tracker.presentation.position)
        tracker.stop()
        XCTAssertTrue(tracker.presentation.fusedRoute.isEmpty)
    }

    func testFastPositionUpdatesAreIndependentOfDashboardAndThinOnlyTheMapTrail() {
        let tracker = TrackerConnection(present: { _ in })
        let start = ContinuousClock.now
        XCTAssertTrue(tracker.receiveAuthenticatedData(dashboard, at: start))
        for tick in 0..<60 {
            var frame = Data([0xa7, 1, 1])
            func append<T: FixedWidthInteger>(_ value: T) {
                var word = value.littleEndian
                withUnsafeBytes(of: &word) { frame.append(contentsOf: $0) }
            }
            append(UInt64(tick * 100_000))
            append((45.0 + Double(tick) * 0.00001).bitPattern)
            append(Double(-76).bitPattern)
            append(UInt16(90))
            let at = start.advanced(by: .milliseconds(tick * 100))
            let first = tick * 10
            XCTAssertTrue(tracker.receiveAuthenticatedData(batch(first..<first+5) + batch(first+5..<first+10) + frame, at: at))
            XCTAssertTrue(tracker.refreshTelemetry(at: at))
            XCTAssertEqual(tracker.presentation.position?.timestampUS, UInt64(tick * 100_000))
        }
        XCTAssertNil(tracker.presentation.reading, "Dashboard freshness is independent of position updates")
        XCTAssertEqual(tracker.presentation.fusedRoute.count, 12)
        XCTAssertEqual(tracker.presentation.position?.timestampUS, 5_900_000)
        XCTAssertTrue(tracker.refreshTelemetry(at: start.advanced(by: .seconds(10))))
        XCTAssertNil(tracker.presentation.position)
    }

    func testRecordingResumesThenSavesAfterSustainedDisconnect() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let saved = expectation(description: "Interrupted recording saved")
        var archive: TrackerRecording.Saved?
        let tracker = TrackerConnection(present: { snapshot in
            if case .saved(let result) = snapshot.recording, archive == nil {
                archive = result
                saved.fulfill()
            }
        })
        let first = batch(0..<4)
        let second = batch(4..<8)
        let late = batch(8..<12)
        let start = ContinuousClock.now
        tracker.dispatch { connection in
            connection.beginRecordedReplay(directory: directory)
            XCTAssertTrue(connection.receiveAuthenticatedData(first, at: start))
            connection.interruptRecording(.reconnecting, at: start + .seconds(1))
            // A short outage resumes the file. The old deadline is canceled.
            XCTAssertTrue(connection.receiveAuthenticatedData(second, at: start + .seconds(10)))
            connection.expireRecordingRecovery(at: start + .seconds(31))
            guard case .recording = connection.presentation.recording else {
                return XCTFail("Recovered recording should remain active")
            }
            connection.interruptRecording(.reconnecting, at: start + .seconds(32))
            connection.interruptRecording(.reconnecting, at: start + .seconds(50))
            connection.expireRecordingRecovery(at: start + .seconds(61))
            guard case .recording = connection.presentation.recording else {
                return XCTFail("Recording ended before its recovery deadline")
            }
            // A late callback must not extend or bypass the original deadline.
            XCTAssertTrue(connection.receiveAuthenticatedData(late, at: start + .seconds(62)))
            guard case .saving = connection.presentation.recording else {
                return XCTFail("Recording should be finalizing")
            }
        }
        await fulfillment(of: [saved], timeout: 5)
        withExtendedLifetime(tracker) {}
        let result = try XCTUnwrap(archive)
        XCTAssertFalse(result.complete)
        let rows = try String(contentsOf: result.url, encoding: .utf8)
            .split(separator: "\n")
            .map { try JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] ?? [:] }
        XCTAssertEqual(rows.filter { $0["type"] as? String == "resume" }.count, 1)
        XCTAssertEqual(rows.filter { $0["type"] as? String == "interruption" }.count, 2)
        XCTAssertEqual(rows.last?["reason"] as? String, "disconnected")
        XCTAssertEqual(rows.last?["complete"] as? Bool, false)
        XCTAssertFalse(rows.contains { ($0["sequence"] as? Int ?? 0) >= 8 })
    }

    func testTwoMinutesOfSensorBatchesKeepWorkingAfterTheDashboardExpires() throws {
        let tracker = TrackerConnection(present: { _ in })
        let start = ContinuousClock.now
        XCTAssertTrue(tracker.receiveAuthenticatedData(dashboard, at: start))
        for first in stride(from: 0, to: 12_000, by: 4) {
            let at = start.advanced(by: .milliseconds(first * 10))
            let packet = batch(first..<(first + 4))
            XCTAssertTrue(tracker.receiveAuthenticatedData(Data(packet.prefix(3)), at: at))
            XCTAssertTrue(tracker.receiveAuthenticatedData(Data(packet.dropFirst(3)), at: at))
            XCTAssertTrue(tracker.refreshTelemetry(at: at))
        }
        // Publish the final counters after the graph refresh interval. A
        // repeated sequence never increments the received count.
        let end = start.advanced(by: .milliseconds(120_100))
        XCTAssertTrue(tracker.receiveAuthenticatedData(batch(11_999..<12_000), at: end))
        XCTAssertNil(tracker.presentation.reading, "Stale dashboard metadata clears while sensor batches continue")
        XCTAssertEqual(tracker.presentation.history.counts.map(\.received), [12_000, 12_000, 240])
        XCTAssertEqual(tracker.presentation.history.counts.map(\.dropped), [0, 0, 0])
        XCTAssertEqual(tracker.presentation.history.motion.map(\.count), [500, 500])
        XCTAssertEqual(tracker.presentation.history.positions.count, 240)
        XCTAssertEqual(try XCTUnwrap(tracker.presentation.history.counts[0].rate), 100, accuracy: 0.01)
        XCTAssertEqual(try XCTUnwrap(tracker.presentation.history.counts[2].rate), 2, accuracy: 0.01)
        XCTAssertTrue(tracker.refreshTelemetry(at: end.advanced(by: .seconds(12))))
        XCTAssertFalse(tracker.refreshTelemetry(at: end.advanced(by: .seconds(13))))
    }

    func testSampleGapMarksTheExportIncompleteAndRetirementResetsTheCounters() {
        let tracker = TrackerConnection(present: { _ in })
        let start = ContinuousClock.now
        XCTAssertTrue(tracker.receiveAuthenticatedData(batch(0..<1), at: start))
        XCTAssertTrue(tracker.receiveAuthenticatedData(batch(2..<3), at: start.advanced(by: .seconds(1))))
        XCTAssertEqual(tracker.presentation.history.counts.map(\.dropped), [1, 1, 0])
        XCTAssertEqual(tracker.presentation.status, "Sensor export incomplete. Samples missing.")
        tracker.stop()
        XCTAssertTrue(tracker.receiveAuthenticatedData(batch(12_000..<12_001), at: start.advanced(by: .seconds(2))))
        XCTAssertEqual(tracker.presentation.history.counts.map(\.dropped), [0, 0, 0])
        XCTAssertEqual(tracker.presentation.history.counts.map(\.received), [1, 1, 1])
    }

    func testCaptureOverflowEndsTheExportWithAnExplicitStatus() {
        let tracker = TrackerConnection(present: { _ in })
        let prefix = batch(0..<1)
        let firstMissing = Data([0xa5, 2, 5, 0, 2, 1, 0, 0, 0])
        XCTAssertFalse(tracker.receiveAuthenticatedData(prefix + firstMissing, at: .now))
        XCTAssertEqual(tracker.presentation.history.counts.map(\.received), [1, 1, 1])
        XCTAssertEqual(tracker.presentation.status, "Sensor export incomplete. First missing: Module IMU #1.")
    }

    func testDashboardTrafficDoesNotExtendSampleDeadline() {
        let tracker = TrackerConnection(present: { _ in })
        let start = ContinuousClock.now
        XCTAssertTrue(tracker.receiveAuthenticatedData(batch(0..<1), at: start))
        let later = start.advanced(by: .seconds(13))
        XCTAssertTrue(tracker.receiveAuthenticatedData(dashboard, at: later))
        XCTAssertFalse(tracker.refreshTelemetry(at: later))
    }

    func testNotificationReplayReleasesRetainedCiphertextWhenTheGapCloses() {
        var stream = TrackerNotificationStream()
        XCTAssertEqual(stream.accept(Data([0, 0, 0, 0, 10, 11])), Data([10, 11]))
        XCTAssertNil(stream.accept(Data([4, 0, 0, 0, 14, 15])), "A gap must never reach TLS")
        XCTAssertEqual(stream.acknowledgement, Data([1, 2, 0, 0, 0]))
        XCTAssertNil(stream.accept(Data([4, 0, 0, 0, 14, 15])))
        XCTAssertEqual(stream.bufferedCount, 2)
        XCTAssertEqual(stream.accept(Data([1, 0, 0, 0, 11, 12, 13, 14])), Data([12, 13, 14, 15]))
        XCTAssertNil(stream.accept(Data([2, 0, 0, 0, 12, 13])))
        XCTAssertNil(stream.accept(Data([5, 0, 0, 0, 15])))
        XCTAssertEqual(stream.bufferedCount, 0)
        XCTAssertEqual(stream.acknowledgement, Data([1, 6, 0, 0, 0]))
    }

    func testNotificationWindowStaysBoundedAcrossOffsetWrap() {
        var stream = TrackerNotificationStream(offset: .max - 1)
        XCTAssertNil(stream.accept(Data([254, 7, 0, 0, 99])), "Outside the 2 KiB window")
        XCTAssertNil(stream.accept(Data([0, 0, 0, 0, 3, 4])))
        XCTAssertNil(stream.accept(Data([4, 0, 0, 0, 7])))
        XCTAssertEqual(stream.accept(Data([254, 255, 255, 255, 1, 2])), Data([1, 2, 3, 4]))
        XCTAssertEqual(stream.acknowledgement, Data([1, 2, 0, 0, 0]))
        XCTAssertEqual(stream.bufferedCount, 1, "A second gap must stay buffered")
        XCTAssertEqual(stream.accept(Data([2, 0, 0, 0, 5, 6])), Data([5, 6, 7]))
        XCTAssertEqual(stream.acknowledgement, Data([1, 5, 0, 0, 0]))
    }

    private func batch(_ ticks: Range<Int>) -> Data {
        var records = Data()
        func append<T: FixedWidthInteger>(_ value: T) {
            var word = value.littleEndian
            withUnsafeBytes(of: &word) { records.append(contentsOf: $0) }
        }
        for tick in ticks {
            for source: UInt8 in [1, 2] {
                records.append(source)
                append(UInt32(tick))
                append(UInt32(tick * 10))
                for _ in 0..<6 { append(Float(source).bitPattern) }
            }
            if tick % 50 == 0 {
                records.append(3)
                append(UInt32(tick / 50))
                append(UInt32(tick * 10))
                append(Double(45).bitPattern)
                append(Double(-76).bitPattern)
                append(Float(2).bitPattern)
            }
        }
        return Data([0xa5, 1, UInt8(truncatingIfNeeded: records.count), UInt8(records.count >> 8)]) + records
    }
}
