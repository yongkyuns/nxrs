import CoreGraphics
import ImageIO
import Foundation
import XCTest
@testable import NxrsTrackerCore

final class TrackerTelemetryTests: XCTestCase {
    func testTemperatureRecordRetainsIndependentSequenceAndCaptureMicroseconds() throws {
        let advertisement = Data((#"{"v":1,"temperature_version":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"stale"}}"# + "\n").utf8)
        // Identical timed payload layout to Rust's temperature capture test.
        var frame = Data([0xa5, 3, 29, 0])
        func append<T: FixedWidthInteger>(_ word: T) {
            var value = word.littleEndian
            withUnsafeBytes(of: &value) { frame.append(contentsOf: $0) }
        }
        append(Int64(10000))
        frame.append(4)
        append(UInt32(7))
        append(UInt64(1234))
        append(Float(32).bitPattern)
        append(UInt32(567))
        var parser = TrackerExportFrames()
        var samples: [TrackerMeasurement] = []
        try parser.receive(advertisement, snapshot: { XCTAssertEqual($0.temperatureVersion, 1) }, measurement: { _ in XCTFail() })
        for byte in frame {
            try parser.receive(Data([byte]), snapshot: { _ in XCTFail() }, measurement: { samples.append($0) })
        }
        XCTAssertEqual(samples, [.temperature(index: 0, sequence: 7, receivedMS: 1234, timestampUS: 1_234_567, celsius: 32, utcMS: 11_234)])
        XCTAssertEqual(TrackerExportFrames.includingTemperature(TrackerExportFrames.relayRequest).last, 0x14)
        var unavailable = frame
        unavailable[12] = 5
        unavailable.replaceSubrange(25..<29, with: [0, 0, 0xc0, 0x7f])
        try parser.receive(unavailable, snapshot: { _ in XCTFail() }, measurement: { samples.append($0) })
        XCTAssertEqual(samples.last, .temperature(index: 1, sequence: 7, receivedMS: 1234,
            timestampUS: 1_234_567, celsius: nil, utcMS: 11_234))
        var legacy = TrackerExportFrames()
        XCTAssertThrowsError(try legacy.receive(frame, snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() }))

        // The same temperature record can accompany a full receiver fix in v4.
        XCTAssertEqual(TrackerExportFrames.includingGNSSDetails(
            TrackerExportFrames.includingTemperature(TrackerExportFrames.relayRequest)).last, 0x34)
        var combined = Data([0xa5, 4, 98, 0]) + frame.dropFirst(4)
        func combinedWord<T: FixedWidthInteger>(_ word: T) {
            var value = word.littleEndian
            withUnsafeBytes(of: &value) { combined.append(contentsOf: $0) }
        }
        combined.append(3)
        combinedWord(UInt32(2))
        combinedWord(UInt64(1000))
        combinedWord(Double(45).bitPattern)
        combinedWord(Double(-76).bitPattern)
        combinedWord(Float(2).bitPattern)
        combinedWord(UInt32(123 | (1 << 10)))
        combined.append(Data(repeating: 0, count: 32))
        samples.removeAll()
        try parser.receive(combined, snapshot: { _ in XCTFail() }, measurement: { samples.append($0) })
        XCTAssertEqual(samples.count, 2)
        XCTAssertEqual(samples[0], .temperature(index: 0, sequence: 7, receivedMS: 1234,
            timestampUS: 1_234_567, celsius: 32, utcMS: 11_234))
        guard case let .fix(sequence, time, latitude, longitude, speed, utc, details) = samples[1] else {
            return XCTFail("Expected full GNSS fix")
        }
        XCTAssertEqual(sequence, 2)
        XCTAssertEqual(time, 1000)
        XCTAssertEqual(latitude, 45)
        XCTAssertEqual(longitude, -76)
        XCTAssertEqual(speed, 2)
        XCTAssertEqual(utc, 11_000)
        XCTAssertEqual(details?.timestampUS, 1_000_123)
        XCTAssertEqual(details?.isCaptureTime, true)

    }

    func testPositionFrameNegotiatesAndSurvivesArbitraryReadSplits() throws {
        let dashboard = Data((#"{"v":1,"position_version":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"stale"}}"# + "\n").utf8)
        var frame = Data([0xa7, 1, 2])
        func append<T: FixedWidthInteger>(_ word: T) {
            var value = word.littleEndian
            withUnsafeBytes(of: &value) { frame.append(contentsOf: $0) }
        }
        append(UInt64(123_456_789))
        append(Double(45.25).bitPattern)
        append(Double(-76.5).bitPattern)
        append(UInt16(270))
        let unavailable = Data([0xa7, 1, 0] + Array(repeating: 0, count: 26))
        var parser = TrackerExportFrames()
        var version: Int?
        var positions: [TrackerTelemetry.Position?] = []
        for byte in dashboard + frame + unavailable {
            try parser.receive(Data([byte]), snapshot: { version = $0.positionVersion }, measurement: { _ in XCTFail("Unexpected sensor sample") }, position: { positions.append($0) })
        }
        XCTAssertEqual(version, 1)
        XCTAssertEqual(TrackerExportFrames.includingPositions(TrackerExportFrames.includingSyslog(TrackerExportFrames.timedRequest)).last, 0xc3)
        XCTAssertEqual(positions.count, 2)
        XCTAssertEqual(positions[0]?.timestampUS, 123_456_789)
        XCTAssertEqual(positions[0]?.latitude, 45.25)
        XCTAssertEqual(positions[0]?.longitude, -76.5)
        XCTAssertEqual(positions[0]?.headingDegrees, 270)
        XCTAssertEqual(positions[0]?.imu, 2)
        XCTAssertNil(positions[1])
        frame[1] = 9
        XCTAssertThrowsError(try parser.receive(frame, snapshot: { _ in }, measurement: { _ in }))
    }
    func testFusedPositionIsIndependentAndPhoneCollectorUsesExistingSummary() throws {
        let line = #"{"v":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"stale"},"position":{"timestamp_us":123000,"lat_deg":45,"lon_deg":-76,"imu":2,"heading_deg":275}}"# + "\n"
        var frames = TrackerExportFrames()
        var reading: TrackerTelemetry?
        try frames.receive(Data(line.utf8), snapshot: { reading = $0 }, measurement: { _ in })
        let snapshot = try XCTUnwrap(reading)
        XCTAssertEqual(snapshot.position?.latitude, 45)
        XCTAssertEqual(snapshot.position?.imu, 2)
        XCTAssertEqual(snapshot.position?.headingDegrees, 275)
        XCTAssertEqual(snapshot.gnss.state, .stale)
        let bytes = try snapshot.collectorSummary()
        XCTAssertEqual(bytes.last, 10)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        XCTAssertEqual(json["kind"] as? String, "summary")
        XCTAssertEqual(json["imu"] as? [String], ["waiting", "waiting"])
        XCTAssertTrue(json["imu1_received_ms"] is NSNull)
        XCTAssertEqual((json["gnss"] as? [String: String])?["state"], "stale")
        XCTAssertThrowsError(try frames.receive(Data(line.replacingOccurrences(of: "45", with: "95").utf8),
                                                snapshot: { _ in }, measurement: { _ in }))
    }

    func testSplitFramesPreserveIndependentSensorsAndRejectUnknownVersions() throws {
        let waiting = #"{"v":1,"imu":[{"state":"waiting"},{"state":"fault"}],"gnss":{"state":"stale"}}"#
        let live = #"{"v":1,"imu":[{"state":"live","seq":4,"accel_mps2":[0,1,9.8],"gyro_rps":[0,0,0]},{"state":"waiting"}],"gnss":{"state":"live","lat_deg":45,"lon_deg":-80,"speed_mps":1}}"#
        var reader = TrackerFrames()
        var output = [TrackerTelemetry]()
        for byte in (waiting + "\n" + live + "\n").utf8 {
            try reader.receive(Data([byte])) { output.append($0) }
        }
        XCTAssertEqual(output.count, 2)
        XCTAssertEqual(output[0].imu[1].state, .fault)
        XCTAssertEqual(output[0].gnss.latitude, nil)
        XCTAssertEqual(output[1].imu[0].sequence, 4)
        XCTAssertEqual(output[1].gnss.longitude, -80)
        XCTAssertThrowsError(try reader.receive(Data((waiting.replacingOccurrences(of: "\"v\":1", with: "\"v\":2") + "\n").utf8)) { _ in })
        XCTAssertThrowsError(try reader.receive(Data(repeating: 0x31, count: 768)) { _ in })
    }
    func testRelayFrameSplitsAndInterleavesWithOlderTelemetry() throws {
        let open = Data([0xa6, 1, 0, 0, 0, 7, 0, 6, 192, 0, 2, 2, 0x20, 0xfc])
        let json = Data(("{\"v\":1,\"relay\":1,\"imu\":[{\"state\":\"waiting\"},{\"state\":\"waiting\"}],"
                         + "\"gnss\":{\"state\":\"waiting\"}}\n").utf8)
        let payload = Data([0xa6, 0x7b, 0xa5])
        let response = TrackerRelayFrame(kind: .data, id: 7, data: payload)
        let encoded = try XCTUnwrap(response.encode())
        XCTAssertEqual(encoded, Data([0xa6, 2, 0, 0, 0, 7, 0, 3, 0xa6, 0x7b, 0xa5]))
        var reader = TrackerExportFrames()
        var frames: [TrackerRelayFrame] = []
        var relayVersion: Int?
        for byte in open + json + encoded {
            try reader.receive(Data([byte]), snapshot: { relayVersion = $0.relay },
                               measurement: { _ in XCTFail("Unexpected measurement") },
                               relay: { frames.append($0) })
        }
        XCTAssertEqual(relayVersion, 1)
        XCTAssertEqual(frames, [.init(kind: .open, id: 7, data: Data(open.suffix(6))), response])
        XCTAssertThrowsError(try reader.receive(Data([0xa6, 2, 0, 0, 0, 7, 2, 1]),
                                                 snapshot: { _ in }, measurement: { _ in }))
    }

    func testMapRequestAndNorthUpRaster() throws {
        let tile = try JSONDecoder().decode(TrackerTile.self, from: Data("[15,10,20]".utf8))
        XCTAssertThrowsError(try JSONDecoder().decode(TrackerTile.self, from: Data("[15,32768,20]".utf8)))
        XCTAssertEqual(tile.reply(pixels: nil), Data([78, 88, 77, 53, 15, 0, 0, 0, 10, 0, 0, 0, 20, 1]))
        let detail = try JSONDecoder().decode(TrackerTile.self, from: Data("[18,196606,262143]".utf8))
        XCTAssertEqual(detail.reply(pixels: nil), Data([78, 88, 77, 53, 18, 0, 2, 255, 254, 0, 3, 255, 255, 1]))
        XCTAssertThrowsError(try JSONDecoder().decode(TrackerTile.self, from: Data("[18,262144,20]".utf8)))
        XCTAssertThrowsError(try JSONDecoder().decode(TrackerTile.self, from: Data("[19,10,20]".utf8)))
        let source = Data(Array(repeating: [UInt8(236), 167, 123, 255], count: 256 * 128).flatMap { $0 }
                        + Array(repeating: [UInt8(170), 211, 223, 255], count: 256 * 128).flatMap { $0 })
        let image = try XCTUnwrap(CGImage(width: 256, height: 256, bitsPerComponent: 8, bitsPerPixel: 32,
                                          bytesPerRow: 1024, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                          bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                                          provider: CGDataProvider(data: source as CFData)!, decode: nil,
                                          shouldInterpolate: false, intent: .defaultIntent))
        let encoded = NSMutableData()
        let png = try XCTUnwrap(CGImageDestinationCreateWithData(encoded, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(png, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(png))
        let pixels = try XCTUnwrap(TrackerTile.raster(encoded as Data))
        XCTAssertEqual(pixels.count, 14482)
        XCTAssertEqual(pixels[32], 0xdd)
        XCTAssertEqual(pixels.last, 0x88)
        let packet = tile.reply(pixels: pixels)
        XCTAssertLessThan(packet.count, 2500)
        XCTAssertEqual(packet[14..<46], pixels.prefix(32))
        let scanlines = packet[46..<216]
        var offset = 216
        for (row, length) in scanlines.enumerated() {
            let bytes = packet[offset..<(offset + Int(length))]
            let original = pixels[(32 + row * 85)..<(32 + (row + 1) * 85)]
            let decoded = bytes.flatMap { Array(repeating: $0 & 15, count: Int($0 >> 4) + 1) }
            XCTAssertEqual(decoded, original.flatMap { [$0 >> 4, $0 & 15] })
            offset += Int(length)
        }
        XCTAssertEqual(packet.count, offset)
    }
}

extension TrackerTelemetryTests {
    func testProtobufSyslogNegotiationAndMixedStream() throws {
        let dashboard = #"{"v":1,"export_version":5,"syslog_version":1,"syslog_protobuf":1,"temperature_version":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"waiting"}}"# + "\n"
        let telemetry = try JSONDecoder().decode(TrackerTelemetry.self, from: Data(dashboard.utf8))
        XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: telemetry, relay: false).last, 0x97)
        XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: telemetry, relay: true).last, 0x98)
        let legacy = try JSONDecoder().decode(TrackerTelemetry.self, from: Data(dashboard.replacingOccurrences(of: "\"syslog_protobuf\":1,", with: "").utf8))
        XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: legacy, relay: false).last, 0x95)
        let binary = Data([0xa8, 1, 8, 0, 8, 0, 18, 4, 0, 0xff, 10, 0xc3])
        let json = Data((#"{"v":1,"kind":"syslog","seq":1,"lost":null,"hex":"00ff0ac3"}"# + "\n").utf8)
        var parser = TrackerExportFrames()
        var chunks: [TrackerSyslog] = []
        var snapshots = 0
        for byte in binary + Data(dashboard.utf8) + json {
            try parser.receive(Data([byte]), snapshot: { _ in snapshots += 1 }, measurement: { _ in XCTFail("log became a sensor sample") }, syslog: { chunks.append($0) })
        }
        XCTAssertEqual(snapshots, 1)
        XCTAssertEqual(chunks.map(\.sequence), [0, 1])
        XCTAssertEqual(chunks.map(\.hex), ["00ff0ac3", "00ff0ac3"])
        for malformed in [Data([0xa8, 2, 8, 0]), Data([0xa8, 1, 110, 0]), Data([0xa8, 1, 5, 0, 18, 3, 0, 1, 2]), Data([0xa8, 1, 7, 0, 8, 0, 18, 1, 0, 24, 0])] {
            var rejected = TrackerExportFrames()
            XCTAssertThrowsError(try rejected.receive(malformed, snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() }, syslog: { _ in XCTFail() }))
        }
    }

    func testNegotiatedSyslogChunksPreserveArbitraryBytesWithoutBecomingSensorUpdates() throws {
        XCTAssertEqual(TrackerExportFrames.includingSyslog(TrackerExportFrames.timedRequest),
                       Data([0x4e, 0x58, 0x52, 0x53, 0x83]))
        XCTAssertEqual(TrackerExportFrames.timedRequest, Data([0x4e, 0x58, 0x52, 0x53, 3]))
        let line = #"{"v":1,"kind":"syslog","seq":18446744073709551615,"lost":null,"hex":"00ff0ac3"}"# + "\n"
        let dashboard = #"{"v":1,"syslog_version":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"waiting"}}"# + "\n"
        var parser = TrackerExportFrames()
        var chunks: [TrackerSyslog] = []
        var snapshots = 0
        for byte in (line + dashboard + line).utf8 {
            try parser.receive(Data([byte]), snapshot: { record in
                XCTAssertEqual(record.syslogVersion, 1)
                snapshots += 1
            }, measurement: { _ in XCTFail("a syslog chunk is not a sample") },
                               syslog: { chunks.append($0) })
        }
        XCTAssertEqual(snapshots, 1)
        XCTAssertEqual(chunks.count, 2)
        XCTAssertEqual(chunks[0].sequence, .max)
        XCTAssertEqual(chunks[0].bytes, Data([0, 255, 10, 195]))
        for invalid in [line.replacingOccurrences(of: "null", with: "0"),
                        line.replacingOccurrences(of: "00ff0ac3", with: "f"),
                        line.replacingOccurrences(of: "00ff0ac3", with: "FF"),
                        line.replacingOccurrences(of: "00ff0ac3", with: String(repeating: "00", count: 97))] {
            var rejected = TrackerExportFrames()
            XCTAssertThrowsError(try rejected.receive(Data(invalid.utf8),
                                                       snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() }))
        }
    }

    func testTimedBatchDecodesCountsAndBothClocks() throws {
        let scale = [Float(0.125).bitPattern, Float(0.25).bitPattern]
        let advertisement = """
        {"v":1,"imu_scale_bits":[[\(scale[0]),\(scale[1])],null],"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"waiting"}}
        """
        let first = UInt64(UInt32.max)
        let utc: Int64 = 1_767_225_600_000
        var payload = Data()
        func append<T: FixedWidthInteger>(_ value: T) {
            var word = value.littleEndian
            withUnsafeBytes(of: &word) { payload.append(contentsOf: $0) }
        }
        append(utc - Int64(first + 3))
        payload.append(0x61)
        append(UInt32(1))
        append(first)
        let counts: [Int16] = [.min, 0, .max, -1, 4, .max]
        counts.forEach(append)
        payload.append(3)
        append(UInt32(4))
        append(first + 3)
        append(Double(45).bitPattern)
        append(Double(-75).bitPattern)
        append(Float(2).bitPattern)
        payload.append(contentsOf: [0xc1, 9])
        counts.forEach(append)
        var parser = TrackerExportFrames()
        try parser.receive(Data((advertisement + "\n").utf8), snapshot: { _ in }, measurement: { _ in XCTFail() })
        let frame = Data([0xa5, 3, UInt8(payload.count), 0]) + payload
        var actual: [TrackerMeasurement] = []
        try parser.receive(frame.prefix(21), snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() })
        try parser.receive(Data(frame.dropFirst(21)), snapshot: { _ in XCTFail() }, measurement: { actual.append($0) })
        let accel: [Float] = [-4096, 0, 4095.875]
        let gyro: [Float] = [-0.25, 1, 8191.75]
        XCTAssertEqual(actual, [
            .imu(index: 0, sequence: 1, receivedMS: first, accel: accel, gyro: gyro),
            .fix(sequence: 4, receivedMS: first + 3, latitude: 45, longitude: -75, speed: 2, utcMS: utc),
            .imu(index: 0, sequence: 2, receivedMS: first + 9, accel: accel, gyro: gyro, utcMS: utc + 6)
        ])
    }

    func testCompactBatchRestoresSequencesAndTimestampsAcrossWrap() throws {
        let payload = [UInt8](repeating: 0, count: 24)
        let first: [UInt8] = [1, 255, 255, 255, 255, 250, 255, 255, 255]
        var parser = TrackerExportFrames()
        var samples: [TrackerMeasurement] = []
        try parser.receive(Data([0xa5, 2, 59, 0] + first + payload),
                           snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() })
        try parser.receive(Data([0x81, 11] + payload),
                           snapshot: { _ in XCTFail() }, measurement: { samples.append($0) })
        XCTAssertEqual(samples, [
            .imu(index: 0, sequence: .max, receivedMS: UInt64(UInt32.max) - 5, accel: [0, 0, 0], gyro: [0, 0, 0]),
            .imu(index: 0, sequence: 0, receivedMS: 5, accel: [0, 0, 0], gyro: [0, 0, 0])
        ])
        let orphan = Data([0xa5, 2, 52, 0] + [0x81, 1] + payload + [0x81, 1] + payload)
        XCTAssertThrowsError(try parser.receive(orphan, snapshot: { _ in XCTFail() },
                                                measurement: { _ in XCTFail() }))
    }

    func testCompactOverflowReportsFirstMissingSourceAndSequence() throws {
        var parser = TrackerExportFrames()
        try parser.receive(Data([0xa5, 2, 5, 0, 2]), snapshot: { _ in XCTFail() },
                           measurement: { _ in XCTFail() })
        XCTAssertThrowsError(try parser.receive(Data([0x20, 0x03, 0, 0]),
                                                snapshot: { _ in XCTFail() },
                                                measurement: { _ in XCTFail() })) { error in
            guard case TrackerFrames.FrameError.captureOverflowAt(source: 2, sequence: 800) = error else {
                return XCTFail("Expected the first missing module IMU sample")
            }
        }
    }

    func testExportDecodesSplitBatchAndPreservesDashboardFraming() throws {
        var binary = Data([0xa5, 1, 62, 0])
        func append<T: FixedWidthInteger>(_ value: T) {
            var word = value.littleEndian
            withUnsafeBytes(of: &word) { binary.append(contentsOf: $0) }
        }
        binary.append(2)
        append(UInt32(10))
        append(UInt32(100))
        for value: Float in [1, 2, 3, -1, -2, -3] { append(value.bitPattern) }
        binary.append(3)
        append(UInt32(7))
        append(UInt32(500))
        append(Double(45.25).bitPattern)
        append(Double(-75.125).bitPattern)
        append(Float(2.5).bitPattern)
        let snapshot = Data("""
        {"v":1,"imu":[{"state":"waiting"},{"state":"waiting"}],"gnss":{"state":"waiting"},"tile":[18,130983,87169]}
        """.utf8) + Data([10])

        var parser = TrackerExportFrames()
        var samples: [TrackerMeasurement] = []
        var snapshots = 0
        try parser.receive(binary.prefix(16), snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() })
        try parser.receive(Data(binary.dropFirst(16)) + snapshot, snapshot: { record in
            snapshots += 1
            XCTAssertEqual(record.tile?.reply(pixels: nil), Data([78, 88, 77, 53, 18, 0, 1, 255, 167, 0, 1, 84, 129, 1]))
        },
                           measurement: { samples.append($0) })
        XCTAssertEqual(snapshots, 1)
        XCTAssertEqual(samples, [
            .imu(index: 1, sequence: 10, receivedMS: 100, accel: [1, 2, 3], gyro: [-1, -2, -3]),
            .fix(sequence: 7, receivedMS: 500, latitude: 45.25, longitude: -75.125, speed: 2.5)
        ])
    }

    func testExportRejectsOversizedAndMalformedBatch() throws {
        for bytes in [Data([0xa5, 1, 255, 255]), Data([0xa5, 1, 29, 0] + [UInt8](repeating: 0, count: 29))] {
            var parser = TrackerExportFrames()
            XCTAssertThrowsError(try parser.receive(bytes, snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() }))
        }
    }

    func testExportDetectsTrackerBufferOverflow() throws {
        var parser = TrackerExportFrames()
        try parser.receive(Data([0xa5, 1, 0]), snapshot: { _ in XCTFail() }, measurement: { _ in XCTFail() })
        XCTAssertThrowsError(try parser.receive(Data([0]), snapshot: { _ in XCTFail() },
                                                measurement: { _ in XCTFail() })) { error in
            guard case TrackerFrames.FrameError.captureOverflow = error else {
                return XCTFail("Expected an explicit capture overflow")
            }
        }
    }
}
