import Foundation

public struct TrackerTelemetry: Decodable, Sendable {
    public enum Status: String, Codable, Sendable {
        case waiting, live, stale, fault
    }

    public struct IMU: Decodable, Sendable {
        public let state: Status
        public let sequence: UInt64?
        public let receivedMS: UInt64?
        public let utcMS: Int64?
        public let acceleration: [Double]?
        public let gyro: [Double]?

        enum CodingKeys: String, CodingKey {
            case receivedMS = "received_ms", utcMS = "utc_ms"
            case state, sequence = "seq", acceleration = "accel_mps2", gyro = "gyro_rps"
        }
    }

    public struct GNSS: Codable, Sendable {
        public let state: Status
        public let sequence: UInt64?
        public let receivedMS: UInt64?
        public let utcMS: Int64?
        public let latitude: Double?
        public let longitude: Double?
        public let speed: Double?

        enum CodingKeys: String, CodingKey {
            case sequence = "seq", receivedMS = "received_ms", utcMS = "utc_ms"
            case state, latitude = "lat_deg", longitude = "lon_deg", speed = "speed_mps"
        }
    }

    public struct Position: Codable, Equatable, Sendable {
        public let timestampUS: UInt64
        public let latitude: Double
        public let longitude: Double
        public let imu: Int
        public let headingDegrees: UInt16?

        enum CodingKeys: String, CodingKey {
            case timestampUS = "timestamp_us", latitude = "lat_deg", longitude = "lon_deg", imu, headingDegrees = "heading_deg"
        }

        public var valid: Bool {
            (-90...90).contains(latitude) && (-180...180).contains(longitude) && (1...2).contains(imu)
                && (headingDegrees.map { $0 < 360 } ?? true)
        }
    }

    public let v: Int
    public let position: Position?
    public let imu: [IMU]
    public let gnss: GNSS
    public let tile: TrackerTile?
    public let exportVersion: Int?
    public let relay: Int?
    public let imuScaleBits: [[UInt32]?]?
    public let syslogVersion: Int?
    public let syslogProtobuf: Int?
    public let positionVersion: Int?
    public let temperatureVersion: Int?

    /// The collector accepts the same summary schema over a phone IP connection.
    public func collectorSummary() throws -> Data {
        struct Summary: Encodable {
            let v = 1
            let kind = "summary"
            let imu: [Status]
            let imu1_received_ms: UInt64?
            let gnss: GNSS

            enum CodingKeys: String, CodingKey { case v, kind, imu, imu1_received_ms, gnss }
            func encode(to encoder: Encoder) throws {
                var fields = encoder.container(keyedBy: CodingKeys.self)
                try fields.encode(v, forKey: .v)
                try fields.encode(kind, forKey: .kind)
                try fields.encode(imu, forKey: .imu)
                try fields.encode(imu1_received_ms, forKey: .imu1_received_ms)
                try fields.encode(gnss, forKey: .gnss)
            }
        }
        var bytes = try JSONEncoder().encode(Summary(imu: imu.map(\.state), imu1_received_ms: imu.first?.receivedMS, gnss: gnss))
        bytes.append(10)
        guard bytes.count <= 288 else { throw TrackerFrames.FrameError.invalidRecord }
        return bytes
    }

    enum CodingKeys: String, CodingKey {
        case v, imu, gnss, position, tile, relay, exportVersion = "export_version", imuScaleBits = "imu_scale_bits"
        case syslogVersion = "syslog_version", syslogProtobuf = "syslog_protobuf", positionVersion = "position_version", temperatureVersion = "temperature_version"
    }
}

/// An arbitrary fragment of the device's best-effort diagnostic byte stream.
/// Sequence counts transmitted chunks; native overwritten bytes are unknown.
/// A fragment may start/end inside a native record or a UTF-8 codepoint.
public struct TrackerSyslog: Decodable, Sendable {
    public let sequence: UInt64
    public let bytes: Data
    public var hex: String {
        let digits = Array("0123456789abcdef".utf8)
        var encoded = [UInt8]()
        encoded.reserveCapacity(bytes.count * 2)
        for byte in bytes {
            encoded.append(digits[Int(byte >> 4)])
            encoded.append(digits[Int(byte & 15)])
        }
        return String(decoding: encoded, as: UTF8.self)
    }

    private enum CodingKeys: String, CodingKey { case v, kind, seq, lost, hex }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        guard try fields.decode(Int.self, forKey: .v) == 1,
              try fields.decode(String.self, forKey: .kind) == "syslog",
              fields.contains(.lost), try fields.decodeNil(forKey: .lost) else {
            throw TrackerFrames.FrameError.invalidRecord
        }
        sequence = try fields.decode(UInt64.self, forKey: .seq)
        let hex = try fields.decode(String.self, forKey: .hex)
        let encoded = Array(hex.utf8)
        guard !encoded.isEmpty, encoded.count <= 192, encoded.count.isMultiple(of: 2) else {
            throw TrackerFrames.FrameError.invalidRecord
        }
        func digit(_ byte: UInt8) throws -> UInt8 {
            switch byte {
            case 48...57: return byte - 48
            case 97...102: return byte - 87
            default: throw TrackerFrames.FrameError.invalidRecord
            }
        }
        var decoded = Data(capacity: encoded.count / 2)
        for index in stride(from: 0, to: encoded.count, by: 2) {
            try decoded.append(digit(encoded[index]) << 4 | digit(encoded[index + 1]))
        }
        bytes = decoded
    }

    init(sequence: UInt64, bytes: Data) throws {
        guard (1...96).contains(bytes.count) else { throw TrackerFrames.FrameError.invalidRecord }
        self.sequence = sequence
        self.bytes = bytes
    }
}

/// One bounded NDJSON line across arbitrary stream splits and joins.
public struct TrackerFrames {
    private var pending = Data()
    public init() {}

    public enum FrameError: Error {
        case invalidRecord
        case captureOverflow
        case captureOverflowAt(source: UInt8, sequence: UInt32)
    }

    public mutating func receive(
        _ bytes: Data,
        syslog: (TrackerSyslog) -> Void = { _ in },
        emit: (TrackerTelemetry) -> Void
    ) throws {
        for byte in bytes {
            if byte == 10 {
                struct Header: Decodable { let kind: String? }
                let kind = try JSONDecoder().decode(Header.self, from: pending).kind
                if kind == "syslog" {
                    let chunk = try JSONDecoder().decode(TrackerSyslog.self, from: pending)
                    pending.removeAll(keepingCapacity: true)
                    syslog(chunk)
                    continue
                }
                guard kind == nil else { throw FrameError.invalidRecord }
                let frame = try JSONDecoder().decode(TrackerTelemetry.self, from: pending)
                pending.removeAll(keepingCapacity: true)
                guard frame.v == 1, frame.imu.count == 2,
                      frame.imu.allSatisfy({ imu in
                          if imu.state == .live {
                              guard let acceleration = imu.acceleration, let gyro = imu.gyro else { return false }
                              return imu.sequence != nil && acceleration.count == 3 && gyro.count == 3 &&
                                  acceleration.allSatisfy(\.isFinite) && gyro.allSatisfy(\.isFinite)
                          }
                          return imu.sequence == nil && imu.acceleration == nil && imu.gyro == nil
                      }),
                      valid(frame.gnss), frame.position?.valid != false
                else { throw FrameError.invalidRecord }
                emit(frame)
            } else {
                guard pending.count < 767 else { throw FrameError.invalidRecord }
                pending.append(byte)
            }
        }
    }

    private func valid(_ fix: TrackerTelemetry.GNSS) -> Bool {
        guard fix.state == .live else {
            return fix.latitude == nil && fix.longitude == nil && fix.speed == nil
        }
        guard let latitude = fix.latitude, let longitude = fix.longitude, let speed = fix.speed else {
            return false
        }
        return (-90...90).contains(latitude) && (-180...180).contains(longitude) && speed.isFinite && speed >= 0
    }
}

/// Additional fields of a receiver fix, carried by negotiated v4 and Protobuf batches.
/// A missing scalar remains nil rather than becoming a zero measurement.
/// The speed estimate is a single receiver accuracy, not per-axis covariance.
public struct TrackerGNSSDetails: Equatable, Sendable {
    public let timestampUS: UInt64
    public let isCaptureTime: Bool
    public let altitudeM: Double?
    public let velocityNEDMPS: [Float]?
    public let horizontalAccuracyM: Float?
    public let verticalAccuracyM: Float?
    public let speedAccuracyMPS: Float?
}

public enum TrackerMeasurement: Equatable, Sendable {
    case imu(index: Int, sequence: UInt32, receivedMS: UInt64, accel: [Float], gyro: [Float], utcMS: Int64? = nil)
    case temperature(index: Int, sequence: UInt32, receivedMS: UInt64, timestampUS: UInt64, celsius: Float?, utcMS: Int64? = nil)
    case fix(sequence: UInt32, receivedMS: UInt64, latitude: Double, longitude: Double, speed: Float, utcMS: Int64? = nil, details: TrackerGNSSDetails? = nil)
}

public struct TrackerRelayFrame: Equatable, Sendable {
    public enum Kind: UInt8, Sendable {
        case open = 1, data, close

        fileprivate func allows(_ length: Int) -> Bool {
            switch self {
            case .open: length == 6
            case .data: (1...TrackerRelayFrame.maximumData).contains(length)
            case .close: length == 0
            }
        }
    }

    public static let tag: UInt8 = 0xa6
    public static let maximumData = 512
    private static let headerSize = 8

    public let kind: Kind
    public let id: UInt32
    public let data: Data

    public init(kind: Kind, id: UInt32, data: Data = Data()) {
        self.kind = kind
        self.id = id
        self.data = data
    }

    public func encode() -> Data? {
        guard id != 0, kind.allows(data.count) else { return nil }
        var id = self.id.bigEndian
        var length = UInt16(data.count).bigEndian
        return Data([Self.tag, kind.rawValue])
            + withUnsafeBytes(of: &id) { Data($0) }
            + withUnsafeBytes(of: &length) { Data($0) } + data
    }

    fileprivate static func decode(_ bytes: Data) throws -> Self? {
        guard bytes.count >= headerSize else { return nil }
        let id = bytes.withUnsafeBytes { UInt32(bigEndian: $0.loadUnaligned(fromByteOffset: 2, as: UInt32.self)) }
        let length = Int(bytes[6]) << 8 | Int(bytes[7])
        guard id != 0, let kind = Kind(rawValue: bytes[1]), kind.allows(length) else {
            throw TrackerFrames.FrameError.invalidRecord
        }
        guard bytes.count == headerSize + length else { return nil }
        return Self(kind: kind, id: id, data: Data(bytes.dropFirst(headerSize)))
    }
}

/// The authenticated byte stream combines dashboard JSON with versioned binary batches.
public struct TrackerExportFrames {
    public static let request = Data([0x4e, 0x58, 0x52, 0x53, 1])
    public static let compactRequest = Data([0x4e, 0x58, 0x52, 0x53, 2])
    public static let timedRequest = Data([0x4e, 0x58, 0x52, 0x53, 3])
    public static let relayRequest = Data([0x4e, 0x58, 0x52, 0x53, 4])

    public static let protobufRequest = Data([0x4e, 0x58, 0x52, 0x53, 5])
    public static let protobufRelayRequest = Data([0x4e, 0x58, 0x52, 0x53, 6])
    public static let protobufLogRequest = Data([0x4e, 0x58, 0x52, 0x53, 7])
    public static let protobufLogRelayRequest = Data([0x4e, 0x58, 0x52, 0x53, 8])

    public static func negotiatedRequest(telemetry: TrackerTelemetry, relay: Bool) -> Data {
        let version = telemetry.exportVersion ?? 0
        var request: Data
        if version >= 5, telemetry.syslogProtobuf == 1 {
            request = relay ? protobufLogRelayRequest : protobufLogRequest
            request = includingSyslog(request)
        } else if version >= 5 {
            request = relay ? protobufRelayRequest : protobufRequest
        } else if relay {
            request = relayRequest
        } else if telemetry.imuScaleBits?.count == 2 {
            request = timedRequest
        } else {
            request = version >= 2 ? compactRequest : Self.request
        }
        if version == 4 { request = includingGNSSDetails(request) }
        if telemetry.syslogVersion == 1 { request = includingSyslog(request) }
        if telemetry.positionVersion == 1 { request = includingPositions(request) }
        if telemetry.temperatureVersion == 1 { request = includingTemperature(request) }
        return request
    }

    /// Version 6 admits a 1 Hz position and Protobuf syslog subscription
    /// without starting a development sensor capture.
    public static func productionRequest(telemetry: TrackerTelemetry, relay: Bool) -> Data? {
        guard (telemetry.exportVersion ?? 0) >= 6 else { return nil }
        return Data([0x4e, 0x58, 0x52, 0x53, relay ? 0xca : 0xc9])
    }

    /// Set this flag only after a summary advertises syslog_version: 1.
    /// The binary sensor-batch version remains unchanged.
    public static func includingSyslog(_ request: Data) -> Data {
        var flagged = request
        if flagged.count == 5 { flagged[4] |= 0x80 }
        return flagged
    }

    /// Opt in only after the tracker advertises position_version: 1.
    public static func includingPositions(_ request: Data) -> Data {
        var flagged = request
        if flagged.count == 5 { flagged[4] |= 0x40 }
        return flagged
    }

    /// Upgrade timed sensor batches only after the device advertises support.
    public static func includingGNSSDetails(_ request: Data) -> Data {
        var flagged = request
        if flagged.count == 5, (3...4).contains(flagged[4] & 0x0f) { flagged[4] |= 0x20 }
        return flagged
    }

    public static func includingTemperature(_ request: Data) -> Data {
        var flagged = request
        if flagged.count == 5, (3...8).contains(flagged[4] & 0x0f) { flagged[4] |= 0x10 }
        return flagged
    }

    private var temperatureAvailable = false
    private var dashboard = TrackerFrames()
    private var scales: [[Float]?] = [nil, nil]
    private var pending = Data()

    public init() {}

    public mutating func receive(
        _ bytes: Data,
        snapshot: (TrackerTelemetry) -> Void,
        measurement: (TrackerMeasurement) -> Void,
        relay: (TrackerRelayFrame) -> Void = { _ in },
        syslog: (TrackerSyslog) -> Void = { _ in },
        position: (TrackerTelemetry.Position?) -> Void = { _ in }
    ) throws {
        for byte in bytes {
            pending.append(byte)
            if pending[0] == TrackerRelayFrame.tag {
                if let frame = try TrackerRelayFrame.decode(pending) {
                    relay(frame)
                    pending.removeAll(keepingCapacity: true)
                }
            } else if pending[0] == 0xa8 {
                guard pending.count >= 4 else { continue }
                let count = Int(pending[2]) | (Int(pending[3]) << 8)
                guard pending[1] == 1, (5...109).contains(count) else {
                    throw TrackerFrames.FrameError.invalidRecord
                }
                if pending.count == count + 4 {
                    syslog(try TrackerProtobuf.decodeLog(pending.dropFirst(4)))
                    pending.removeAll(keepingCapacity: true)
                }
            } else if pending[0] == 0xa7 {
                if pending.count == 29 {
                    position(try Self.decodePosition(pending))
                    pending.removeAll(keepingCapacity: true)
                }
            } else if pending[0] == 0xa5 {
                guard pending.count >= 4 else { continue }
                let count = Int(pending[2]) | (Int(pending[3]) << 8)
                let version = pending[1]
                guard (1...5).contains(version) else {
                    throw TrackerFrames.FrameError.invalidRecord
                }
                if version == 1 && count == 0 { throw TrackerFrames.FrameError.captureOverflow }
                if (2...4).contains(version) && count == 5 {
                    guard pending.count >= 9 else { continue }
                    let source = pending[4]
                    guard (1...3).contains(source) else { throw TrackerFrames.FrameError.invalidRecord }
                    let sequence = pending.withUnsafeBytes {
                        UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: 5, as: UInt32.self))
                    }
                    throw TrackerFrames.FrameError.captureOverflowAt(source: source, sequence: sequence)
                }
                let bounds = version == 5 ? 1...600 : version >= 3 ? (temperatureAvailable ? 29...600 : 33...600) : 29...528
                guard bounds.contains(count) else { throw TrackerFrames.FrameError.invalidRecord }
                if pending.count == count + 4 {
                    if version == 5 {
                        try TrackerProtobuf.decode(pending.dropFirst(4), scales: scales, temperatureAvailable: temperatureAvailable, emit: measurement)
                    } else {
                        try Self.decode(pending, version: version, scales: scales, temperatureAvailable: temperatureAvailable, emit: measurement)
                    }
                    pending.removeAll(keepingCapacity: true)
                }
            } else {
                guard pending[0] == 0x7b, pending.count <= 768 else {
                    throw TrackerFrames.FrameError.invalidRecord
                }
                if byte == 10 {
                    try dashboard.receive(pending, syslog: syslog) { telemetry in
                        if let bits = telemetry.imuScaleBits, bits.count == 2 {
                            scales = bits.map { source in
                                guard let source, source.count == 2 else { return nil }
                                let values = source.map(Float.init(bitPattern:))
                                return values.allSatisfy { $0.isFinite && $0 > 0 } ? values : nil
                            }
                        }
                        if telemetry.temperatureVersion == 1 { temperatureAvailable = true }
                        snapshot(telemetry)
                    }
                    pending.removeAll(keepingCapacity: true)
                }
            }
        }
    }

    private static func decodePosition(_ bytes: Data) throws -> TrackerTelemetry.Position? {
        guard bytes[1] == 1 else { throw TrackerFrames.FrameError.invalidRecord }
        let imu = Int(bytes[2])
        if imu == 0 {
            guard bytes.dropFirst(3).allSatisfy({ $0 == 0 }) else { throw TrackerFrames.FrameError.invalidRecord }
            return nil
        }
        func word<T: FixedWidthInteger>(_ index: Int, as _: T.Type) -> T {
            bytes.withUnsafeBytes { T(littleEndian: $0.loadUnaligned(fromByteOffset: index, as: T.self)) }
        }
        let heading = word(27, as: UInt16.self)
        let value = TrackerTelemetry.Position(
            timestampUS: word(3, as: UInt64.self),
            latitude: Double(bitPattern: word(11, as: UInt64.self)),
            longitude: Double(bitPattern: word(19, as: UInt64.self)),
            imu: imu, headingDegrees: heading == UInt16.max ? nil : heading)
        guard value.valid else { throw TrackerFrames.FrameError.invalidRecord }
        return value
    }

    private static func decode(
        _ bytes: Data,
        version: UInt8,
        scales: [[Float]?],
        temperatureAvailable: Bool,
        emit: (TrackerMeasurement) -> Void
    ) throws {
        func word<T: FixedWidthInteger>(_ index: Int, as _: T.Type) -> T {
            bytes.withUnsafeBytes { T(littleEndian: $0.loadUnaligned(fromByteOffset: index, as: T.self)) }
        }
        let timed = version >= 3
        let clockOffset = timed ? word(4, as: Int64.self) : Int64.min
        var start = timed ? 12 : 4
        var batch: [TrackerMeasurement] = []
        var previous: [(UInt32, UInt64)?] = [nil, nil, nil, nil, nil]
        while start < bytes.count {
            let tag = bytes[start]
            let delta = version >= 2 && tag & 0x80 != 0
            let counts = timed && tag & 0x40 != 0
            let kind = timed ? tag & 0x1f : delta ? tag & 0x7f : tag
            let header = delta ? 2 : timed ? 13 : 9
            let temperature = kind == 4 || kind == 5
            let size = header + (temperature ? 8 : kind == 3 ? (version == 4 ? 56 : 20) : counts ? 12 : 24)
            guard ((1...3).contains(kind) || (timed && temperatureAvailable && temperature)),
                  start + size <= bytes.count, batch.count < 16,
                  kind <= 2 || !counts else { throw TrackerFrames.FrameError.invalidRecord }
            let index = Int(kind - 1)
            let sequence: UInt32
            let time: UInt64
            if delta {
                guard let (priorSequence, priorTime) = previous[index] else {
                    throw TrackerFrames.FrameError.invalidRecord
                }
                sequence = priorSequence &+ 1
                let elapsed = bytes[start + 1]
                if timed {
                    let (value, overflow) = priorTime.addingReportingOverflow(UInt64(elapsed))
                    guard !overflow else { throw TrackerFrames.FrameError.invalidRecord }
                    time = value
                } else {
                    time = UInt64(UInt32(priorTime) &+ UInt32(elapsed))
                }
            } else {
                sequence = word(start + 1, as: UInt32.self)
                time = timed ? word(start + 5, as: UInt64.self) : UInt64(word(start + 5, as: UInt32.self))
            }
            previous[index] = (sequence, time)
            let utcMS: Int64?
            if clockOffset != .min, tag & 0x20 == 0 {
                guard let monotonic = Int64(exactly: time) else { throw TrackerFrames.FrameError.invalidRecord }
                let (value, overflow) = clockOffset.addingReportingOverflow(monotonic)
                guard !overflow else { throw TrackerFrames.FrameError.invalidRecord }
                utcMS = value
            } else {
                utcMS = nil
            }
            let payload = start + header
            if temperature {
                let bits = word(payload, as: UInt32.self)
                let celsius = Float(bitPattern: bits)
                let fraction = UInt64(word(payload + 4, as: UInt32.self))
                let (base, overflow) = time.multipliedReportingOverflow(by: 1000)
                let (timestampUS, fractionOverflow) = base.addingReportingOverflow(fraction)
                guard (celsius.isFinite || bits == 0x7fc00000), fraction < 1000, !overflow, !fractionOverflow else {
                    throw TrackerFrames.FrameError.invalidRecord
                }
                batch.append(.temperature(index: Int(kind - 4), sequence: sequence, receivedMS: time, timestampUS: timestampUS,
                                          celsius: celsius.isFinite ? celsius : nil, utcMS: utcMS))
            } else if kind == 3 {
                let latitude = Double(bitPattern: word(payload, as: UInt64.self))
                let longitude = Double(bitPattern: word(payload + 8, as: UInt64.self))
                let speed = Float(bitPattern: word(payload + 16, as: UInt32.self))
                guard (-90...90).contains(latitude), (-180...180).contains(longitude),
                      speed.isFinite, speed >= 0 else { throw TrackerFrames.FrameError.invalidRecord }
                let details: TrackerGNSSDetails?
                if version == 4 {
                    let metadata = word(payload + 20, as: UInt32.self)
                    let fraction = UInt64(metadata & 0x3ff)
                    let (whole, overflow) = time.multipliedReportingOverflow(by: 1000)
                    let (timestamp, additionOverflow) = whole.addingReportingOverflow(fraction)
                    guard !overflow, !additionOverflow, fraction < 1000,
                          metadata & 0xffff0000 == 0 else { throw TrackerFrames.FrameError.invalidRecord }
                    func optionalScalar(_ offset: Int, flag: UInt32) throws -> Float? {
                        let bits = word(payload + offset, as: UInt32.self)
                        let present = metadata & flag != 0
                        let value = Float(bitPattern: bits)
                        guard present ? value.isFinite && value >= 0 : bits == 0 else {
                            throw TrackerFrames.FrameError.invalidRecord
                        }
                        return present ? value : nil
                    }
                    let altitudeBits = word(payload + 24, as: UInt64.self)
                    let altitude = Double(bitPattern: altitudeBits)
                    let hasAltitude = metadata & (1 << 11) != 0
                    let velocityBits = (0..<3).map { word(payload + 32 + 4 * $0, as: UInt32.self) }
                    let velocity = velocityBits.map(Float.init(bitPattern:))
                    let hasVelocity = metadata & (1 << 12) != 0
                    guard hasAltitude ? altitude.isFinite : altitudeBits == 0,
                          hasVelocity ? velocity.allSatisfy(\.isFinite) : velocityBits.allSatisfy({ $0 == 0 })
                    else { throw TrackerFrames.FrameError.invalidRecord }
                    details = try TrackerGNSSDetails(
                        timestampUS: timestamp, isCaptureTime: metadata & (1 << 10) != 0,
                        altitudeM: hasAltitude ? altitude : nil, velocityNEDMPS: hasVelocity ? velocity : nil,
                        horizontalAccuracyM: optionalScalar(44, flag: 1 << 13),
                        verticalAccuracyM: optionalScalar(48, flag: 1 << 14),
                        speedAccuracyMPS: optionalScalar(52, flag: 1 << 15))
                } else {
                    details = nil
                }
                batch.append(.fix(sequence: sequence, receivedMS: time, latitude: latitude,
                                  longitude: longitude, speed: speed, utcMS: utcMS, details: details))
            } else {
                let axes: [Float]
                if counts {
                    guard let scale = scales[index] else { throw TrackerFrames.FrameError.invalidRecord }
                    axes = (0..<6).map { Float(word(payload + 2 * $0, as: Int16.self)) * scale[$0 / 3] }
                } else {
                    axes = (0..<6).map { Float(bitPattern: word(payload + 4 * $0, as: UInt32.self)) }
                }
                guard axes.allSatisfy(\.isFinite) else { throw TrackerFrames.FrameError.invalidRecord }
                batch.append(.imu(index: index, sequence: sequence, receivedMS: time,
                                  accel: Array(axes.prefix(3)), gyro: Array(axes.suffix(3)), utcMS: utcMS))
            }
            start += size
        }
        batch.forEach(emit)
    }
}
