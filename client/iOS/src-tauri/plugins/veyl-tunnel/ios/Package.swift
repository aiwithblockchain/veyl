// swift-tools-version:5.7
import PackageDescription

let package = Package(
  name: "tauri-plugin-veyl-tunnel",
  platforms: [
    .macOS(.v10_13),
    .iOS(.v16),
  ],
  products: [
    .library(
      name: "tauri-plugin-veyl-tunnel",
      type: .static,
      targets: ["tauri-plugin-veyl-tunnel"])
  ],
  dependencies: [
    .package(name: "Tauri", path: "../.tauri/tauri-api")
  ],
  targets: [
    .target(
      name: "tauri-plugin-veyl-tunnel",
      dependencies: [
        .byName(name: "Tauri")
      ],
      path: "Sources"),
    .testTarget(
      name: "VeylTunnelPluginTests",
      dependencies: ["tauri-plugin-veyl-tunnel"],
      path: "Tests"),
  ]
)
