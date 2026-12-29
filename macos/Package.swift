// swift-tools-version: 6.0
import Foundation
import PackageDescription

let packageDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let repoRoot = packageDir.deletingLastPathComponent()
let rustReleaseDir = repoRoot.appendingPathComponent("target/release").path
let ffiIncludeDir = repoRoot.appendingPathComponent("crates/glint-ffi/include").path

let package = Package(
    name: "Glint",
    platforms: [
        .macOS(.v13),
    ],
    products: [
        .executable(name: "Glint", targets: ["Glint"]),
    ],
    targets: [
        .systemLibrary(
            name: "CGlintCore",
            path: "Sources/CGlintCore"
        ),
        .executableTarget(
            name: "Glint",
            dependencies: ["CGlintCore"],
            path: "Sources/Glint",
            cSettings: [
                .unsafeFlags(["-I\(ffiIncludeDir)"]),
            ],
            linkerSettings: [
                .unsafeFlags(["-L\(rustReleaseDir)", "-lglint_ffi"]),
                .linkedFramework("AppKit"),
                .linkedFramework("Carbon"),
                .linkedFramework("ApplicationServices"),
            ]
        ),
    ]
)
