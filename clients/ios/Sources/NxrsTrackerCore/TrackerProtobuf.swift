import Foundation
import SwiftProtobuf

/// Convert the shared wire schema into the recording and presentation types.
/// Validate an entire bounded batch before publishing any of its readings.
enum TrackerProtobuf {
    static func decodeLog(_ payload: Data) throws -> TrackerSyslog {
        let message: Nxrs_Logging_V1_LogChunk
        do {
            message = try Nxrs_Logging_V1_LogChunk(serializedBytes: payload)
        } catch {
            throw TrackerFrames.FrameError.invalidRecord
        }
        guard message.isInitialized, !message.hasLostBytes else {
            throw TrackerFrames.FrameError.invalidRecord
        }
        return try TrackerSyslog(sequence: message.sequence, bytes: message.data)
    }

    static func decode(_ payload: Data, scales: [[Float]?], temperatureAvailable: Bool, emit: (TrackerMeasurement) -> Void) throws {
        let invalid = TrackerFrames.FrameError.invalidRecord
        let batch: Nxrs_Telemetry_V1_SensorBatch
        do {
            batch = try Nxrs_Telemetry_V1_SensorBatch(serializedBytes: payload)
        } catch {
            throw invalid
        }
        guard batch.isInitialized else { throw invalid }
        if batch.hasOverflow {
            guard batch.imu1.isEmpty, batch.imu2.isEmpty, batch.gnss.isEmpty, batch.temperature.isEmpty, !batch.hasClock,
                  (1...3).contains(batch.overflow.source) else { throw invalid }
            throw TrackerFrames.FrameError.captureOverflowAt(
                source: UInt8(batch.overflow.source), sequence: batch.overflow.sequence)
        }

        func utc(_ time: UInt64) throws -> Int64? {
            guard batch.hasClock, time >= batch.clock.sinceMs else { return nil }
            guard let monotonic = Int64(exactly: time) else { throw invalid }
            let (value, overflow) = monotonic.addingReportingOverflow(batch.clock.utcOffsetMs)
            guard !overflow else { throw invalid }
            return value
        }

        var measurements: [TrackerMeasurement] = []
        measurements.reserveCapacity(16)
        for (index, blocks) in [batch.imu1, batch.imu2].enumerated() {
            for block in blocks {
                let count = block.elapsedMs.count + 1
                guard count <= 16 - measurements.count,
                      block.sequenceDeltas.isEmpty || block.sequenceDeltas.count == count - 1,
                      block.floatMask >> count == 0 else { throw invalid }
                let floats = block.floatMask.nonzeroBitCount
                guard block.values.count == 6 * floats, block.counts.count == 6 * (count - floats) else { throw invalid }
                var sequence = block.firstSequence
                var time = block.firstTimeMs
                var countOffset = 0
                var floatOffset = 0
                for row in 0..<count {
                    if row > 0 {
                        sequence &+= block.sequenceDeltas.isEmpty ? 1 : block.sequenceDeltas[row - 1]
                        time &+= block.elapsedMs[row - 1]
                    }
                    let axes: [Float]
                    if block.floatMask & (1 << row) != 0 {
                        axes = Array(block.values[floatOffset..<(floatOffset + 6)])
                        floatOffset += 6
                    } else {
                        guard let scale = scales[index] else { throw invalid }
                        axes = try (0..<6).map { axis in
                            guard let raw = Int16(exactly: block.counts[countOffset + axis]) else { throw invalid }
                            return Float(raw) * scale[axis / 3]
                        }
                        countOffset += 6
                    }
                    guard axes.allSatisfy(\.isFinite) else { throw invalid }
                    measurements.append(try .imu(index: index, sequence: sequence, receivedMS: time,
                                                  accel: Array(axes.prefix(3)), gyro: Array(axes.suffix(3)), utcMS: utc(time)))
                }
            }
        }
        guard measurements.count + 2 * batch.gnss.count + batch.temperature.count <= 16,
              temperatureAvailable || batch.temperature.isEmpty else { throw invalid }
        for fix in batch.gnss {
            guard (-90...90).contains(fix.latitudeDeg), (-180...180).contains(fix.longitudeDeg),
                  fix.speedMps.isFinite, fix.speedMps >= 0, fix.submillisecondUs < 1000,
                  !fix.hasAltitudeM || fix.altitudeM.isFinite,
                  fix.velocityNedMps.isEmpty || (fix.velocityNedMps.count == 3 && fix.velocityNedMps.allSatisfy(\.isFinite))
            else { throw invalid }
            func accuracy(_ present: Bool, _ value: Float) throws -> Float? {
                guard present else { return nil }
                guard value.isFinite, value >= 0 else { throw invalid }
                return value
            }
            let (whole, overflow) = fix.timeMs.multipliedReportingOverflow(by: 1000)
            let (timestamp, additionOverflow) = whole.addingReportingOverflow(UInt64(fix.submillisecondUs))
            guard !overflow, !additionOverflow else { throw invalid }
            let details = try TrackerGNSSDetails(
                timestampUS: timestamp, isCaptureTime: fix.captureTime,
                altitudeM: fix.hasAltitudeM ? fix.altitudeM : nil,
                velocityNEDMPS: fix.velocityNedMps.isEmpty ? nil : fix.velocityNedMps,
                horizontalAccuracyM: accuracy(fix.hasHorizontalAccuracyM, fix.horizontalAccuracyM),
                verticalAccuracyM: accuracy(fix.hasVerticalAccuracyM, fix.verticalAccuracyM),
                speedAccuracyMPS: accuracy(fix.hasSpeedAccuracyMps, fix.speedAccuracyMps))
            measurements.append(try .fix(sequence: fix.sequence, receivedMS: fix.timeMs,
                                         latitude: fix.latitudeDeg, longitude: fix.longitudeDeg,
                                         speed: fix.speedMps, utcMS: utc(fix.timeMs), details: details))
        }
        for reading in batch.temperature {
            guard (1...2).contains(reading.imu), !reading.hasCelsius || reading.celsius.isFinite else { throw invalid }
            let time = reading.timestampUs / 1000
            measurements.append(.temperature(index: Int(reading.imu - 1), sequence: reading.sequence,
                                             receivedMS: time, timestampUS: reading.timestampUs,
                                             celsius: reading.hasCelsius ? reading.celsius : nil, utcMS: try utc(time)))
        }
        guard !measurements.isEmpty else { throw invalid }
        measurements.forEach(emit)
    }
}
