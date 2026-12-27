import Foundation

/// Voice wearable transfer v1. One bounded clip per authenticated connection.
public struct VoiceWire {
    public struct Clip: Sendable {
        public let identity: Data
        public let samples: [Float]
    }

    public enum Event {
        case began, aborted, finished(Clip)
    }

    public enum Failure: Error { case invalidFrame, incompleteClip, clipTooLong }

    private var pending = Data()
    private var identity: Data?
    private var completed: Data?
    private var audio = [Float]()
    private var timestamp: UInt64 = 0
    private var replySequence: UInt32 = 0
    private var controlSequence: UInt64 = 0
    public static let maxSamples = 30 * 16_000

    public init() {}

    public var recording: Bool { identity != nil }

    public mutating func receive(_ bytes: Data, emit: (Event) -> Void) throws {
        pending.append(bytes)
        while pending.count >= 10 {
            let header = Array(pending.prefix(10))
            let length = Int(header[4]) | Int(header[5]) << 8
            guard header.prefix(3).elementsEqual([78, 87, 1]), (1...256).contains(length)
            else { throw Failure.invalidFrame }
            guard pending.count >= 10 + length else { return }
            let body = Array(pending.dropFirst(10).prefix(length))
            pending.removeFirst(10 + length)
            let sequence = Self.word(header, 6, 4)
            switch header[3] {
            case 1:
                guard sequence > controlSequence else { throw Failure.invalidFrame }
                controlSequence = sequence
                try control(body, emit: emit)
            case 4:
                guard sequence == 0 else { throw Failure.invalidFrame }
                try live(body)
            default: throw Failure.invalidFrame
            }
        }
    }

    private mutating func control(_ body: [UInt8], emit: (Event) -> Void) throws {
        guard body.count >= 22, body[0] == 1,
              Self.word(body, 2, 4) != 0, Self.word(body, 6, 8) != 0,
              Self.word(body, 14, 8) != 0 else { throw Failure.invalidFrame }
        let id = Data(body[2..<22])
        switch body[1] {
        case 1:
            guard body.count == 22, identity == nil else { throw Failure.invalidFrame }
            identity = id
            completed = nil
            timestamp = 0
            audio.removeAll(keepingCapacity: true)
            emit(.began)
        case 2:
            guard body.count == 30, identity == id, !audio.isEmpty,
                  Self.word(body, 22, 8) == audio.count else { throw Failure.incompleteClip }
            let clip = Clip(identity: id, samples: audio)
            identity = nil
            completed = id
            audio = []
            emit(.finished(clip))
        case 3:
            guard body.count == 22, identity == id || completed == id else { throw Failure.invalidFrame }
            identity = nil
            completed = nil
            audio.removeAll()
            emit(.aborted)
        default: throw Failure.invalidFrame
        }
    }

    private mutating func live(_ body: [UInt8]) throws {
        guard let identity, body.count == 200,
              Self.word(body, 0, 8) == Self.word(Array(identity), 12, 8),
              Self.word(body, 8, 8) == audio.count,
              Self.word(body, 16, 8) > timestamp,
              Self.word(body, 24, 4) == 320, Self.word(body, 28, 4) == 0,
              Self.word(body, 32, 2) == 1, Self.word(body, 34, 2) == 1
        else { throw Failure.incompleteClip }
        guard audio.count + 320 <= Self.maxSamples else { throw Failure.clipTooLong }
        timestamp = Self.word(body, 16, 8)
        try Self.decodeADPCM(Array(body[36...]), into: &audio)
    }

    public mutating func reply(to identity: Data, kind: UInt8, value: UInt64) -> Data? {
        guard completed == identity, (1...3).contains(kind), replySequence < UInt32.max else { return nil }
        completed = nil
        replySequence += 1
        var result = Data([78, 87, 1, 1, 31, 0])
        result.append(contentsOf: Self.bytes(UInt64(replySequence), 4))
        result.append(contentsOf: [1, 4])
        result.append(identity)
        result.append(kind)
        result.append(contentsOf: Self.bytes(value, 8))
        return result
    }

    private static func word(_ bytes: [UInt8], _ at: Int, _ width: Int) -> UInt64 {
        (0..<width).reduce(0) { $0 | UInt64(bytes[at + $1]) << (8 * $1) }
    }

    private static func bytes(_ word: UInt64, _ width: Int) -> [UInt8] {
        (0..<width).map { UInt8(truncatingIfNeeded: word >> (8 * $0)) }
    }

    private static let steps = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
        73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
        494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
        2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
        10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767
    ]
    private static let changes = [-1, -1, -1, -1, 2, 4, 6, 8]

    private static func decodeADPCM(_ block: [UInt8], into output: inout [Float]) throws {
        guard block.count == 164, block[2] < 89, block[3] == 0, block[163] < 16
        else { throw Failure.invalidFrame }
        var predictor = Int(Int16(bitPattern: UInt16(block[0]) | UInt16(block[1]) << 8))
        var index = Int(block[2])
        output.append(Float(predictor) / 32768)
        for sample in 0..<319 {
            let code = Int(block[4 + sample / 2] >> (4 * (sample % 2)) & 15)
            let step = steps[index]
            let delta = (step >> 3) + (code & 4 != 0 ? step : 0)
                + (code & 2 != 0 ? step >> 1 : 0) + (code & 1 != 0 ? step >> 2 : 0)
            predictor = min(32767, max(-32768, predictor + (code & 8 == 0 ? delta : -delta)))
            index = min(88, max(0, index + changes[code & 7]))
            output.append(Float(predictor) / 32768)
        }
    }
}
