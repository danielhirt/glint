import AppKit
import Darwin
import Foundation
import UniformTypeIdentifiers

struct DiscoveredApp: Sendable, Equatable, Codable {
    let id: String
    let name: String
    let path: String
    let bundleIdentifier: String?
    let keywords: [String]
}

struct DirMtimeEntry: Sendable, Equatable, Codable {
    let path: String
    let tvSec: Int
    let tvNsec: Int
}

struct AppScanResult: Sendable {
    let dirs: [String]
    let apps: [DiscoveredApp]
    let dirMtimes: [DirMtimeEntry]
    let hasIncompleteBundle: Bool
}

private struct AppCatalogCache: Codable {
    static let currentVersion = 2

    let version: Int
    let localeIdentifier: String
    let dirs: [String]
    let dirMtimes: [DirMtimeEntry]
    let apps: [DiscoveredApp]
}

struct RunningAppSnapshot: Sendable {
    let runningIDs: [String]
    let extraRunning: [AppEntry]
}

private final class SendableIconCache: @unchecked Sendable {
    private let cache: NSCache<NSString, NSImage>

    init(countLimit: Int) {
        let c = NSCache<NSString, NSImage>()
        c.countLimit = countLimit
        self.cache = c
    }

    func object(forKey key: String) -> NSImage? {
        cache.object(forKey: key as NSString)
    }

    func setObject(_ image: NSImage, forKey key: String) {
        cache.setObject(image, forKey: key as NSString)
    }
}

private final class ConcurrentResultsBox<T>: @unchecked Sendable {
    let storage: UnsafeMutablePointer<T?>
    let count: Int

    init(count: Int) {
        self.count = count
        self.storage = .allocate(capacity: count)
        self.storage.initialize(repeating: nil, count: count)
    }

    deinit {
        storage.deinitialize(count: count)
        storage.deallocate()
    }
}

private struct InspectedBundleResult {
    let app: DiscoveredApp
    let isRecentlyIncomplete: Bool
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
    private nonisolated static let iconSize = NSSize(width: 28, height: 28)
    /// Periodic background refresh interval to catch in-place app updates whose parent
    /// directory mtime did not change.
    private static let backgroundRefreshInterval: TimeInterval = 300.0

    private let scanQueue = DispatchQueue(
        label: "com.danielhirt.glint.appdiscovery",
        qos: .userInitiated
    )
    private let iconWarmQueue = DispatchQueue(
        label: "com.danielhirt.glint.iconwarm",
        qos: .utility
    )

    private var cachedApps: [DiscoveredApp] = []
    private var cachedDirMtimes: [DirMtimeEntry] = []
    private var scannedDirs: [String] = []
    private var inFlightDirs: [String]?
    private var lastFullScan: Date = .distantPast
    private var hasIncompleteBundle = false
    private var scanGeneration: UInt64 = 0
    private var cacheFilePath: String?

    private let appIconCache = SendableIconCache(countLimit: 256)
    private var fileTypeIconCache: [String: NSImage] = [:]
    private static var resolvedURLCache: [URL: String] = [:]

    func configureCacheDirectory(fromFrecencyFile frecencyFile: String) {
        let dir = URL(fileURLWithPath: frecencyFile).deletingLastPathComponent()
        cacheFilePath = dir.appendingPathComponent("apps-cache.json").path
    }

    /// Attempts to hydrate the app catalog from `apps-cache.json` in <1 ms if the cached
    /// locale, directories, and POSIX `stat()` mtimes still match the filesystem.
    @discardableResult
    func loadCacheIfValid(dirs: [String]) -> [AppEntry]? {
        guard let cachePath = cacheFilePath,
              let data = try? Data(contentsOf: URL(fileURLWithPath: cachePath)),
              let cache = try? JSONDecoder().decode(AppCatalogCache.self, from: data),
              cache.version == AppCatalogCache.currentVersion,
              cache.localeIdentifier == Locale.current.identifier,
              cache.dirs == dirs,
              !cache.apps.isEmpty,
              Self.mtimesMatch(cache.dirMtimes)
        else {
            return nil
        }
        scannedDirs = dirs
        cachedApps = cache.apps
        cachedDirMtimes = cache.dirMtimes
        hasIncompleteBundle = false
        lastFullScan = Date()
        return catalogEntries()
    }

    /// Fast O(dirs) POSIX `stat()` check (~0.1 ms) to detect added, removed, or renamed apps,
    /// incomplete mid-copy bundles, or periodic background staleness.
    func needsRescan(for dirs: [String], includePeriodicTTL: Bool = false) -> Bool {
        if dirs != scannedDirs || cachedApps.isEmpty || hasIncompleteBundle {
            return true
        }
        if !Self.mtimesMatch(cachedDirMtimes) {
            return true
        }
        if includePeriodicTTL
            && Date().timeIntervalSince(lastFullScan) > Self.backgroundRefreshInterval
        {
            return true
        }
        return false
    }

    /// Returns static `AppEntry` records for the discovered catalog (without extra running apps).
    func catalogEntries() -> [AppEntry] {
        cachedApps.map { app in
            AppEntry(
                id: app.id,
                name: app.name,
                path: app.path,
                isRunning: false,
                keywords: app.keywords
            )
        }
    }

    /// Scans `dirs` asynchronously off the main thread and invokes `onComplete` on the main actor
    /// with the updated catalog entries (unless superseded by a newer scan request).
    func refreshInBackground(
        dirs: [String],
        force: Bool = false,
        onComplete: @escaping @MainActor ([AppEntry]) -> Void
    ) {
        if !force && !needsRescan(for: dirs, includePeriodicTTL: true) {
            return
        }
        if !force && inFlightDirs == dirs {
            return
        }

        scanGeneration &+= 1
        let expectedGen = scanGeneration
        inFlightDirs = dirs
        let cachePath = cacheFilePath
        let localeID = Locale.current.identifier

        scanQueue.async { [weak self] in
            let scanResult = Self.scanDirectoriesWithMtimes(dirs)
            if let cachePath, !scanResult.hasIncompleteBundle {
                Self.writeCache(scanResult, localeIdentifier: localeID, to: cachePath)
            }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard let self, self.scanGeneration == expectedGen else { return }
                    self.inFlightDirs = nil
                    self.scannedDirs = scanResult.dirs
                    self.cachedApps = scanResult.apps
                    self.cachedDirMtimes = scanResult.dirMtimes
                    self.hasIncompleteBundle = scanResult.hasIncompleteBundle
                    self.lastFullScan = Date()
                    onComplete(self.catalogEntries())
                }
            }
        }
    }

    /// Synchronous scan retained for compatibility and tests.
    func scanIfNeeded(dirs: [String], force: Bool = false) -> [AppEntry] {
        if force || needsRescan(for: dirs) {
            // Supersede any older in-flight background scan so it cannot overwrite newer results.
            scanGeneration &+= 1
            inFlightDirs = nil
            let scanResult = Self.scanDirectoriesWithMtimes(dirs)
            scannedDirs = scanResult.dirs
            cachedApps = scanResult.apps
            cachedDirMtimes = scanResult.dirMtimes
            hasIncompleteBundle = scanResult.hasIncompleteBundle
            lastFullScan = Date()
            if let cachePath = cacheFilePath, !scanResult.hasIncompleteBundle {
                let path = cachePath
                let localeID = Locale.current.identifier
                scanQueue.async {
                    Self.writeCache(scanResult, localeIdentifier: localeID, to: path)
                }
            }
        }

        return entriesWithRunningState()
    }

    /// Returns only the currently running app IDs and any running regular apps outside the
    /// discovered catalog, suitable for lightweight `CoreBridge.setRunningApps` updates.
    func runningAppSnapshot() -> RunningAppSnapshot {
        let selfPID = ProcessInfo.processInfo.processIdentifier
        let running = NSWorkspace.shared.runningApplications.filter {
            $0.activationPolicy == .regular && $0.processIdentifier != selfPID
        }

        var catalogByPath: [String: DiscoveredApp] = [:]
        var catalogByBundleID: [String: [DiscoveredApp]] = [:]
        catalogByPath.reserveCapacity(cachedApps.count)
        for app in cachedApps {
            catalogByPath[app.path] = app
            if let bid = app.bundleIdentifier {
                catalogByBundleID[bid, default: []].append(app)
            }
        }

        var runningIDs = Set<String>()
        var extraRunning: [AppEntry] = []
        var seenExtraPaths = Set<String>()

        for app in running {
            if let url = app.bundleURL {
                let path = Self.cachedResolvedPath(for: url)
                if let matched = catalogByPath[path] {
                    runningIDs.insert(matched.id)
                } else if seenExtraPaths.insert(path).inserted {
                    let name = app.localizedName ?? Self.displayName(for: url)
                    let id = "app:\(path)"
                    runningIDs.insert(id)
                    extraRunning.append(
                        AppEntry(
                            id: id,
                            name: name,
                            path: path,
                            isRunning: true,
                            keywords: []
                        )
                    )
                }
            } else if let bid = app.bundleIdentifier, let matchedList = catalogByBundleID[bid] {
                for matched in matchedList {
                    runningIDs.insert(matched.id)
                }
            }
        }

        return RunningAppSnapshot(
            runningIDs: Array(runningIDs),
            extraRunning: extraRunning
        )
    }

    func entriesWithRunningState() -> [AppEntry] {
        let snapshot = runningAppSnapshot()
        let runningIDSet = Set(snapshot.runningIDs)
        var entries = cachedApps.map { app in
            AppEntry(
                id: app.id,
                name: app.name,
                path: app.path,
                isRunning: runningIDSet.contains(app.id),
                keywords: app.keywords
            )
        }
        entries.append(contentsOf: snapshot.extraRunning)
        return entries
    }

    /// Returns a cached bundle icon for `.app` items and a fast `UTType`-keyed icon for
    /// regular files, packages, and folders.
    func icon(forPath path: String, kind: ItemKind = .app, isDirectory: Bool = false) -> NSImage {
        if kind == .file {
            return fileTypeIcon(forPath: path, isDirectory: isDirectory)
        }
        if let existing = appIconCache.object(forKey: path) {
            return existing
        }
        let img = NSWorkspace.shared.icon(forFile: path)
        img.size = Self.iconSize
        appIconCache.setObject(img, forKey: path)
        return img
    }

    /// Pre-warms and rasterizes a bounded batch of app bundle icons off the main thread into
    /// 56×56 px (28×28 pt @2x) bitmaps so the very first paint skips lazy `.icns` decoding.
    func prewarmIcons(forPaths paths: [String]) {
        let missing = paths.filter { appIconCache.object(forKey: $0) == nil }
        guard !missing.isEmpty else { return }

        let cache = appIconCache
        iconWarmQueue.async {
            for path in missing {
                if cache.object(forKey: path) != nil { continue }
                let raw = NSWorkspace.shared.icon(forFile: path)
                let rasterized = Self.rasterizeIcon(raw, pointSize: AppDiscovery.iconSize, scale: 2)
                cache.setObject(rasterized, forKey: path)
            }
        }
    }

    private nonisolated static func rasterizeIcon(
        _ image: NSImage,
        pointSize: NSSize,
        scale: Int
    ) -> NSImage {
        let pixelWidth = Int(pointSize.width) * scale
        let pixelHeight = Int(pointSize.height) * scale
        guard let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
              let ctx = CGContext(
                  data: nil,
                  width: pixelWidth,
                  height: pixelHeight,
                  bitsPerComponent: 8,
                  bytesPerRow: 0,
                  space: colorSpace,
                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
              )
        else {
            image.size = pointSize
            return image
        }

        ctx.interpolationQuality = .high
        ctx.scaleBy(x: CGFloat(scale), y: CGFloat(scale))

        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
        image.draw(
            in: NSRect(origin: .zero, size: pointSize),
            from: .zero,
            operation: .copy,
            fraction: 1.0
        )
        NSGraphicsContext.restoreGraphicsState()

        guard let cgImage = ctx.makeImage() else {
            image.size = pointSize
            return image
        }
        return NSImage(cgImage: cgImage, size: pointSize)
    }

    private func fileTypeIcon(forPath path: String, isDirectory: Bool) -> NSImage {
        let ext = (path as NSString).pathExtension.lowercased()
        let cacheKey: String
        let utType: UTType

        if isDirectory {
            if !ext.isEmpty,
               let pkgType = UTType(filenameExtension: ext),
               pkgType.conforms(to: .package)
            {
                cacheKey = "pkg:\(ext)"
                utType = pkgType
            } else {
                cacheKey = "__dir__"
                utType = .folder
            }
        } else if ext.isEmpty {
            cacheKey = "__file__"
            utType = .data
        } else {
            cacheKey = "ext:\(ext)"
            utType = UTType(filenameExtension: ext) ?? .data
        }

        if let existing = fileTypeIconCache[cacheKey] {
            return existing
        }

        let img = NSWorkspace.shared.icon(for: utType)
        img.size = Self.iconSize
        fileTypeIconCache[cacheKey] = img
        return img
    }

    func launchOrFocus(path: String, onError: (@MainActor (String) -> Void)? = nil) {
        let url = URL(fileURLWithPath: path)
        let resolvedPath = Self.cachedResolvedPath(for: url)

        if let running = NSWorkspace.shared.runningApplications.first(where: { app in
            guard app.activationPolicy == .regular, let bundleURL = app.bundleURL else {
                return false
            }
            return Self.cachedResolvedPath(for: bundleURL) == resolvedPath
        }) {
            if running.isHidden {
                running.unhide()
            }
            running.activate(options: [])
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
            return "app:\(cachedResolvedPath(for: url))"
        }
        if let bid = app.bundleIdentifier {
            return "app:\(bid)"
        }
        return nil
    }

    private static func cachedResolvedPath(for url: URL) -> String {
        if let cached = resolvedURLCache[url] {
            return cached
        }
        let resolved = url.resolvingSymlinksInPath().path
        if resolvedURLCache.count > 512 {
            resolvedURLCache.removeAll(keepingCapacity: true)
        }
        resolvedURLCache[url] = resolved
        return resolved
    }

    nonisolated static func scanDirectories(
        _ dirs: [String],
        includeFinder: Bool = true
    ) -> [DiscoveredApp] {
        scanDirectoriesWithMtimes(dirs, includeFinder: includeFinder).apps
    }

    nonisolated static func scanDirectoriesWithMtimes(
        _ dirs: [String],
        includeFinder: Bool = true
    ) -> AppScanResult {
        let fm = FileManager.default
        var seenDirMinDepth: [String: Int] = [:]
        var seenPaths = Set<String>()
        var dirMtimes: [DirMtimeEntry] = []
        var candidates: [(url: URL, localizedName: String?)] = []

        func recordDirMtime(_ path: String) {
            var st = stat()
            if stat(path, &st) == 0 {
                dirMtimes.append(
                    DirMtimeEntry(
                        path: path,
                        tvSec: Int(st.st_mtimespec.tv_sec),
                        tvNsec: Int(st.st_mtimespec.tv_nsec)
                    )
                )
            } else {
                dirMtimes.append(DirMtimeEntry(path: path, tvSec: -1, tvNsec: -1))
            }
        }

        func considerApp(at url: URL, isSymlink: Bool, localizedName: String?) {
            let resolved = isSymlink ? url.resolvingSymlinksInPath() : url
            let path = resolved.path
            // Drop dangling symlinks so they never pollute the catalog or disable caching.
            if isSymlink {
                var st = stat()
                guard stat(path, &st) == 0 else { return }
            }
            guard seenPaths.insert(path).inserted else { return }
            // Symlink targets may carry a different localized display name than the link itself.
            candidates.append((resolved, isSymlink ? nil : localizedName))
        }

        func walk(_ dirURL: URL, depth: Int) {
            guard depth <= 2 else { return }
            let canonicalURL = dirURL.resolvingSymlinksInPath()
            let canonDir = canonicalURL.path
            if let prevDepth = seenDirMinDepth[canonDir], prevDepth <= depth {
                return
            }
            let firstVisit = seenDirMinDepth[canonDir] == nil
            seenDirMinDepth[canonDir] = depth
            if firstVisit {
                recordDirMtime(canonDir)
            }

            // List `canonicalURL` so symlinked roots succeed, and omit `.skipsHiddenFiles`
            // because macOS marks some bundled system app symlinks (e.g. Safari) with UF_HIDDEN.
            guard let items = try? fm.contentsOfDirectory(
                at: canonicalURL,
                includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey, .localizedNameKey],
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
                    let values = try? item.resourceValues(
                        forKeys: [.isSymbolicLinkKey, .localizedNameKey]
                    )
                    considerApp(
                        at: item,
                        isSymlink: values?.isSymbolicLink ?? true,
                        localizedName: values?.localizedName
                    )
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
            var st = stat()
            if stat(url.path, &st) == 0 && (st.st_mode & S_IFMT) == S_IFDIR {
                walk(url, depth: 0)
            } else {
                // Track missing configured dirs too so creating them triggers a rescan.
                recordDirMtime(url.path)
            }
        }

        if includeFinder {
            var st = stat()
            if stat(finderPath, &st) == 0 {
                considerApp(
                    at: URL(fileURLWithPath: finderPath),
                    isSymlink: false,
                    localizedName: nil
                )
            }
        }

        guard !candidates.isEmpty else {
            return AppScanResult(
                dirs: dirs,
                apps: [],
                dirMtimes: dirMtimes,
                hasIncompleteBundle: false
            )
        }

        let resultsBox = ConcurrentResultsBox<InspectedBundleResult>(count: candidates.count)
        let snapshotCandidates = candidates
        DispatchQueue.concurrentPerform(iterations: snapshotCandidates.count) { idx in
            let candidate = snapshotCandidates[idx]
            resultsBox.storage[idx] = inspectBundleDetailed(
                at: candidate.url,
                prefetchedLocalizedName: candidate.localizedName
            )
        }

        var found: [DiscoveredApp] = []
        found.reserveCapacity(candidates.count)
        var hasIncompleteBundle = false
        for idx in 0..<candidates.count {
            if let result = resultsBox.storage[idx] {
                found.append(result.app)
                if result.isRecentlyIncomplete {
                    hasIncompleteBundle = true
                }
            }
        }

        return AppScanResult(
            dirs: dirs,
            apps: found,
            dirMtimes: dirMtimes,
            hasIncompleteBundle: hasIncompleteBundle
        )
    }

    nonisolated static func mtimesMatch(_ entries: [DirMtimeEntry]) -> Bool {
        guard !entries.isEmpty else { return false }
        for entry in entries {
            var st = stat()
            if stat(entry.path, &st) == 0 {
                if Int(st.st_mtimespec.tv_sec) != entry.tvSec
                    || Int(st.st_mtimespec.tv_nsec) != entry.tvNsec
                {
                    return false
                }
            } else if entry.tvSec != -1 || entry.tvNsec != -1 {
                return false
            }
        }
        return true
    }

    private nonisolated static func writeCache(
        _ scan: AppScanResult,
        localeIdentifier: String,
        to cachePath: String
    ) {
        let cache = AppCatalogCache(
            version: AppCatalogCache.currentVersion,
            localeIdentifier: localeIdentifier,
            dirs: scan.dirs,
            dirMtimes: scan.dirMtimes,
            apps: scan.apps
        )
        guard let data = try? JSONEncoder().encode(cache) else { return }
        let url = URL(fileURLWithPath: cachePath)
        let parent = url.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
        let tmpURL = parent.appendingPathComponent(".\(url.lastPathComponent).tmp.\(ProcessInfo.processInfo.processIdentifier)")
        if (try? data.write(to: tmpURL, options: [])) != nil {
            _ = rename(tmpURL.path, url.path)
        }
    }

    nonisolated static func displayName(for url: URL) -> String {
        let raw = FileManager.default.displayName(atPath: url.path)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.lowercased().hasSuffix(".app") {
            return String(raw.dropLast(4))
        }
        return raw
    }

    nonisolated static func inspectBundle(
        at url: URL,
        prefetchedLocalizedName: String? = nil
    ) -> DiscoveredApp? {
        inspectBundleDetailed(at: url, prefetchedLocalizedName: prefetchedLocalizedName)?.app
    }

    private nonisolated static func inspectBundleDetailed(
        at url: URL,
        prefetchedLocalizedName: String?
    ) -> InspectedBundleResult? {
        let filenameStem = url.deletingPathExtension().lastPathComponent
        let plist = loadBundleInfoPlist(at: url)

        let bundleID = plist?["CFBundleIdentifier"] as? String
        let infoDisplayName = (plist?["CFBundleDisplayName"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let bundleName = (plist?["CFBundleName"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)

        let finderName: String
        if let rawLocalized = prefetchedLocalizedName?.trimmingCharacters(in: .whitespacesAndNewlines),
           !rawLocalized.isEmpty
        {
            finderName = rawLocalized.lowercased().hasSuffix(".app")
                ? String(rawLocalized.dropLast(4))
                : rawLocalized
        } else {
            finderName = displayName(for: url)
        }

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

        // Treat a missing Info.plist as transient/incomplete only if the bundle was modified
        // recently (e.g. mid-copy/install), so non-standard old bundles never disable caching.
        let isRecentlyIncomplete: Bool
        if plist != nil {
            isRecentlyIncomplete = false
        } else {
            var st = stat()
            if stat(url.path, &st) == 0 {
                let age = Date().timeIntervalSince1970 - TimeInterval(st.st_mtimespec.tv_sec)
                isRecentlyIncomplete = age < 120.0
            } else {
                isRecentlyIncomplete = false
            }
        }

        // Use canonical resolved path so apps sharing a bundle ID (e.g. Xcode & Xcode-beta)
        // never collide in discovery or frecency.
        let stableID = "app:\(url.path)"

        return InspectedBundleResult(
            app: DiscoveredApp(
                id: stableID,
                name: primaryName,
                path: url.path,
                bundleIdentifier: bundleID,
                keywords: keywords
            ),
            isRecentlyIncomplete: isRecentlyIncomplete
        )
    }

    /// Loads Info.plist from standard macOS (`Contents/Info.plist`) and Apple-silicon wrapped
    /// iOS app bundles (`WrappedBundle/Info.plist` or `Wrapper/*.app/Info.plist`).
    private nonisolated static func loadBundleInfoPlist(at url: URL) -> [String: Any]? {
        let standard = url.appendingPathComponent("Contents/Info.plist")
        if let plist = NSDictionary(contentsOf: standard) as? [String: Any] {
            return plist
        }
        let wrapped = url.appendingPathComponent("WrappedBundle/Info.plist")
        if let plist = NSDictionary(contentsOf: wrapped) as? [String: Any] {
            return plist
        }
        let wrapperDir = url.appendingPathComponent("Wrapper")
        if let items = try? FileManager.default.contentsOfDirectory(
            at: wrapperDir,
            includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles]
        ) {
            for item in items where item.pathExtension.lowercased() == "app" {
                let iosPlist = item.appendingPathComponent("Info.plist")
                if let plist = NSDictionary(contentsOf: iosPlist) as? [String: Any] {
                    return plist
                }
            }
        }
        return nil
    }
}
