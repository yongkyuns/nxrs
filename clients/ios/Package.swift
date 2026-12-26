// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "NxrsMonitorCore",
    platforms: [.iOS(.v16), .macOS(.v13)],
    products: [
        .library(name: "NxrsMonitorCore", targets: ["NxrsMonitorCore"]),
        .library(name: "NxrsTrackerCore", targets: ["NxrsTrackerCore"])
    ],
    dependencies: [
        .package(url: "https://github.com/apple/swift-protobuf.git", exact: "1.29.0")
    ],
    targets: [
        .target(name: "NxrsMonitorCore"),
        .target(name: "NxrsTrackerCore", dependencies: [
            .product(name: "SwiftProtobuf", package: "swift-protobuf")
        ]),
        .testTarget(name: "NxrsTrackerCoreTests", dependencies: ["NxrsTrackerCore"]),
        .testTarget(name: "NxrsMonitorCoreTests", dependencies: ["NxrsMonitorCore"],
                    resources: [.copy("Fixtures")])
    ]
)
