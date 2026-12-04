// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-system",
    platforms: [
        .macOS(.v10_13),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-system",
            type: .static,
            targets: ["device-system"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-system",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
