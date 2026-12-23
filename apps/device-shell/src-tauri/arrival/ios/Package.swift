// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-arrival",
    platforms: [
        .macOS(.v10_13),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-arrival",
            type: .static,
            targets: ["device-arrival"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-arrival",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
