import AppKit
import Foundation

struct DiscoveredApp: Sendable {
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

    private static let finderPath = "/System/Library/CoreServices/Finder.app"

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

        var runningBundleIDs = Set<String>()
        var runningPaths = Set<String>()
        for app in running {
            if let bid = app.bundleIdentifier {
                runningBundleIDs.insert(bid)
            }
            if let url = app.bundleURL {
                runningPaths.insert(url.resolvingSymlinksInPath().path)
            }
        }

        var coveredBundleIDs = Set<String>()
        var coveredPaths = Set<String>()

        var entries = cachedApps.map { app in
            if let bid = app.bundleIdentifier {
                coveredBundleIDs.insert(bid)
            }
            coveredPaths.insert(app.path)
            let isRunning = (app.bundleIdentifier.map { runningBundleIDs.contains($0) } ?? false)
                || runningPaths.contains(app.path)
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
            if let bid = app.bundleIdentifier, coveredBundleIDs.contains(bid) { continue }
            let name = app.localizedName ?? url.deletingPathExtension().lastPathComponent
            let id = app.bundleIdentifier.map { "app:\($0)" } ?? "app:\(path)"
            coveredPaths.insert(path)
            if let bid = app.bundleIdentifier {
                coveredBundleIDs.insert(bid)
            }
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

    func launchOrFocus(path: String) {
        let url = URL(fileURLWithPath: path)
        let resolvedPath = url.resolvingSymlinksInPath().path

        if let running = NSWorkspace.shared.runningApplications.first(where: { app in
            guard app.activationPolicy == .regular else { return false }
            if let bundleURL = app.bundleURL,
               bundleURL.resolvingSymlinksInPath().path == resolvedPath
            {
                return true
            }
            return false
        }) {
            if running.isHidden {
                running.unhide()
            }
            running.activate(options: [.activateAllWindows])
        }

        let config = NSWorkspace.OpenConfiguration()
        config.activates = true
        NSWorkspace.shared.openApplication(at: url, configuration: config) { _, _ in }
    }

    func revealInFinder(path: String) {
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
    }

    private static func scanDirectories(_ dirs: [String]) -> [DiscoveredApp] {
        let fm = FileManager.default
        var seenPaths = Set<String>()
        var seenIDs = Set<String>()
        var found: [DiscoveredApp] = []

        func considerApp(at url: URL) {
            let resolved = url.resolvingSymlinksInPath()
            let path = resolved.path
            guard !seenPaths.contains(path) else { return }
            guard let app = inspectBundle(at: resolved) else { return }
            // Keep first seen if duplicate bundle IDs exist (e.g. /Applications wins over nested copies).
            if let bid = app.bundleIdentifier, seenIDs.contains(bid) {
                return
            }
            seenPaths.insert(path)
            if let bid = app.bundleIdentifier {
                seenIDs.insert(bid)
            }
            found.append(app)
        }

        func walk(_ dirURL: URL, depth: Int) {
            guard depth <= 2 else { return }
            guard let items = try? fm.contentsOfDirectory(
                at: dirURL,
                includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey],
                options: [.skipsHiddenFiles]
            ) else {
                return
            }

            for item in items {
                let ext = item.pathExtension.lowercased()
                if ext == "app" {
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

        if fm.fileExists(atPath: finderPath) {
            considerApp(at: URL(fileURLWithPath: finderPath))
        }

        return found
    }

    private static func inspectBundle(at url: URL) -> DiscoveredApp? {
        let filenameStem = url.deletingPathExtension().lastPathComponent
        let plistURL = url.appendingPathComponent("Contents/Info.plist")
        let plist = NSDictionary(contentsOf: plistURL) as? [String: Any]

        let bundleID = plist?["CFBundleIdentifier"] as? String
        let displayName = (plist?["CFBundleDisplayName"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let bundleName = (plist?["CFBundleName"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)

        let primaryName: String
        if let displayName, !displayName.isEmpty {
            primaryName = displayName
        } else if !filenameStem.isEmpty {
            primaryName = filenameStem
        } else if let bundleName, !bundleName.isEmpty {
            primaryName = bundleName
        } else {
            return nil
        }

        var keywords: [String] = []
        if !filenameStem.isEmpty, filenameStem.caseInsensitiveCompare(primaryName) != .orderedSame {
            keywords.append(filenameStem)
        }
        if let bundleName,
           !bundleName.isEmpty,
           bundleName.caseInsensitiveCompare(primaryName) != .orderedSame,
           !keywords.contains(where: { $0.caseInsensitiveCompare(bundleName) == .orderedSame })
        {
            keywords.append(bundleName)
        }

        let stableID = bundleID.map { "app:\($0)" } ?? "app:\(url.path)"

        return DiscoveredApp(
            id: stableID,
            name: primaryName,
            path: url.path,
            bundleIdentifier: bundleID,
            keywords: keywords
        )
    }
}
