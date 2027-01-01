import Foundation

/// Sender for the shared NXRS authenticated, exact-length upload protocol.
/// The BLE session chooses the update command before subscribing to telemetry.
public struct FirmwareUpload: Sendable {
    public static let maximumBytes = 2 * 1024 * 1024
    private static let selector = Data([0x4e, 0x58, 0x52, 0x53, 9])
    public static let request = selector + Data("NXU1".utf8)
    public static let infoRequest = selector + Data("NXI1".utf8)
    public static let commit = Data("CMIT".utf8)

    public enum Reply: Equatable, Sendable { case ready, received }
    public enum Failure: Error { case invalidImage, invalidReply, capacity }
    private enum Phase: Sendable { case ready, length, payload, receipt, committed }
    private let image: Data
    private var phase = Phase.ready
    private var input = Data()
    public private(set) var sent = 0
    public var count: Int { image.count }
    public var version: Data { image.subdata(in: 20..<28) }

    public init(image: Data) throws {
        guard (32...Self.maximumBytes).contains(image.count),
              Array(image.prefix(4)) == [0x3d, 0xb8, 0xf3, 0x96] else {
            throw Failure.invalidImage
        }
        self.image = image
    }

    /// Read a bounded local image. The caller owns any security-scoped URL.
    public static func read(_ url: URL) throws -> Self {
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        var bytes = Data()
        while bytes.count <= maximumBytes {
            guard let chunk = try file.read(upToCount: min(64 * 1024, maximumBytes + 1 - bytes.count)), !chunk.isEmpty else { break }
            bytes.append(chunk)
        }
        return try Self(image: bytes)
    }

    public mutating func receive(_ bytes: Data) throws -> Reply? {
        guard phase == .ready || phase == .receipt, input.count + bytes.count <= 2048 else {
            throw Failure.invalidReply
        }
        input.append(bytes)
        // The notification-capable tracker can send a JSON dashboard before
        // the initial command arrives. No export subscription was admitted.
        if phase == .ready, try !Self.skipDashboard(&input) { return nil }
        let expected = phase == .ready ? Data("NXRD".utf8) : Data("NXOK".utf8)
        let prefix = min(input.count, expected.count)
        guard input.prefix(prefix).elementsEqual(expected.prefix(prefix)) else { throw Failure.invalidReply }
        if phase == .ready {
            guard input.count >= 8 else { return nil }
            let maximum = input.dropFirst(4).prefix(4).reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
            guard input.count == 8 else { throw Failure.invalidReply }
            guard image.count <= Int(maximum) else { throw Failure.capacity }
            input.removeAll(keepingCapacity: true)
            phase = .length
            return .ready
        }
        guard input.count >= 4 else { return nil }
        guard input.count == 4 else { throw Failure.invalidReply }
        phase = .committed
        return .received
    }

    private static func skipDashboard(_ input: inout Data) throws -> Bool {
        while input.first == UInt8(ascii: "{") {
            guard let newline = input.firstIndex(of: 10) else { return false }
            guard newline - input.startIndex < 1024 else { throw Failure.invalidReply }
            input.removeFirst(newline - input.startIndex + 1)
        }
        return true
    }

    /// Parse the confirmed image's version after reconnecting. A dashboard
    /// may precede the bounded status reply on the fresh BLE session.
    public static func receiveVersion(_ bytes: Data, buffer: inout Data) throws -> Data? {
        guard buffer.count + bytes.count <= 2048 else { throw Failure.invalidReply }
        buffer.append(bytes)
        guard try skipDashboard(&buffer) else { return nil }
        let expected = Data("NXVS".utf8)
        let prefix = min(buffer.count, expected.count)
        guard buffer.prefix(prefix).elementsEqual(expected.prefix(prefix)) else { throw Failure.invalidReply }
        guard buffer.count >= 12 else { return nil }
        guard buffer.count == 12 else { throw Failure.invalidReply }
        return Data(buffer.dropFirst(4))
    }

    public static func versionText(_ version: Data) -> String {
        let bytes = Array(version)
        guard bytes.count == 8 else { return "unknown" }
        let revision = UInt16(bytes[2]) | UInt16(bytes[3]) << 8
        let build = UInt32(bytes[4]) | UInt32(bytes[5]) << 8 | UInt32(bytes[6]) << 16 | UInt32(bytes[7]) << 24
        return "\(bytes[0]).\(bytes[1]).\(revision)+\(build)"
    }

    /// One frame at a time. The connection sends the next only after the
    /// previous write completes. Receipt is separate from successful boot.
    public mutating func next() -> Data? {
        switch phase {
        case .length:
            phase = .payload
            var length = UInt32(image.count).bigEndian
            return withUnsafeBytes(of: &length) { Data($0) }
        case .payload:
            if sent == image.count {
                phase = .receipt
                return Data("DONE".utf8)
            }
            let end = min(sent + 1024, image.count)
            let bytes = image.subdata(in: sent..<end)
            sent = end
            return bytes
        default: return nil
        }
    }
}
