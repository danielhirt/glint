import Foundation
import XCTest
@testable import GlintApp

final class FileSearchTests: XCTestCase {
    func testBuildsEscapedMultiTokenMdfindQuery() {
        let query = FileSearch.buildMdfindQuery(for: "tax 2026")
        XCTAssertEqual(
            query,
            "kMDItemFSName == '*tax*'cd && kMDItemFSName == '*2026*'cd"
        )

        let escaped = FileSearch.buildMdfindQuery(for: "a'b*c?d\\e")
        XCTAssertEqual(
            escaped,
            "kMDItemFSName == '*a\\'b\\*c\\?d\\\\e*'cd"
        )
    }

    func testFiltersAppsHiddenAndNoisyPaths() {
        let dirs = ["/Users/alice"]
        XCTAssertTrue(
            FileSearch.shouldSkipPath("/Applications/Safari.app", query: "saf", searchDirs: dirs)
        )
        XCTAssertTrue(
            FileSearch.shouldSkipPath("/Users/alice/repo/.git/config", query: "config", searchDirs: dirs)
        )
        XCTAssertTrue(
            FileSearch.shouldSkipPath("/Users/alice/Library/Caches/foo.txt", query: "foo", searchDirs: dirs)
        )
        XCTAssertTrue(
            FileSearch.shouldSkipPath("/Users/alice/.zshrc", query: "zsh", searchDirs: dirs)
        )
        XCTAssertFalse(
            FileSearch.shouldSkipPath("/Users/alice/.zshrc", query: ".zsh", searchDirs: dirs)
        )
        XCTAssertFalse(
            FileSearch.shouldSkipPath("/Users/alice/Documents/Notes.md", query: "notes", searchDirs: dirs)
        )
    }

    func testCompactParentPathUsesTilde() {
        XCTAssertEqual(
            FileSearch.compactParentPath(for: "/Users/alice/notes.md", homeDir: "/Users/alice"),
            "~"
        )
        XCTAssertEqual(
            FileSearch.compactParentPath(
                for: "/Users/alice/Documents/Tax.pdf",
                homeDir: "/Users/alice"
            ),
            "~/Documents"
        )
        XCTAssertEqual(
            FileSearch.compactParentPath(for: "/etc/hosts", homeDir: "/Users/alice"),
            "/etc"
        )
    }

    @MainActor
    func testCoreBridgeSuggestionsDemotionAndFileRanking() {
        let bridge = CoreBridge()
        bridge.setApps([
            AppEntry(
                id: "app:/Applications/Safari.app",
                name: "Safari",
                path: "/Applications/Safari.app",
                isRunning: true,
                keywords: []
            ),
            AppEntry(
                id: "app:/System/Applications/Utilities/Terminal.app",
                name: "Terminal",
                path: "/System/Applications/Utilities/Terminal.app",
                isRunning: true,
                keywords: []
            ),
        ])

        bridge.recordActivation(appID: "app:/System/Applications/Utilities/Terminal.app")
        bridge.recordActivation(appID: "app:/Applications/Safari.app")
        bridge.setFrontmostApp(appID: "app:/Applications/Safari.app")

        let suggestions = bridge.search("")
        XCTAssertEqual(suggestions.first?.title, "Terminal")

        let rankedFiles = bridge.rankFiles(
            query: "~/Documents",
            files: [
                FileEntry(
                    path: "/Users/alice/Documents",
                    name: "Documents",
                    parent: "~",
                    isDirectory: true
                ),
            ]
        )
        XCTAssertEqual(rankedFiles.first?.kind, .file)
        XCTAssertEqual(rankedFiles.first?.title, "Documents")
        XCTAssertEqual(rankedFiles.first?.isDirectory, true)
    }
}
