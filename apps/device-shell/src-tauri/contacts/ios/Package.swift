// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-contacts",
    platforms: [
        .macOS(.v10_15),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-contacts",
            type: .static,
            targets: ["device-contacts"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-contacts",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
