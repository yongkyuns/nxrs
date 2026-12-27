import XCTest
@testable import NxrsTrackerCore

final class VoiceTests: XCTestCase {
    private let begin = Data([1, 1, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0])
    private func frame(_ kind: UInt8, _ body: Data, sequence: UInt8 = 0) -> Data {
        Data([78, 87, 1, kind, UInt8(truncatingIfNeeded: body.count), UInt8(body.count >> 8), sequence, 0, 0, 0]) + body
    }
    private func word(_ number: UInt64, _ size: Int) -> Data {
        Data((0..<size).map { UInt8(truncatingIfNeeded: number >> ($0 * 8)) })
    }
    private func live(first: UInt64 = 0, block: Data = Data(repeating: 0, count: 164)) -> Data {
        frame(4, word(3, 8) + word(first, 8) + word(first + 1, 8) + word(320, 4)
              + word(0, 4) + word(1, 2) + word(1, 2) + block)
    }
    private var finish: Data {
        frame(1, Data([1, 2]) + begin.dropFirst(2) + word(320, 8), sequence: 2)
    }

    func testFragmentedLiveCommandAndSingleReply() throws {
        var wire = VoiceWire()
        var clip: VoiceWire.Clip?
        var block = Data(repeating: 0, count: 164)
        block[0] = 123 // independent firmware peer's constant predictor fixture
        let message = frame(1, begin, sequence: 1) + live(block: block) + finish
        for byte in message {
            try wire.receive(Data([byte])) {
                if case .finished(let value) = $0 { clip = value }
            }
        }
        let value = try XCTUnwrap(clip)
        XCTAssertEqual(value.samples, [Float](repeating: 123 / 32768, count: 320))
        XCTAssertEqual(wire.reply(to: value.identity, kind: 2, value: 9),
                       Data([78, 87, 1, 1, 31, 0, 1, 0, 0, 0, 1, 4]) + begin.dropFirst(2) + Data([2]) + word(9, 8))
        XCTAssertNil(wire.reply(to: value.identity, kind: 2, value: 9))
    }

    func testRejectsGapBadPaddingAndCancelledReply() throws {
        for payload in [frame(1, begin, sequence: 1), live(first: 320), live(block: Data(repeating: 0, count: 163) + Data([16])), finish] {
            var wire = VoiceWire()
            try wire.receive(frame(1, begin, sequence: 1)) { _ in }
            XCTAssertThrowsError(try wire.receive(payload) { _ in XCTFail("admitted invalid clip") })
        }
        var wire = VoiceWire()
        var clip: VoiceWire.Clip?
        try wire.receive(frame(1, begin, sequence: 1) + live() + finish) {
            if case .finished(let value) = $0 { clip = value }
        }
        try wire.receive(frame(1, Data([1, 3]) + begin.dropFirst(2), sequence: 3)) { _ in }
        XCTAssertNil(wire.reply(to: try XCTUnwrap(clip).identity, kind: 1, value: 1))
    }

    func testADPCMCodeOrderAndClipLimit() throws {
        var wire = VoiceWire()
        var block = Data(repeating: 0, count: 164)
        block[4] = 0x87 // +11 with step 7, then -2 with step 16
        try wire.receive(frame(1, begin, sequence: 1) + live(block: block) + finish) { event in
            if case .finished(let clip) = event {
                XCTAssertEqual(Array(clip.samples.prefix(3)), [0, 11.0 / 32768, 9.0 / 32768])
            }
        }
        wire = VoiceWire()
        try wire.receive(frame(1, begin, sequence: 1)) { _ in }
        for first in stride(from: 0, to: VoiceWire.maxSamples, by: 320) {
            try wire.receive(live(first: UInt64(first))) { _ in }
        }
        XCTAssertThrowsError(try wire.receive(live(first: UInt64(VoiceWire.maxSamples))) { _ in })
    }

    func testGroundedActions() {
        func timer(_ duration: String, _ text: String) -> VoiceAction? {
            let result = Data("""
            {"success":true,"function_calls":[{"name":"timer","arguments":{"duration":"\(duration)"}}]}
            """.utf8)
            return VoiceAction.decode(result, transcript: text)
        }
        XCTAssertEqual(timer("two minutes and ten seconds", "Count down for two minutes and ten seconds"), .timer(130))
        XCTAssertEqual(timer("an hour", "Set a timer for an hour"), .timer(3600))
        XCTAssertEqual(timer("5 minutes", "Set a timer for five minutes"), .timer(300))
        XCTAssertNil(timer("5 minutes", "Set a timer for one hundred and five minutes"))
        XCTAssertEqual(timer("25 minutes", "Start a twenty-five minute timer"), .timer(1500))
        XCTAssertEqual(timer("thirty seconds", "Start a thirty seconds timer"), .timer(30))
        XCTAssertNil(timer("two minutes", "Count down for two minutes and ten seconds"))
        XCTAssertNil(timer("32 seconds", "Start a 32nd timer"))
        XCTAssertNil(timer("90000 hours", "Set a timer for 90000 hours"))
        XCTAssertNil(timer("5 minutes", "Set a timer for 1.5 minutes"))
        XCTAssertNil(timer("5 minutes", "Set a timer for minus five minutes"))
        XCTAssertNil(VoiceAction.decode(Data(#"{"success":true,"function_calls":[{"name":"note","arguments":{"text":"Invented text"}}]}"#.utf8),
                                        transcript: "Take a note that the package arrived"))
        XCTAssertNil(VoiceAction.decode(Data(#"{"success":true,"function_calls":[]}"#.utf8), transcript: "Hello"))
    }
}
