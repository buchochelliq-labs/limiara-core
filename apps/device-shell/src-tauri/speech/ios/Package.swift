// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-speech",
    platforms: [
        .macOS(.v10_15),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-speech",
            type: .static,
            targets: ["device-speech"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-speech",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
