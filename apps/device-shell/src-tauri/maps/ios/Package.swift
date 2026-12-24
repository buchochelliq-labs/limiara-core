// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-maps",
    platforms: [
        .macOS(.v10_13),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-maps",
            type: .static,
            targets: ["device-maps"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-maps",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
