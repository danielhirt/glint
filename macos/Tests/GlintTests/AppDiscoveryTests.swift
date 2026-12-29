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

        bridge.setRunningApps(
            runningIDs: ["app:/System/Applications/FindMy.app"],
            extraRunning: [
                AppEntry(
                    id: "app:/opt/Custom.app",
                    name: "Custom",
                    path: "/opt/Custom.app",
                    isRunning: true,
                    keywords: []
                ),
            ]
        )
        let runningCheck = bridge.search("findmy")
        XCTAssertEqual(runningCheck.first?.isRunning, true)
        let extraCheck = bridge.search("custom")
        XCTAssertEqual(extraCheck.first?.title, "Custom")
    }

    @MainActor
    func testAppDiscoveryCacheHydratesAndInvalidatesOnDirectoryChange() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("glint-cache-\(UUID().uuidString)")
        let appsDir = root.appendingPathComponent("apps")
        let dataDir = root.appendingPathComponent("data")
        try FileManager.default.createDirectory(at: appsDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        try makeFakeApp(
            at: appsDir.appendingPathComponent("Alpha.app"),
            bundleID: "com.example.alpha",
            bundleName: "Alpha"
        )

        let frecencyPath = dataDir.appendingPathComponent("frecency.json").path
        let first = AppDiscovery()
        first.configureCacheDirectory(fromFrecencyFile: frecencyPath)
        let scanned = first.scanIfNeeded(dirs: [appsDir.path], force: true)
        XCTAssertTrue(scanned.contains(where: { $0.name == "Alpha" }))

        // Wait briefly for the async cache write to land before reloading in a new instance.
        let cacheURL = dataDir.appendingPathComponent("apps-cache.json")
        let deadline = Date().addingTimeInterval(2.0)
        while !FileManager.default.fileExists(atPath: cacheURL.path) && Date() < deadline {
            Thread.sleep(forTimeInterval: 0.01)
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: cacheURL.path))

        let second = AppDiscovery()
        second.configureCacheDirectory(fromFrecencyFile: frecencyPath)
        let hydrated = second.loadCacheIfValid(dirs: [appsDir.path])
        XCTAssertNotNil(hydrated)
        XCTAssertTrue(hydrated?.contains(where: { $0.name == "Alpha" }) == true)
        XCTAssertFalse(second.needsRescan(for: [appsDir.path]))

        // Adding an app bumps directory mtime (advance mtime explicitly to avoid filesystem timestamp granularity).
        try makeFakeApp(
            at: appsDir.appendingPathComponent("Beta.app"),
            bundleID: "com.example.beta",
            bundleName: "Beta"
        )
        try FileManager.default.setAttributes(
            [.modificationDate: Date().addingTimeInterval(5)],
            ofItemAtPath: appsDir.path
        )
        XCTAssertTrue(second.needsRescan(for: [appsDir.path]))
    }

    func testScanHandlesNestedAndSymlinkedRootsWithoutDroppingApps() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("glint-roots-\(UUID().uuidString)")
        let nestA = root.appendingPathComponent("nest/A/B/C")
        let realTarget = root.appendingPathComponent("real")
        let linkRoot = root.appendingPathComponent("link")
        try FileManager.default.createDirectory(at: nestA, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: realTarget, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: linkRoot, withDestinationURL: realTarget)
        defer { try? FileManager.default.removeItem(at: root) }

        try makeFakeApp(
            at: nestA.appendingPathComponent("Deep.app"),
            bundleID: "com.example.deep",
            bundleName: "Deep"
        )
        try makeFakeApp(
            at: realTarget.appendingPathComponent("Linked.app"),
            bundleID: "com.example.linked",
            bundleName: "Linked"
        )

        // Nested root listed after parent: B is seen at depth 2 first, then revisited at depth 0.
        let nestedDiscovered = AppDiscovery.scanDirectories(
            [
                root.appendingPathComponent("nest").path,
                root.appendingPathComponent("nest/A/B").path,
            ],
            includeFinder: false
        )
        XCTAssertTrue(nestedDiscovered.contains(where: { $0.name == "Deep" }))

        // Symlinked root listed before its target must still discover apps inside it.
        let linkedDiscovered = AppDiscovery.scanDirectories(
            [linkRoot.path, realTarget.path],
            includeFinder: false
        )
        XCTAssertEqual(linkedDiscovered.count, 1)
        XCTAssertEqual(linkedDiscovered.first?.name, "Linked")
    }

    @MainActor
    func testRefreshInBackgroundDeliversCatalogAndCoalescesInFlightDirs() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("glint-async-scan-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        try makeFakeApp(
            at: root.appendingPathComponent("Gamma.app"),
            bundleID: "com.example.gamma",
            bundleName: "Gamma"
        )

        let discovery = AppDiscovery()
        let exp = expectation(description: "background scan completes")
        var received: [AppEntry] = []
        discovery.refreshInBackground(dirs: [root.path]) { entries in
            received = entries
            exp.fulfill()
        }
        // Duplicate non-forced call while same dirs are in flight must be coalesced.
        discovery.refreshInBackground(dirs: [root.path]) { _ in
            XCTFail("Duplicate in-flight scan should have been coalesced")
        }

        wait(for: [exp], timeout: 3.0)
        XCTAssertTrue(received.contains(where: { $0.name == "Gamma" }))
    }
}
