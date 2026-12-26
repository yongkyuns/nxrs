import Foundation
import XCTest
@testable import NxrsTrackerCore

final class TrackerProtobufTests: XCTestCase {
    private func fixture() throws -> (Data, [String: Any]) {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { root.deleteLastPathComponent() }
        let path = root.appendingPathComponent("service/navigation-telemetry/proto/sensor-batch-fixture.json")
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? [String: Any])
        let summary = try JSONSerialization.data(withJSONObject: XCTUnwrap(value["summary"])) + Data([10])
        return (summary, value)
    }

    private func bytes(_ fixture: [String: Any], _ name: String) throws -> Data {
        let hex = Array(try XCTUnwrap(fixture[name] as? String))
        return try Data(stride(from: 0, to: hex.count, by: 2).map {
            try XCTUnwrap(UInt8(String(hex[$0...($0 + 1)]), radix: 16))
        })
    }

    func testProtobufTemperatureOptInAndMixedBatch() throws {
        let (_, fixture) = try fixture()
        var summary = try XCTUnwrap(fixture["summary"] as? [String: Any])
        let frame = try bytes(fixture, "temperature_batch")
        let legacy = try JSONSerialization.data(withJSONObject: summary) + Data([10])
        var old = TrackerExportFrames()
        XCTAssertThrowsError(try old.receive(legacy + frame, snapshot: { _ in }, measurement: { _ in XCTFail() }))
        summary["temperature_version"] = 1
        let advertisement = try JSONSerialization.data(withJSONObject: summary) + Data([10])
        var parser = TrackerExportFrames()
        var samples: [TrackerMeasurement] = []
        try parser.receive(advertisement + frame, snapshot: { telemetry in
            XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: telemetry, relay: false).last, 0xd5)
            XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: telemetry, relay: true).last, 0xd6)
        }, measurement: { samples.append($0) })
        XCTAssertEqual(samples.count, 4)
        XCTAssertEqual(Array(samples.suffix(2)), [
            .temperature(index: 0, sequence: 7, receivedMS: 1234, timestampUS: 1_234_567, celsius: 32, utcMS: 1_767_225_601_234),
            .temperature(index: 1, sequence: 8, receivedMS: 2234, timestampUS: 2_234_999, celsius: nil, utcMS: 1_767_225_602_234)
        ])
    }

    func testProtobufNegotiationAndSharedSchemaFixture() throws {
        let (summary, fixture) = try fixture()
        var frames = TrackerExportFrames()
        var measurements: [TrackerMeasurement] = []
        let stream = summary + (try bytes(fixture, "batch"))
        for offset in stride(from: 0, to: stream.count, by: 7) {
            try frames.receive(Data(stream[offset..<min(offset + 7, stream.count)]), snapshot: { telemetry in
                XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: telemetry, relay: false).last, 0xc5)
                XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: telemetry, relay: true).last, 0xc6)
            }, measurement: { measurements.append($0) })
        }
        XCTAssertEqual(measurements, [
            .imu(index: 0, sequence: 0xfffffffe, receivedMS: 1000, accel: [0.5, -1, 1.5], gyro: [-1, 1.25, -1.5]),
            .imu(index: 0, sequence: 0, receivedMS: 1010, accel: [1.25, -2.5, 3.75], gyro: [4, -5, 6], utcMS: 1700000001010),
            .imu(index: 1, sequence: 20, receivedMS: 1012, accel: [0, 1, 2], gyro: [3, 4, 5], utcMS: 1700000001012),
            .fix(sequence: 40, receivedMS: 1015, latitude: 45.25, longitude: -76.5, speed: 12.5, utcMS: 1700000001015,
                 details: TrackerGNSSDetails(timestampUS: 1015123, isCaptureTime: true, altitudeM: 17.5,
                                             velocityNEDMPS: [1, 2, 3], horizontalAccuracyM: 0.5,
                                             verticalAccuracyM: nil, speedAccuracyMPS: 0.25))
        ])
        for field in ["bad", "overflow"] {
            var rejected = TrackerExportFrames()
            XCTAssertThrowsError(try rejected.receive(summary + bytes(fixture, field), snapshot: { _ in }, measurement: { _ in
                XCTFail("Invalid batch emitted a measurement")
            })) { error in
                if field == "overflow" {
                    guard case TrackerFrames.FrameError.captureOverflowAt(source: 2, sequence: 200) = error else {
                        return XCTFail("Unexpected overflow error: \(error)")
                    }
                }
            }
        }
        let legacy = try XCTUnwrap(JSONSerialization.jsonObject(with: summary) as? [String: Any])
        for (version, expected): (Int, UInt8) in [(4, 0xe3), (3, 0xc3), (2, 0xc2)] {
            var value = legacy
            value["export_version"] = version
            if version < 3 { value.removeValue(forKey: "imu_scale_bits") }
            var parser = TrackerExportFrames()
            let data = try JSONSerialization.data(withJSONObject: value) + Data([10])
            try parser.receive(data, snapshot: {
                XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: $0, relay: false).last, expected)
            }, measurement: { _ in })
        }
    }
}
