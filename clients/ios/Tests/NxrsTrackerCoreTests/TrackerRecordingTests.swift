import Foundation
import XCTest
@testable import NxrsTrackerCore

final class TrackerRecordingTests: XCTestCase {
    private let imu = TrackerMeasurement.imu(index: 0, sequence: 10, receivedMS: 100,
                                              accel: [1, 0, 9.8], gyro: [0, 1, 0], utcMS: 1_000)

    func testTemperatureArchivesKeepMotionAndTemperatureSequencesSeparate() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let saved: TrackerRecording.Saved = try await withCheckedThrowingContinuation { continuation in
            let recorder = TrackerRecording(directory: folder) { continuation.resume(with: $0) }
            recorder.append([imu,
                             .temperature(index: 0, sequence: 1, receivedMS: 110, timestampUS: 110_345, celsius: 32),
                             .imu(index: 0, sequence: 11, receivedMS: 120, accel: [1,0,9.8], gyro: [0,1,0]),
                             .temperature(index: 1, sequence: 8, receivedMS: 125, timestampUS: 125_111, celsius: 31),
                             .temperature(index: 0, sequence: 2, receivedMS: 1110, timestampUS: 1_110_456, celsius: 32.1)])
            recorder.finish()
        }
        let rows = try read(saved.url)
        XCTAssertTrue(saved.complete)
        XCTAssertEqual(rows.compactMap { $0["type"] as? String }, ["header", "imu", "temperature", "imu", "temperature", "temperature", "end"])
        XCTAssertEqual(rows[2]["timestamp_us"] as? Int, 110_345)
        XCTAssertEqual(rows[2]["temperature_c"] as? Double, 32)
        XCTAssertNil(rows[3]["missed_before"])
        XCTAssertEqual(try TrackerPlayback.read(saved.url).counts, [2,0,0])
    }

    func testRecordsSourceTimestampsGapsAndReconnects() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }

        let saved: TrackerRecording.Saved = try await withCheckedThrowingContinuation { continuation in
            let recorder = TrackerRecording(directory: folder) { continuation.resume(with: $0) }
            recorder.append([imu, imu,
                             .imu(index: 0, sequence: 13, receivedMS: 100, accel: [2, 0, 9.8], gyro: [0, 0, 0]),
                             .fix(sequence: 3, receivedMS: 110, latitude: 45, longitude: -76, speed: 2)])
            recorder.interrupt(.reconnecting)
            recorder.resume()
            recorder.append([.imu(index: 1, sequence: 50, receivedMS: 150, accel: [-2, 0, 9.8], gyro: [0, 0, 0])])
            recorder.finish()
        }

        let rows = try read(saved.url)
        XCTAssertEqual(try TrackerRecording.files(in: folder).map(\.lastPathComponent), [saved.url.lastPathComponent])
        XCTAssertFalse(saved.complete)
        XCTAssertEqual(rows.compactMap { $0["type"] as? String },
                       ["header", "imu", "imu", "gnss", "interruption", "resume", "imu", "end"])
        XCTAssertEqual(rows[1]["utc_ms"] as? Int, 1_000)
        XCTAssertEqual(rows[2]["received_ms"] as? Int, 100)
        XCTAssertEqual(rows[2]["missed_before"] as? Int, 2)
        XCTAssertEqual(rows[3]["lon_deg"] as? Int, -76)
        XCTAssertEqual(rows[6]["source"] as? String, "imu_secondary")
        XCTAssertEqual(rows.last?["complete"] as? Bool, false)
    }

    func testExtendedGNSSBatchRecordsAccuracyVelocityAndCaptureEpoch() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        XCTAssertEqual(TrackerExportFrames.includingGNSSDetails(TrackerExportFrames.timedRequest).last, 0x23)
        var packet = Data([0xa5, 4, 77, 0])
        func append<T: FixedWidthInteger>(_ value: T) {
            var word = value.littleEndian
            withUnsafeBytes(of: &word) { packet.append(contentsOf: $0) }
        }
        append(Int64.min)
        packet.append(3)
        append(UInt32(7))
        append(UInt64(3500))
        append(Double(45).bitPattern)
        append(Double(-76).bitPattern)
        append(Float(2).bitPattern)
        append(UInt32(0xfc7b))
        append(Double(-12.5).bitPattern)
        for value: Float in [1.25, -2.5, 0.75, 1.5, 2.5, 0.125] {
            append(value.bitPattern)
        }
        var parser = TrackerExportFrames()
        var samples: [TrackerMeasurement] = []
        for byte in packet {
            try parser.receive(Data([byte]), snapshot: { _ in XCTFail() }, measurement: { samples.append($0) })
        }
        XCTAssertEqual(samples.count, 1)
        let saved: TrackerRecording.Saved = try await withCheckedThrowingContinuation { continuation in
            let recorder = TrackerRecording(directory: folder) { continuation.resume(with: $0) }
            recorder.append(samples)
            recorder.finish()
        }
        let row = try XCTUnwrap(try read(saved.url).first { $0["type"] as? String == "gnss" })
        XCTAssertEqual(row["timestamp_us"] as? Int, 3_500_123)
        XCTAssertEqual(row["time_source"] as? String, "capture")
        XCTAssertEqual(row["altitude_m"] as? Double, -12.5)
        XCTAssertEqual(row["velocity_ned_mps"] as? [Double], [1.25, -2.5, 0.75])
        XCTAssertEqual(row["horizontal_accuracy_m"] as? Double, 1.5)
        XCTAssertEqual(row["vertical_accuracy_m"] as? Double, 2.5)
        XCTAssertEqual(row["speed_accuracy_mps"] as? Double, 0.125)
        packet[48] = 1 // Reserved metadata bit.
        XCTAssertThrowsError(try parser.receive(packet, snapshot: { _ in }, measurement: { _ in XCTFail() }))
    }

    func testPlaybackReadsRawMotionAndFusedPositionFromSavedArchive() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let position = try JSONDecoder().decode(TrackerTelemetry.Position.self, from: Data(
            #"{"timestamp_us":110000,"lat_deg":45.1,"lon_deg":-76.1,"imu":2,"heading_deg":37}"#.utf8))
        let saved: TrackerRecording.Saved = try await withCheckedThrowingContinuation { continuation in
            let recorder = TrackerRecording(directory: folder) { continuation.resume(with: $0) }
            recorder.append([imu, .fix(sequence: 3, receivedMS: 110, latitude: 45, longitude: -76, speed: 2)])
            recorder.append(position: position)
            recorder.append([.imu(index: 1, sequence: 20, receivedMS: 150, accel: [1, 0, 9.8], gyro: [0, 1, 0])])
            recorder.finish()
        }
        let playback = try TrackerPlayback.read(saved.url)
        XCTAssertEqual(playback.counts, [1, 1, 1])
        XCTAssertTrue(playback.complete)
        XCTAssertEqual(playback.duration, 0.05, accuracy: 0.0001)
        XCTAssertEqual(playback.raw.first?.latitude, 45)
        XCTAssertEqual(playback.fused.first?.latitude, 45.1)
        XCTAssertEqual(playback.fused.first?.headingDegrees, 37)
        XCTAssertTrue(playback.points(playback.fused, at: 0).isEmpty)
        XCTAssertEqual(playback.points(playback.fused, at: 0.02).count, 1)
        XCTAssertEqual(try playback.motion(in: saved.url, at: 0), [imu])
        XCTAssertEqual(try playback.motion(in: saved.url, at: playback.duration).count, 2)
    }

    func testWriterOverrunFinalizesTheAcceptedPrefix() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }

        let saved: TrackerRecording.Saved = try await withCheckedThrowingContinuation { continuation in
            let recorder = TrackerRecording(directory: folder) { continuation.resume(with: $0) }
            recorder.append([imu])
            recorder.append(Array(repeating: imu, count: 1_025))
            recorder.finish()
        }

        let rows = try read(saved.url)
        XCTAssertFalse(saved.complete)
        XCTAssertEqual(rows.count, 3)
        XCTAssertEqual(rows.last?["reason"] as? String, "writer_overrun")
    }

    func testSyslogChunksShareTheArchiveWithoutClaimingCompleteNativeLogs() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let chunk = try JSONDecoder().decode(TrackerSyslog.self, from: Data(
            #"{"v":1,"kind":"syslog","seq":7,"lost":null,"hex":"00ff0ac3"}"#.utf8))
        let saved: TrackerRecording.Saved = try await withCheckedThrowingContinuation { continuation in
            let recorder = TrackerRecording(directory: folder) { continuation.resume(with: $0) }
            recorder.append([imu])
            recorder.append(syslog: chunk)
            recorder.finish()
        }
        let rows = try read(saved.url)
        XCTAssertEqual(rows.compactMap { $0["type"] as? String }, ["header", "imu", "syslog", "end"])
        XCTAssertEqual(rows[2]["chunk_sequence"] as? Int, 7)
        XCTAssertEqual(rows[2]["hex"] as? String, "00ff0ac3")
        XCTAssertEqual(rows[2]["native_loss"] as? String, "unknown")
        // Completeness describes the sensor recording only, never native logs.
        XCTAssertTrue(saved.complete)
    }

    func testFullWriterDropsSyslogWithoutTerminatingSensorRecording() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let queue = DispatchQueue(label: "tracker-test-occupied-writer")
        let release = DispatchSemaphore(value: 0)
        // Occupy the serial owner before setup or sample tasks can execute.
        // Admission stays synchronous, so saturation is deterministic.
        queue.async { release.wait() }
        defer { release.signal() }
        let chunk = try JSONDecoder().decode(TrackerSyslog.self, from: Data(
            #"{"v":1,"kind":"syslog","seq":7,"lost":null,"hex":"00ff0ac3"}"#.utf8))
        let saved: TrackerRecording.Saved = try await withCheckedThrowingContinuation { continuation in
            let recorder = TrackerRecording(directory: folder, queue: queue) {
                continuation.resume(with: $0)
            }
            let samples = (0..<1_024).map { index in
                TrackerMeasurement.imu(index: 0, sequence: UInt32(index), receivedMS: UInt64(index),
                                       accel: [1, 0, 9.8], gyro: [0, 1, 0])
            }
            recorder.append(samples)
            recorder.append(syslog: chunk)
            recorder.finish()
            release.signal()
        }
        let rows = try read(saved.url)
        XCTAssertTrue(saved.complete)
        XCTAssertEqual(rows.count, 1_026)
        XCTAssertEqual(rows.filter { $0["type"] as? String == "imu" }.count, 1_024)
        XCTAssertFalse(rows.contains { $0["type"] as? String == "syslog" })
        XCTAssertEqual(rows.last?["reason"] as? String, "stopped")
    }

    func testStoppingBeforeAnySamplesLeavesNoArchive() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }

        let result: Result<TrackerRecording.Saved, Error> = await withCheckedContinuation { continuation in
            let recorder = TrackerRecording(directory: folder) { continuation.resume(returning: $0) }
            recorder.finish()
        }
        XCTAssertThrowsError(try result.get()) { error in
            XCTAssertEqual(error as? TrackerRecording.WriteError, .noSamples)
        }
        XCTAssertTrue(try TrackerRecording.files(in: folder).isEmpty)
    }

    private func read(_ url: URL) throws -> [[String: Any]] {
        let lines = try String(contentsOf: url, encoding: .utf8).split(separator: "\n")
        return try lines.map {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any])
        }
    }
}
