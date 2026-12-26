import SwiftUI
import VisionKit

struct MotionGraph: View {
    enum Quantity: String, CaseIterable {
        case acceleration = "Acceleration"
        case gyro = "Gyroscope"
        var unit: String { self == .acceleration ? "m/s²" : "rad/s" }
    }

    let samples: [TrackerHistory.Motion]
    let quantity: Quantity
    private let colors: [Color] = [.red, .green, .blue]

    var body: some View {
        if let newest = samples.last {
            let axes = samples.map { quantity == .acceleration ? $0.acceleration : $0.gyro }
            let limit = max(0.1, axes.flatMap { $0 }.map { abs($0) }.max() ?? 0)
            Canvas { context, size in
                let mid = size.height / 2
                var zero = Path()
                zero.move(to: CGPoint(x: 0, y: mid))
                zero.addLine(to: CGPoint(x: size.width, y: mid))
                context.stroke(zero, with: .color(.secondary.opacity(0.4)))
                for axis in colors.indices {
                    var line = Path()
                    var previous: UInt32?
                    for (sample, values) in zip(samples, axes) {
                        let ago = newest.sequence &- sample.sequence
                        guard ago < 500 else { continue }
                        let point = CGPoint(x: size.width * (1 - CGFloat(ago) / 500),
                                            y: mid - CGFloat(values[axis] / limit) * (mid - 5))
                        if let previous, sample.sequence &- previous == 1 { line.addLine(to: point) }
                        else { line.move(to: point) }
                        previous = sample.sequence
                    }
                    context.stroke(line, with: .color(colors[axis]), lineWidth: 1.3)
                }
            }
            .frame(height: 96)
            .accessibilityLabel("Recent \(quantity.rawValue.lowercased()) across three axes")
            HStack(spacing: 12) {
                ForEach(0..<3, id: \.self) { axis in
                    Label(["X", "Y", "Z"][axis], systemImage: "circle.fill")
                        .labelStyle(.titleAndIcon)
                        .foregroundStyle(colors[axis])
                }
                Spacer()
                Text("Last 5 s · ±\(limit.formatted(.number.precision(.fractionLength(1)))) \(quantity.unit)")
                    .foregroundStyle(.secondary)
            }
            .font(.caption2)
        } else {
            Text("Waiting for samples").foregroundStyle(.secondary)
        }
    }
}

struct PairingScanner: UIViewControllerRepresentable {
    let finish: (String?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(finish: finish) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])])
        scanner.delegate = context.coordinator
        Task { @MainActor [weak scanner] in
            guard let scanner else { return }
            do { try scanner.startScanning() }
            catch { context.coordinator.finish(nil) }
        }
        return scanner
    }

    func updateUIViewController(_ viewController: DataScannerViewController, context: Context) {}

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
    }

    @MainActor final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let finish: (String?) -> Void
        private var finished = false

        init(finish: @escaping (String?) -> Void) { self.finish = finish }

        func dataScanner(_ scanner: DataScannerViewController, didAdd added: [RecognizedItem], allItems: [RecognizedItem]) {
            guard !finished else { return }
            for case .barcode(let barcode) in added {
                guard let value = barcode.payloadStringValue, value.hasPrefix("NXRS1:"),
                      value.utf8.count == 70 else { continue }
                finished = true
                scanner.stopScanning()
                finish(String(value.dropFirst(6)))
                return
            }
        }

        func dataScanner(_ scanner: DataScannerViewController,
                         becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
            guard !finished else { return }
            finished = true
            finish(nil)
        }
    }
}
