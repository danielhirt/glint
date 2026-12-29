import Foundation
import XCTest
@testable import GlintApp

final class AppDiscoveryTests: XCTestCase {
    private func makeFakeApp(at url: URL, bundleID: String, bundleName: String) throws {
        let contents = url.appendingPathComponent("Contents")
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        let plist: [String: Any] = [
            "CFBundleIdentifier": bundleID,
            "CFBundleName": bundleName,
        ]
        let data = try PropertyListSerialization.data(
            fromPropertyList: plist,
            format: .xml,
            options: 0
        )
        try data.write(to: contents.appendingPathComponent("Info.plist"))
    }

    func testFindsHiddenFlaggedSymlinksAndSkipsDotfiles() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("glint-discovery-\(UUID().uuidString)")
        let targetDir = root.appendingPathComponent("targets")
        let scanDir = root.appendingPathComponent("apps")
        try FileManager.default.createDirectory(at: targetDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: scanDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        // Real target app
        let realApp = targetDir.appendingPathComponent("Browser.app")
        try makeFakeApp(at: realApp, bundleID: "com.example.browser", bundleName: "Browser")

        // Hidden-flagged symlink (mirrors macOS /Applications/Safari.app)
        let hiddenLink = scanDir.appendingPathComponent("Browser.app")
        try FileManager.default.createSymbolicLink(at: hiddenLink, withDestinationURL: realApp)
        var linkURL = hiddenLink
        var values = URLResourceValues()
        values.isHidden = true
        try? linkURL.setResourceValues(values)

        // Dotfile app should still be skipped
        let dotApp = scanDir.appendingPathComponent(".Secret.app")
        try makeFakeApp(at: dotApp, bundleID: "com.example.secret", bundleName: "Secret")

        let discovered = AppDiscovery.scanDirectories([scanDir.path], includeFinder: false)
        XCTAssertEqual(discovered.count, 1)
        XCTAssertEqual(discovered.first?.name, "Browser")
    }

    func testKeepsMultipleAppsSharingBundleIdentifier() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("glint-dupes-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let stable = root.appendingPathComponent("Xcode.app")
        let beta = root.appendingPathComponent("Xcode-beta.app")
        try makeFakeApp(at: stable, bundleID: "com.apple.dt.Xcode", bundleName: "Xcode")
        try makeFakeApp(at: beta, bundleID: "com.apple.dt.Xcode", bundleName: "Xcode")

        let discovered = AppDiscovery.scanDirectories([root.path], includeFinder: false)
        XCTAssertEqual(discovered.count, 2)
        XCTAssertEqual(Set(discovered.map(\.id)).count, 2)
        XCTAssertTrue(discovered.contains(where: { $0.name == "Xcode" }))
        XCTAssertTrue(discovered.contains(where: { $0.name == "Xcode-beta" }))
    }

    func testLiveApplicationsScanFindsSafariWhenInstalled() {
        guard FileManager.default.fileExists(atPath: "/Applications/Safari.app") else {
            return
        }
        let discovered = AppDiscovery.scanDirectories(["/Applications"], includeFinder: false)
        XCTAssertTrue(
            discovered.contains(where: { $0.bundleIdentifier == "com.apple.Safari" }),
            "Expected /Applications scan to discover Safari even when marked hidden"
        )
    }

    @MainActor
    func testCoreBridgeRoundTripSearch() {
        let bridge = CoreBridge()
        bridge.setApps([
            AppEntry(
                id: "app:/Applications/Safari.app",
                name: "Safari",
                path: "/Applications/Safari.app",
                isRunning: false,
                keywords: []
            ),
            AppEntry(
                id: "app:/System/Applications/FindMy.app",
                name: "Find My",
                path: "/System/Applications/FindMy.app",
                isRunning: false,
                keywords: ["FindMy"]
            ),
        ])

        let results = bridge.search("find my")
        XCTAssertEqual(results.first?.title, "Find My")

        let aliasResults = bridge.search("findmy")
        XCTAssertEqual(aliasResults.first?.title, "Find My")
    }
}
