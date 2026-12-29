import Foundation

final class LockedProcessBox: @unchecked Sendable {
    private let lock = NSLock()
    private var process: Process?
    private var cancelled = false

    func attach(_ process: Process) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if cancelled {
            return false
        }
        self.process = process
        return true
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let proc = process
        process = nil
        lock.unlock()

        if let proc, proc.isRunning {
            proc.terminate()
        }
    }

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }
}

@MainActor
final class FileSearch {
    private nonisolated static let noisyPathFragments = [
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

    private var debounceWorkItem: DispatchWorkItem?
    private var activeBox: LockedProcessBox?
    private var generation: UInt64 = 0

    func cancel() {
        generation &+= 1
        debounceWorkItem?.cancel()
        debounceWorkItem = nil
        activeBox?.cancel()
        activeBox = nil
    }

    func search(
        query: String,
        dirs: [String],
        debounce: TimeInterval = 0.08,
        completion: @escaping @MainActor ([FileEntry]) -> Void
    ) {
        cancel()

        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            completion([])
            return
        }

        let currentGeneration = generation
        let box = LockedProcessBox()
        activeBox = box

        let isDirectPath = trimmed.hasPrefix("/") || trimmed.hasPrefix("~/") || trimmed == "~"
        let effectiveDelay = isDirectPath ? 0.0 : debounce

        let work = DispatchWorkItem { [weak self] in
            Task.detached(priority: .userInitiated) {
                let candidates = FileSearch.runSearchSync(
                    query: trimmed,
                    dirs: dirs,
                    maxCandidates: 180,
                    box: box
                )
                await MainActor.run {
                    guard let self, self.generation == currentGeneration else { return }
                    completion(candidates)
                }
            }
        }
        debounceWorkItem = work

        if effectiveDelay <= 0 {
            work.perform()
        } else {
            DispatchQueue.main.asyncAfter(deadline: .now() + effectiveDelay, execute: work)
        }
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
        if path.lowercased().hasSuffix(".app") || path.contains(".app/") {
            return true
        }

        let allowHidden = query.trimmingCharacters(in: .whitespaces).hasPrefix(".")
        if !allowHidden {
            let components = path.split(separator: "/")
            if components.contains(where: { $0.hasPrefix(".") }) {
                return true
            }
        }

        for fragment in noisyPathFragments {
            if path.contains(fragment) {
                let explicitlyScoped = searchDirs.contains { dir in
                    let normalized = dir.hasSuffix("/") ? dir : dir + "/"
                    return normalized.contains(fragment)
                }
                if !explicitlyScoped {
                    return true
                }
            }
        }

        return false
    }

    nonisolated static func compactParentPath(for path: String, homeDir: String = NSHomeDirectory()) -> String {
        let parent = URL(fileURLWithPath: path).deletingLastPathComponent().path
        if parent == homeDir {
            return "~"
        }
        let homePrefix = homeDir.hasSuffix("/") ? homeDir : homeDir + "/"
        if parent.hasPrefix(homePrefix) {
            return "~/" + parent.dropFirst(homePrefix.count)
        }
        return parent
    }

    nonisolated static func runSearchSync(
        query: String,
        dirs: [String],
        maxCandidates: Int = 180,
        box: LockedProcessBox? = nil
    ) -> [FileEntry] {
        let fm = FileManager.default
        let homeDir = NSHomeDirectory()
        var results: [FileEntry] = []
        var seen = Set<String>()

        func appendPath(_ rawPath: String) {
            guard !seen.contains(rawPath) else { return }
            var isDir: ObjCBool = false
            guard fm.fileExists(atPath: rawPath, isDirectory: &isDir) else { return }
            seen.insert(rawPath)
            let url = URL(fileURLWithPath: rawPath)
            let name = url.lastPathComponent.isEmpty ? rawPath : url.lastPathComponent
            let parent = compactParentPath(for: rawPath, homeDir: homeDir)
            results.append(
                FileEntry(
                    path: rawPath,
                    name: name,
                    parent: parent,
                    isDirectory: isDir.boolValue
                )
            )
        }

        // Direct path support (e.g. `~/Downloads` or `/etc/hosts`).
        if query.hasPrefix("/") || query.hasPrefix("~/") || query == "~" {
            let expanded = (query as NSString).expandingTildeInPath
            appendPath(expanded)
            if !results.isEmpty {
                return results
            }
        }

        guard let predicate = buildMdfindQuery(for: query) else {
            return results
        }

        let validDirs = dirs.filter { dir in
            var isDir: ObjCBool = false
            return fm.fileExists(atPath: dir, isDirectory: &isDir) && isDir.boolValue
        }

        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/mdfind")
        var args: [String] = []
        for dir in validDirs {
            args.append("-onlyin")
            args.append(dir)
        }
        args.append(predicate)
        process.arguments = args

        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        process.standardOutput = stdoutPipe
        process.standardError = stderrPipe

        if let box, !box.attach(process) {
            return []
        }

        do {
            try process.run()
        } catch {
            return results
        }

        let handle = stdoutPipe.fileHandleForReading
        var buffer = Data()

        while results.count < maxCandidates {
            if box?.isCancelled == true {
                if process.isRunning {
                    process.terminate()
                }
                break
            }
            let chunk = handle.availableData
            if chunk.isEmpty {
                break
            }
            buffer.append(chunk)

            while let newlineIdx = buffer.firstIndex(of: 0x0A) {
                let lineData = buffer[..<newlineIdx]
                buffer.removeSubrange(...newlineIdx)
                guard let line = String(data: lineData, encoding: .utf8), !line.isEmpty else {
                    continue
                }
                if shouldSkipPath(line, query: query, searchDirs: validDirs) {
                    continue
                }
                appendPath(line)
                if results.count >= maxCandidates {
                    if process.isRunning {
                        process.terminate()
                    }
                    break
                }
            }
        }

        if !buffer.isEmpty,
           results.count < maxCandidates,
           box?.isCancelled != true,
           let tail = String(data: buffer, encoding: .utf8),
           !tail.isEmpty,
           !shouldSkipPath(tail, query: query, searchDirs: validDirs)
        {
            appendPath(tail)
        }

        try? handle.close()
        process.waitUntilExit()
        return box?.isCancelled == true ? [] : results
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
