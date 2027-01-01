import Foundation
import XCTest
@testable import NxrsTrackerCore

final class FirmwareUploadTests: XCTestCase {
    func testFragmentedReadyAndExactPayload() throws {
        let image = Data([0x3d, 0xb8, 0xf3, 0x96] + [UInt8](repeating: 7, count: 2049))
        var upload = try FirmwareUpload(image: image)
        XCTAssertNil(try upload.receive(Data("{}\nNX".utf8)))
        XCTAssertEqual(try upload.receive(Data([0x52, 0x44, 0, 0, 0x20, 0])), .ready)
        XCTAssertEqual(upload.next(), Data([0, 0, 8, 5]))
        var received = Data()
        while let chunk = upload.next() {
            if chunk == Data("DONE".utf8) { break }
            XCTAssertLessThanOrEqual(chunk.count, 1024)
            received.append(chunk)
        }
        XCTAssertEqual(received, image)
        XCTAssertNil(upload.next())
        XCTAssertNil(try upload.receive(Data("NX".utf8)))
        XCTAssertEqual(try upload.receive(Data("OK".utf8)), .received)
        var response = Data()
        XCTAssertNil(try FirmwareUpload.receiveVersion(Data("{}\nNX".utf8), buffer: &response))
        XCTAssertEqual(try FirmwareUpload.receiveVersion(Data("VS".utf8) + upload.version, buffer: &response), upload.version)
    }

    func testRejectsWrongImageAndInsufficientCapacity() throws {
        XCTAssertThrowsError(try FirmwareUpload(image: Data(repeating: 0, count: 32)))
        var upload = try FirmwareUpload(image: Data([0x3d, 0xb8, 0xf3, 0x96] + [UInt8](repeating: 0, count: 28)))
        XCTAssertThrowsError(try upload.receive(Data([0x4e, 0x58, 0x52, 0x44, 0, 0, 0, 31])))
    }
}
