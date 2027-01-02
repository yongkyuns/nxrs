import Foundation
import XCTest
@testable import NxrsTrackerCore

final class TrackerProductionTests: XCTestCase {
    private func summary(version: Int = 6) throws -> TrackerTelemetry {
        try JSONDecoder().decode(TrackerTelemetry.self, from: Data("""
        {"v":1,"export_version":\(version),"position_version":1,"syslog_version":1,"syslog_protobuf":1,"imu":[{"state":"live"},{"state":"live"}],
        "gnss":{"state":"live","received_ms":1000,"lat_deg":43,"lon_deg":-79,"speed_mps":12}}
        """.utf8))
    }

    func testProductionRequestAndPositionSource() throws {
        let snapshot = try summary()
        XCTAssertNil(TrackerExportFrames.productionRequest(telemetry: try summary(version: 5), relay: false))
        XCTAssertEqual(TrackerExportFrames.productionRequest(telemetry: snapshot, relay: false), Data([0x4e,0x58,0x52,0x53,0xc9]))
        XCTAssertEqual(TrackerExportFrames.productionRequest(telemetry: snapshot, relay: true), Data([0x4e,0x58,0x52,0x53,0xca]))
        XCTAssertEqual(TrackerExportFrames.negotiatedRequest(telemetry: snapshot, relay: false), Data([0x4e,0x58,0x52,0x53,0xc7]))
        let timestamp = Date(timeIntervalSince1970: 1_800_000_000)
        let raw = try XCTUnwrap(TrackerProductionPosition(position: nil, summary: snapshot, observedAt: timestamp))
        XCTAssertEqual(raw.fix.source, 3)
        XCTAssertEqual(raw.fix.latitudeE7, 430_000_000)
        XCTAssertEqual(raw.fix.longitudeE7, -790_000_000)
        let fused = TrackerTelemetry.Position(timestampUS: 1_000_000, latitude: 43.1, longitude: -79.1, imu: 2, headingDegrees: 90)
        let report = try XCTUnwrap(TrackerProductionPosition(position: fused, summary: snapshot, observedAt: timestamp))
        XCTAssertEqual(report.fix.source, 2)
        XCTAssertEqual(report.fix.headingDeg, 90)
        XCTAssertEqual(report.fix.speedMmps, 12000)
        XCTAssertNil(TrackerProductionPosition(position: nil, summary: nil, observedAt: timestamp))
    }

    func testPinnedHTTPSHostnameDoesNotAdmitURLComponents() {
        XCTAssertTrue(TrackerProductionWire.validHostname("tracker-gateway.example.net"))
        for invalid in ["https://gateway.example.net", "gateway.example.net:8443", "gateway.example.net/path", "a@b.example.net", "a..example.net", "-a.example.net", "a.example.net#fragment", "999.99.99.99"] {
            XCTAssertFalse(TrackerProductionWire.validHostname(invalid), invalid)
        }
    }

    func testDeveloperCaptureRetainsProductionRateAndLogBudget() throws {
        var cadence = TrackerProductionCadence()
        let start = ContinuousClock.now
        for tick in 0..<30 {
            XCTAssertEqual(cadence.position(at: start + .milliseconds(tick * 100)), tick % 10 == 0)
        }
        let chunks = try (0..<4).map { try TrackerSyslog(sequence: UInt64($0), bytes: Data(repeating: 65, count: 48)) }
        XCTAssertEqual(cadence.logs(chunks, at: start).map(\.sequence), [0, 1])
        XCTAssertTrue(cadence.logs(chunks, at: start + .milliseconds(999)).isEmpty)
        XCTAssertEqual(cadence.logs(chunks, at: start + .seconds(1)).map(\.sequence), [0, 1])
        XCTAssertEqual(chunks.count, 4) // Local recording still receives every chunk.
    }

    func testOutboxCompressesRetainsAndResumesOnlyAfterExactReceipt() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let timestamp = Date(timeIntervalSince1970: 1_800_000_000)
        var records: [TrackerProductionRecord] = []
        let positions = try (0..<10).map { index in
            try XCTUnwrap(TrackerProductionPosition(position: nil, summary: try summary(), observedAt: timestamp.addingTimeInterval(Double(index))))
        }
        records.append(try .positions(positions))
        for sequence in 0..<5 {
            records.append(try .syslog(TrackerSyslog(sequence: UInt64(sequence), bytes: Data(repeating: 65, count: 96))))
        }
        let expected = try TrackerProductionWire.batch(records, first: 0)
        var outbox = try TrackerProductionOutbox(directory: directory, byteLimit: 8192, fileLimit: 2)
        try outbox.append(records)
        let first = try XCTUnwrap(outbox.oldest)
        XCTAssertTrue(first.deflated)
        let compressed = try Data(contentsOf: first.url)
        XCTAssertLessThan(compressed.count, expected.count)
        XCTAssertEqual(try (compressed as NSData).decompressed(using: .zlib) as Data, expected)
        // A second file is retained while the first is in flight.
        try outbox.append(records)
        XCTAssertThrowsError(try outbox.append(records))
        let journal = outbox.journal
        outbox = try TrackerProductionOutbox(directory: directory, byteLimit: 8192, fileLimit: 2)
        XCTAssertEqual(outbox.journal, journal)
        XCTAssertEqual(outbox.oldest, first)
        XCTAssertThrowsError(try outbox.acknowledge(first, receipt: TrackerProductionWire.receipt(first.last + 1)))
        XCTAssertEqual(outbox.count, 2)
        try outbox.acknowledge(first, receipt: TrackerProductionWire.receipt(first.last))
        let second = try XCTUnwrap(outbox.oldest)
        XCTAssertEqual(second.last, first.last * 2 + 1)
        try outbox.acknowledge(second, receipt: TrackerProductionWire.receipt(second.last))
        outbox = try TrackerProductionOutbox(directory: directory, byteLimit: 8192, fileLimit: 2)
        try outbox.append(records)
        XCTAssertEqual(outbox.oldest?.last, second.last + UInt64(records.count))

        // Optional cross-language integration input; only synthetic data.
        if let path = ProcessInfo.processInfo.environment["NXRS_PRODUCTION_TEST_BATCH"] {
            try compressed.write(to: URL(fileURLWithPath: path), options: .atomic)
        }
    }
}
