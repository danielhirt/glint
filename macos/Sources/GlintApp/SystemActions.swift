import AppKit
import Foundation

enum SystemActionOutcome: Sendable, Equatable {
    case succeeded(String)
    case cancelled(String)
    case alreadyRunning
    case failed(String)
}

struct ProcessResult: Sendable, Equatable {
    let exitCode: Int32
    let stdout: String
    let stderr: String
}

typealias ProcessRunner = @Sendable (_ executable: String, _ arguments: [String]) -> ProcessResult

protocol SystemActionHandler: Sendable {
    /// Matches `SystemAction.action_key` from `glint-core`.
    var actionKey: String { get }
    /// Whether the launcher should hide immediately before running this action
    /// (for example power commands or commands that surface dialogs in other apps).
    var hidesPanelBeforeRun: Bool { get }
    func execute() async -> SystemActionOutcome
}

extension SystemActionHandler {
    var hidesPanelBeforeRun: Bool { false }
}

enum SystemActionIcons {
    @MainActor
    private static var cache: [String: NSImage] = [:]

    @MainActor
    static func image(for semanticName: String?, pointSize: CGFloat = 11.5) -> NSImage? {
        let symbolName: String
        switch semanticName {
        case "trash":
            symbolName = "trash"
        case "sleep":
            symbolName = "moon.zzz"
        case "close_all":
            symbolName = "xmark.rectangle.on.rectangle"
        default:
            symbolName = "bolt.circle"
        }
        let cacheKey = "\(symbolName)@\(pointSize)"
        if let cached = cache[cacheKey] {
            return cached
        }
        guard let img = NSImage(
            systemSymbolName: symbolName,
            accessibilityDescription: semanticName ?? "System Action"
        )?.withSymbolConfiguration(.init(pointSize: pointSize, weight: .semibold)) else {
            return nil
        }
        cache[cacheKey] = img
        return img
    }
}

/// Modular registry mapping platform-agnostic `action_key` values to macOS handlers.
/// Add new system actions by implementing `SystemActionHandler` and registering it here.
@MainActor
final class SystemActionExecutor {
    private var handlers: [String: any SystemActionHandler] = [:]
    private var inFlightKeys: Set<String> = []

    static func makeDefault() -> SystemActionExecutor {
        let executor = SystemActionExecutor()
        executor.register(EmptyTrashActionHandler())
        executor.register(SleepActionHandler())
        executor.register(CloseAllAppsActionHandler())
        return executor
    }

    var registeredActionKeys: [String] {
        Array(handlers.keys).sorted()
    }

    func register(_ handler: any SystemActionHandler) {
        handlers[handler.actionKey] = handler
    }

    func supports(actionKey: String) -> Bool {
        handlers[actionKey] != nil
    }

    func hidesPanelBeforeRun(actionKey: String) -> Bool {
        handlers[actionKey]?.hidesPanelBeforeRun ?? false
    }

    func isRunning(actionKey: String) -> Bool {
        inFlightKeys.contains(actionKey)
    }

    func execute(actionKey: String) async -> SystemActionOutcome {
        guard let handler = handlers[actionKey] else {
            return .failed("Unsupported system action '\(actionKey)'")
        }
        guard !inFlightKeys.contains(actionKey) else {
            return .alreadyRunning
        }

        inFlightKeys.insert(actionKey)
        defer { inFlightKeys.remove(actionKey) }
        return await handler.execute()
    }
}

// MARK: - Shared subprocess runner

private final class DataBox: @unchecked Sendable {
    var data = Data()
}

enum SubprocessSupport {
    /// Runs an executable directly without a shell, draining stdout and stderr concurrently
    /// so child processes with large output can never deadlock on full pipe buffers.
    static let liveRunner: ProcessRunner = { executable, arguments in
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = arguments

        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        process.standardOutput = stdoutPipe
        process.standardError = stderrPipe

        do {
            try process.run()
        } catch {
            return ProcessResult(
                exitCode: -1,
                stdout: "",
                stderr: error.localizedDescription
            )
        }

        let stdoutBox = DataBox()
        let stderrBox = DataBox()
        let group = DispatchGroup()

        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            stdoutBox.data = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
            group.leave()
        }

        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            stderrBox.data = stderrPipe.fileHandleForReading.readDataToEndOfFile()
            group.leave()
        }

        process.waitUntilExit()
        group.wait()

        return ProcessResult(
            exitCode: process.terminationStatus,
            stdout: String(data: stdoutBox.data, encoding: .utf8)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
            stderr: String(data: stderrBox.data, encoding: .utf8)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        )
    }
}

// MARK: - Built-in macOS handlers

struct EmptyTrashActionHandler: SystemActionHandler {
    let actionKey = "empty_trash"
    let hidesPanelBeforeRun = false
    private let runProcess: ProcessRunner

    init(runProcess: @escaping ProcessRunner = SubprocessSupport.liveRunner) {
        self.runProcess = runProcess
    }

    func execute() async -> SystemActionOutcome {
        let runner = runProcess
        let script = """
            tell application "Finder"
                with timeout of 300 seconds
                    if (count of items of trash) is 0 then
                        return "empty"
                    else
                        empty trash
                        return "emptied"
                    end if
                end timeout
            end tell
            """
        let result = await Task.detached(priority: .userInitiated) {
            runner("/usr/bin/osascript", ["-e", script])
        }.value

        if result.exitCode == 0 {
            if result.stdout == "empty" {
                return .succeeded("Trash is already empty")
            }
            return .succeeded("Emptied Trash")
        }

        if result.stderr.contains("-128")
            || result.stderr.localizedCaseInsensitiveContains("user canceled")
        {
            return .cancelled("Canceled emptying Trash")
        }

        if result.stderr.contains("-1743")
            || result.stderr.localizedCaseInsensitiveContains("not authorized")
        {
            return .failed("Allow Finder automation in System Settings to empty Trash")
        }

        if result.stderr.contains("-1712")
            || result.stderr.localizedCaseInsensitiveContains("timed out")
        {
            return .failed("Timed out waiting for Finder to finish emptying Trash")
        }

        let detail = result.stderr.isEmpty ? "exit code \(result.exitCode)" : result.stderr
        return .failed("Failed to empty Trash: \(detail)")
    }
}

struct SleepActionHandler: SystemActionHandler {
    let actionKey = "sleep"
    let hidesPanelBeforeRun = true
    private let delayNanoseconds: UInt64
    private let runProcess: ProcessRunner

    init(
        delayNanoseconds: UInt64 = 250_000_000,
        runProcess: @escaping ProcessRunner = SubprocessSupport.liveRunner
    ) {
        self.delayNanoseconds = delayNanoseconds
        self.runProcess = runProcess
    }

    func execute() async -> SystemActionOutcome {
        // Brief pause so releasing the Return key does not immediately wake the Mac.
        if delayNanoseconds > 0 {
            try? await Task.sleep(nanoseconds: delayNanoseconds)
        }

        let runner = runProcess
        let result = await Task.detached(priority: .userInitiated) {
            runner("/usr/bin/pmset", ["sleepnow"])
        }.value

        if result.exitCode == 0 {
            return .succeeded("Putting computer to sleep…")
        }
        let detail = result.stderr.isEmpty ? "exit code \(result.exitCode)" : result.stderr
        return .failed("Failed to sleep: \(detail)")
    }
}

struct RunningAppDescriptor: Sendable {
    let pid: Int32
    let bundleIdentifier: String?
    let name: String
    let terminate: @MainActor @Sendable () -> Bool
}

struct CloseAllAppsActionHandler: SystemActionHandler {
    let actionKey = "close_all_apps"
    let hidesPanelBeforeRun = true

    private static let protectedBundleIDs: Set<String> = [
        "com.apple.finder",
    ]

    private let appListProvider: @MainActor @Sendable () -> [RunningAppDescriptor]
    private let selfPIDProvider: @Sendable () -> Int32
    private let selfBundleIDProvider: @Sendable () -> String?

    init(
        appListProvider: @escaping @MainActor @Sendable () -> [RunningAppDescriptor] = CloseAllAppsActionHandler.liveRunningApps,
        selfPIDProvider: @escaping @Sendable () -> Int32 = { ProcessInfo.processInfo.processIdentifier },
        selfBundleIDProvider: @escaping @Sendable () -> String? = { Bundle.main.bundleIdentifier }
    ) {
        self.appListProvider = appListProvider
        self.selfPIDProvider = selfPIDProvider
        self.selfBundleIDProvider = selfBundleIDProvider
    }

    @MainActor
    private static func liveRunningApps() -> [RunningAppDescriptor] {
        NSWorkspace.shared.runningApplications
            .filter { $0.activationPolicy == .regular }
            .map { app in
                RunningAppDescriptor(
                    pid: app.processIdentifier,
                    bundleIdentifier: app.bundleIdentifier,
                    name: app.localizedName ?? "App",
                    terminate: { app.terminate() }
                )
            }
    }

    func execute() async -> SystemActionOutcome {
        let selfPID = selfPIDProvider()
        let selfBundleID = selfBundleIDProvider()
        let provider = appListProvider

        let summary = await MainActor.run { () -> (total: Int, requested: Int, failedNames: [String]) in
            let candidates = provider().filter { app in
                if app.pid == selfPID { return false }
                if let bid = app.bundleIdentifier {
                    if let selfBundleID, bid == selfBundleID { return false }
                    if Self.protectedBundleIDs.contains(bid.lowercased()) { return false }
                }
                return true
            }

            var requested = 0
            var failedNames: [String] = []
            for app in candidates {
                if app.terminate() {
                    requested += 1
                } else {
                    failedNames.append(app.name)
                }
            }
            return (candidates.count, requested, failedNames)
        }

        if summary.total == 0 {
            return .succeeded("No running applications to close")
        }

        if !summary.failedNames.isEmpty {
            let names = summary.failedNames.joined(separator: ", ")
            if summary.requested == 0 {
                return .failed("Could not quit: \(names)")
            }
            return .failed("Asked \(summary.requested) to quit; refused: \(names)")
        }

        if summary.requested == 1 {
            return .succeeded("Asked 1 application to quit")
        }
        return .succeeded("Asked \(summary.requested) applications to quit")
    }
}
