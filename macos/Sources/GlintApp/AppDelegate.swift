import AppKit

@MainActor
public final class AppDelegate: NSObject, NSApplicationDelegate {
    private let core = CoreBridge()
    private let discovery = AppDiscovery()
    private let fileSearch = FileSearch()
    private let hotkeyManager = HotkeyManager()
    private let pasteService = PasteService()
    private let panelController = LauncherPanelController()

    private var statusItem: NSStatusItem?
    private var activeHotkey: HotkeySpec?
    private var hotkeyWarning: String?
    private var currentFallbackMode: FallbackMode = .files
    private var currentMaxResults: Int = 8
    private var previousApp: NSRunningApplication?
    private var activationObserver: NSObjectProtocol?
    private var sigIntSource: DispatchSourceSignal?
    private var sigTermSource: DispatchSourceSignal?

    public override init() {
        super.init()
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        setupSignalHandlers()
        observeAppActivations()
        wirePanelCallbacks()

        let snapshot = core.configSnapshot()
        applySnapshot(snapshot, forceAppRescan: true)
        if let warning = combinedWarning(coreWarning: snapshot.warning) {
            fputs("Glint: \(warning)\n", stderr)
        }
    }

    public func applicationWillTerminate(_ notification: Notification) {
        fileSearch.cancel()
        hotkeyManager.unregister()
        if let observer = activationObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(observer)
            activationObserver = nil
        }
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

    private func observeAppActivations() {
        let selfPID = ProcessInfo.processInfo.processIdentifier

        if let current = NSWorkspace.shared.frontmostApplication,
           current.processIdentifier != selfPID,
           let id = AppDiscovery.stableID(for: current)
        {
            core.recordActivation(appID: id)
        }

        activationObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            guard let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
                  app.processIdentifier != selfPID
            else {
                return
            }
            Task { @MainActor [weak self] in
                guard let self, let id = AppDiscovery.stableID(for: app) else { return }
                self.core.recordActivation(appID: id)
            }
        }
    }

    private func wirePanelCallbacks() {
        panelController.iconProvider = { [weak self] path in
            self?.discovery.icon(forPath: path) ?? NSImage()
        }

        panelController.onQueryChanged = { [weak self] query in
            self?.handleQueryChanged(query)
        }

        panelController.onPrimaryAction = { [weak self] result in
            self?.executePrimary(result)
        }

        panelController.onSecondaryAction = { [weak self] result in
            self?.executeSecondary(result)
        }

        panelController.onReloadRequested = { [weak self] in
            self?.reloadAll(showStatus: true)
        }

        panelController.onDismissed = { [weak self] in
            self?.fileSearch.cancel()
        }
    }

    private func applySnapshot(_ snapshot: ConfigSnapshot, forceAppRescan: Bool) {
        currentFallbackMode = snapshot.config.fallback.mode
        currentMaxResults = snapshot.config.appearance.maxResults

        panelController.applyAppearance(snapshot.config.appearance)
        updateMenuBarItem(visible: snapshot.config.appearance.showMenuBarIcon)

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
        }

        let appDirs = core.effectiveAppDirs(defaults: AppDiscovery.defaultAppDirs)
        let apps = discovery.scanIfNeeded(dirs: appDirs, force: forceAppRescan)
        core.setApps(apps)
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
        if panelController.isVisible {
            panelController.hide()
            return
        }
        openPanel()
    }

    private func openPanel() {
        fileSearch.cancel()

        let front = NSWorkspace.shared.frontmostApplication
        if front?.processIdentifier != ProcessInfo.processInfo.processIdentifier {
            previousApp = front
        }

        let frontmostID = previousApp.flatMap { AppDiscovery.stableID(for: $0) }
        core.setFrontmostApp(appID: frontmostID)

        let report = core.reloadIfChanged()
        let snapshot = core.configSnapshot()
        applySnapshot(snapshot, forceAppRescan: report.configReloaded)

        let initial = core.search("")
        panelController.show(initialResults: initial)

        if let warning = combinedWarning(coreWarning: report.warning ?? snapshot.warning) {
            panelController.showTransientStatus("Warning: \(warning)", duration: 4.5)
        }
    }

    private func handleQueryChanged(_ query: String) {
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

        panelController.updateResults(
            instant,
            sectionTitle: nil,
            searchingFiles: instant.isEmpty
        )

        let searchDirs = core.effectiveFileSearchDirs()
        fileSearch.search(query: trimmed, dirs: searchDirs) { [weak self] candidates in
            guard let self, self.panelController.isVisible else { return }
            let currentTrimmed = self.panelController.currentQuery.trimmingCharacters(in: .whitespacesAndNewlines)
            guard currentTrimmed == trimmed else { return }

            let rankedFiles = self.core.rankFiles(query: trimmed, files: candidates)
            let merged = Array((instant + rankedFiles).prefix(self.currentMaxResults))
            let title: String? = (instant.isEmpty && !rankedFiles.isEmpty) ? "Files" : nil
            self.panelController.updateResults(merged, sectionTitle: title, searchingFiles: false)
        }
    }

    private func executePrimary(_ result: SearchResult) {
        let query = panelController.currentQuery

        switch result.kind {
        case .app:
            guard let path = result.path else { return }
            core.recordUse(id: result.id, query: query)
            panelController.hide()
            discovery.launchOrFocus(path: path)

        case .snippet:
            let clipboard = pasteService.currentClipboardString()
            guard let expanded = core.renderSnippet(id: result.id, clipboard: clipboard) else { return }
            core.recordUse(id: result.id, query: query)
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

        case .file:
            guard let path = result.path else { return }
            core.recordUse(id: result.id, query: query)
            panelController.hide()
            discovery.openFile(path: path)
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
            let clipboard = pasteService.currentClipboardString()
            guard let expanded = core.renderSnippet(id: result.id, clipboard: clipboard) else { return }
            core.recordUse(id: result.id, query: query)
            pasteService.copyToClipboard(expanded)
            panelController.showTransientStatus("Copied to clipboard", duration: 1.5)
            panelController.hideAfter(delay: 0.35)
        }
    }

    private func reloadAll(showStatus: Bool) {
        let report = core.forceReload()
        let snapshot = core.configSnapshot()
        applySnapshot(snapshot, forceAppRescan: true)

        if panelController.isVisible {
            handleQueryChanged(panelController.currentQuery)
        }

        if showStatus && panelController.isVisible {
            if let warning = combinedWarning(coreWarning: report.warning ?? snapshot.warning) {
                panelController.showTransientStatus("Warning: \(warning)", duration: 4.5)
            } else {
                panelController.showTransientStatus("Reloaded config, snippets, and apps")
            }
        }
    }

    @objc private func menuOpenGlint() {
        openPanel()
    }

    @objc private func menuReload() {
        reloadAll(showStatus: true)
    }

    @objc private func menuOpenConfigFolder() {
        let snapshot = core.configSnapshot()
        let dirURL = URL(fileURLWithPath: snapshot.configFile).deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
        NSWorkspace.shared.open(dirURL)
    }

    @objc private func menuQuit() {
        NSApp.terminate(nil)
    }
}
