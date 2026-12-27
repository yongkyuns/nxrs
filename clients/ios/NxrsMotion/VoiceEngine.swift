import Foundation
import NxrsTrackerCore

/// Cactus has process-wide state. This owner runs all native calls serially
/// on the voice inference queue; the Bluetooth queue never runs inference.
final class VoiceEngine {
    static let available: Bool = {
        #if NXRS_CACTUS
        return Bundle.main.url(forResource: "whistle", withExtension: "cact") != nil
            && Bundle.main.url(forResource: "needle3", withExtension: "cact") != nil
        #else
        return false
        #endif
    }()

    struct Transcription {
        let text: String
        let action: VoiceAction?
    }

    enum Failure: Error { case unavailable, inference }

    #if NXRS_CACTUS
    private var weights: [Data] = []
    private var loaded = false

    private func load() throws {
        guard !loaded else { return }
        cactus_set_threads(2)
        if weights.isEmpty {
            weights = try ["whistle", "needle3"].map { name in
                guard let url = Bundle.main.url(forResource: name, withExtension: "cact")
                else { throw Failure.unavailable }
                return try Data(contentsOf: url, options: .mappedIfSafe)
            }
        }
        for weight in weights {
            let result = weight.withUnsafeBytes {
                cactus_load($0.bindMemory(to: UInt8.self).baseAddress, UInt64($0.count))
            }
            guard result >= 0 else { throw Failure.inference }
        }
        guard cactus_init(VoiceAction.prompt, VoiceAction.tools, nil) >= 0
        else { throw Failure.inference }
        loaded = true
    }
    #endif

    func prepare() throws {
        #if NXRS_CACTUS
        try load()
        #else
        throw Failure.unavailable
        #endif
    }

    func process(_ audio: [Float]) throws -> Transcription {
        #if NXRS_CACTUS
        try load()
        let capacity: Int32 = 16_384
        var output = [CChar](repeating: 0, count: Int(capacity))
        let count = audio.withUnsafeBufferPointer {
            cactus_transcribe($0.baseAddress, Int32($0.count), "en", nil, 0, &output, capacity)
        }
        struct Speech: Decodable { let text: String }
        guard count >= 0, let speech = try? JSONDecoder().decode(Speech.self, from: Self.data(output))
        else { throw Failure.inference }
        cactus_reset()
        output = [CChar](repeating: 0, count: Int(capacity))
        guard !speech.text.isEmpty else { return .init(text: "", action: nil) }
        guard cactus_complete(speech.text, nil, 0, 128, &output, capacity) >= 0
        else { throw Failure.inference }
        return .init(text: speech.text, action: VoiceAction.decode(Self.data(output), transcript: speech.text))
        #else
        throw Failure.unavailable
        #endif
    }

    private static func data(_ output: [CChar]) -> Data {
        Data(output.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) })
    }
}
