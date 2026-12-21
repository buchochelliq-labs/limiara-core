// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-places",
    platforms: [
        .macOS(.v10_15),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-places",
            type: .static,
            targets: ["device-places"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-places",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
