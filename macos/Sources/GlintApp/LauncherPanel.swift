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

private final class SurfaceEffectView: NSVisualEffectView {
    var onAppearanceChanged: (() -> Void)?

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        onAppearanceChanged?()
    }
}

private final class TintedView: NSView {
    var fillProvider: ((NSAppearance) -> NSColor)? {
        didSet { updateFill() }
    }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateFill()
    }

    func updateFill() {
        guard let fillProvider else { return }
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = fillProvider(effectiveAppearance).cgColor
        }
    }
}

private final class KeycapView: NSView {
    private let label = NSTextField(labelWithString: "")

    init(symbol: String) {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 5
        layer?.cornerCurve = .continuous
        layer?.borderWidth = 0.5

        label.translatesAutoresizingMaskIntoConstraints = false
        label.stringValue = symbol
        label.font = .systemFont(ofSize: 10.5, weight: .medium)
        label.textColor = .secondaryLabelColor
        label.alignment = .center

        addSubview(label)
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 19),
            widthAnchor.constraint(greaterThanOrEqualToConstant: 20),
            label.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 5),
            label.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -5),
            label.centerYAnchor.constraint(equalTo: centerYAnchor, constant: -0.5),
        ])
        refreshColors()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshColors()
    }

    private func refreshColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            let isDark = effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(isDark ? 0.09 : 0.06).cgColor
            layer?.borderColor = NSColor.labelColor.withAlphaComponent(isDark ? 0.12 : 0.10).cgColor
        }
    }
}

private final class ActionHintView: NSStackView {
    private let titleLabel = NSTextField(labelWithString: "")
    private let keycapsStack = NSStackView()

    init() {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        orientation = .horizontal
        alignment = .centerY
        spacing = 6

        titleLabel.font = .systemFont(ofSize: 11.5, weight: .medium)
        titleLabel.textColor = .secondaryLabelColor

        keycapsStack.orientation = .horizontal
        keycapsStack.alignment = .centerY
        keycapsStack.spacing = 3

        addArrangedSubview(titleLabel)
        addArrangedSubview(keycapsStack)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(title: String, keys: [String]) {
        titleLabel.stringValue = title
        for view in keycapsStack.arrangedSubviews {
            keycapsStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        for key in keys {
            keycapsStack.addArrangedSubview(KeycapView(symbol: key))
        }
    }
}

private final class NonFocusStealingTableView: NSTableView {
    override var acceptsFirstResponder: Bool { false }
}

private final class RoundedSelectionRowView: NSTableRowView {
    override var isEmphasized: Bool {
        get { true }
        set {}
    }

    override func drawSelection(in dirtyRect: NSRect) {
        guard selectionHighlightStyle != .none else { return }
        let insetRect = bounds.insetBy(dx: 8, dy: 1)
        let path = NSBezierPath(roundedRect: insetRect, xRadius: 8, yRadius: 8)

        let isDark = effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        NSColor.labelColor.withAlphaComponent(isDark ? 0.115 : 0.08).setFill()
        path.fill()

        NSColor.labelColor.withAlphaComponent(isDark ? 0.08 : 0.06).setStroke()
        path.lineWidth = 0.5
        path.stroke()
    }
}

private final class ResultRowCellView: NSTableCellView {
    private let iconContainer = NSView()
    private let iconImageView = NSImageView()
    private let titleLabel = NSTextField(labelWithString: "")
    private let subtitleLabel = NSTextField(labelWithString: "")
    private let trailingStack = NSStackView()
    private let runningDot = NSView()
    private let keywordPillContainer = NSView()
    private let keywordPillLabel = NSTextField(labelWithString: "")
    private let badgeLabel = NSTextField(labelWithString: "")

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
        iconContainer.layer?.cornerCurve = .continuous

        iconImageView.translatesAutoresizingMaskIntoConstraints = false
        iconImageView.imageScaling = .scaleProportionallyUpOrDown
        iconContainer.addSubview(iconImageView)

        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1
        titleLabel.setContentHuggingPriority(.defaultHigh, for: .horizontal)
        titleLabel.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)

        subtitleLabel.translatesAutoresizingMaskIntoConstraints = false
        subtitleLabel.font = .systemFont(ofSize: 12.5, weight: .regular)
        subtitleLabel.textColor = .tertiaryLabelColor
        subtitleLabel.lineBreakMode = .byTruncatingMiddle
        subtitleLabel.maximumNumberOfLines = 1
        subtitleLabel.setContentHuggingPriority(.defaultLow, for: .horizontal)
        subtitleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        let textStack = NSStackView(views: [titleLabel, subtitleLabel])
        textStack.translatesAutoresizingMaskIntoConstraints = false
        textStack.orientation = .horizontal
        textStack.alignment = .firstBaseline
        textStack.spacing = 8

        runningDot.translatesAutoresizingMaskIntoConstraints = false
        runningDot.wantsLayer = true
        runningDot.layer?.cornerRadius = 2.5

        keywordPillContainer.translatesAutoresizingMaskIntoConstraints = false
        keywordPillContainer.wantsLayer = true
        keywordPillContainer.layer?.cornerRadius = 5
        keywordPillContainer.layer?.cornerCurve = .continuous

        keywordPillLabel.translatesAutoresizingMaskIntoConstraints = false
        keywordPillLabel.font = .monospacedSystemFont(ofSize: 10.5, weight: .medium)
        keywordPillLabel.textColor = .secondaryLabelColor
        keywordPillContainer.addSubview(keywordPillLabel)

        badgeLabel.translatesAutoresizingMaskIntoConstraints = false
        badgeLabel.font = .systemFont(ofSize: 11.5, weight: .regular)
        badgeLabel.textColor = .tertiaryLabelColor

        trailingStack.translatesAutoresizingMaskIntoConstraints = false
        trailingStack.orientation = .horizontal
        trailingStack.alignment = .centerY
        trailingStack.spacing = 7
        trailingStack.addArrangedSubview(runningDot)
        trailingStack.addArrangedSubview(keywordPillContainer)
        trailingStack.addArrangedSubview(badgeLabel)
        trailingStack.setContentHuggingPriority(.required, for: .horizontal)
        trailingStack.setContentCompressionResistancePriority(.required, for: .horizontal)

        addSubview(iconContainer)
        addSubview(textStack)
        addSubview(trailingStack)

        NSLayoutConstraint.activate([
            iconContainer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),
            iconContainer.centerYAnchor.constraint(equalTo: centerYAnchor),
            iconContainer.widthAnchor.constraint(equalToConstant: 22),
            iconContainer.heightAnchor.constraint(equalToConstant: 22),

            iconImageView.centerXAnchor.constraint(equalTo: iconContainer.centerXAnchor),
            iconImageView.centerYAnchor.constraint(equalTo: iconContainer.centerYAnchor),
            iconImageView.widthAnchor.constraint(equalToConstant: 21),
            iconImageView.heightAnchor.constraint(equalToConstant: 21),

            runningDot.widthAnchor.constraint(equalToConstant: 5),
            runningDot.heightAnchor.constraint(equalToConstant: 5),

            keywordPillLabel.leadingAnchor.constraint(equalTo: keywordPillContainer.leadingAnchor, constant: 5),
            keywordPillLabel.trailingAnchor.constraint(equalTo: keywordPillContainer.trailingAnchor, constant: -5),
            keywordPillLabel.topAnchor.constraint(equalTo: keywordPillContainer.topAnchor, constant: 2),
            keywordPillLabel.bottomAnchor.constraint(equalTo: keywordPillContainer.bottomAnchor, constant: -2),

            textStack.leadingAnchor.constraint(equalTo: iconContainer.trailingAnchor, constant: 10),
            textStack.centerYAnchor.constraint(equalTo: centerYAnchor),
            textStack.trailingAnchor.constraint(lessThanOrEqualTo: trailingStack.leadingAnchor, constant: -12),

            trailingStack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -18),
            trailingStack.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    func configure(with result: SearchResult, icon: NSImage?) {
        titleLabel.attributedStringValue = highlightedTitle(
            result.title,
            indices: result.matchIndices
        )

        effectiveAppearance.performAsCurrentDrawingAppearance {
            runningDot.layer?.backgroundColor = NSColor.systemGreen.withAlphaComponent(0.9).cgColor
            keywordPillContainer.layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(0.075).cgColor
        }

        switch result.kind {
        case .app:
            iconContainer.layer?.backgroundColor = NSColor.clear.cgColor
            iconImageView.image = icon
            iconImageView.contentTintColor = nil
            subtitleLabel.isHidden = true
            runningDot.isHidden = !result.isRunning
            keywordPillContainer.isHidden = true
            badgeLabel.stringValue = result.isRunning ? "Running" : "Application"
            badgeLabel.isHidden = false

        case .snippet:
            effectiveAppearance.performAsCurrentDrawingAppearance {
                iconContainer.layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(0.08).cgColor
            }
            let symbol = NSImage(
                systemSymbolName: "text.quote",
                accessibilityDescription: "Snippet"
            )?.withSymbolConfiguration(.init(pointSize: 11, weight: .semibold))
            iconImageView.image = symbol
            iconImageView.contentTintColor = .secondaryLabelColor
            subtitleLabel.stringValue = result.subtitle
            subtitleLabel.isHidden = result.subtitle.isEmpty
            runningDot.isHidden = true
            if let kw = result.keyword, !kw.isEmpty {
                keywordPillLabel.stringValue = kw
                keywordPillContainer.isHidden = false
            } else {
                keywordPillContainer.isHidden = true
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
            keywordPillContainer.isHidden = true
            badgeLabel.stringValue = result.isDirectory ? "Folder" : "File"
            badgeLabel.isHidden = false
        }
    }

    /// Highlights Unicode scalar indices returned by `glint-core`, using `unicodeScalars`
    /// so combining marks (NFD) stay aligned with UTF-16 NSRange offsets.
    private func highlightedTitle(_ title: String, indices: [Int]) -> NSAttributedString {
        let hasMatches = !indices.isEmpty
        let baseFont = NSFont.systemFont(ofSize: 13.5, weight: hasMatches ? .regular : .medium)
        let matchFont = NSFont.systemFont(ofSize: 13.5, weight: .semibold)
        let baseColor = hasMatches
            ? NSColor.labelColor.withAlphaComponent(0.72)
            : NSColor.labelColor

        let attributed = NSMutableAttributedString(
            string: title,
            attributes: [
                .font: baseFont,
                .foregroundColor: baseColor,
            ]
        )

        guard hasMatches else { return attributed }
        let indexSet = Set(indices)
        var utf16Offset = 0
        for (scalarIdx, scalar) in title.unicodeScalars.enumerated() {
            let len = scalar.utf16.count
            if indexSet.contains(scalarIdx) {
                attributed.addAttributes(
                    [
                        .font: matchFont,
                        .foregroundColor: NSColor.labelColor,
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
    private let visualEffect = SurfaceEffectView()
    private let searchIcon = NSImageView()
    private let searchField = NSTextField()
    private let modePillContainer = NSView()
    private let modePillLabel = NSTextField(labelWithString: "Snippets")
    private let sectionHeaderContainer = NSView()
    private let sectionHeaderLabel = NSTextField(labelWithString: "")
    private let scrollView = NSScrollView()
    private let tableView = NonFocusStealingTableView()
    private let emptyLabel = NSTextField(labelWithString: "No matching apps, snippets, or files")
    private let footer = TintedView()
    private let footerMark = NSImageView()
    private let statusLabel = NSTextField(labelWithString: "")
    private let actionsStack = NSStackView()
    private let primaryHint = ActionHintView()
    private let secondaryHint = ActionHintView()

    private var sectionHeaderHeightConstraint: NSLayoutConstraint!
    private var scrollHeightConstraint: NSLayoutConstraint!
    private var results: [SearchResult] = []
    private var sectionTitle: String?
    private var isSearchingFiles = false
    private var panelWidth: CGFloat = 640
    private var maxVisibleRows: Int = 8
    private var transientStatusResetWorkItem: DispatchWorkItem?
    private var pendingHideWorkItem: DispatchWorkItem?

    private let searchBarHeight: CGFloat = 52
    private let sectionBarHeight: CGFloat = 22
    private let rowHeight: CGFloat = 38
    private let footerHeight: CGFloat = 34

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
        refreshSurfaceColors()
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
        visualEffect.layer?.cornerRadius = 16
        visualEffect.layer?.cornerCurve = .continuous
        visualEffect.layer?.masksToBounds = true
        visualEffect.layer?.borderWidth = 0.75
        visualEffect.onAppearanceChanged = { [weak self] in
            self?.refreshSurfaceColors()
        }

        panel.contentView = visualEffect

        let searchHeader = NSView()
        searchHeader.translatesAutoresizingMaskIntoConstraints = false

        searchIcon.translatesAutoresizingMaskIntoConstraints = false
        searchIcon.image = NSImage(
            systemSymbolName: "magnifyingglass",
            accessibilityDescription: "Search"
        )?.withSymbolConfiguration(.init(pointSize: 15, weight: .medium))
        searchIcon.contentTintColor = .tertiaryLabelColor

        searchField.translatesAutoresizingMaskIntoConstraints = false
        searchField.isBordered = false
        searchField.isBezeled = false
        searchField.drawsBackground = false
        searchField.focusRingType = .none
        searchField.font = .systemFont(ofSize: 18, weight: .regular)
        searchField.textColor = .labelColor
        searchField.placeholderAttributedString = NSAttributedString(
            string: "Search apps, snippets, or files…",
            attributes: [
                .font: NSFont.systemFont(ofSize: 18, weight: .regular),
                .foregroundColor: NSColor.placeholderTextColor,
            ]
        )
        searchField.delegate = self

        modePillContainer.translatesAutoresizingMaskIntoConstraints = false
        modePillContainer.wantsLayer = true
        modePillContainer.layer?.cornerRadius = 6
        modePillContainer.layer?.cornerCurve = .continuous
        modePillContainer.isHidden = true

        modePillLabel.translatesAutoresizingMaskIntoConstraints = false
        modePillLabel.font = .systemFont(ofSize: 11, weight: .medium)
        modePillLabel.textColor = .secondaryLabelColor
        modePillContainer.addSubview(modePillLabel)

        searchHeader.addSubview(searchIcon)
        searchHeader.addSubview(searchField)
        searchHeader.addSubview(modePillContainer)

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
        scrollView.automaticallyAdjustsContentInsets = false
        scrollView.contentInsets = NSEdgeInsets(top: 2, left: 0, bottom: 6, right: 0)

        emptyLabel.translatesAutoresizingMaskIntoConstraints = false
        emptyLabel.font = .systemFont(ofSize: 13, weight: .regular)
        emptyLabel.textColor = .tertiaryLabelColor
        emptyLabel.alignment = .center
        emptyLabel.isHidden = true

        footer.translatesAutoresizingMaskIntoConstraints = false
        footer.fillProvider = { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return NSColor.labelColor.withAlphaComponent(isDark ? 0.045 : 0.035)
        }

        footerMark.translatesAutoresizingMaskIntoConstraints = false
        footerMark.image = NSImage(
            systemSymbolName: "sparkle",
            accessibilityDescription: "Glint"
        )?.withSymbolConfiguration(.init(pointSize: 11, weight: .medium))
        footerMark.contentTintColor = .tertiaryLabelColor

        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        statusLabel.font = .systemFont(ofSize: 11.5, weight: .regular)
        statusLabel.textColor = .tertiaryLabelColor
        statusLabel.lineBreakMode = .byTruncatingTail
        statusLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        actionsStack.translatesAutoresizingMaskIntoConstraints = false
        actionsStack.orientation = .horizontal
        actionsStack.alignment = .centerY
        actionsStack.spacing = 14
        actionsStack.addArrangedSubview(primaryHint)
        actionsStack.addArrangedSubview(secondaryHint)
        actionsStack.setContentHuggingPriority(.required, for: .horizontal)
        actionsStack.setContentCompressionResistancePriority(.required, for: .horizontal)

        footer.addSubview(footerMark)
        footer.addSubview(statusLabel)
        footer.addSubview(actionsStack)

        visualEffect.addSubview(searchHeader)
        visualEffect.addSubview(sectionHeaderContainer)
        visualEffect.addSubview(scrollView)
        visualEffect.addSubview(emptyLabel)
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
            searchIcon.widthAnchor.constraint(equalToConstant: 18),
            searchIcon.heightAnchor.constraint(equalToConstant: 18),

            searchField.leadingAnchor.constraint(equalTo: searchIcon.trailingAnchor, constant: 10),
            searchField.centerYAnchor.constraint(equalTo: searchHeader.centerYAnchor),
            searchField.trailingAnchor.constraint(equalTo: modePillContainer.leadingAnchor, constant: -10),

            modePillLabel.leadingAnchor.constraint(equalTo: modePillContainer.leadingAnchor, constant: 7),
            modePillLabel.trailingAnchor.constraint(equalTo: modePillContainer.trailingAnchor, constant: -7),
            modePillLabel.topAnchor.constraint(equalTo: modePillContainer.topAnchor, constant: 3),
            modePillLabel.bottomAnchor.constraint(equalTo: modePillContainer.bottomAnchor, constant: -3),

            modePillContainer.trailingAnchor.constraint(equalTo: searchHeader.trailingAnchor, constant: -16),
            modePillContainer.centerYAnchor.constraint(equalTo: searchHeader.centerYAnchor),

            sectionHeaderContainer.topAnchor.constraint(equalTo: searchHeader.bottomAnchor),
            sectionHeaderContainer.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            sectionHeaderContainer.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            sectionHeaderHeightConstraint,

            sectionHeaderLabel.leadingAnchor.constraint(equalTo: sectionHeaderContainer.leadingAnchor, constant: 18),
            sectionHeaderLabel.bottomAnchor.constraint(equalTo: sectionHeaderContainer.bottomAnchor, constant: -3),

            scrollView.topAnchor.constraint(equalTo: sectionHeaderContainer.bottomAnchor),
            scrollView.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            scrollHeightConstraint,

            emptyLabel.centerXAnchor.constraint(equalTo: scrollView.centerXAnchor),
            emptyLabel.centerYAnchor.constraint(equalTo: scrollView.centerYAnchor, constant: -2),

            footer.topAnchor.constraint(equalTo: scrollView.bottomAnchor),
            footer.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            footer.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            footer.bottomAnchor.constraint(equalTo: visualEffect.bottomAnchor),
            footer.heightAnchor.constraint(equalToConstant: footerHeight),

            footerMark.leadingAnchor.constraint(equalTo: footer.leadingAnchor, constant: 16),
            footerMark.centerYAnchor.constraint(equalTo: footer.centerYAnchor),
            footerMark.widthAnchor.constraint(equalToConstant: 14),
            footerMark.heightAnchor.constraint(equalToConstant: 14),

            statusLabel.leadingAnchor.constraint(equalTo: footerMark.trailingAnchor, constant: 7),
            statusLabel.centerYAnchor.constraint(equalTo: footer.centerYAnchor),
            statusLabel.trailingAnchor.constraint(lessThanOrEqualTo: actionsStack.leadingAnchor, constant: -12),

            actionsStack.trailingAnchor.constraint(equalTo: footer.trailingAnchor, constant: -14),
            actionsStack.centerYAnchor.constraint(equalTo: footer.centerYAnchor),
        ])
    }

    private func refreshSurfaceColors() {
        visualEffect.effectiveAppearance.performAsCurrentDrawingAppearance {
            let isDark = visualEffect.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            visualEffect.layer?.borderColor = (isDark
                ? NSColor.white.withAlphaComponent(0.14)
                : NSColor.black.withAlphaComponent(0.10)).cgColor
            modePillContainer.layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(isDark ? 0.10 : 0.07).cgColor
        }
        footer.updateFill()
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
        refreshSurfaceColors()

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
        modePillContainer.isHidden = true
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
        statusLabel.textColor = .secondaryLabelColor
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

        let chromeHeight = searchBarHeight + activeSectionHeight + footerHeight
        let topAnchor = reposition
            ? visibleFrame.maxY - (visibleFrame.height * 0.21)
            : min(panel.frame.maxY, visibleFrame.maxY - 24)
        let availableBelowTop = max(rowHeight * 3, topAnchor - visibleFrame.minY - 24 - chromeHeight)
        let maxListHeight = min(availableBelowTop, visibleFrame.height * 0.72 - chromeHeight)

        let queryNotEmpty = !searchField.stringValue.trimmingCharacters(in: .whitespaces).isEmpty
        let visibleRows = min(results.count, maxVisibleRows)
        let desiredListHeight: CGFloat
        if visibleRows > 0 {
            desiredListHeight = CGFloat(visibleRows) * rowHeight + 8
        } else if queryNotEmpty {
            desiredListHeight = 50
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
        panel.invalidateShadow()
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
        statusLabel.textColor = .tertiaryLabelColor
        guard let item = selectedResult() else {
            statusLabel.stringValue = isSearchingFiles ? "Searching files…" : "; for snippets"
            primaryHint.isHidden = true
            secondaryHint.isHidden = false
            secondaryHint.configure(title: "Close", keys: ["esc"])
            return
        }

        statusLabel.stringValue = "; for snippets"
        primaryHint.isHidden = false
        secondaryHint.isHidden = false

        switch item.kind {
        case .app:
            primaryHint.configure(
                title: item.isRunning ? "Switch to App" : "Open App",
                keys: ["↵"]
            )
            secondaryHint.configure(title: "Reveal", keys: ["⌘", "↵"])

        case .snippet:
            primaryHint.configure(title: "Paste Snippet", keys: ["↵"])
            secondaryHint.configure(title: "Copy", keys: ["⌘", "↵"])

        case .file:
            primaryHint.configure(
                title: item.isDirectory ? "Open Folder" : "Open File",
                keys: ["↵"]
            )
            secondaryHint.configure(title: "Reveal", keys: ["⌘", "↵"])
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
        modePillContainer.isHidden = !query.trimmingCharacters(in: .whitespaces).hasPrefix(";")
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
