import Foundation
import XCTest
@testable import GlintApp

private struct MockSystemActionHandler: SystemActionHandler {
    let actionKey: String
    let hidesPanelBeforeRun: Bool
    let outcome: SystemActionOutcome

    init(
        actionKey: String,
        hidesPanelBeforeRun: Bool = false,
        outcome: SystemActionOutcome
    ) {
        self.actionKey = actionKey
        self.hidesPanelBeforeRun = hidesPanelBeforeRun
        self.outcome = outcome
    }

    func execute() async -> SystemActionOutcome {
        outcome
    }
}

private struct SlowSystemActionHandler: SystemActionHandler {
    let actionKey: String
    let delayNanoseconds: UInt64

    func execute() async -> SystemActionOutcome {
        try? await Task.sleep(nanoseconds: delayNanoseconds)
        return .succeeded("Done")
    }
}

final class SystemActionsTests: XCTestCase {
    @MainActor
    func testDefaultExecutorCoversEveryCoreBuiltinActionAndSupportsExtension() async {
        let bridge = CoreBridge()
        let executor = SystemActionExecutor.makeDefault()

        let builtinKeys = bridge.builtinActionKeys()
        XCTAssertFalse(builtinKeys.isEmpty)
        for key in builtinKeys {
            XCTAssertTrue(
                executor.supports(actionKey: key),
                "Missing macOS SystemActionHandler for core built-in action '\(key)'"
            )
        }

        XCTAssertFalse(executor.hidesPanelBeforeRun(actionKey: "empty_trash"))
        XCTAssertTrue(executor.hidesPanelBeforeRun(actionKey: "sleep"))
        XCTAssertTrue(executor.hidesPanelBeforeRun(actionKey: "close_all_apps"))

        executor.register(
            MockSystemActionHandler(
                actionKey: "custom_action",
                hidesPanelBeforeRun: true,
                outcome: .succeeded("Custom done")
            )
        )
        XCTAssertTrue(executor.supports(actionKey: "custom_action"))
        XCTAssertTrue(executor.hidesPanelBeforeRun(actionKey: "custom_action"))
        let customOutcome = await executor.execute(actionKey: "custom_action")
        XCTAssertEqual(customOutcome, .succeeded("Custom done"))

        let unknown = await executor.execute(actionKey: "missing")
        XCTAssertEqual(unknown, .failed("Unsupported system action 'missing'"))
    }

    @MainActor
    func testExecutorRejectsConcurrentDuplicateRun() async {
        let executor = SystemActionExecutor()
        executor.register(SlowSystemActionHandler(actionKey: "slow_op", delayNanoseconds: 120_000_000))

        async let first = executor.execute(actionKey: "slow_op")
        try? await Task.sleep(nanoseconds: 20_000_000)
        XCTAssertTrue(executor.isRunning(actionKey: "slow_op"))

        let duplicate = await executor.execute(actionKey: "slow_op")
        XCTAssertEqual(duplicate, .alreadyRunning)

        let firstResult = await first
        XCTAssertEqual(firstResult, .succeeded("Done"))
        XCTAssertFalse(executor.isRunning(actionKey: "slow_op"))
    }

    func testEmptyTrashHandlerHandlesAllOutcomes() async {
        let emptied = EmptyTrashActionHandler { executable, _ in
            XCTAssertEqual(executable, "/usr/bin/osascript")
            return ProcessResult(exitCode: 0, stdout: "emptied", stderr: "")
        }
        let r1 = await emptied.execute()
        XCTAssertEqual(r1, .succeeded("Emptied Trash"))

        let alreadyEmpty = EmptyTrashActionHandler { _, _ in
            ProcessResult(exitCode: 0, stdout: "empty", stderr: "")
        }
        let r2 = await alreadyEmpty.execute()
        XCTAssertEqual(r2, .succeeded("Trash is already empty"))

        let denied = EmptyTrashActionHandler { _, _ in
            ProcessResult(exitCode: 1, stdout: "", stderr: "Not authorized to send Apple events to Finder. (-1743)")
        }
        let r3 = await denied.execute()
        XCTAssertEqual(r3, .failed("Allow Finder automation in System Settings to empty Trash"))

        let cancelled = EmptyTrashActionHandler { _, _ in
            ProcessResult(exitCode: 1, stdout: "", stderr: "execution error: User canceled. (-128)")
        }
        let r4 = await cancelled.execute()
        XCTAssertEqual(r4, .cancelled("Canceled emptying Trash"))

        let timedOut = EmptyTrashActionHandler { _, _ in
            ProcessResult(exitCode: 1, stdout: "", stderr: "execution error: Finder got an error: AppleEvent timed out. (-1712)")
        }
        let r5 = await timedOut.execute()
        XCTAssertEqual(r5, .failed("Timed out waiting for Finder to finish emptying Trash"))

        let genericFailure = EmptyTrashActionHandler { _, _ in
            ProcessResult(exitCode: 2, stdout: "", stderr: "unexpected error")
        }
        let r6 = await genericFailure.execute()
        XCTAssertEqual(r6, .failed("Failed to empty Trash: unexpected error"))
    }

    func testSleepHandlerSuccessAndFailure() async {
        let handler = SleepActionHandler(delayNanoseconds: 0) { executable, args in
            XCTAssertEqual(executable, "/usr/bin/pmset")
            XCTAssertEqual(args, ["sleepnow"])
            return ProcessResult(exitCode: 0, stdout: "", stderr: "")
        }
        let outcome = await handler.execute()
        XCTAssertEqual(outcome, .succeeded("Putting computer to sleep…"))

        let failing = SleepActionHandler(delayNanoseconds: 0) { _, _ in
            ProcessResult(exitCode: 1, stdout: "", stderr: "sleep prevented")
        }
        let err = await failing.execute()
        XCTAssertEqual(err, .failed("Failed to sleep: sleep prevented"))
    }

    @MainActor
    func testCloseAllAppsHandlesExclusionsNilBundleIDNoCandidatesAndRefusals() async {
        var terminated: [String] = []
        let apps: [RunningAppDescriptor] = [
            RunningAppDescriptor(
                pid: 100,
                bundleIdentifier: "com.danielhirt.glint",
                name: "Glint",
                terminate: {
                    terminated.append("Glint")
                    return true
                }
            ),
            RunningAppDescriptor(
                pid: 101,
                bundleIdentifier: "com.apple.finder",
                name: "Finder",
                terminate: {
                    terminated.append("Finder")
                    return true
                }
            ),
            RunningAppDescriptor(
                pid: 102,
                bundleIdentifier: "com.apple.Safari",
                name: "Safari",
                terminate: {
                    terminated.append("Safari")
                    return true
                }
            ),
            RunningAppDescriptor(
                pid: 103,
                bundleIdentifier: nil,
                name: "UnnamedTool",
                terminate: {
                    terminated.append("UnnamedTool")
                    return true
                }
            ),
        ]

        let handler = CloseAllAppsActionHandler(
            appListProvider: { apps },
            selfPIDProvider: { 100 },
            selfBundleIDProvider: { "com.danielhirt.glint" }
        )
        let outcome = await handler.execute()
        XCTAssertEqual(terminated, ["Safari", "UnnamedTool"])
        XCTAssertEqual(outcome, .succeeded("Asked 2 applications to quit"))

        // Zero eligible candidates -> clean success message
        let noneHandler = CloseAllAppsActionHandler(
            appListProvider: { [apps[0], apps[1]] },
            selfPIDProvider: { 100 },
            selfBundleIDProvider: { "com.danielhirt.glint" }
        )
        let noneOutcome = await noneHandler.execute()
        XCTAssertEqual(noneOutcome, .succeeded("No running applications to close"))

        // Every app refuses -> failure naming the refusing apps (not "No running applications")
        let refusingApps: [RunningAppDescriptor] = [
            RunningAppDescriptor(pid: 201, bundleIdentifier: "com.example.A", name: "Editor", terminate: { false }),
            RunningAppDescriptor(pid: 202, bundleIdentifier: "com.example.B", name: "Terminal", terminate: { false }),
        ]
        let refusedHandler = CloseAllAppsActionHandler(
            appListProvider: { refusingApps },
            selfPIDProvider: { 100 },
            selfBundleIDProvider: { "com.danielhirt.glint" }
        )
        let refusedOutcome = await refusedHandler.execute()
        XCTAssertEqual(refusedOutcome, .failed("Could not quit: Editor, Terminal"))

        // Partial refusal -> failure reporting both counts and refusing app names
        let partialApps: [RunningAppDescriptor] = [
            RunningAppDescriptor(pid: 301, bundleIdentifier: "com.example.Ok", name: "Notes", terminate: { true }),
            RunningAppDescriptor(pid: 302, bundleIdentifier: "com.example.No", name: "Xcode", terminate: { false }),
        ]
        let partialHandler = CloseAllAppsActionHandler(
            appListProvider: { partialApps },
            selfPIDProvider: { 100 },
            selfBundleIDProvider: { "com.danielhirt.glint" }
        )
        let partialOutcome = await partialHandler.execute()
        XCTAssertEqual(partialOutcome, .failed("Asked 1 to quit; refused: Xcode"))
    }

    @MainActor
    func testCoreBridgeFiltersActionsBySupportedKeys() {
        let bridge = CoreBridge()
        bridge.setSupportedActions(["close_all_apps"])

        let closeAll = bridge.search("close all")
        XCTAssertEqual(closeAll.first?.kind, .systemAction)
        XCTAssertEqual(closeAll.first?.actionKey, "close_all_apps")
        XCTAssertEqual(closeAll.first?.requiresConfirmation, true)
        XCTAssertNotNil(closeAll.first?.confirmation)

        // Unsupported keys must not appear in search results
        let sleep = bridge.search("sleep")
        XCTAssertTrue(sleep.allSatisfy { $0.actionKey != "sleep" })
    }

    @MainActor
    func testConfirmationGuardBlocksImmediateKeyboardDoubleTapAndBumpsSessionToken() {
        let controller = LauncherPanelController()
        let bridge = CoreBridge()
        let closeAll = bridge.search("close all").first!
        let confirmation = closeAll.confirmation!

        var confirmed: [SearchResult] = []
        controller.onConfirmAction = { result in
            confirmed.append(result)
        }

        let initialToken = controller.sessionToken
        controller.showActionConfirmation(for: closeAll, confirmation: confirmation, guardDelay: 0.30)
        XCTAssertGreaterThan(controller.sessionToken, initialToken)

        // Immediate keyboard Return within 300ms guard must be ignored.
        XCTAssertFalse(controller.confirmPendingAction(fromKeyboard: true))
        XCTAssertTrue(confirmed.isEmpty)

        // Explicit button click (non-keyboard) confirms immediately and exits prompt cleanly.
        let tokenBeforeConfirm = controller.sessionToken
        XCTAssertTrue(controller.confirmPendingAction(fromKeyboard: false))
        XCTAssertEqual(confirmed.count, 1)
        XCTAssertEqual(confirmed.first?.actionKey, "close_all_apps")
        XCTAssertGreaterThan(controller.sessionToken, tokenBeforeConfirm)

        controller.hide()
    }
}
