import AppKit

private final class NonActivatingPanel: NSPanel {
    var onMoveUp: (() -> Void)?
    var onMoveDown: (() -> Void)?
    var onCommandReturn: (() -> Void)?
    var onCommandReload: (() -> Void)?

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // Mask only explicit shortcut modifiers so Caps Lock, Num Lock, or Fn don't disable bindings.
        let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])

        if flags == .control, let chars = event.charactersIgnoringModifiers?.lowercased() {
            if chars == "n" {
                onMoveDown?()
                return true
            }
            if chars == "p" {
                onMoveUp?()
                return true
            }
        }

        if flags == .command {
            if event.keyCode == 36 || event.keyCode == 76 { // Return / Enter
                onCommandReturn?()
                return true
            }
            if let chars = event.charactersIgnoringModifiers?.lowercased() {
                switch chars {
                case "r":
                    onCommandReload?()
                    return true
                case "a":
                    if NSApp.sendAction(#selector(NSResponder.selectAll(_:)), to: nil, from: self) {
                        return true
                    }
                case "c":
                    if NSApp.sendAction(#selector(NSText.copy(_:)), to: nil, from: self) {
                        return true
                    }
                case "v":
                    if NSApp.sendAction(#selector(NSText.paste(_:)), to: nil, from: self) {
                        return true
                    }
                case "x":
                    if NSApp.sendAction(#selector(NSText.cut(_:)), to: nil, from: self) {
                        return true
                    }
                case "z":
                    if NSApp.sendAction(Selector(("undo:")), to: nil, from: self) {
                        return true
                    }
                default:
                    break
                }
            }
        }

        return super.performKeyEquivalent(with: event)
    }
}

private final class NonFocusStealingTableView: NSTableView {
    override var acceptsFirstResponder: Bool { false }
}

private final class RoundedSelectionRowView: NSTableRowView {
    override func drawSelection(in dirtyRect: NSRect) {
        guard selectionHighlightStyle != .none else { return }
        let insetRect = bounds.insetBy(dx: 8, dy: 2)
        let path = NSBezierPath(roundedRect: insetRect, xRadius: 8, yRadius: 8)
        NSColor.controlAccentColor.withAlphaComponent(0.18).setFill()
        path.fill()
    }
}

private final class ResultRowCellView: NSTableCellView {
    private let iconContainer = NSView()
    private let iconImageView = NSImageView()
    private let titleLabel = NSTextField(labelWithString: "")
    private let subtitleLabel = NSTextField(labelWithString: "")
    private let trailingStack = NSStackView()
    private let runningDot = NSView()
    private let badgeLabel = NSTextField(labelWithString: "")
    private let keywordPill = NSTextField(labelWithString: "")

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setupViews()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func setupViews() {
        iconContainer.translatesAutoresizingMaskIntoConstraints = false
        iconContainer.wantsLayer = true
        iconContainer.layer?.cornerRadius = 6

        iconImageView.translatesAutoresizingMaskIntoConstraints = false
        iconImageView.imageScaling = .scaleProportionallyUpOrDown
        iconContainer.addSubview(iconImageView)

        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1
        titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        subtitleLabel.translatesAutoresizingMaskIntoConstraints = false
        subtitleLabel.font = .systemFont(ofSize: 11.5)
        subtitleLabel.textColor = .secondaryLabelColor
        subtitleLabel.lineBreakMode = .byTruncatingTail
        subtitleLabel.maximumNumberOfLines = 1
        subtitleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        let textStack = NSStackView(views: [titleLabel, subtitleLabel])
        textStack.translatesAutoresizingMaskIntoConstraints = false
        textStack.orientation = .vertical
        textStack.alignment = .leading
        textStack.spacing = 1

        runningDot.translatesAutoresizingMaskIntoConstraints = false
        runningDot.wantsLayer = true
        runningDot.layer?.cornerRadius = 3
        runningDot.layer?.backgroundColor = NSColor.systemGreen.cgColor

        keywordPill.translatesAutoresizingMaskIntoConstraints = false
        keywordPill.font = .monospacedSystemFont(ofSize: 11, weight: .medium)
        keywordPill.textColor = .secondaryLabelColor
        keywordPill.wantsLayer = true
        keywordPill.layer?.cornerRadius = 4
        keywordPill.layer?.backgroundColor = NSColor.quaternaryLabelColor.cgColor

        badgeLabel.translatesAutoresizingMaskIntoConstraints = false
        badgeLabel.font = .systemFont(ofSize: 11, weight: .medium)
        badgeLabel.textColor = .tertiaryLabelColor

        trailingStack.translatesAutoresizingMaskIntoConstraints = false
        trailingStack.orientation = .horizontal
        trailingStack.alignment = .centerY
        trailingStack.spacing = 6
        trailingStack.addArrangedSubview(runningDot)
        trailingStack.addArrangedSubview(keywordPill)
        trailingStack.addArrangedSubview(badgeLabel)
        trailingStack.setContentHuggingPriority(.required, for: .horizontal)
        trailingStack.setContentCompressionResistancePriority(.required, for: .horizontal)

        addSubview(iconContainer)
        addSubview(textStack)
        addSubview(trailingStack)

        NSLayoutConstraint.activate([
            iconContainer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16),
            iconContainer.centerYAnchor.constraint(equalTo: centerYAnchor),
            iconContainer.widthAnchor.constraint(equalToConstant: 28),
            iconContainer.heightAnchor.constraint(equalToConstant: 28),

            iconImageView.centerXAnchor.constraint(equalTo: iconContainer.centerXAnchor),
            iconImageView.centerYAnchor.constraint(equalTo: iconContainer.centerYAnchor),
            iconImageView.widthAnchor.constraint(equalToConstant: 26),
            iconImageView.heightAnchor.constraint(equalToConstant: 26),

            runningDot.widthAnchor.constraint(equalToConstant: 6),
            runningDot.heightAnchor.constraint(equalToConstant: 6),

            textStack.leadingAnchor.constraint(equalTo: iconContainer.trailingAnchor, constant: 12),
            textStack.centerYAnchor.constraint(equalTo: centerYAnchor),
            textStack.trailingAnchor.constraint(lessThanOrEqualTo: trailingStack.leadingAnchor, constant: -12),

            trailingStack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            trailingStack.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    func configure(with result: SearchResult, icon: NSImage?) {
        titleLabel.attributedStringValue = highlightedTitle(
            result.title,
            indices: result.matchIndices
        )

        switch result.kind {
        case .app:
            iconContainer.layer?.backgroundColor = NSColor.clear.cgColor
            iconImageView.image = icon
            iconImageView.contentTintColor = nil
            subtitleLabel.isHidden = true
            runningDot.isHidden = !result.isRunning
            keywordPill.isHidden = true
            badgeLabel.stringValue = result.isRunning ? "Running" : "App"
            badgeLabel.isHidden = false

        case .snippet:
            iconContainer.layer?.backgroundColor = NSColor.controlAccentColor.withAlphaComponent(0.14).cgColor
            let symbol = NSImage(
                systemSymbolName: "text.quote",
                accessibilityDescription: "Snippet"
            )
            iconImageView.image = symbol
            iconImageView.contentTintColor = .controlAccentColor
            subtitleLabel.stringValue = result.subtitle
            subtitleLabel.isHidden = result.subtitle.isEmpty
            runningDot.isHidden = true
            if let kw = result.keyword, !kw.isEmpty {
                keywordPill.stringValue = " \(kw) "
                keywordPill.isHidden = false
            } else {
                keywordPill.isHidden = true
            }
            badgeLabel.stringValue = "Snippet"
            badgeLabel.isHidden = false

        case .file:
            iconContainer.layer?.backgroundColor = NSColor.clear.cgColor
            iconImageView.image = icon
            iconImageView.contentTintColor = nil
            subtitleLabel.stringValue = result.subtitle
            subtitleLabel.isHidden = result.subtitle.isEmpty
            runningDot.isHidden = true
            keywordPill.isHidden = true
            badgeLabel.stringValue = result.isDirectory ? "Folder" : "File"
            badgeLabel.isHidden = false
        }
    }

    /// Highlights Unicode scalar indices returned by `glint-core`, using `unicodeScalars`
    /// so combining marks (NFD) stay aligned with UTF-16 NSRange offsets.
    private func highlightedTitle(_ title: String, indices: [Int]) -> NSAttributedString {
        let baseFont = NSFont.systemFont(ofSize: 14, weight: .regular)
        let matchFont = NSFont.systemFont(ofSize: 14, weight: .semibold)
        let attributed = NSMutableAttributedString(
            string: title,
            attributes: [
                .font: baseFont,
                .foregroundColor: NSColor.labelColor,
            ]
        )

        guard !indices.isEmpty else { return attributed }
        let indexSet = Set(indices)
        var utf16Offset = 0
        for (scalarIdx, scalar) in title.unicodeScalars.enumerated() {
            let len = scalar.utf16.count
            if indexSet.contains(scalarIdx) {
                attributed.addAttributes(
                    [
                        .font: matchFont,
                        .foregroundColor: NSColor.controlAccentColor,
                    ],
                    range: NSRange(location: utf16Offset, length: len)
                )
            }
            utf16Offset += len
        }
        return attributed
    }
}

@MainActor
final class LauncherPanelController: NSObject,
    NSWindowDelegate,
    NSTextFieldDelegate,
    NSTableViewDataSource,
    NSTableViewDelegate
{
    var onQueryChanged: ((String) -> Void)?
    var onPrimaryAction: ((SearchResult) -> Void)?
    var onSecondaryAction: ((SearchResult) -> Void)?
    var onReloadRequested: (() -> Void)?
    var onDismissed: (() -> Void)?
    var iconProvider: ((String) -> NSImage)?

    private let panel: NonActivatingPanel
    private let visualEffect = NSVisualEffectView()
    private let searchIcon = NSImageView()
    private let searchField = NSTextField()
    private let modePill = NSTextField(labelWithString: "Snippets")
    private let topDivider = NSView()
    private let sectionHeaderContainer = NSView()
    private let sectionHeaderLabel = NSTextField(labelWithString: "")
    private let scrollView = NSScrollView()
    private let tableView = NonFocusStealingTableView()
    private let emptyLabel = NSTextField(labelWithString: "No matching apps, snippets, or files")
    private let bottomDivider = NSView()
    private let statusLabel = NSTextField(labelWithString: "")
    private let shortcutsLabel = NSTextField(labelWithString: "; Snippets   esc Close")

    private var sectionHeaderHeightConstraint: NSLayoutConstraint!
    private var scrollHeightConstraint: NSLayoutConstraint!
    private var results: [SearchResult] = []
    private var sectionTitle: String?
    private var isSearchingFiles = false
    private var panelWidth: CGFloat = 640
    private var maxVisibleRows: Int = 8
    private var transientStatusResetWorkItem: DispatchWorkItem?
    private var pendingHideWorkItem: DispatchWorkItem?

    private let searchBarHeight: CGFloat = 54
    private let sectionBarHeight: CGFloat = 24
    private let rowHeight: CGFloat = 44
    private let footerHeight: CGFloat = 28

    var isVisible: Bool {
        panel.isVisible
    }

    var currentQuery: String {
        searchField.stringValue
    }

    override init() {
        self.panel = NonActivatingPanel(
            contentRect: NSRect(x: 0, y: 0, width: 640, height: 120),
            styleMask: [.borderless, .nonactivatingPanel, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        super.init()
        setupPanel()
        setupContent()
    }

    private func setupPanel() {
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.delegate = self

        panel.onMoveUp = { [weak self] in self?.moveSelection(by: -1) }
        panel.onMoveDown = { [weak self] in self?.moveSelection(by: 1) }
        panel.onCommandReturn = { [weak self] in
            guard let self, let item = self.selectedResult() else { return }
            self.onSecondaryAction?(item)
        }
        panel.onCommandReload = { [weak self] in
            self?.onReloadRequested?()
        }
    }

    private func setupContent() {
        visualEffect.translatesAutoresizingMaskIntoConstraints = false
        visualEffect.material = .hudWindow
        visualEffect.blendingMode = .behindWindow
        visualEffect.state = .active
        visualEffect.wantsLayer = true
        visualEffect.layer?.cornerRadius = 14
        visualEffect.layer?.masksToBounds = true
        visualEffect.layer?.borderWidth = 1
        visualEffect.layer?.borderColor = NSColor.separatorColor.withAlphaComponent(0.35).cgColor

        panel.contentView = visualEffect

        let searchHeader = NSView()
        searchHeader.translatesAutoresizingMaskIntoConstraints = false

        searchIcon.translatesAutoresizingMaskIntoConstraints = false
        searchIcon.image = NSImage(
            systemSymbolName: "magnifyingglass",
            accessibilityDescription: "Search"
        )
        searchIcon.contentTintColor = .secondaryLabelColor
        searchIcon.symbolConfiguration = .init(pointSize: 17, weight: .medium)

        searchField.translatesAutoresizingMaskIntoConstraints = false
        searchField.isBordered = false
        searchField.isBezeled = false
        searchField.drawsBackground = false
        searchField.focusRingType = .none
        searchField.font = .systemFont(ofSize: 20, weight: .regular)
        searchField.placeholderString = "Search apps, snippets, or files…"
        searchField.delegate = self

        modePill.translatesAutoresizingMaskIntoConstraints = false
        modePill.font = .systemFont(ofSize: 11, weight: .semibold)
        modePill.textColor = .controlAccentColor
        modePill.alignment = .center
        modePill.wantsLayer = true
        modePill.layer?.cornerRadius = 5
        modePill.layer?.backgroundColor = NSColor.controlAccentColor.withAlphaComponent(0.15).cgColor
        modePill.isHidden = true

        searchHeader.addSubview(searchIcon)
        searchHeader.addSubview(searchField)
        searchHeader.addSubview(modePill)

        topDivider.translatesAutoresizingMaskIntoConstraints = false
        topDivider.wantsLayer = true
        topDivider.layer?.backgroundColor = NSColor.separatorColor.withAlphaComponent(0.3).cgColor

        sectionHeaderContainer.translatesAutoresizingMaskIntoConstraints = false
        sectionHeaderLabel.translatesAutoresizingMaskIntoConstraints = false
        sectionHeaderLabel.font = .systemFont(ofSize: 11, weight: .semibold)
        sectionHeaderLabel.textColor = .tertiaryLabelColor
        sectionHeaderContainer.addSubview(sectionHeaderLabel)

        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("result"))
        column.resizingMask = .autoresizingMask
        tableView.addTableColumn(column)
        tableView.headerView = nil
        tableView.backgroundColor = .clear
        tableView.selectionHighlightStyle = .regular
        tableView.intercellSpacing = .zero
        tableView.rowHeight = rowHeight
        tableView.dataSource = self
        tableView.delegate = self
        tableView.target = self
        tableView.doubleAction = #selector(handleRowDoubleClick)

        scrollView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.documentView = tableView
        scrollView.drawsBackground = false
        scrollView.hasVerticalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.hasHorizontalScroller = false
        scrollView.borderType = .noBorder

        emptyLabel.translatesAutoresizingMaskIntoConstraints = false
        emptyLabel.font = .systemFont(ofSize: 13)
        emptyLabel.textColor = .tertiaryLabelColor
        emptyLabel.alignment = .center
        emptyLabel.isHidden = true

        bottomDivider.translatesAutoresizingMaskIntoConstraints = false
        bottomDivider.wantsLayer = true
        bottomDivider.layer?.backgroundColor = NSColor.separatorColor.withAlphaComponent(0.25).cgColor

        let footer = NSView()
        footer.translatesAutoresizingMaskIntoConstraints = false

        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        statusLabel.font = .systemFont(ofSize: 11.5)
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.lineBreakMode = .byTruncatingTail

        shortcutsLabel.translatesAutoresizingMaskIntoConstraints = false
        shortcutsLabel.font = .systemFont(ofSize: 11.5)
        shortcutsLabel.textColor = .tertiaryLabelColor
        shortcutsLabel.setContentHuggingPriority(.required, for: .horizontal)
        shortcutsLabel.setContentCompressionResistancePriority(.required, for: .horizontal)

        footer.addSubview(statusLabel)
        footer.addSubview(shortcutsLabel)

        visualEffect.addSubview(searchHeader)
        visualEffect.addSubview(topDivider)
        visualEffect.addSubview(sectionHeaderContainer)
        visualEffect.addSubview(scrollView)
        visualEffect.addSubview(emptyLabel)
        visualEffect.addSubview(bottomDivider)
        visualEffect.addSubview(footer)

        sectionHeaderHeightConstraint = sectionHeaderContainer.heightAnchor.constraint(equalToConstant: 0)
        scrollHeightConstraint = scrollView.heightAnchor.constraint(equalToConstant: 0)

        NSLayoutConstraint.activate([
            searchHeader.topAnchor.constraint(equalTo: visualEffect.topAnchor),
            searchHeader.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            searchHeader.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            searchHeader.heightAnchor.constraint(equalToConstant: searchBarHeight),

            searchIcon.leadingAnchor.constraint(equalTo: searchHeader.leadingAnchor, constant: 18),
            searchIcon.centerYAnchor.constraint(equalTo: searchHeader.centerYAnchor),
            searchIcon.widthAnchor.constraint(equalToConstant: 20),
            searchIcon.heightAnchor.constraint(equalToConstant: 20),

            searchField.leadingAnchor.constraint(equalTo: searchIcon.trailingAnchor, constant: 12),
            searchField.centerYAnchor.constraint(equalTo: searchHeader.centerYAnchor),
            searchField.trailingAnchor.constraint(equalTo: modePill.leadingAnchor, constant: -10),

            modePill.trailingAnchor.constraint(equalTo: searchHeader.trailingAnchor, constant: -16),
            modePill.centerYAnchor.constraint(equalTo: searchHeader.centerYAnchor),
            modePill.widthAnchor.constraint(equalToConstant: 64),
            modePill.heightAnchor.constraint(equalToConstant: 20),

            topDivider.topAnchor.constraint(equalTo: searchHeader.bottomAnchor),
            topDivider.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            topDivider.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            topDivider.heightAnchor.constraint(equalToConstant: 1),

            sectionHeaderContainer.topAnchor.constraint(equalTo: topDivider.bottomAnchor),
            sectionHeaderContainer.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            sectionHeaderContainer.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            sectionHeaderHeightConstraint,

            sectionHeaderLabel.leadingAnchor.constraint(equalTo: sectionHeaderContainer.leadingAnchor, constant: 16),
            sectionHeaderLabel.bottomAnchor.constraint(equalTo: sectionHeaderContainer.bottomAnchor, constant: -2),

            scrollView.topAnchor.constraint(equalTo: sectionHeaderContainer.bottomAnchor),
            scrollView.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            scrollHeightConstraint,

            emptyLabel.centerXAnchor.constraint(equalTo: scrollView.centerXAnchor),
            emptyLabel.centerYAnchor.constraint(equalTo: scrollView.centerYAnchor),

            bottomDivider.topAnchor.constraint(equalTo: scrollView.bottomAnchor),
            bottomDivider.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            bottomDivider.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            bottomDivider.heightAnchor.constraint(equalToConstant: 1),

            footer.topAnchor.constraint(equalTo: bottomDivider.bottomAnchor),
            footer.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            footer.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            footer.bottomAnchor.constraint(equalTo: visualEffect.bottomAnchor),
            footer.heightAnchor.constraint(equalToConstant: footerHeight),

            statusLabel.leadingAnchor.constraint(equalTo: footer.leadingAnchor, constant: 16),
            statusLabel.centerYAnchor.constraint(equalTo: footer.centerYAnchor),
            statusLabel.trailingAnchor.constraint(lessThanOrEqualTo: shortcutsLabel.leadingAnchor, constant: -12),

            shortcutsLabel.trailingAnchor.constraint(equalTo: footer.trailingAnchor, constant: -16),
            shortcutsLabel.centerYAnchor.constraint(equalTo: footer.centerYAnchor),
        ])
    }

    func applyAppearance(_ appearance: AppearanceConfig) {
        panelWidth = CGFloat(appearance.width)
        maxVisibleRows = appearance.maxResults

        switch appearance.theme {
        case .system:
            panel.appearance = nil
        case .dark:
            panel.appearance = NSAppearance(named: .darkAqua)
        case .light:
            panel.appearance = NSAppearance(named: .aqua)
        }

        if isVisible {
            updatePanelFrame(reposition: false)
        }
    }

    func show(initialResults: [SearchResult]) {
        pendingHideWorkItem?.cancel()
        pendingHideWorkItem = nil
        transientStatusResetWorkItem?.cancel()
        transientStatusResetWorkItem = nil

        searchField.stringValue = ""
        modePill.isHidden = true
        isSearchingFiles = false
        updateResults(initialResults, sectionTitle: initialResults.isEmpty ? nil : "Suggestions")
        updatePanelFrame(reposition: true)
        panel.orderFrontRegardless()
        panel.makeKey()
        panel.makeFirstResponder(searchField)
    }

    func hide() {
        pendingHideWorkItem?.cancel()
        pendingHideWorkItem = nil
        guard panel.isVisible else { return }
        panel.orderOut(nil)
        onDismissed?()
    }

    func hideAfter(delay: TimeInterval) {
        pendingHideWorkItem?.cancel()
        let work = DispatchWorkItem { [weak self] in
            self?.pendingHideWorkItem = nil
            self?.hide()
        }
        pendingHideWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    func showTransientStatus(_ message: String, duration: TimeInterval = 2.2) {
        transientStatusResetWorkItem?.cancel()
        statusLabel.stringValue = message
        let work = DispatchWorkItem { [weak self] in
            self?.refreshDefaultFooterHint()
        }
        transientStatusResetWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + duration, execute: work)
    }

    func updateResults(
        _ newResults: [SearchResult],
        sectionTitle: String? = nil,
        searchingFiles: Bool = false
    ) {
        results = newResults
        self.sectionTitle = sectionTitle
        self.isSearchingFiles = searchingFiles
        tableView.reloadData()

        if !results.isEmpty {
            tableView.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
            tableView.scrollRowToVisible(0)
            emptyLabel.isHidden = true
        } else {
            tableView.deselectAll(nil)
            emptyLabel.stringValue = searchingFiles
                ? "Searching files…"
                : "No matching apps, snippets, or files"
            emptyLabel.isHidden = searchField.stringValue.trimmingCharacters(in: .whitespaces).isEmpty
        }

        if let title = sectionTitle, !results.isEmpty {
            sectionHeaderLabel.stringValue = title
            sectionHeaderContainer.isHidden = false
        } else {
            sectionHeaderLabel.stringValue = ""
            sectionHeaderContainer.isHidden = true
        }

        refreshDefaultFooterHint()
        updatePanelFrame(reposition: false)
    }

    private func updatePanelFrame(reposition: Bool) {
        let screen = reposition ? activeScreen() : (panel.screen ?? activeScreen())
        let visibleFrame = screen.visibleFrame
        let activeSectionHeight: CGFloat = (sectionTitle != nil && !results.isEmpty) ? sectionBarHeight : 0
        sectionHeaderHeightConstraint.constant = activeSectionHeight

        let chromeHeight = searchBarHeight + 1 + activeSectionHeight + 1 + footerHeight
        let topAnchor = reposition
            ? visibleFrame.maxY - (visibleFrame.height * 0.22)
            : min(panel.frame.maxY, visibleFrame.maxY - 24)
        let availableBelowTop = max(rowHeight * 3, topAnchor - visibleFrame.minY - 24 - chromeHeight)
        let maxListHeight = min(availableBelowTop, visibleFrame.height * 0.72 - chromeHeight)

        let queryNotEmpty = !searchField.stringValue.trimmingCharacters(in: .whitespaces).isEmpty
        let visibleRows = min(results.count, maxVisibleRows)
        let desiredListHeight: CGFloat
        if visibleRows > 0 {
            desiredListHeight = CGFloat(visibleRows) * rowHeight + 8
        } else if queryNotEmpty {
            desiredListHeight = 52
        } else {
            desiredListHeight = 0
        }

        let clampedListHeight = min(desiredListHeight, max(0, maxListHeight))
        scrollView.hasVerticalScroller = desiredListHeight > clampedListHeight + 1
        scrollHeightConstraint.constant = clampedListHeight

        let totalHeight = chromeHeight + clampedListHeight
        let clampedWidth = min(panelWidth, visibleFrame.width - 32)

        if reposition {
            let x = visibleFrame.midX - (clampedWidth / 2)
            let y = max(visibleFrame.minY + 24, topAnchor - totalHeight)
            panel.setFrame(NSRect(x: x, y: y, width: clampedWidth, height: totalHeight), display: true)
        } else {
            let current = panel.frame
            let clampedTop = min(current.maxY, visibleFrame.maxY - 24)
            let newY = max(visibleFrame.minY + 24, clampedTop - totalHeight)
            panel.setFrame(
                NSRect(x: current.minX, y: newY, width: clampedWidth, height: totalHeight),
                display: true
            )
        }
    }

    private func activeScreen() -> NSScreen {
        let mouse = NSEvent.mouseLocation
        if let screen = NSScreen.screens.first(where: { NSMouseInRect(mouse, $0.frame, false) }) {
            return screen
        }
        return NSScreen.main ?? NSScreen.screens[0]
    }

    private func selectedResult() -> SearchResult? {
        let row = tableView.selectedRow
        guard row >= 0, row < results.count else { return nil }
        return results[row]
    }

    private func moveSelection(by delta: Int) {
        guard !results.isEmpty else { return }
        let current = tableView.selectedRow
        let next = max(0, min(results.count - 1, (current < 0 ? 0 : current) + delta))
        tableView.selectRowIndexes(IndexSet(integer: next), byExtendingSelection: false)
        tableView.scrollRowToVisible(next)
        refreshDefaultFooterHint()
    }

    private func refreshDefaultFooterHint() {
        guard let item = selectedResult() else {
            statusLabel.stringValue = isSearchingFiles
                ? "Searching files…"
                : "Type to search apps, files, or start with ; for snippets"
            return
        }
        switch item.kind {
        case .app:
            statusLabel.stringValue = item.isRunning
                ? "↵ Switch to app   ⌘↵ Reveal in Finder"
                : "↵ Launch app   ⌘↵ Reveal in Finder"
        case .snippet:
            statusLabel.stringValue = "↵ Paste snippet   ⌘↵ Copy to clipboard"
        case .file:
            statusLabel.stringValue = item.isDirectory
                ? "↵ Open folder   ⌘↵ Reveal in Finder"
                : "↵ Open file   ⌘↵ Reveal in Finder"
        }
    }

    @objc private func handleRowDoubleClick() {
        guard let item = selectedResult() else { return }
        onPrimaryAction?(item)
    }

    // MARK: - NSWindowDelegate

    func windowDidResignKey(_ notification: Notification) {
        hide()
    }

    // MARK: - NSTextFieldDelegate

    func controlTextDidChange(_ obj: Notification) {
        let query = searchField.stringValue
        modePill.isHidden = !query.trimmingCharacters(in: .whitespaces).hasPrefix(";")
        onQueryChanged?(query)
    }

    func control(
        _ control: NSControl,
        textView: NSTextView,
        doCommandBy commandSelector: Selector
    ) -> Bool {
        if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
            hide()
            return true
        }
        if commandSelector == #selector(NSResponder.moveUp(_:)) {
            moveSelection(by: -1)
            return true
        }
        if commandSelector == #selector(NSResponder.moveDown(_:)) {
            moveSelection(by: 1)
            return true
        }
        if commandSelector == #selector(NSResponder.insertNewline(_:)) {
            guard let item = selectedResult() else { return true }
            let flags = NSApp.currentEvent?.modifierFlags.intersection([.command, .option, .control, .shift]) ?? []
            if flags.contains(.command) {
                onSecondaryAction?(item)
            } else {
                onPrimaryAction?(item)
            }
            return true
        }
        return false
    }

    // MARK: - NSTableViewDataSource & NSTableViewDelegate

    func numberOfRows(in tableView: NSTableView) -> Int {
        results.count
    }

    func tableView(_ tableView: NSTableView, rowViewForRow row: Int) -> NSTableRowView? {
        RoundedSelectionRowView()
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let identifier = NSUserInterfaceItemIdentifier("GlintResultCell")
        let cell: ResultRowCellView
        if let reused = tableView.makeView(withIdentifier: identifier, owner: self) as? ResultRowCellView {
            cell = reused
        } else {
            cell = ResultRowCellView()
            cell.identifier = identifier
        }

        let item = results[row]
        let icon = item.path.flatMap { iconProvider?($0) }
        cell.configure(with: item, icon: icon)
        return cell
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        refreshDefaultFooterHint()
    }
}
