import AppKit

@MainActor
public final class AppDelegate: NSObject, NSApplicationDelegate {
    private let core = CoreBridge()
    private let discovery = AppDiscovery()
    private let hotkeyManager = HotkeyManager()
    private let pasteService = PasteService()
    private let panelController = LauncherPanelController()

    private var statusItem: NSStatusItem?
    private var activeHotkey: HotkeySpec?
    private var hotkeyWarning: String?
    private var previousApp: NSRunningApplication?
    private var sigIntSource: DispatchSourceSignal?
    private var sigTermSource: DispatchSourceSignal?

    public override init() {
        super.init()
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        setupSignalHandlers()
        wirePanelCallbacks()

        let snapshot = core.configSnapshot()
        applySnapshot(snapshot, forceAppRescan: true)
        if let warning = combinedWarning(coreWarning: snapshot.warning) {
            fputs("Glint: \(warning)\n", stderr)
        }
    }

    public func applicationWillTerminate(_ notification: Notification) {
        hotkeyManager.unregister()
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

    private func wirePanelCallbacks() {
        panelController.iconProvider = { [weak self] path in
            self?.discovery.icon(forPath: path) ?? NSImage()
        }

        panelController.onQueryChanged = { [weak self] query in
            guard let self else { return }
            self.panelController.updateResults(self.core.search(query))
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
    }

    private func applySnapshot(_ snapshot: ConfigSnapshot, forceAppRescan: Bool) {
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
        let front = NSWorkspace.shared.frontmostApplication
        if front?.processIdentifier != ProcessInfo.processInfo.processIdentifier {
            previousApp = front
        }

        let report = core.reloadIfChanged()
        let snapshot = core.configSnapshot()
        applySnapshot(snapshot, forceAppRescan: report.configReloaded)

        let initial = core.search("")
        panelController.show(initialResults: initial)

        if let warning = combinedWarning(coreWarning: report.warning ?? snapshot.warning) {
            panelController.showTransientStatus("Warning: \(warning)", duration: 4.5)
        }
    }

    private func executePrimary(_ result: SearchResult) {
        switch result.kind {
        case .app:
            guard let path = result.path else { return }
            core.recordUse(id: result.id)
            panelController.hide()
            discovery.launchOrFocus(path: path)

        case .snippet:
            let clipboard = pasteService.currentClipboardString()
            guard let expanded = core.renderSnippet(id: result.id, clipboard: clipboard) else { return }
            core.recordUse(id: result.id)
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
        }
    }

    private func executeSecondary(_ result: SearchResult) {
        switch result.kind {
        case .app:
            guard let path = result.path else { return }
            panelController.hide()
            discovery.revealInFinder(path: path)

        case .snippet:
            let clipboard = pasteService.currentClipboardString()
            guard let expanded = core.renderSnippet(id: result.id, clipboard: clipboard) else { return }
            core.recordUse(id: result.id)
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
            let refreshed = core.search(panelController.currentQuery)
            panelController.updateResults(refreshed)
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
