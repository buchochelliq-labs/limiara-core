// swift-tools-version:5.3

import PackageDescription

let package = Package(
    name: "device-photos",
    platforms: [
        .macOS(.v10_15),
        .iOS(.v13),
    ],
    products: [
        .library(
            name: "device-photos",
            type: .static,
            targets: ["device-photos"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "device-photos",
            dependencies: [.byName(name: "Tauri")],
            path: "Sources"
        ),
    ]
)
