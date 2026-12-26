import Foundation

/// Reads saved v1 archives without loading their full-rate IMU rows into RAM.
public struct TrackerPlayback: Sendable {
    public struct Point: Sendable {
        public let timeMS: UInt64
        public let latitude: Double
        public let longitude: Double
        public let headingDegrees: UInt16?

        public init(timeMS: UInt64, latitude: Double, longitude: Double, headingDegrees: UInt16? = nil) {
            self.timeMS = timeMS
            self.latitude = latitude
            self.longitude = longitude
            self.headingDegrees = headingDegrees
        }
    }

    public let startMS: UInt64
    public let endMS: UInt64
    public let counts: [Int]
    public let complete: Bool
    public let raw: [Point]
    public let fused: [Point]
    private let blocks: [Block]

    private struct Block: Sendable {
        let offset: UInt64
        let length: Int
        let first: UInt64
        let last: UInt64
    }

    public var duration: Double { Double(endMS - startMS) / 1000 }

    private struct Row: Decodable {
        let type: String
        let format: String?
        let version: Int?
        let received_ms: UInt64?
        let source: String?
        let lat_deg: Double?
        let lon_deg: Double?
        let complete: Bool?
        let position: TrackerTelemetry.Position?
        let sequence: UInt32?
        let accel_mps2: [Float]?
        let gyro_rps: [Float]?
        let timestamp_us: UInt64?
        let temperature_c: Float?
        let temperature_status: String?
        let utc_ms: Int64?
        let missed_before: UInt32?
    }

    private struct Route {
        var points: [Point] = []
        var stride: UInt64 = 1
        var seen: UInt64 = 0

        mutating func append(_ point: Point) {
            defer { seen += 1 }
            guard seen % stride == 0 else { return }
            if points.count == 32_768 {
                points = points.enumerated().compactMap { index, value in index.isMultiple(of: 2) ? value : nil }
                stride *= 2
                guard seen % stride == 0 else { return }
            }
            points.append(point)
        }
    }

    public static func read(_ url: URL) throws -> TrackerPlayback {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var start = UInt64.max, end: UInt64 = 0
        var counts = [0, 0, 0]
        var raw = Route(), fused = Route()
        var header = false, footer: Bool?
        var interrupted = false
        var paused = false
        var hasLoss = false
        var lastSequences: [UInt32?] = [nil, nil, nil, nil, nil]
        var lastTimes: [UInt64?] = [nil, nil, nil, nil, nil]
        var pending = Data()
        let decoder = JSONDecoder()
        var blocks: [Block] = []
        var blockStart: UInt64 = 0, fileOffset: UInt64 = 0
        var blockFirst = UInt64.max, blockLast: UInt64 = 0
        var blockRows = 0

        func index(_ bytes: Int) {
            fileOffset += UInt64(bytes)
            blockRows += 1
            if blockRows >= 256 {
                finishBlock()
            }
        }
        func finishBlock() {
            if blockFirst <= blockLast {
                blocks.append(Block(offset: blockStart, length: Int(fileOffset - blockStart),
                                    first: blockFirst, last: blockLast))
            }
            blockStart = fileOffset
            blockRows = 0
            blockFirst = UInt64.max
            blockLast = 0
        }

        func consume(_ line: Data) throws {
            guard !line.isEmpty, footer == nil else { throw CocoaError(.fileReadCorruptFile) }
            let row = try decoder.decode(Row.self, from: line)
            if !header {
                guard row.type == "header", row.format == "nxrs-motion-tracker", row.version == 1 else {
                    throw CocoaError(.fileReadCorruptFile)
                }
                header = true
                return
            }
            switch row.type {
            case "end":
                guard let complete = row.complete, !complete || (!interrupted && !hasLoss) else { throw CocoaError(.fileReadCorruptFile) }
                footer = complete
            case "imu", "gnss":
                guard !paused, let time = row.received_ms, let seq = row.sequence, let source = row.source,
                      let index = ["imu_primary", "imu_secondary", "gnss"].firstIndex(of: source),
                      (row.type == "gnss") == (index == 2) else { throw CocoaError(.fileReadCorruptFile) }
                guard time >= lastTimes[index] ?? 0 else { throw CocoaError(.fileReadCorruptFile) }
                let missing = row.missed_before ?? 0
                if let previous = lastSequences[index] {
                    let step = seq &- previous
                    guard step > 0, step < 0x8000_0000, missing == step - 1 else {
                        throw CocoaError(.fileReadCorruptFile)
                    }
                } else if missing != 0 { throw CocoaError(.fileReadCorruptFile) }
                hasLoss = hasLoss || missing != 0
                lastSequences[index] = seq
                lastTimes[index] = time
                counts[index] += 1
                start = min(start, time)
                end = max(end, time)
                if index < 2 {
                    guard let accel = row.accel_mps2, let gyro = row.gyro_rps, accel.count == 3, gyro.count == 3,
                          accel.allSatisfy(\.isFinite), gyro.allSatisfy(\.isFinite) else {
                        throw CocoaError(.fileReadCorruptFile)
                    }
                    blockFirst = min(blockFirst, time)
                    blockLast = max(blockLast, time)
                }
                if index == 2 {
                    guard let lat = row.lat_deg, let lon = row.lon_deg,
                          (-90...90).contains(lat), (-180...180).contains(lon) else { throw CocoaError(.fileReadCorruptFile) }
                    raw.append(Point(timeMS: time, latitude: lat, longitude: lon))
                }
            case "temperature":
                guard let time = row.received_ms, let seq = row.sequence, let source = row.source,
                      let lane = ["imu_primary", "imu_secondary"].firstIndex(of: source),
                      let captureTime = row.timestamp_us, captureTime / 1000 == time,
                      (row.temperature_status == "live" && row.temperature_c?.isFinite == true)
                        || (row.temperature_status == "unavailable" && row.temperature_c == nil)
                else { throw CocoaError(.fileReadCorruptFile) }
                let index = lane + 3
                guard time >= lastTimes[index] ?? 0 else { throw CocoaError(.fileReadCorruptFile) }
                let missing = row.missed_before ?? 0
                if let previous = lastSequences[index] {
                    let step = seq &- previous
                    guard step > 0, step < 0x8000_0000, missing == step - 1 else {
                        throw CocoaError(.fileReadCorruptFile)
                    }
                } else if missing != 0 { throw CocoaError(.fileReadCorruptFile) }
                hasLoss = hasLoss || missing != 0 || row.temperature_c == nil
                lastSequences[index] = seq
                lastTimes[index] = time
            case "position":
                guard let value = row.position, value.valid else { throw CocoaError(.fileReadCorruptFile) }
                fused.append(Point(timeMS: value.timestampUS / 1000, latitude: value.latitude, longitude: value.longitude,
                                    headingDegrees: value.headingDegrees))
            case "interruption":
                guard !paused else { throw CocoaError(.fileReadCorruptFile) }
                paused = true
                interrupted = true
            case "resume":
                guard paused else { throw CocoaError(.fileReadCorruptFile) }
                paused = false
                lastSequences = [nil, nil, nil, nil, nil]
            case "syslog": break
            default: throw CocoaError(.fileReadCorruptFile)
            }
        }
        while let chunk = try handle.read(upToCount: 64 * 1024), !chunk.isEmpty {
            try Task.checkCancellation()
            pending.append(chunk)
            var offset = pending.startIndex
            while let newline = pending[offset...].firstIndex(of: 10) {
                guard newline - offset <= 4096 else { throw CocoaError(.fileReadCorruptFile) }
                try consume(Data(pending[offset..<newline]))
                index(newline + 1 - offset)
                offset = newline + 1
            }
            pending = Data(pending[offset...])
            guard pending.count <= 4096 else { throw CocoaError(.fileReadCorruptFile) }
        }
        guard pending.isEmpty, let footer, start <= end else { throw CocoaError(.fileReadCorruptFile) }
        finishBlock()
        return TrackerPlayback(startMS: start, endMS: end, counts: counts, complete: footer,
                               raw: raw.points.sorted { $0.timeMS < $1.timeMS },
                               fused: fused.points.sorted { $0.timeMS < $1.timeMS }, blocks: blocks)
    }

    /// Fetch the five-second raw IMU window around a playback cursor. The
    /// archive index stores file ranges only; the writer and export stay raw.
    public func motion(in url: URL, at elapsed: Double) throws -> [TrackerMeasurement] {
        let target = time(at: elapsed)
        let first = target > 5_000 ? target - 5_000 : 0
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let decoder = JSONDecoder()
        var output: [TrackerMeasurement] = []
        for block in blocks where block.first <= target && block.last >= first {
            try Task.checkCancellation()
            try handle.seek(toOffset: block.offset)
            guard let bytes = try handle.read(upToCount: block.length), bytes.count == block.length else {
                throw CocoaError(.fileReadCorruptFile)
            }
            for line in bytes.split(separator: 10) {
                let row = try decoder.decode(Row.self, from: Data(line))
                guard row.type == "imu", let time = row.received_ms, (first...target).contains(time),
                      let source = row.source, let index = ["imu_primary", "imu_secondary"].firstIndex(of: source),
                      let seq = row.sequence, let accel = row.accel_mps2, let gyro = row.gyro_rps,
                      accel.count == 3, gyro.count == 3, accel.allSatisfy(\.isFinite), gyro.allSatisfy(\.isFinite) else { continue }
                output.append(.imu(index: index, sequence: seq, receivedMS: time, accel: accel, gyro: gyro, utcMS: row.utc_ms))
                guard output.count <= 2_000 else { throw CocoaError(.fileReadCorruptFile) }
            }
        }
        return output
    }

    public func time(at elapsed: Double) -> UInt64 {
        guard elapsed.isFinite, elapsed > 0 else { return startMS }
        if elapsed >= duration { return endMS }
        let offset = UInt64(exactly: (elapsed * 1000).rounded(.down)) ?? (endMS - startMS)
        return startMS + min(offset, endMS - startMS)
    }

    public func points(_ route: [Point], at elapsed: Double) -> [Point] {
        let target = time(at: elapsed)
        // Binary search keeps timeline scrubbing cheap for long recordings.
        var lower = 0, upper = route.count
        while lower < upper {
            let middle = (lower + upper) / 2
            if route[middle].timeMS <= target { lower = middle + 1 } else { upper = middle }
        }
        return Array(route[max(0, lower - 600)..<lower])
    }
}
