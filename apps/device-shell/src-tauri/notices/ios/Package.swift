// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-notices",
    platforms: [
        .macOS(.v10_13),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-notices",
            type: .static,
            targets: ["device-notices"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-notices",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
