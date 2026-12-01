import Foundation
import XCTest
@testable import NxrsTrackerCore

final class TrackerRecordingTests: XCTestCase {
    private let imu = TrackerMeasurement.imu(index: 0, sequence: 10, receivedMS: 100,
                                              accel: [1, 0, 9.8], gyro: [0, 1, 0], utcMS: 1_000)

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
