import AppKit

@MainActor
public final class AppDelegate: NSObject, NSApplicationDelegate {
    private let core = CoreBridge()
    private let discovery = AppDiscovery()
    private let fileSearch = FileSearch()
    private let systemActions = SystemActionExecutor.makeDefault()
    private let hotkeyManager = HotkeyManager()
    private let pasteService = PasteService()
    private var panelControllerStorage: LauncherPanelController?

    private var statusItem: NSStatusItem?
    private var cachedSnapshot: ConfigSnapshot?
    private var cachedAppDirs: [String] = []
    private var cachedFileSearchDirs: [String] = []
    private var lastLoadedCatalog: [AppEntry] = []
    private var knownRunningIDs = Set<String>()
    private var directPathPlaceholderWorkItem: DispatchWorkItem?
    private var activeHotkey: HotkeySpec?
    private var hotkeyWarning: String?
    private var pendingActionError: String?
    private var currentFallbackMode: FallbackMode = .files
    private var currentMaxResults: Int = 8
    private var previousApp: NSRunningApplication?
    private var pendingDeleteSnippetID: String?
    private var pendingDeleteResetWorkItem: DispatchWorkItem?
    private var workspaceObservers: [NSObjectProtocol] = []
    private var sigIntSource: DispatchSourceSignal?
    private var sigTermSource: DispatchSourceSignal?

    private var panelController: LauncherPanelController {
        if let existing = panelControllerStorage {
            return existing
        }
        let controller = LauncherPanelController()
        wirePanelCallbacks(controller)
        if let snapshot = cachedSnapshot {
            controller.applyAppearance(snapshot.config.appearance)
        }
        panelControllerStorage = controller
        return controller
    }

    public override init() {
        super.init()
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        setupSignalHandlers()
        core.setSupportedActions(systemActions.registeredActionKeys)

        let snapshot = core.configSnapshot()
        applyConfigSnapshot(snapshot)
        observeWorkspaceNotifications()

        // Hydrate discovered apps from disk cache in <1 ms if directory mtimes still match,
        // and kick off an off-main scan only when missing/stale so startup never blocks.
        discovery.configureCacheDirectory(fromFrecencyFile: snapshot.frecencyFile)
        if let hydrated = discovery.loadCacheIfValid(dirs: cachedAppDirs) {
            lastLoadedCatalog = hydrated
            core.setApps(hydrated)
            syncRunningApps()
            prewarmAppIcons()
        } else {
            // Sync already-running apps immediately so switching works even before scan finishes.
            syncRunningApps()
            triggerBackgroundAppRefresh(force: true)
        }

        // Pre-warm the lightweight search panel on the next run-loop turn so the very first
        // hotkey press doesn't pay NSPanel / NSVisualEffectView construction latency.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            _ = self.panelController
        }

        if let warning = combinedWarning(coreWarning: snapshot.warning) {
            fputs("Glint: \(warning)\n", stderr)
        }
    }

    public func applicationWillTerminate(_ notification: Notification) {
        fileSearch.cancel()
        hotkeyManager.unregister()
        let center = NSWorkspace.shared.notificationCenter
        for observer in workspaceObservers {
            center.removeObserver(observer)
        }
        workspaceObservers.removeAll()
        core.flushFrecency()
    }

    private func setupSignalHandlers() {
        signal(SIGINT, SIG_IGN)
        signal(SIGTERM, SIG_IGN)

        let intSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
        intSource.setEventHandler { NSApp.terminate(nil) }
        intSource.resume()
        sigIntSource = intSource

        let termSource = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        termSource.setEventHandler { NSApp.terminate(nil) }
        termSource.resume()
        sigTermSource = termSource
    }

    private func observeWorkspaceNotifications() {
        let selfPID = ProcessInfo.processInfo.processIdentifier
        let center = NSWorkspace.shared.notificationCenter

        if let current = NSWorkspace.shared.frontmostApplication,
           current.processIdentifier != selfPID,
           let id = AppDiscovery.stableID(for: current)
        {
            core.recordActivation(appID: id)
        }

        let activateObs = center.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            guard let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
                  app.processIdentifier != selfPID
            else {
                return
            }
            MainActor.assumeIsolated {
                guard let self, let id = AppDiscovery.stableID(for: app) else { return }
                self.core.recordActivation(appID: id)
                if !self.knownRunningIDs.contains(id) {
                    self.syncRunningApps()
                }
            }
        }

        let launchObs = center.addObserver(
            forName: NSWorkspace.didLaunchApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            guard let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
                  app.activationPolicy == .regular,
                  app.processIdentifier != selfPID
            else {
                return
            }
            MainActor.assumeIsolated {
                self?.syncRunningApps()
            }
        }

        let terminateObs = center.addObserver(
            forName: NSWorkspace.didTerminateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            guard let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
                  app.activationPolicy == .regular,
                  app.processIdentifier != selfPID
            else {
                return
            }
            MainActor.assumeIsolated {
                self?.syncRunningApps()
            }
        }

        workspaceObservers = [activateObs, launchObs, terminateObs]
    }

    private func wirePanelCallbacks(_ controller: LauncherPanelController) {
        controller.iconProvider = { [weak self] path, kind, isDirectory in
            self?.discovery.icon(forPath: path, kind: kind, isDirectory: isDirectory) ?? NSImage()
        }

        controller.onQueryChanged = { [weak self] query in
            self?.clearPendingDelete()
            self?.handleQueryChanged(query)
        }

        controller.onSelectionChanged = { [weak self] in
            self?.clearPendingDelete()
        }

        controller.onPrimaryAction = { [weak self] result in
            self?.clearPendingDelete()
            self?.executePrimary(result)
        }

        controller.onSecondaryAction = { [weak self] result in
            self?.clearPendingDelete()
            self?.executeSecondary(result)
        }

        controller.onReloadRequested = { [weak self] in
            self?.clearPendingDelete()
            self?.reloadAll(showStatus: true)
        }

        controller.onCreateSnippetRequested = { [weak self] in
            self?.openNewSnippetEditor()
        }

        controller.onEditSnippetRequested = { [weak self] result in
            self?.openEditSnippetEditor(for: result)
        }

        controller.onDeleteSnippetRequested = { [weak self] result in
            self?.requestDeleteSnippet(id: result.id, name: result.title, fromEditor: false)
        }

        controller.onSaveSnippet = { [weak self] editingID, name, keyword, content in
            self?.saveSnippet(editingID: editingID, name: name, keyword: keyword, content: content)
        }

        controller.onDeleteEditingSnippet = { [weak self] snippetID in
            guard let self else { return }
            let name = self.core.getSnippet(id: snippetID)?.name ?? "snippet"
            self.requestDeleteSnippet(id: snippetID, name: name, fromEditor: true)
        }

        controller.onConfirmAction = { [weak self] result in
            self?.runSystemAction(result)
        }

        controller.onDismissed = { [weak self] in
            self?.clearPendingDelete()
            self?.cancelDirectPathPlaceholder()
            self?.fileSearch.cancel()
        }
    }

    private func applyConfigSnapshot(_ snapshot: ConfigSnapshot) {
        cachedSnapshot = snapshot
        currentFallbackMode = snapshot.config.fallback.mode
        currentMaxResults = snapshot.config.appearance.maxResults
        cachedAppDirs = core.effectiveAppDirs(defaults: AppDiscovery.defaultAppDirs)
        cachedFileSearchDirs = core.effectiveFileSearchDirs()

        if activeHotkey != snapshot.parsedHotkey {
            let registered = hotkeyManager.register(spec: snapshot.parsedHotkey) { [weak self] in
                self?.togglePanel()
            }
            if registered {
                activeHotkey = snapshot.parsedHotkey
                hotkeyWarning = nil
            } else {
                let message = "failed to register hotkey '\(snapshot.config.hotkey)'"
                hotkeyWarning = message
                fputs("Glint: \(message)\n", stderr)
            }
        } else {
            hotkeyWarning = nil
        }

        panelControllerStorage?.applyAppearance(snapshot.config.appearance)
        updateMenuBarItem(visible: snapshot.config.appearance.showMenuBarIcon)
    }

    private func syncRunningApps() {
        let running = discovery.runningAppSnapshot()
        knownRunningIDs = Set(running.runningIDs)
        core.setRunningApps(runningIDs: running.runningIDs, extraRunning: running.extraRunning)
    }

    private func triggerBackgroundAppRefresh(force: Bool) {
        discovery.refreshInBackground(dirs: cachedAppDirs, force: force) { [weak self] entries in
            guard let self else { return }
            let catalogChanged = entries != self.lastLoadedCatalog
            if catalogChanged {
                self.lastLoadedCatalog = entries
                self.core.setApps(entries)
                self.syncRunningApps()
                self.prewarmAppIcons()
            }
            if catalogChanged, let controller = self.panelControllerStorage, controller.isVisible {
                self.refreshVisibleResultsInPlace(query: controller.currentQuery)
            }
        }
    }

    private func refreshVisibleResultsInPlace(query: String) {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let instant = core.search(query)

        if trimmed.isEmpty {
            panelController.updateResults(
                instant,
                sectionTitle: instant.isEmpty ? nil : "Suggestions",
                preserveSelection: true
            )
            return
        }

        if trimmed.hasPrefix(";") {
            panelController.updateResults(
                instant,
                sectionTitle: instant.isEmpty ? nil : "Snippets",
                preserveSelection: true
            )
            return
        }

        let hasAppMatch = instant.contains(where: { $0.kind == .app })
        if hasAppMatch {
            fileSearch.cancel()
            panelController.updateResults(instant, preserveSelection: true)
        }
    }

    /// Pre-warms top suggested app icons first, then the rest of the catalog at utility priority
    /// (~12 KB per 56×56 bitmap) so typed app queries never pay cold `.icns` decoding on main.
    private func prewarmAppIcons() {
        let suggested = core.search("").compactMap { item -> String? in
            item.kind == .app ? item.path : nil
        }
        var seen = Set(suggested)
        var orderedPaths = suggested
        orderedPaths.reserveCapacity(lastLoadedCatalog.count)
        for app in lastLoadedCatalog where seen.insert(app.path).inserted {
            orderedPaths.append(app.path)
        }
        discovery.prewarmIcons(forPaths: orderedPaths)
    }

    private func combinedWarning(coreWarning: String?) -> String? {
        let parts = [coreWarning, hotkeyWarning].compactMap { $0 }.filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: "; ")
    }

    private func updateMenuBarItem(visible: Bool) {
        if visible {
            guard statusItem == nil else { return }
            let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
            if let button = item.button {
                button.image = NSImage(
                    systemSymbolName: "sparkle",
                    accessibilityDescription: "Glint"
                )
            }

            let menu = NSMenu()
            menu.addItem(
                withTitle: "Open Glint",
                action: #selector(menuOpenGlint),
                keyEquivalent: ""
            )
            menu.addItem(
                withTitle: "New Snippet…",
                action: #selector(menuNewSnippet),
                keyEquivalent: "n"
            )
            menu.addItem(
                withTitle: "Reload Config & Apps",
                action: #selector(menuReload),
                keyEquivalent: "r"
            )
            menu.addItem(
                withTitle: "Open Config Folder",
                action: #selector(menuOpenConfigFolder),
                keyEquivalent: ""
            )
            menu.addItem(.separator())
            menu.addItem(
                withTitle: "Quit Glint",
                action: #selector(menuQuit),
                keyEquivalent: "q"
            )

            for entry in menu.items {
                entry.target = self
            }
            item.menu = menu
            statusItem = item
        } else if let existing = statusItem {
            NSStatusBar.system.removeStatusItem(existing)
            statusItem = nil
        }
    }

    private func togglePanel() {
        if let controller = panelControllerStorage, controller.isVisible {
            controller.hide()
            return
        }
        openPanel()
    }

    private func openPanel() {
        clearPendingDelete()
        fileSearch.cancel()

        let front = NSWorkspace.shared.frontmostApplication
        if front?.processIdentifier != ProcessInfo.processInfo.processIdentifier {
            previousApp = front
        }

        let frontmostID = previousApp.flatMap { AppDiscovery.stableID(for: $0) }
        core.setFrontmostApp(appID: frontmostID)

        let report = core.reloadIfChanged()
        if report.configReloaded {
            let snapshot = core.configSnapshot()
            applyConfigSnapshot(snapshot)
            discovery.configureCacheDirectory(fromFrecencyFile: snapshot.frecencyFile)
            triggerBackgroundAppRefresh(force: true)
        } else if discovery.needsRescan(for: cachedAppDirs, includePeriodicTTL: true) {
            triggerBackgroundAppRefresh(force: false)
        }

        let initial = core.search("")
        panelController.show(initialResults: initial)

        if let actionError = pendingActionError {
            pendingActionError = nil
            panelController.showTransientStatus(actionError, duration: 4.5)
        } else if let warning = combinedWarning(coreWarning: report.warning) {
            panelController.showTransientStatus("Warning: \(warning)", duration: 4.5)
        }
    }

    private func openNewSnippetEditor() {
        clearPendingDelete()
        fileSearch.cancel()

        let report = core.reloadIfChanged()
        if report.configReloaded {
            let snapshot = core.configSnapshot()
            applyConfigSnapshot(snapshot)
            discovery.configureCacheDirectory(fromFrecencyFile: snapshot.frecencyFile)
            triggerBackgroundAppRefresh(force: true)
        }

        // If the user typed `;something` with no match, prefill that text as the new snippet name.
        var prefilled: String?
        if let controller = panelControllerStorage, controller.isVisible {
            let trimmed = controller.currentQuery.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.hasPrefix(";") {
                let candidate = String(trimmed.dropFirst()).trimmingCharacters(in: .whitespaces)
                if !candidate.isEmpty {
                    prefilled = candidate
                }
            }
        }
        panelController.showSnippetEditor(editing: nil, prefilledName: prefilled)
    }

    private func openEditSnippetEditor(for result: SearchResult) {
        clearPendingDelete()
        fileSearch.cancel()

        guard let record = core.getSnippet(id: result.id) else {
            panelController.showTransientStatus("Snippet not found", duration: 2.0)
            return
        }
        panelController.showSnippetEditor(editing: record)
    }

    private func saveSnippet(editingID: String?, name: String, keyword: String?, content: String) {
        clearPendingDelete()
        let result: Result<SnippetRecord, CoreError>
        if let editingID {
            result = core.updateSnippet(id: editingID, name: name, keyword: keyword, content: content)
        } else {
            result = core.createSnippet(name: name, keyword: keyword, content: content)
        }

        switch result {
        case .success(let saved):
            let wasEmptyQuery = panelController.currentQuery
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .isEmpty
            // When creating from an empty search field, switch to `;` so the new snippet is immediately visible.
            let nextQuery: String? = (editingID == nil && wasEmptyQuery) ? ";" : nil
            panelController.exitSnippetEditor(setQuery: nextQuery)
            let verb = editingID == nil ? "Created" : "Saved"
            panelController.showTransientStatus("\(verb) '\(saved.name)'", duration: 2.2)

        case .failure(let error):
            panelController.showTransientStatus("Save failed: \(error.message)", duration: 3.5)
        }
    }

    private func requestDeleteSnippet(id: String, name: String, fromEditor: Bool) {
        if pendingDeleteSnippetID == id {
            clearPendingDelete()
            switch core.deleteSnippet(id: id) {
            case .success(true):
                if fromEditor {
                    panelController.exitSnippetEditor()
                } else {
                    handleQueryChanged(panelController.currentQuery)
                }
                panelController.showTransientStatus("Deleted '\(name)'", duration: 2.2)

            case .success(false):
                panelController.showTransientStatus("Snippet already removed", duration: 2.0)

            case .failure(let error):
                panelController.showTransientStatus("Delete failed: \(error.message)", duration: 3.5)
            }
            return
        }

        pendingDeleteSnippetID = id
        pendingDeleteResetWorkItem?.cancel()
        panelController.showTransientStatus("Press ⌘⌫ again to delete '\(name)'", duration: 3.0)
        let reset = DispatchWorkItem { [weak self] in
            self?.pendingDeleteSnippetID = nil
            self?.pendingDeleteResetWorkItem = nil
        }
        pendingDeleteResetWorkItem = reset
        DispatchQueue.main.asyncAfter(deadline: .now() + 3.0, execute: reset)
    }

    private func clearPendingDelete() {
        pendingDeleteSnippetID = nil
        pendingDeleteResetWorkItem?.cancel()
        pendingDeleteResetWorkItem = nil
    }

    private func cancelDirectPathPlaceholder() {
        directPathPlaceholderWorkItem?.cancel()
        directPathPlaceholderWorkItem = nil
    }

    private func handleQueryChanged(_ query: String) {
        cancelDirectPathPlaceholder()
        fileSearch.cancel()

        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let instant = core.search(query)

        if trimmed.isEmpty {
            panelController.updateResults(
                instant,
                sectionTitle: instant.isEmpty ? nil : "Suggestions"
            )
            return
        }

        if trimmed.hasPrefix(";") {
            panelController.updateResults(
                instant,
                sectionTitle: instant.isEmpty ? nil : "Snippets"
            )
            return
        }

        let hasAppMatch = instant.contains(where: { $0.kind == .app })
        let isDirectPath = trimmed.hasPrefix("/") || trimmed.hasPrefix("~/") || trimmed == "~"
        let shouldRunFallbackFiles = currentFallbackMode == .files
            && !hasAppMatch
            && (trimmed.count >= 2 || isDirectPath)

        guard shouldRunFallbackFiles else {
            panelController.updateResults(instant)
            return
        }

        if isDirectPath && instant.isEmpty {
            // Delay the placeholder briefly so fast local direct-path resolution transitions
            // smoothly without collapsing/flashing "No matching results".
            let placeholderWork = DispatchWorkItem { [weak self] in
                guard let self, self.panelController.isVisible else { return }
                let currentTrimmed = self.panelController.currentQuery.trimmingCharacters(in: .whitespacesAndNewlines)
                guard currentTrimmed == trimmed else { return }
                self.directPathPlaceholderWorkItem = nil
                self.panelController.updateResults([], sectionTitle: nil, searchingFiles: true)
            }
            directPathPlaceholderWorkItem = placeholderWork
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.055, execute: placeholderWork)
        } else {
            panelController.updateResults(
                instant,
                sectionTitle: nil,
                searchingFiles: instant.isEmpty
            )
        }

        fileSearch.search(query: trimmed, dirs: cachedFileSearchDirs) { [weak self] candidates, isFinal in
            guard let self, self.panelController.isVisible else { return }
            let currentTrimmed = self.panelController.currentQuery.trimmingCharacters(in: .whitespacesAndNewlines)
            guard currentTrimmed == trimmed else { return }

            self.cancelDirectPathPlaceholder()
            let searchGen = self.fileSearch.generation
            let rankedFiles = self.core.rankFiles(query: trimmed, files: candidates)
            self.applyVerifiedFileResults(
                query: trimmed,
                instant: instant,
                allCandidates: candidates,
                rankedFiles: rankedFiles,
                isFinal: isFinal,
                searchGen: searchGen,
                allowBackfill: true
            )
        }
    }

    private func applyVerifiedFileResults(
        query: String,
        instant: [SearchResult],
        allCandidates: [FileEntry],
        rankedFiles: [SearchResult],
        isFinal: Bool,
        searchGen: UInt64,
        allowBackfill: Bool
    ) {
        fileSearch.verifyOffMain(rankedFiles, expectedGeneration: searchGen) { [weak self] batch in
            guard let self, self.panelController.isVisible else { return }
            let currentTrimmed = self.panelController.currentQuery.trimmingCharacters(in: .whitespacesAndNewlines)
            guard currentTrimmed == query else { return }

            // If stale Spotlight entries were dropped and additional candidates exist, backfill once.
            if allowBackfill,
               !batch.droppedPaths.isEmpty,
               batch.verified.count < self.currentMaxResults
            {
                let remaining = allCandidates.filter { !batch.droppedPaths.contains($0.path) }
                if remaining.count < allCandidates.count && !remaining.isEmpty {
                    let reranked = self.core.rankFiles(query: query, files: remaining)
                    self.applyVerifiedFileResults(
                        query: query,
                        instant: instant,
                        allCandidates: remaining,
                        rankedFiles: reranked,
                        isFinal: isFinal,
                        searchGen: searchGen,
                        allowBackfill: false
                    )
                    return
                }
            }

            let merged = Array((instant + batch.verified).prefix(self.currentMaxResults))
            let title: String? = (instant.isEmpty && !batch.verified.isEmpty) ? "Files" : nil
            self.panelController.updateResults(
                merged,
                sectionTitle: title,
                searchingFiles: !isFinal && merged.isEmpty,
                preserveSelection: true
            )
        }
    }

    private func executePrimary(_ result: SearchResult) {
        let query = panelController.currentQuery

        switch result.kind {
        case .app:
            guard let path = result.path else { return }
            panelController.hide()
            discovery.launchOrFocus(path: path)
            core.recordUse(id: result.id, query: query)

        case .snippet:
            let clipboard = core.snippetUsesClipboard(id: result.id)
                ? pasteService.currentClipboardString()
                : nil
            guard let expanded = core.renderSnippet(id: result.id, clipboard: clipboard) else { return }
            let target = previousApp
            let outcome = pasteService.paste(expanded, into: target)
            switch outcome {
            case .pasted:
                panelController.hide()
            case .copiedOnlyNeedsAccessibility:
                panelController.showTransientStatus(
                    "Copied to clipboard (grant Accessibility for auto-paste)",
                    duration: 2.5
                )
                panelController.hideAfter(delay: 0.9)
            }
            core.recordUse(id: result.id, query: query)

        case .file:
            guard let path = result.path else { return }
            panelController.hide()
            discovery.openFile(path: path)
            core.recordUse(id: result.id, query: query)

        case .systemAction:
            if let confirmation = result.confirmation {
                panelController.showActionConfirmation(for: result, confirmation: confirmation)
            } else {
                runSystemAction(result)
            }
        }
    }

    private func runSystemAction(_ result: SearchResult) {
        guard let actionKey = result.actionKey else { return }

        if systemActions.isRunning(actionKey: actionKey) {
            panelController.showTransientStatus("\(result.title) is already running…", duration: 2.0)
            return
        }

        let hideBeforeRun = systemActions.hidesPanelBeforeRun(actionKey: actionKey)
        if hideBeforeRun {
            panelController.hide()
        } else {
            panelController.showTransientStatus("Running \(result.title)…", duration: nil)
        }

        core.recordUse(id: result.id, query: panelController.currentQuery)

        let launchSessionToken = panelController.sessionToken

        Task { @MainActor [weak self] in
            guard let self else { return }
            let outcome = await self.systemActions.execute(actionKey: actionKey)
            let stillOnSamePanelSession = !hideBeforeRun
                && self.panelController.isVisible
                && self.panelController.sessionToken == launchSessionToken

            switch outcome {
            case .succeeded(let message):
                if stillOnSamePanelSession {
                    self.panelController.showTransientStatus(message, duration: 2.0)
                    self.panelController.hideAfter(delay: 0.8)
                }

            case .cancelled(let message):
                if stillOnSamePanelSession {
                    self.panelController.showTransientStatus(message, duration: 2.2)
                }

            case .alreadyRunning:
                if stillOnSamePanelSession {
                    self.panelController.showTransientStatus(
                        "\(result.title) is already running…",
                        duration: 2.0
                    )
                }

            case .failed(let error):
                fputs("Glint: \(error)\n", stderr)
                if stillOnSamePanelSession {
                    self.panelController.showTransientStatus(error, duration: 4.5)
                } else {
                    // Surface the failure next time the user opens Glint so errors are never silent.
                    self.pendingActionError = error
                }
            }
        }
    }

    private func executeSecondary(_ result: SearchResult) {
        let query = panelController.currentQuery

        switch result.kind {
        case .app, .file:
            guard let path = result.path else { return }
            panelController.hide()
            discovery.revealInFinder(path: path)

        case .snippet:
            let clipboard = core.snippetUsesClipboard(id: result.id)
                ? pasteService.currentClipboardString()
                : nil
            guard let expanded = core.renderSnippet(id: result.id, clipboard: clipboard) else { return }
            pasteService.copyToClipboard(expanded)
            panelController.showTransientStatus("Copied to clipboard", duration: 1.5)
            panelController.hideAfter(delay: 0.35)
            core.recordUse(id: result.id, query: query)

        case .systemAction:
            break
        }
    }

    private func reloadAll(showStatus: Bool) {
        let report = core.forceReload()
        let snapshot = core.configSnapshot()
        applyConfigSnapshot(snapshot)
        discovery.configureCacheDirectory(fromFrecencyFile: snapshot.frecencyFile)
        triggerBackgroundAppRefresh(force: true)

        if let controller = panelControllerStorage, controller.isVisible {
            handleQueryChanged(controller.currentQuery)
            if showStatus {
                if let warning = combinedWarning(coreWarning: report.warning ?? snapshot.warning) {
                    controller.showTransientStatus("Warning: \(warning)", duration: 4.5)
                } else {
                    controller.showTransientStatus("Reloaded config, snippets, and apps")
                }
            }
        }
    }

    @objc private func menuOpenGlint() {
        openPanel()
    }

    @objc private func menuNewSnippet() {
        openNewSnippetEditor()
    }

    @objc private func menuReload() {
        reloadAll(showStatus: true)
    }

    @objc private func menuOpenConfigFolder() {
        let configFile = cachedSnapshot?.configFile ?? core.configSnapshot().configFile
        let dirURL = URL(fileURLWithPath: configFile).deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
        NSWorkspace.shared.open(dirURL)
    }

    @objc private func menuQuit() {
        NSApp.terminate(nil)
    }
}
