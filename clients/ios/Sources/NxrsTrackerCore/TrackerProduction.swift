import Foundation
import SwiftProtobuf

/// Production observations use the navigation-owned bounded Protobuf schema.
public struct TrackerProductionPosition: Sendable {
    let fix: Nxrs_Telemetry_V1_PositionFix
    public var source: UInt32 { fix.source }
    public var deviceTimeUS: UInt64? { fix.hasDeviceTimeUs ? fix.deviceTimeUs : nil }

    public init?(position: TrackerTelemetry.Position?, summary: TrackerTelemetry?,
                 observedAt: Date) {
        let ms = observedAt.timeIntervalSince1970 * 1_000
        guard ms.isFinite, ms > 0, ms < Double(UInt64.max) else { return nil }
        var fix = Nxrs_Telemetry_V1_PositionFix()
        fix.observedUnixMs = UInt64(ms)
        let gnss = summary?.gnss
        if let position, position.valid {
            fix.latitudeE7 = Int32((position.latitude * 1e7).rounded())
            fix.longitudeE7 = Int32((position.longitude * 1e7).rounded())
            fix.source = UInt32(position.imu)
            fix.deviceTimeUs = position.timestampUS
            if let heading = position.headingDegrees { fix.headingDeg = UInt32(heading) }
        } else if let gnss, gnss.state == .live,
                  let latitude = gnss.latitude, let longitude = gnss.longitude,
                  (-90...90).contains(latitude), (-180...180).contains(longitude) {
            fix.latitudeE7 = Int32((latitude * 1e7).rounded())
            fix.longitudeE7 = Int32((longitude * 1e7).rounded())
            fix.source = 3
            if let ms = gnss.receivedMS, ms <= UInt64.max / 1000 {
                fix.deviceTimeUs = ms * 1000
            }
        } else {
            return nil
        }
        if let gnss, gnss.state == .live, let speed = gnss.speed, (0...200).contains(speed) {
            fix.speedMmps = UInt32((speed * 1000).rounded())
        }
        self.fix = fix
    }
}

/// Bound the production uplink while an explicit developer session delivers
/// faster position and diagnostic frames. Full-rate local recording is separate.
public struct TrackerProductionCadence {
    private var nextPosition: ContinuousClock.Instant?
    private var logWindowEnd: ContinuousClock.Instant?
    private var logBytes = 0

    public init() {}

    public mutating func position(at now: ContinuousClock.Instant) -> Bool {
        guard nextPosition.map({ now >= $0 }) ?? true else { return false }
        nextPosition = now + .seconds(1)
        return true
    }

    public mutating func logs(_ chunks: [TrackerSyslog], at now: ContinuousClock.Instant) -> [TrackerSyslog] {
        if logWindowEnd.map({ now >= $0 }) ?? true {
            logWindowEnd = now + .seconds(1)
            logBytes = 0
        }
        return chunks.filter { chunk in
            guard chunk.bytes.count <= 96 - logBytes else { return false }
            logBytes += chunk.bytes.count
            return true
        }
    }
}

public struct TrackerProductionRecord: Sendable {
    fileprivate let schema: String
    fileprivate let payload: Data

    public static func positions(_ positions: [TrackerProductionPosition]) throws -> Self {
        guard (1...16).contains(positions.count) else { throw TrackerProductionError.invalid }
        var batch = Nxrs_Telemetry_V1_PositionBatch()
        batch.fixes = positions.map(\.fix)
        return .init(schema: "nxrs.telemetry.v1.PositionBatch", payload: try batch.serializedData())
    }

    public static func syslog(_ log: TrackerSyslog) throws -> Self {
        var chunk = Nxrs_Logging_V1_LogChunk()
        chunk.sequence = log.sequence
        chunk.data = log.bytes
        return .init(schema: "nxrs.logging.v1.LogChunk", payload: try chunk.serializedData())
    }

    public var framedBytes: Int { 16 + schema.utf8.count + payload.count }
}

public enum TrackerProductionError: Error { case invalid, full }

public enum TrackerProductionWire {
    public static let batchBytes = 4096
    public static let headerBytes = 16

    /// Accept a fully qualified ASCII DNS name for pinned HTTPS endpoints.
    /// The app also accepts IPv4 literals through Network's IPv4Address.
    public static func validHostname(_ host: String) -> Bool {
        guard host.utf8.count <= 253 else { return false }
        let labels = host.split(separator: ".", omittingEmptySubsequences: false)
        guard labels.count >= 2 else { return false }
        return labels.allSatisfy { label in
            (1...63).contains(label.utf8.count) && label.first != "-" && label.last != "-"
                && label.utf8.allSatisfy { (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 45 }
        } && labels.last?.utf8.contains(where: { (65...90).contains($0) || (97...122).contains($0) }) == true
    }

    private static func append<T: FixedWidthInteger>(_ value: T, to data: inout Data) {
        var little = value.littleEndian
        withUnsafeBytes(of: &little) { data.append(contentsOf: $0) }
    }

    public static func batch(_ records: [TrackerProductionRecord], first: UInt64) throws -> Data {
        guard !records.isEmpty, UInt64(records.count) <= UInt64.max - first else {
            throw TrackerProductionError.invalid
        }
        let count = records.reduce(0) { $0 + $1.framedBytes }
        guard count <= batchBytes - headerBytes else { throw TrackerProductionError.full }
        var data = Data("NXP1".utf8)
        append(UInt32(count), to: &data)
        append(first + UInt64(records.count) - 1, to: &data)
        for (index, record) in records.enumerated() {
            data.append(contentsOf: "NXL1".utf8)
            data.append(1)
            data.append(UInt8(record.schema.utf8.count))
            append(UInt16(record.payload.count), to: &data)
            append(first + UInt64(index), to: &data)
            data.append(contentsOf: record.schema.utf8)
            data.append(record.payload)
        }
        return data
    }

    public static func receipt(_ sequence: UInt64) -> Data {
        var data = Data("NXA1".utf8)
        append(sequence, to: &data)
        return data
    }
}

/// Exclusive, bounded file outbox for one configured tracker and collector.
/// Atomically publish batch files before offering them to a network task.
/// Sequence and journal persist across app restarts; receipts release files.
public final class TrackerProductionOutbox {
    public struct Batch: Equatable, Sendable {
        public let url: URL
        public let last: UInt64
        public let deflated: Bool
    }
    public let journal: String
    public let directory: URL
    private let byteLimit: Int
    private let fileLimit: Int
    private var files: [Batch] = []
    private var bytes = 0
    private var next: UInt64 = 0

    public init(directory: URL, byteLimit: Int = 32 * 1024 * 1024,
                fileLimit: Int = 8192) throws {
        guard byteLimit >= 4096, fileLimit > 0 else { throw TrackerProductionError.invalid }
        let directory = directory.standardizedFileURL.resolvingSymlinksInPath()
        self.directory = directory
        self.byteLimit = byteLimit
        self.fileLimit = fileLimit
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        #if os(iOS)
        var privateDirectory = directory
        var resource = URLResourceValues()
        resource.isExcludedFromBackup = true
        try privateDirectory.setResourceValues(resource)
        try FileManager.default.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: directory.path)
        #endif
        let identity = directory.appendingPathComponent("journal")
        if FileManager.default.fileExists(atPath: identity.path) {
            journal = try String(contentsOf: identity, encoding: .utf8)
            guard journal.utf8.count == 32, journal.utf8.allSatisfy(Self.hex) else { throw TrackerProductionError.invalid }
        } else {
            journal = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
            try Self.persist(Data(journal.utf8), at: identity)
        }
        let cursor = directory.appendingPathComponent("next")
        if FileManager.default.fileExists(atPath: cursor.path) {
            guard let saved = UInt64(try String(contentsOf: cursor, encoding: .utf8)) else {
                throw TrackerProductionError.invalid
            }
            next = saved
        }
        for file in try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.fileSizeKey, .isRegularFileKey]) {
            guard ["nxp", "deflate"].contains(file.pathExtension),
                  let last = UInt64(file.deletingPathExtension().lastPathComponent), last < UInt64.max else { continue }
            let info = try file.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
            guard info.isRegularFile == true, let size = info.fileSize, (1...4096).contains(size) else {
                throw TrackerProductionError.invalid
            }
            files.append(Batch(url: file.resolvingSymlinksInPath(), last: last, deflated: file.pathExtension == "deflate"))
            bytes += size
            next = max(next, last + 1)
        }
        files.sort { $0.last < $1.last }
        guard files.count <= fileLimit, bytes <= byteLimit,
              zip(files, files.dropFirst()).allSatisfy({ $0.last < $1.last }) else {
            throw TrackerProductionError.invalid
        }
    }

    public var oldest: Batch? { files.first }
    public var count: Int { files.count }

    public func append(_ records: [TrackerProductionRecord]) throws {
        let body = try TrackerProductionWire.batch(records, first: next)
        let compressed = try? (body as NSData).compressed(using: .zlib) as Data
        // Apple's ZLIB compression is raw RFC1951 DEFLATE. The gateway
        // decodes only into the fixed 4096-byte NXP1 bound.
        let deflated = compressed.map { $0.count < body.count } ?? false
        let data = deflated ? (compressed ?? body) : body
        guard files.count < fileLimit, data.count <= byteLimit - bytes else {
            throw TrackerProductionError.full
        }
        let following = next + UInt64(records.count)
        let last = following - 1
        let file = directory.appendingPathComponent("\(last).\(deflated ? "deflate" : "nxp")")
        try Self.persist(data, at: file)
        files.append(Batch(url: file.resolvingSymlinksInPath(), last: last, deflated: deflated))
        bytes += data.count
        next = following
    }

    public func acknowledge(_ batch: Batch, receipt: Data) throws {
        guard oldest == batch, receipt == TrackerProductionWire.receipt(batch.last) else {
            throw TrackerProductionError.invalid
        }
        // Save the sequence before deleting the only remaining batch file.
        // If either operation is interrupted, the gateway accepts identical retry.
        try Self.persist(Data(String(next).utf8), at: directory.appendingPathComponent("next"))
        let size = try batch.url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        try FileManager.default.removeItem(at: batch.url)
        files.removeFirst()
        bytes -= size
    }

    private static func hex(_ byte: UInt8) -> Bool {
        (48...57).contains(byte) || (97...102).contains(byte)
    }

    private static func persist(_ data: Data, at url: URL) throws {
        #if os(iOS)
        try data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        #else
        try data.write(to: url, options: .atomic)
        #endif
        let file = try FileHandle(forWritingTo: url)
        defer { try? file.close() }
        try file.synchronize()
    }
}
