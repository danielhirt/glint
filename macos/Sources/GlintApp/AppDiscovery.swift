import AppKit
import Foundation

struct DiscoveredApp: Sendable, Equatable {
    let id: String
    let name: String
    let path: String
    let bundleIdentifier: String?
    let keywords: [String]
}

@MainActor
final class AppDiscovery {
    static let defaultAppDirs = [
        "/Applications",
        "/System/Applications",
        "/System/Applications/Utilities",
        "~/Applications",
    ]

    private nonisolated static let finderPath = "/System/Library/CoreServices/Finder.app"

    private var cachedApps: [DiscoveredApp] = []
    private var iconCache: [String: NSImage] = [:]
    private var scannedDirs: [String] = []
    private var lastFullScan: Date = .distantPast

    func scanIfNeeded(dirs: [String], force: Bool = false) -> [AppEntry] {
        let shouldRescan = force
            || dirs != scannedDirs
            || cachedApps.isEmpty
            || Date().timeIntervalSince(lastFullScan) > 30.0

        if shouldRescan {
            scannedDirs = dirs
            cachedApps = Self.scanDirectories(dirs)
            lastFullScan = Date()
        }

        return entriesWithRunningState()
    }

    func entriesWithRunningState() -> [AppEntry] {
        let selfPID = ProcessInfo.processInfo.processIdentifier
        let running = NSWorkspace.shared.runningApplications.filter {
            $0.activationPolicy == .regular && $0.processIdentifier != selfPID
        }

        var runningPaths = Set<String>()
        var runningBundleIDsWithoutPath = Set<String>()
        for app in running {
            if let url = app.bundleURL {
                runningPaths.insert(url.resolvingSymlinksInPath().path)
            } else if let bid = app.bundleIdentifier {
                runningBundleIDsWithoutPath.insert(bid)
            }
        }

        var coveredPaths = Set<String>()

        var entries = cachedApps.map { app in
            coveredPaths.insert(app.path)
            let isRunning = runningPaths.contains(app.path)
                || (app.bundleIdentifier.map { runningBundleIDsWithoutPath.contains($0) } ?? false)
            return AppEntry(
                id: app.id,
                name: app.name,
                path: app.path,
                isRunning: isRunning,
                keywords: app.keywords
            )
        }

        // Also surface any running regular app outside configured app_dirs so switching always works.
        for app in running {
            guard let url = app.bundleURL else { continue }
            let path = url.resolvingSymlinksInPath().path
            if coveredPaths.contains(path) { continue }
            let name = app.localizedName ?? Self.displayName(for: url)
            let id = "app:\(path)"
            coveredPaths.insert(path)
            entries.append(
                AppEntry(
                    id: id,
                    name: name,
                    path: path,
                    isRunning: true,
                    keywords: []
                )
            )
        }

        return entries
    }

    func icon(forPath path: String) -> NSImage {
        if let existing = iconCache[path] {
            return existing
        }
        let img = NSWorkspace.shared.icon(forFile: path)
        img.size = NSSize(width: 28, height: 28)
        iconCache[path] = img
        return img
    }

    func launchOrFocus(path: String, onError: (@MainActor (String) -> Void)? = nil) {
        let url = URL(fileURLWithPath: path)
        let resolvedPath = url.resolvingSymlinksInPath().path

        if let running = NSWorkspace.shared.runningApplications.first(where: { app in
            guard app.activationPolicy == .regular else { return false }
            guard let bundleURL = app.bundleURL else { return false }
            return bundleURL.resolvingSymlinksInPath().path == resolvedPath
        }) {
            if running.isHidden {
                running.unhide()
            }
        }

        let config = NSWorkspace.OpenConfiguration()
        config.activates = true
        NSWorkspace.shared.openApplication(at: url, configuration: config) { _, error in
            guard let error else { return }
            let message = "Failed to open \(url.deletingPathExtension().lastPathComponent): \(error.localizedDescription)"
            fputs("Glint: \(message)\n", stderr)
            if let onError {
                Task { @MainActor in
                    onError(message)
                }
            }
        }
    }

    func revealInFinder(path: String) {
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
    }

    func openFile(path: String) {
        NSWorkspace.shared.open(URL(fileURLWithPath: path))
    }

    static func stableID(for app: NSRunningApplication) -> String? {
        guard app.activationPolicy == .regular else { return nil }
        if let url = app.bundleURL {
            return "app:\(url.resolvingSymlinksInPath().path)"
        }
        if let bid = app.bundleIdentifier {
            return "app:\(bid)"
        }
        return nil
    }

    nonisolated static func scanDirectories(
        _ dirs: [String],
        includeFinder: Bool = true
    ) -> [DiscoveredApp] {
        let fm = FileManager.default
        var seenPaths = Set<String>()
        var found: [DiscoveredApp] = []

        func considerApp(at url: URL) {
            let resolved = url.resolvingSymlinksInPath()
            let path = resolved.path
            guard !seenPaths.contains(path) else { return }
            guard let app = inspectBundle(at: resolved) else { return }
            seenPaths.insert(path)
            found.append(app)
        }

        func walk(_ dirURL: URL, depth: Int) {
            guard depth <= 2 else { return }
            // Do not pass `.skipsHiddenFiles`: macOS marks some bundled system app symlinks
            // (such as `/Applications/Safari.app`) with UF_HIDDEN. Skip dotfiles by name instead.
            guard let items = try? fm.contentsOfDirectory(
                at: dirURL,
                includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey],
                options: []
            ) else {
                return
            }

            for item in items {
                let name = item.lastPathComponent
                if name.hasPrefix(".") {
                    continue
                }
                if item.pathExtension.lowercased() == "app" {
                    considerApp(at: item)
                    continue
                }
                let values = try? item.resourceValues(forKeys: [.isDirectoryKey])
                if values?.isDirectory == true {
                    walk(item, depth: depth + 1)
                }
            }
        }

        for dir in dirs {
            let url = URL(fileURLWithPath: dir)
            var isDir: ObjCBool = false
            if fm.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue {
                walk(url, depth: 0)
            }
        }

        if includeFinder && fm.fileExists(atPath: finderPath) {
            considerApp(at: URL(fileURLWithPath: finderPath))
        }

        return found
    }

    nonisolated static func displayName(for url: URL) -> String {
        let raw = FileManager.default.displayName(atPath: url.path)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.lowercased().hasSuffix(".app") {
            return String(raw.dropLast(4))
        }
        return raw
    }

    nonisolated static func inspectBundle(at url: URL) -> DiscoveredApp? {
        let filenameStem = url.deletingPathExtension().lastPathComponent
        let plistURL = url.appendingPathComponent("Contents/Info.plist")
        let plist = NSDictionary(contentsOf: plistURL) as? [String: Any]

        let bundleID = plist?["CFBundleIdentifier"] as? String
        let infoDisplayName = (plist?["CFBundleDisplayName"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let bundleName = (plist?["CFBundleName"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let finderName = displayName(for: url)

        let primaryName: String
        if !finderName.isEmpty {
            primaryName = finderName
        } else if let infoDisplayName, !infoDisplayName.isEmpty {
            primaryName = infoDisplayName
        } else if !filenameStem.isEmpty {
            primaryName = filenameStem
        } else if let bundleName, !bundleName.isEmpty {
            primaryName = bundleName
        } else {
            return nil
        }

        var keywords: [String] = []
        func addKeyword(_ candidate: String?) {
            guard let candidate, !candidate.isEmpty else { return }
            if candidate.caseInsensitiveCompare(primaryName) == .orderedSame { return }
            if keywords.contains(where: { $0.caseInsensitiveCompare(candidate) == .orderedSame }) {
                return
            }
            keywords.append(candidate)
        }

        addKeyword(filenameStem)
        addKeyword(infoDisplayName)
        addKeyword(bundleName)

        // Use canonical resolved path so apps sharing a bundle ID (e.g. Xcode & Xcode-beta)
        // never collide in discovery or frecency.
        let stableID = "app:\(url.path)"

        return DiscoveredApp(
            id: stableID,
            name: primaryName,
            path: url.path,
            bundleIdentifier: bundleID,
            keywords: keywords
        )
    }
}
