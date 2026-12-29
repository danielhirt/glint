import CoreServices
import Darwin
import Foundation

/// Precomputed UTF-8 filter state shared across all candidate paths in a single search.
private struct PathFilter: Sendable {
    let allowHidden: Bool
    let activeNoisyFragments: [[UInt8]]

    init(query: String, searchDirs: [String]) {
        self.allowHidden = query.trimmingCharacters(in: .whitespaces).hasPrefix(".")
        self.activeNoisyFragments = FileSearch.noisyPathFragments.compactMap { fragment in
            let explicitlyScoped = searchDirs.contains { dir in
                let normalized = dir.hasSuffix("/") ? dir : dir + "/"
                return normalized.contains(fragment)
            }
            return explicitlyScoped ? nil : Array(fragment.utf8)
        }
    }

    func shouldSkip(_ path: String) -> Bool {
        var mutable = path
        return mutable.withUTF8 { bytes in
            let count = bytes.count
            guard count > 0 else { return true }

            // Skip `.app` bundles and files nested inside `.app/` without lowercasing the path.
            if hasAppBundleSegment(bytes) {
                return true
            }

            // Skip dotfile/dotdir path components unless query starts with `.`.
            if !allowHidden && hasHiddenPathComponent(bytes) {
                return true
            }

            for needle in activeNoisyFragments {
                if containsASCIIBytes(bytes, needle) {
                    return true
                }
            }

            return false
        }
    }

    private func hasAppBundleSegment(_ bytes: UnsafeBufferPointer<UInt8>) -> Bool {
        let count = bytes.count
        guard count >= 4 else { return false }
        var i = 0
        while i + 3 < count {
            if bytes[i] == 0x2E, // '.'
               (bytes[i + 1] | 0x20) == 0x61, // 'a'
               (bytes[i + 2] | 0x20) == 0x70, // 'p'
               (bytes[i + 3] | 0x20) == 0x70  // 'p'
            {
                let next = i + 4
                if next == count || bytes[next] == 0x2F { // end or '/'
                    return true
                }
            }
            i += 1
        }
        return false
    }

    private func hasHiddenPathComponent(_ bytes: UnsafeBufferPointer<UInt8>) -> Bool {
        let count = bytes.count
        if bytes[0] == 0x2E {
            return true
        }
        var i = 0
        while i + 1 < count {
            if bytes[i] == 0x2F && bytes[i + 1] == 0x2E { // "/."
                return true
            }
            i += 1
        }
        return false
    }

    private func containsASCIIBytes(
        _ haystack: UnsafeBufferPointer<UInt8>,
        _ needle: [UInt8]
    ) -> Bool {
        let nLen = needle.count
        let hLen = haystack.count
        guard nLen > 0, hLen >= nLen else { return false }
        let first = needle[0]
        let limit = hLen - nLen
        var i = 0
        while i <= limit {
            if haystack[i] == first {
                var j = 1
                while j < nLen && haystack[i + j] == needle[j] {
                    j += 1
                }
                if j == nLen {
                    return true
                }
            }
            i += 1
        }
        return false
    }
}

/// Manages a single in-process Spotlight `MDQuery` on a dedicated serial dispatch queue,
/// delivering at most one early snapshot for fast feedback plus one final snapshot on finish/cap.
private final class ActiveSpotlightSearch: @unchecked Sendable {
    private let queue: DispatchQueue
    private let trimmedQuery: String
    private let predicate: String
    private let candidateDirs: [String]
    private let homeDir: String
    private let homePrefix: String
    private let maxCandidates: Int
    private let onSnapshot: @Sendable ([FileEntry], Bool) -> Void

    private let cancelLock = NSLock()
    private var cancelled = false

    // Accessed exclusively on `queue`.
    private var filter: PathFilter?
    private var query: MDQuery?
    private var observers: [NSObjectProtocol] = []
    private var finished = false
    private var seenItems = Set<UnsafeRawPointer>()
    private var seenPaths = Set<String>()
    private var collected: [FileEntry] = []
    private var deliveredEarlySnapshot = false

    init(
        queue: DispatchQueue,
        trimmedQuery: String,
        predicate: String,
        candidateDirs: [String],
        homeDir: String,
        maxCandidates: Int,
        onSnapshot: @escaping @Sendable ([FileEntry], Bool) -> Void
    ) {
        self.queue = queue
        self.trimmedQuery = trimmedQuery
        self.predicate = predicate
        self.candidateDirs = candidateDirs
        self.homeDir = homeDir
        self.homePrefix = homeDir.hasSuffix("/") ? homeDir : homeDir + "/"
        self.maxCandidates = maxCandidates
        self.onSnapshot = onSnapshot
    }

    func start() {
        queue.async { [self] in
            guard !isCancelled else { return }

            // Resolve direct filesystem paths off the main thread so hung network mounts never freeze UI.
            if let direct = FileSearch.resolveDirectPath(trimmedQuery) {
                finished = true
                onSnapshot(direct, true)
                return
            }

            // Validate search directories off the main thread.
            let validDirs = candidateDirs.filter { dir in
                var st = stat()
                return stat(dir, &st) == 0 && (st.st_mode & S_IFMT) == S_IFDIR
            }
            self.filter = PathFilter(query: trimmedQuery, searchDirs: validDirs)

            guard !isCancelled else { return }

            let sortAttrs: CFArray = [kMDItemFSContentChangeDate] as CFArray
            guard let mdQuery = MDQueryCreate(
                kCFAllocatorDefault,
                predicate as CFString,
                nil,
                sortAttrs
            ) else {
                deliverFinal()
                return
            }

            if !validDirs.isEmpty {
                MDQuerySetSearchScope(mdQuery, validDirs as CFArray, 0)
            }
            MDQuerySetSortOptionFlagsForAttribute(
                mdQuery,
                kMDItemFSContentChangeDate,
                UInt32(kMDQueryReverseSortOrderFlag.rawValue)
            )
            MDQuerySetDispatchQueue(mdQuery, queue)
            let batchParams = MDQueryBatchingParams(
                first_max_num: 48,
                first_max_ms: 15,
                progress_max_num: 120,
                progress_max_ms: 35,
                update_max_num: 120,
                update_max_ms: 35
            )
            MDQuerySetBatchingParameters(mdQuery, batchParams)

            self.query = mdQuery
            let center = NotificationCenter.default
            let progressObs = center.addObserver(
                forName: NSNotification.Name(kMDQueryProgressNotification as String),
                object: mdQuery,
                queue: nil
            ) { [weak self] _ in
                self?.handleBatch(isFinish: false)
            }
            let finishObs = center.addObserver(
                forName: NSNotification.Name(kMDQueryDidFinishNotification as String),
                object: mdQuery,
                queue: nil
            ) { [weak self] _ in
                self?.handleBatch(isFinish: true)
            }
            self.observers = [progressObs, finishObs]

            if !MDQueryExecute(mdQuery, CFOptionFlags(0)) {
                stopOnQueue()
                deliverFinal()
            }
        }
    }

    func cancel() {
        cancelLock.lock()
        cancelled = true
        cancelLock.unlock()

        queue.async { [self] in
            stopOnQueue()
        }
    }

    private var isCancelled: Bool {
        cancelLock.lock()
        defer { cancelLock.unlock() }
        return cancelled
    }

    private func handleBatch(isFinish: Bool) {
        guard !finished else { return }
        if isCancelled {
            stopOnQueue()
            return
        }
        guard let mdQuery = query, let filter else { return }

        MDQueryDisableUpdates(mdQuery)
        let count = MDQueryGetResultCount(mdQuery)
        for idx in 0..<count {
            if collected.count >= maxCandidates || isCancelled {
                break
            }
            guard let rawPtr = MDQueryGetResultAtIndex(mdQuery, idx) else { continue }
            guard seenItems.insert(rawPtr).inserted else { continue }

            let item = Unmanaged<MDItem>.fromOpaque(rawPtr).takeUnretainedValue()
            guard let rawPath = MDItemCopyAttribute(item, kMDItemPath) as? String,
                  !rawPath.isEmpty
            else {
                continue
            }
            if filter.shouldSkip(rawPath) {
                continue
            }
            guard seenPaths.insert(rawPath).inserted else { continue }

            collected.append(
                FileSearch.makeEntryUnchecked(
                    path: rawPath,
                    isDirectory: false,
                    homeDir: homeDir,
                    homePrefix: homePrefix
                )
            )
        }
        MDQueryEnableUpdates(mdQuery)

        if isCancelled {
            stopOnQueue()
            return
        }

        if isFinish || collected.count >= maxCandidates {
            stopOnQueue()
            deliverFinal()
            return
        }

        // Emit at most one early snapshot as soon as valid matches arrive so results feel instant
        // without repeatedly churning rows before the final batch completes.
        if !deliveredEarlySnapshot && !collected.isEmpty {
            deliveredEarlySnapshot = true
            onSnapshot(collected, false)
        }
    }

    private func deliverFinal() {
        guard !isCancelled else { return }
        onSnapshot(collected, true)
    }

    private func stopOnQueue() {
        guard !finished else { return }
        finished = true
        let center = NotificationCenter.default
        for obs in observers {
            center.removeObserver(obs)
        }
        observers.removeAll()
        seenItems.removeAll()
        if let mdQuery = query {
            MDQueryStop(mdQuery)
            query = nil
        }
    }

    deinit {
        if !observers.isEmpty {
            let center = NotificationCenter.default
            for obs in observers {
                center.removeObserver(obs)
            }
        }
        if let mdQuery = query {
            MDQueryStop(mdQuery)
        }
    }
}

struct VerifiedFileBatch: Sendable {
    let verified: [SearchResult]
    let droppedPaths: Set<String>
}

@MainActor
final class FileSearch {
    nonisolated static let noisyPathFragments = [
        "/.git/",
        "/node_modules/",
        "/.build/",
        "/target/",
        "/__pycache__/",
        "/.Trash/",
        "/Library/Caches/",
        "/Library/Containers/",
        "/Library/Group Containers/",
        "/Library/Logs/",
        "/Library/Saved Application State/",
        "/Library/Application Support/",
    ]

    private let searchQueue = DispatchQueue(
        label: "com.danielhirt.glint.filesearch",
        qos: .userInitiated
    )
    private let verifyQueue = DispatchQueue(
        label: "com.danielhirt.glint.fileverify",
        qos: .userInitiated,
        attributes: .concurrent
    )
    private var debounceWorkItem: DispatchWorkItem?
    private var activeSearch: ActiveSpotlightSearch?
    private(set) var generation: UInt64 = 0
    private var verifySequence: UInt64 = 0

    func cancel() {
        generation &+= 1
        verifySequence &+= 1
        debounceWorkItem?.cancel()
        debounceWorkItem = nil
        activeSearch?.cancel()
        activeSearch = nil
    }

    /// Resolves an exact direct filesystem path (e.g. `~/Downloads` or `/etc/hosts`) via `stat()`.
    nonisolated static func resolveDirectPath(_ rawQuery: String) -> [FileEntry]? {
        let trimmed = rawQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("/") || trimmed.hasPrefix("~/") || trimmed == "~" else {
            return nil
        }
        let homeDir = NSHomeDirectory()
        let homePrefix = homeDir.hasSuffix("/") ? homeDir : homeDir + "/"
        let expanded: String
        if trimmed == "~" {
            expanded = homeDir
        } else if trimmed.hasPrefix("~/") {
            expanded = homePrefix + trimmed.dropFirst(2)
        } else {
            expanded = trimmed
        }

        var st = stat()
        guard stat(expanded, &st) == 0 else {
            return nil
        }
        let isDir = (st.st_mode & S_IFMT) == S_IFDIR
        return [
            makeEntryUnchecked(
                path: expanded,
                isDirectory: isDir,
                homeDir: homeDir,
                homePrefix: homePrefix
            ),
        ]
    }

    /// Runs an in-process progressive Spotlight query off the main thread. `onUpdate` is called
    /// at most once with an early snapshot (`isFinal == false`) and once with the final snapshot
    /// (`isFinal == true`). Direct paths run with zero debounce on `searchQueue`.
    func search(
        query: String,
        dirs: [String],
        debounce: TimeInterval = 0.03,
        onUpdate: @escaping @MainActor ([FileEntry], Bool) -> Void
    ) {
        cancel()

        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            onUpdate([], true)
            return
        }

        let isDirectPath = trimmed.hasPrefix("/") || trimmed.hasPrefix("~/") || trimmed == "~"
        let basePredicate = Self.buildMdfindQuery(for: trimmed) ?? ""
        if basePredicate.isEmpty && !isDirectPath {
            onUpdate([], true)
            return
        }

        // Exclude application bundles directly inside the Spotlight index query.
        let predicate = basePredicate.isEmpty
            ? ""
            : "\(basePredicate) && kMDItemContentTypeTree != 'com.apple.application-bundle'"
        let currentGeneration = generation
        let queue = searchQueue
        let homeDir = NSHomeDirectory()
        let effectiveDelay = isDirectPath ? 0.0 : debounce

        let work = DispatchWorkItem { [weak self] in
            guard let self, self.generation == currentGeneration else { return }

            let session = ActiveSpotlightSearch(
                queue: queue,
                trimmedQuery: trimmed,
                predicate: predicate,
                candidateDirs: dirs,
                homeDir: homeDir,
                maxCandidates: 180
            ) { [weak self] candidates, isFinal in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard let self, self.generation == currentGeneration else { return }
                        if isFinal {
                            self.activeSearch = nil
                        }
                        onUpdate(candidates, isFinal)
                    }
                }
            }
            self.activeSearch = session
            session.start()
        }
        debounceWorkItem = work

        if effectiveDelay <= 0 {
            work.perform()
        } else {
            DispatchQueue.main.asyncAfter(deadline: .now() + effectiveDelay, execute: work)
        }
    }

    /// Runs POSIX `stat()` verification off the main thread on only the ranked file winners so
    /// hung network mounts can never block UI responsiveness. Supersedes any older in-flight
    /// verification so an earlier snapshot's backfill can never overwrite a newer final batch.
    func verifyOffMain(
        _ ranked: [SearchResult],
        expectedGeneration: UInt64,
        completion: @escaping @MainActor (VerifiedFileBatch) -> Void
    ) {
        verifySequence &+= 1
        let expectedVerifySeq = verifySequence
        verifyQueue.async { [weak self] in
            let batch = Self.verifyAndEnrichBatch(ranked)
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard let self,
                          self.generation == expectedGeneration,
                          self.verifySequence == expectedVerifySeq
                    else {
                        return
                    }
                    completion(batch)
                }
            }
        }
    }

    /// Runs `stat()` on ranked file winners to drop stale Spotlight paths and populate accurate
    /// `isDirectory` metadata.
    nonisolated static func verifyAndEnrich(_ ranked: [SearchResult]) -> [SearchResult] {
        verifyAndEnrichBatch(ranked).verified
    }

    nonisolated static func verifyAndEnrichBatch(_ ranked: [SearchResult]) -> VerifiedFileBatch {
        var verified: [SearchResult] = []
        var dropped = Set<String>()
        verified.reserveCapacity(ranked.count)
        for var item in ranked {
            guard item.kind == .file, let path = item.path else {
                verified.append(item)
                continue
            }
            var st = stat()
            guard stat(path, &st) == 0 else {
                dropped.insert(path)
                continue
            }
            item.isDirectory = (st.st_mode & S_IFMT) == S_IFDIR
            verified.append(item)
        }
        return VerifiedFileBatch(verified: verified, droppedPaths: dropped)
    }

    nonisolated static func buildMdfindQuery(for rawQuery: String) -> String? {
        let tokens = rawQuery
            .split(whereSeparator: \.isWhitespace)
            .map { String($0) }
            .filter { !$0.isEmpty }
        guard !tokens.isEmpty else { return nil }

        let clauses = tokens.map { token -> String in
            let escaped = escapePredicateLiteral(token)
            return "kMDItemFSName == '*\(escaped)*'cd"
        }
        return clauses.joined(separator: " && ")
    }

    nonisolated static func shouldSkipPath(
        _ path: String,
        query: String,
        searchDirs: [String]
    ) -> Bool {
        PathFilter(query: query, searchDirs: searchDirs).shouldSkip(path)
    }

    nonisolated static func compactParentPath(
        for path: String,
        homeDir: String = NSHomeDirectory()
    ) -> String {
        let homePrefix = homeDir.hasSuffix("/") ? homeDir : homeDir + "/"
        return fastCompactParentPath(for: path, homeDir: homeDir, homePrefix: homePrefix)
    }

    nonisolated fileprivate static func makeEntryUnchecked(
        path: String,
        isDirectory: Bool,
        homeDir: String,
        homePrefix: String
    ) -> FileEntry {
        let normalized = (path.count > 1 && path.hasSuffix("/"))
            ? String(path.dropLast())
            : path
        let name: String
        if let slash = normalized.lastIndex(of: "/") {
            let tail = normalized[normalized.index(after: slash)...]
            name = tail.isEmpty ? normalized : String(tail)
        } else {
            name = normalized
        }
        let parent = fastCompactParentPath(
            for: normalized,
            homeDir: homeDir,
            homePrefix: homePrefix
        )
        return FileEntry(
            path: normalized,
            name: name,
            parent: parent,
            isDirectory: isDirectory
        )
    }

    private nonisolated static func fastCompactParentPath(
        for path: String,
        homeDir: String,
        homePrefix: String
    ) -> String {
        let normalized = (path.count > 1 && path.hasSuffix("/"))
            ? String(path.dropLast())
            : path
        let parent: Substring
        if let slash = normalized.lastIndex(of: "/") {
            parent = slash == normalized.startIndex ? "/" : normalized[..<slash]
        } else {
            parent = ""
        }

        if parent == homeDir {
            return "~"
        }
        if parent.hasPrefix(homePrefix) {
            return "~/" + parent.dropFirst(homePrefix.count)
        }
        return String(parent)
    }

    private nonisolated static func escapePredicateLiteral(_ raw: String) -> String {
        var out = String()
        out.reserveCapacity(raw.count)
        for ch in raw {
            switch ch {
            case "\\", "'", "*", "?":
                out.append("\\")
                out.append(ch)
            default:
                out.append(ch)
            }
        }
        return out
    }
}
