import AppKit

private final class NonActivatingPanel: NSPanel {
    var isEditingSnippet = false
    var isConfirmingAction = false
    var onMoveUp: (() -> Void)?
    var onMoveDown: (() -> Void)?
    var onConfirmReturn: (() -> Void)?
    var onCommandReturn: (() -> Void)?
    var onCommandReload: (() -> Void)?
    var onCommandNewSnippet: (() -> Void)?
    var onCommandEditSnippet: (() -> Void)?
    var onCommandDeleteSnippet: (() -> Void)?
    var onEscapeKey: (() -> Void)?

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func cancelOperation(_ sender: Any?) {
        onEscapeKey?()
    }

    override func keyDown(with event: NSEvent) {
        if isConfirmingAction {
            let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])
            if flags.isEmpty && (event.keyCode == 36 || event.keyCode == 76) {
                if !event.isARepeat {
                    onConfirmReturn?()
                }
                return
            }
            if flags.isEmpty && event.keyCode == 53 {
                onEscapeKey?()
                return
            }
        }
        super.keyDown(with: event)
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // Mask only explicit shortcut modifiers so Caps Lock, Num Lock, or Fn don't disable bindings.
        let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])

        if flags.isEmpty && event.keyCode == 53 { // Esc
            onEscapeKey?()
            return true
        }

        if isConfirmingAction {
            if flags.isEmpty && (event.keyCode == 36 || event.keyCode == 76) {
                if !event.isARepeat {
                    onConfirmReturn?()
                }
                return true
            }
            return super.performKeyEquivalent(with: event)
        }

        if !isEditingSnippet, flags == .control,
           let chars = event.charactersIgnoringModifiers?.lowercased()
        {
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
            if event.keyCode == 51 || event.keyCode == 117 { // Delete / Forward Delete
                onCommandDeleteSnippet?()
                return true
            }
            if let chars = event.charactersIgnoringModifiers?.lowercased() {
                switch chars {
                case "r":
                    if !isEditingSnippet {
                        onCommandReload?()
                        return true
                    }
                case "n":
                    if !isEditingSnippet {
                        onCommandNewSnippet?()
                        return true
                    }
                case "e":
                    if !isEditingSnippet {
                        onCommandEditSnippet?()
                        return true
                    }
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
    var borderProvider: ((NSAppearance) -> NSColor)? {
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
        effectiveAppearance.performAsCurrentDrawingAppearance {
            if let fillProvider {
                layer?.backgroundColor = fillProvider(effectiveAppearance).cgColor
            }
            if let borderProvider {
                layer?.borderColor = borderProvider(effectiveAppearance).cgColor
            }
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
    private var currentTitle: String?
    private var currentKeys: [String] = []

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
        if title == currentTitle && keys == currentKeys {
            return
        }
        currentTitle = title
        titleLabel.stringValue = title
        guard keys != currentKeys else { return }
        currentKeys = keys
        for view in keycapsStack.arrangedSubviews {
            keycapsStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        for key in keys {
            keycapsStack.addArrangedSubview(KeycapView(symbol: key))
        }
    }
}

private final class SnippetTextView: NSTextView {
    var onCancel: (() -> Void)?
    var onBacktab: (() -> Void)?

    override func cancelOperation(_ sender: Any?) {
        onCancel?()
    }

    override func insertBacktab(_ sender: Any?) {
        onBacktab?()
    }
}

private final class SnippetEditorView: NSView, NSTextFieldDelegate {
    var onSaveRequested: (() -> Void)?
    var onCancelRequested: (() -> Void)?

    private let headerIcon = NSImageView()
    private let headerTitle = NSTextField(labelWithString: "New Snippet")
    private let headerSubtitle = NSTextField(labelWithString: "Saved in snippets.toml")

    private let nameCaption = NSTextField(labelWithString: "Name")
    private let nameBox = TintedView()
    let nameField = NSTextField()

    private let keywordCaption = NSTextField(labelWithString: "Keyword (optional)")
    private let keywordBox = TintedView()
    let keywordField = NSTextField()

    private let contentCaption = NSTextField(labelWithString: "Content")
    private let contentBox = TintedView()
    private let contentScroll = NSScrollView()
    let contentTextView = SnippetTextView()
    private let placeholderHelp = NSTextField(
        labelWithString: "Placeholders: {{date}}, {{time}}, {{datetime}}, {{clipboard}}"
    )

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setupViews()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(editing: SnippetRecord?, prefilledName: String? = nil) {
        if let editing {
            headerTitle.stringValue = "Edit Snippet"
            nameField.stringValue = editing.name
            keywordField.stringValue = editing.keyword ?? ""
            contentTextView.string = editing.content
        } else {
            headerTitle.stringValue = "New Snippet"
            nameField.stringValue = prefilledName ?? ""
            keywordField.stringValue = ""
            contentTextView.string = ""
        }
    }

    func refreshAppearance() {
        nameBox.updateFill()
        keywordBox.updateFill()
        contentBox.updateFill()
    }

    private func setupViews() {
        let styleInputBox: (TintedView) -> Void = { box in
            box.translatesAutoresizingMaskIntoConstraints = false
            box.layer?.cornerRadius = 8
            box.layer?.cornerCurve = .continuous
            box.layer?.borderWidth = 0.75
            box.fillProvider = { appearance in
                let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
                return NSColor.labelColor.withAlphaComponent(isDark ? 0.065 : 0.04)
            }
            box.borderProvider = { appearance in
                let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
                return NSColor.labelColor.withAlphaComponent(isDark ? 0.13 : 0.10)
            }
        }

        let styleCaption: (NSTextField) -> Void = { label in
            label.translatesAutoresizingMaskIntoConstraints = false
            label.font = .systemFont(ofSize: 11, weight: .semibold)
            label.textColor = .tertiaryLabelColor
        }

        headerIcon.translatesAutoresizingMaskIntoConstraints = false
        headerIcon.image = NSImage(
            systemSymbolName: "text.quote",
            accessibilityDescription: "Snippet"
        )?.withSymbolConfiguration(.init(pointSize: 14, weight: .semibold))
        headerIcon.contentTintColor = .secondaryLabelColor

        headerTitle.translatesAutoresizingMaskIntoConstraints = false
        headerTitle.font = .systemFont(ofSize: 15, weight: .semibold)
        headerTitle.textColor = .labelColor

        headerSubtitle.translatesAutoresizingMaskIntoConstraints = false
        headerSubtitle.font = .systemFont(ofSize: 11.5, weight: .regular)
        headerSubtitle.textColor = .tertiaryLabelColor

        styleCaption(nameCaption)
        styleCaption(keywordCaption)
        styleCaption(contentCaption)

        styleInputBox(nameBox)
        styleInputBox(keywordBox)
        styleInputBox(contentBox)

        nameField.translatesAutoresizingMaskIntoConstraints = false
        nameField.isBordered = false
        nameField.isBezeled = false
        nameField.drawsBackground = false
        nameField.focusRingType = .none
        nameField.font = .systemFont(ofSize: 13.5, weight: .regular)
        nameField.textColor = .labelColor
        nameField.placeholderString = "Email sign-off"
        nameField.delegate = self
        nameBox.addSubview(nameField)

        keywordField.translatesAutoresizingMaskIntoConstraints = false
        keywordField.isBordered = false
        keywordField.isBezeled = false
        keywordField.drawsBackground = false
        keywordField.focusRingType = .none
        keywordField.font = .monospacedSystemFont(ofSize: 13, weight: .regular)
        keywordField.textColor = .labelColor
        keywordField.placeholderString = "sig"
        keywordField.delegate = self
        keywordBox.addSubview(keywordField)

        contentTextView.isRichText = false
        contentTextView.importsGraphics = false
        contentTextView.allowsUndo = true
        contentTextView.isAutomaticQuoteSubstitutionEnabled = false
        contentTextView.isAutomaticDashSubstitutionEnabled = false
        contentTextView.isAutomaticTextReplacementEnabled = false
        contentTextView.isAutomaticSpellingCorrectionEnabled = false
        contentTextView.drawsBackground = false
        contentTextView.font = .systemFont(ofSize: 13, weight: .regular)
        contentTextView.textColor = .labelColor
        contentTextView.insertionPointColor = .labelColor
        contentTextView.textContainerInset = NSSize(width: 8, height: 8)
        contentTextView.isVerticallyResizable = true
        contentTextView.isHorizontallyResizable = false
        contentTextView.autoresizingMask = [.width]
        contentTextView.textContainer?.widthTracksTextView = true
        contentTextView.onCancel = { [weak self] in self?.onCancelRequested?() }
        contentTextView.onBacktab = { [weak self] in
            guard let self else { return }
            self.window?.makeFirstResponder(self.keywordField)
        }

        contentScroll.translatesAutoresizingMaskIntoConstraints = false
        contentScroll.documentView = contentTextView
        contentScroll.drawsBackground = false
        contentScroll.hasVerticalScroller = true
        contentScroll.autohidesScrollers = true
        contentScroll.borderType = .noBorder
        contentBox.addSubview(contentScroll)

        placeholderHelp.translatesAutoresizingMaskIntoConstraints = false
        placeholderHelp.font = .systemFont(ofSize: 11, weight: .regular)
        placeholderHelp.textColor = .tertiaryLabelColor

        nameField.nextKeyView = keywordField
        keywordField.nextKeyView = contentTextView
        contentTextView.nextKeyView = nameField

        addSubview(headerIcon)
        addSubview(headerTitle)
        addSubview(headerSubtitle)
        addSubview(nameCaption)
        addSubview(nameBox)
        addSubview(keywordCaption)
        addSubview(keywordBox)
        addSubview(contentCaption)
        addSubview(contentBox)
        addSubview(placeholderHelp)

        NSLayoutConstraint.activate([
            headerIcon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),
            headerIcon.topAnchor.constraint(equalTo: topAnchor, constant: 16),
            headerIcon.widthAnchor.constraint(equalToConstant: 18),
            headerIcon.heightAnchor.constraint(equalToConstant: 18),

            headerTitle.leadingAnchor.constraint(equalTo: headerIcon.trailingAnchor, constant: 8),
            headerTitle.centerYAnchor.constraint(equalTo: headerIcon.centerYAnchor),

            headerSubtitle.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -18),
            headerSubtitle.centerYAnchor.constraint(equalTo: headerIcon.centerYAnchor),

            nameCaption.topAnchor.constraint(equalTo: headerIcon.bottomAnchor, constant: 16),
            nameCaption.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),

            keywordCaption.centerYAnchor.constraint(equalTo: nameCaption.centerYAnchor),
            keywordCaption.leadingAnchor.constraint(equalTo: keywordBox.leadingAnchor),

            nameBox.topAnchor.constraint(equalTo: nameCaption.bottomAnchor, constant: 5),
            nameBox.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),
            nameBox.heightAnchor.constraint(equalToConstant: 34),

            keywordBox.topAnchor.constraint(equalTo: nameBox.topAnchor),
            keywordBox.leadingAnchor.constraint(equalTo: nameBox.trailingAnchor, constant: 10),
            keywordBox.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -18),
            keywordBox.widthAnchor.constraint(equalToConstant: 180),
            keywordBox.heightAnchor.constraint(equalToConstant: 34),

            nameField.leadingAnchor.constraint(equalTo: nameBox.leadingAnchor, constant: 10),
            nameField.trailingAnchor.constraint(equalTo: nameBox.trailingAnchor, constant: -10),
            nameField.centerYAnchor.constraint(equalTo: nameBox.centerYAnchor),

            keywordField.leadingAnchor.constraint(equalTo: keywordBox.leadingAnchor, constant: 10),
            keywordField.trailingAnchor.constraint(equalTo: keywordBox.trailingAnchor, constant: -10),
            keywordField.centerYAnchor.constraint(equalTo: keywordBox.centerYAnchor),

            contentCaption.topAnchor.constraint(equalTo: nameBox.bottomAnchor, constant: 12),
            contentCaption.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),

            contentBox.topAnchor.constraint(equalTo: contentCaption.bottomAnchor, constant: 5),
            contentBox.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),
            contentBox.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -18),
            contentBox.heightAnchor.constraint(equalToConstant: 126),

            contentScroll.topAnchor.constraint(equalTo: contentBox.topAnchor),
            contentScroll.bottomAnchor.constraint(equalTo: contentBox.bottomAnchor),
            contentScroll.leadingAnchor.constraint(equalTo: contentBox.leadingAnchor),
            contentScroll.trailingAnchor.constraint(equalTo: contentBox.trailingAnchor),

            placeholderHelp.topAnchor.constraint(equalTo: contentBox.bottomAnchor, constant: 7),
            placeholderHelp.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),
            placeholderHelp.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
        ])
    }

    func control(
        _ control: NSControl,
        textView: NSTextView,
        doCommandBy commandSelector: Selector
    ) -> Bool {
        if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
            onCancelRequested?()
            return true
        }
        if commandSelector == #selector(NSResponder.insertNewline(_:)) {
            let flags = NSApp.currentEvent?.modifierFlags.intersection([.command, .option, .control, .shift]) ?? []
            if flags.contains(.command) {
                onSaveRequested?()
            } else if control === nameField {
                window?.makeFirstResponder(keywordField)
            } else if control === keywordField {
                window?.makeFirstResponder(contentTextView)
            }
            return true
        }
        return false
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
    private static let baseMediumFont = NSFont.systemFont(ofSize: 13.5, weight: .medium)
    private static let baseRegularFont = NSFont.systemFont(ofSize: 13.5, weight: .regular)
    private static let matchSemiboldFont = NSFont.systemFont(ofSize: 13.5, weight: .semibold)
    private static let snippetSymbolImage: NSImage? = NSImage(
        systemSymbolName: "text.quote",
        accessibilityDescription: "Snippet"
    )?.withSymbolConfiguration(.init(pointSize: 11, weight: .semibold))

    private let iconContainer = NSView()
    private let iconImageView = NSImageView()
    private let titleLabel = NSTextField(labelWithString: "")
    private let subtitleLabel = NSTextField(labelWithString: "")
    private let trailingStack = NSStackView()
    private let runningDot = NSView()
    private let keywordPillContainer = NSView()
    private let keywordPillLabel = NSTextField(labelWithString: "")
    private let badgeLabel = NSTextField(labelWithString: "")
    private var showsTintedIconBackdrop = false

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setupViews()
        refreshLayerColors()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshLayerColors()
    }

    private func refreshLayerColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            runningDot.layer?.backgroundColor = NSColor.systemGreen.withAlphaComponent(0.9).cgColor
            keywordPillContainer.layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(0.075).cgColor
            iconContainer.layer?.backgroundColor = showsTintedIconBackdrop
                ? NSColor.labelColor.withAlphaComponent(0.08).cgColor
                : NSColor.clear.cgColor
        }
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

        let needsBackdrop: Bool
        switch result.kind {
        case .app:
            needsBackdrop = false
            iconImageView.image = icon
            iconImageView.contentTintColor = nil
            subtitleLabel.isHidden = true
            runningDot.isHidden = !result.isRunning
            keywordPillContainer.isHidden = true
            badgeLabel.stringValue = result.isRunning ? "Running" : "Application"
            badgeLabel.isHidden = false

        case .snippet:
            needsBackdrop = true
            iconImageView.image = Self.snippetSymbolImage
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
            needsBackdrop = false
            iconImageView.image = icon
            iconImageView.contentTintColor = nil
            subtitleLabel.stringValue = result.subtitle
            subtitleLabel.isHidden = result.subtitle.isEmpty
            runningDot.isHidden = true
            keywordPillContainer.isHidden = true
            badgeLabel.stringValue = result.isDirectory ? "Folder" : "File"
            badgeLabel.isHidden = false

        case .systemAction:
            needsBackdrop = true
            iconImageView.image = SystemActionIcons.image(for: result.icon, pointSize: 11.5)
            iconImageView.contentTintColor = .secondaryLabelColor
            subtitleLabel.stringValue = result.subtitle
            subtitleLabel.isHidden = result.subtitle.isEmpty
            runningDot.isHidden = true
            keywordPillContainer.isHidden = true
            badgeLabel.stringValue = "System"
            badgeLabel.isHidden = false
        }

        if showsTintedIconBackdrop != needsBackdrop {
            showsTintedIconBackdrop = needsBackdrop
            if needsBackdrop {
                effectiveAppearance.performAsCurrentDrawingAppearance {
                    iconContainer.layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(0.08).cgColor
                }
            } else {
                iconContainer.layer?.backgroundColor = NSColor.clear.cgColor
            }
        }
    }

    /// Highlights Unicode scalar indices returned by `glint-core`, using `unicodeScalars`
    /// so combining marks (NFD) stay aligned with UTF-16 NSRange offsets, coalescing contiguous
    /// runs into single attribute ranges.
    private func highlightedTitle(_ title: String, indices: [Int]) -> NSAttributedString {
        let hasMatches = !indices.isEmpty
        let baseFont = hasMatches ? Self.baseRegularFont : Self.baseMediumFont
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
        let matchAttrs: [NSAttributedString.Key: Any] = [
            .font: Self.matchSemiboldFont,
            .foregroundColor: NSColor.labelColor,
        ]
        let indexSet = Set(indices)
        var utf16Offset = 0
        var runStart: Int?
        var runLength = 0

        for (scalarIdx, scalar) in title.unicodeScalars.enumerated() {
            let len = scalar.utf16.count
            if indexSet.contains(scalarIdx) {
                if runStart == nil {
                    runStart = utf16Offset
                    runLength = len
                } else {
                    runLength += len
                }
            } else if let start = runStart {
                attributed.addAttributes(matchAttrs, range: NSRange(location: start, length: runLength))
                runStart = nil
                runLength = 0
            }
            utf16Offset += len
        }
        if let start = runStart {
            attributed.addAttributes(matchAttrs, range: NSRange(location: start, length: runLength))
        }
        return attributed
    }
}

private final class ConfirmationPromptView: NSView {
    var onConfirm: (() -> Void)?
    var onCancel: (() -> Void)?

    private let iconBadge = TintedView()
    private let iconView = NSImageView()
    private let titleLabel = NSTextField(labelWithString: "")
    private let messageLabel = NSTextField(wrappingLabelWithString: "")
    private let cancelButton = NSButton(title: "Cancel", target: nil, action: nil)
    private let confirmButton = NSButton(title: "Confirm", target: nil, action: nil)

    private var isDestructive = false

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setupViews()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(confirmation: ActionConfirmation, iconName: String?) {
        isDestructive = confirmation.destructive
        titleLabel.stringValue = confirmation.title
        messageLabel.stringValue = confirmation.message
        confirmButton.title = confirmation.confirmLabel
        iconView.image = SystemActionIcons.image(for: iconName, pointSize: 16)
        refreshAppearance()
    }

    func refreshAppearance() {
        iconBadge.fillProvider = { [isDestructive] appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            if isDestructive {
                return NSColor.systemRed.withAlphaComponent(isDark ? 0.22 : 0.14)
            }
            return NSColor.labelColor.withAlphaComponent(isDark ? 0.10 : 0.07)
        }
        iconView.contentTintColor = isDestructive ? .systemRed : .secondaryLabelColor
        iconBadge.updateFill()

        effectiveAppearance.performAsCurrentDrawingAppearance {
            let isDark = effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            cancelButton.layer?.backgroundColor = NSColor.labelColor
                .withAlphaComponent(isDark ? 0.10 : 0.07).cgColor
            cancelButton.layer?.borderColor = NSColor.labelColor
                .withAlphaComponent(isDark ? 0.14 : 0.10).cgColor
            cancelButton.attributedTitle = NSAttributedString(
                string: cancelButton.title,
                attributes: [
                    .font: NSFont.systemFont(ofSize: 12.5, weight: .medium),
                    .foregroundColor: NSColor.labelColor,
                ]
            )

            let confirmFill = isDestructive
                ? NSColor.systemRed.withAlphaComponent(0.88)
                : NSColor.controlAccentColor
            confirmButton.layer?.backgroundColor = confirmFill.cgColor
            confirmButton.attributedTitle = NSAttributedString(
                string: confirmButton.title,
                attributes: [
                    .font: NSFont.systemFont(ofSize: 12.5, weight: .semibold),
                    .foregroundColor: NSColor.white,
                ]
            )
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshAppearance()
    }

    private func setupViews() {
        iconBadge.translatesAutoresizingMaskIntoConstraints = false
        iconBadge.layer?.cornerRadius = 10
        iconBadge.layer?.cornerCurve = .continuous

        iconView.translatesAutoresizingMaskIntoConstraints = false
        iconBadge.addSubview(iconView)

        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.font = .systemFont(ofSize: 15, weight: .semibold)
        titleLabel.textColor = .labelColor

        messageLabel.translatesAutoresizingMaskIntoConstraints = false
        messageLabel.font = .systemFont(ofSize: 12.5, weight: .regular)
        messageLabel.textColor = .secondaryLabelColor
        messageLabel.maximumNumberOfLines = 3

        for button in [cancelButton, confirmButton] {
            button.translatesAutoresizingMaskIntoConstraints = false
            button.isBordered = false
            button.wantsLayer = true
            button.layer?.cornerRadius = 7
            button.layer?.cornerCurve = .continuous
            button.target = self
        }
        cancelButton.layer?.borderWidth = 0.5
        cancelButton.action = #selector(handleCancel)
        confirmButton.action = #selector(handleConfirm)

        let buttonRow = NSStackView(views: [cancelButton, confirmButton])
        buttonRow.translatesAutoresizingMaskIntoConstraints = false
        buttonRow.orientation = .horizontal
        buttonRow.alignment = .centerY
        buttonRow.spacing = 8

        addSubview(iconBadge)
        addSubview(titleLabel)
        addSubview(messageLabel)
        addSubview(buttonRow)

        NSLayoutConstraint.activate([
            iconBadge.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 20),
            iconBadge.topAnchor.constraint(equalTo: topAnchor, constant: 20),
            iconBadge.widthAnchor.constraint(equalToConstant: 36),
            iconBadge.heightAnchor.constraint(equalToConstant: 36),

            iconView.centerXAnchor.constraint(equalTo: iconBadge.centerXAnchor),
            iconView.centerYAnchor.constraint(equalTo: iconBadge.centerYAnchor),

            titleLabel.leadingAnchor.constraint(equalTo: iconBadge.trailingAnchor, constant: 14),
            titleLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -20),
            titleLabel.topAnchor.constraint(equalTo: iconBadge.topAnchor, constant: 1),

            messageLabel.leadingAnchor.constraint(equalTo: titleLabel.leadingAnchor),
            messageLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -20),
            messageLabel.topAnchor.constraint(equalTo: titleLabel.bottomAnchor, constant: 4),

            cancelButton.heightAnchor.constraint(equalToConstant: 28),
            cancelButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 72),
            confirmButton.heightAnchor.constraint(equalToConstant: 28),
            confirmButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 88),

            buttonRow.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -20),
            buttonRow.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -16),
        ])
    }

    @objc private func handleCancel() {
        onCancel?()
    }

    @objc private func handleConfirm() {
        onConfirm?()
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
    var onCreateSnippetRequested: (() -> Void)?
    var onEditSnippetRequested: ((SearchResult) -> Void)?
    var onDeleteSnippetRequested: ((SearchResult) -> Void)?
    var onSaveSnippet: ((String?, String, String?, String) -> Void)?
    var onDeleteEditingSnippet: ((String) -> Void)?
    var onConfirmAction: ((SearchResult) -> Void)?
    var onSelectionChanged: (() -> Void)?
    var onDismissed: (() -> Void)?
    var iconProvider: ((String, ItemKind, Bool) -> NSImage)?

    private let panel: NonActivatingPanel
    private let visualEffect = SurfaceEffectView()

    // Search view hierarchy
    private let searchContainer = NSView()
    private let searchIcon = NSImageView()
    private let searchField = NSTextField()
    private let modePillContainer = NSView()
    private let modePillLabel = NSTextField(labelWithString: "Snippets")
    private let sectionHeaderContainer = NSView()
    private let sectionHeaderLabel = NSTextField(labelWithString: "")
    private let scrollView = NSScrollView()
    private let tableView = NonFocusStealingTableView()
    private let emptyLabel = NSTextField(labelWithString: "No matching results")

    // Lazily constructed secondary view hierarchies (avoid NSTextView / button init at launch)
    private var editorView: SnippetEditorView?
    private var confirmationView: ConfirmationPromptView?

    // Shared footer
    private let footer = TintedView()
    private let footerMark = NSImageView()
    private let statusLabel = NSTextField(labelWithString: "")
    private let actionsStack = NSStackView()
    private let primaryHint = ActionHintView()
    private let secondaryHint = ActionHintView()
    private let tertiaryHint = ActionHintView()

    private var sectionHeaderHeightConstraint: NSLayoutConstraint!
    private var scrollHeightConstraint: NSLayoutConstraint!
    private var lastAppliedAppearance: AppearanceConfig?
    private var results: [SearchResult] = []
    private var sectionTitle: String?
    private var isSearchingFiles = false
    private var isEditingSnippet = false
    private var editingSnippetID: String?
    private var userMovedSelection = false
    private var isUpdatingSelectionProgrammatically = false
    private var pendingConfirmationResult: SearchResult?
    private var pendingConfirmation: ActionConfirmation?
    private var confirmationArmedAt: TimeInterval = 0
    private(set) var sessionToken: UInt64 = 0
    private var panelWidth: CGFloat = 640
    private var maxVisibleRows: Int = 8
    private var hasActiveTransientStatus = false
    private var transientStatusResetWorkItem: DispatchWorkItem?
    private var pendingHideWorkItem: DispatchWorkItem?

    private let searchBarHeight: CGFloat = 52
    private let sectionBarHeight: CGFloat = 22
    private let rowHeight: CGFloat = 38
    private let footerHeight: CGFloat = 34
    private let editorBodyHeight: CGFloat = 286
    private let confirmationBodyHeight: CGFloat = 142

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
            defer: true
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
        panel.onConfirmReturn = { [weak self] in
            self?.confirmPendingAction(fromKeyboard: true)
        }
        panel.onCommandReturn = { [weak self] in
            guard let self else { return }
            if self.isEditingSnippet {
                self.submitSnippetEditor()
            } else if self.pendingConfirmationResult == nil, let item = self.selectedResult() {
                self.onSecondaryAction?(item)
            }
        }
        panel.onCommandReload = { [weak self] in
            self?.onReloadRequested?()
        }
        panel.onCommandNewSnippet = { [weak self] in
            self?.onCreateSnippetRequested?()
        }
        panel.onCommandEditSnippet = { [weak self] in
            guard let self, let item = self.selectedResult(), item.kind == .snippet else { return }
            self.onEditSnippetRequested?(item)
        }
        panel.onCommandDeleteSnippet = { [weak self] in
            guard let self else { return }
            if self.isEditingSnippet {
                if let id = self.editingSnippetID {
                    self.onDeleteEditingSnippet?(id)
                }
            } else if let item = self.selectedResult(), item.kind == .snippet {
                self.onDeleteSnippetRequested?(item)
            }
        }
        panel.onEscapeKey = { [weak self] in
            guard let self else { return }
            if self.pendingConfirmationResult != nil {
                self.exitConfirmationPrompt()
            } else if self.isEditingSnippet {
                self.exitSnippetEditor()
            } else {
                self.hide()
            }
        }
    }

    private func setupContent() {
        let rootView = NSView(frame: panel.contentRect(forFrameRect: panel.frame))
        rootView.autoresizingMask = [.width, .height]
        rootView.wantsLayer = true
        rootView.layer?.backgroundColor = NSColor.clear.cgColor
        panel.contentView = rootView

        visualEffect.translatesAutoresizingMaskIntoConstraints = false
        visualEffect.material = .hudWindow
        visualEffect.blendingMode = .behindWindow
        visualEffect.state = .active
        visualEffect.maskImage = Self.roundedMaskImage(cornerRadius: 16)
        visualEffect.wantsLayer = true
        visualEffect.layer?.cornerRadius = 16
        visualEffect.layer?.cornerCurve = .circular
        visualEffect.layer?.masksToBounds = true
        visualEffect.layer?.borderWidth = 0.5
        visualEffect.onAppearanceChanged = { [weak self] in
            self?.refreshSurfaceColors()
        }

        rootView.addSubview(visualEffect)
        NSLayoutConstraint.activate([
            visualEffect.topAnchor.constraint(equalTo: rootView.topAnchor),
            visualEffect.bottomAnchor.constraint(equalTo: rootView.bottomAnchor),
            visualEffect.leadingAnchor.constraint(equalTo: rootView.leadingAnchor),
            visualEffect.trailingAnchor.constraint(equalTo: rootView.trailingAnchor),
        ])

        searchContainer.translatesAutoresizingMaskIntoConstraints = false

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
            string: "Search apps, actions, snippets, or files…",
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

        searchContainer.addSubview(searchHeader)
        searchContainer.addSubview(sectionHeaderContainer)
        searchContainer.addSubview(scrollView)
        searchContainer.addSubview(emptyLabel)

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
        actionsStack.spacing = 12
        actionsStack.addArrangedSubview(primaryHint)
        actionsStack.addArrangedSubview(secondaryHint)
        actionsStack.addArrangedSubview(tertiaryHint)
        actionsStack.setContentHuggingPriority(.required, for: .horizontal)
        actionsStack.setContentCompressionResistancePriority(.required, for: .horizontal)

        footer.addSubview(footerMark)
        footer.addSubview(statusLabel)
        footer.addSubview(actionsStack)

        visualEffect.addSubview(searchContainer)
        visualEffect.addSubview(footer)

        sectionHeaderHeightConstraint = sectionHeaderContainer.heightAnchor.constraint(equalToConstant: 0)
        scrollHeightConstraint = scrollView.heightAnchor.constraint(equalToConstant: 0)

        NSLayoutConstraint.activate([
            searchContainer.topAnchor.constraint(equalTo: visualEffect.topAnchor),
            searchContainer.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            searchContainer.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            searchContainer.bottomAnchor.constraint(equalTo: footer.topAnchor),

            searchHeader.topAnchor.constraint(equalTo: searchContainer.topAnchor),
            searchHeader.leadingAnchor.constraint(equalTo: searchContainer.leadingAnchor),
            searchHeader.trailingAnchor.constraint(equalTo: searchContainer.trailingAnchor),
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
            sectionHeaderContainer.leadingAnchor.constraint(equalTo: searchContainer.leadingAnchor),
            sectionHeaderContainer.trailingAnchor.constraint(equalTo: searchContainer.trailingAnchor),
            sectionHeaderHeightConstraint,

            sectionHeaderLabel.leadingAnchor.constraint(equalTo: sectionHeaderContainer.leadingAnchor, constant: 18),
            sectionHeaderLabel.bottomAnchor.constraint(equalTo: sectionHeaderContainer.bottomAnchor, constant: -3),

            scrollView.topAnchor.constraint(equalTo: sectionHeaderContainer.bottomAnchor),
            scrollView.leadingAnchor.constraint(equalTo: searchContainer.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: searchContainer.trailingAnchor),
            scrollHeightConstraint,

            emptyLabel.centerXAnchor.constraint(equalTo: scrollView.centerXAnchor),
            emptyLabel.centerYAnchor.constraint(equalTo: scrollView.centerYAnchor, constant: -2),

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

    private func ensureEditorView() -> SnippetEditorView {
        if let existing = editorView {
            return existing
        }
        let view = SnippetEditorView()
        view.translatesAutoresizingMaskIntoConstraints = false
        view.isHidden = true
        view.onSaveRequested = { [weak self] in self?.submitSnippetEditor() }
        view.onCancelRequested = { [weak self] in self?.exitSnippetEditor() }
        visualEffect.addSubview(view, positioned: .below, relativeTo: footer)
        NSLayoutConstraint.activate([
            view.topAnchor.constraint(equalTo: visualEffect.topAnchor),
            view.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            view.bottomAnchor.constraint(equalTo: footer.topAnchor),
        ])
        view.refreshAppearance()
        editorView = view
        return view
    }

    private func ensureConfirmationView() -> ConfirmationPromptView {
        if let existing = confirmationView {
            return existing
        }
        let view = ConfirmationPromptView()
        view.translatesAutoresizingMaskIntoConstraints = false
        view.isHidden = true
        view.onConfirm = { [weak self] in self?.confirmPendingAction(fromKeyboard: false) }
        view.onCancel = { [weak self] in self?.exitConfirmationPrompt() }
        visualEffect.addSubview(view, positioned: .below, relativeTo: footer)
        NSLayoutConstraint.activate([
            view.topAnchor.constraint(equalTo: visualEffect.topAnchor),
            view.leadingAnchor.constraint(equalTo: visualEffect.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: visualEffect.trailingAnchor),
            view.bottomAnchor.constraint(equalTo: footer.topAnchor),
        ])
        view.refreshAppearance()
        confirmationView = view
        return view
    }

    private func refreshSurfaceColors() {
        visualEffect.effectiveAppearance.performAsCurrentDrawingAppearance {
            let isDark = visualEffect.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            visualEffect.layer?.borderColor = (isDark
                ? NSColor.white.withAlphaComponent(0.14)
                : NSColor.black.withAlphaComponent(0.08)).cgColor
            modePillContainer.layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(isDark ? 0.10 : 0.07).cgColor
        }
        editorView?.refreshAppearance()
        confirmationView?.refreshAppearance()
        footer.updateFill()
    }

    private static func roundedMaskImage(cornerRadius: CGFloat) -> NSImage {
        let edge = cornerRadius * 2 + 2
        let size = NSSize(width: edge, height: edge)
        let image = NSImage(size: size, flipped: false) { rect in
            NSColor.black.setFill()
            NSBezierPath(roundedRect: rect, xRadius: cornerRadius, yRadius: cornerRadius).fill()
            return true
        }
        image.capInsets = NSEdgeInsets(
            top: cornerRadius,
            left: cornerRadius,
            bottom: cornerRadius,
            right: cornerRadius
        )
        image.resizingMode = .stretch
        return image
    }

    func applyAppearance(_ appearance: AppearanceConfig) {
        guard lastAppliedAppearance != appearance else { return }
        lastAppliedAppearance = appearance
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
        sessionToken &+= 1
        pendingHideWorkItem?.cancel()
        pendingHideWorkItem = nil
        clearTransientStatusState()

        setEditorMode(active: false, editingID: nil)
        searchField.stringValue = ""
        modePillContainer.isHidden = true
        isSearchingFiles = false
        userMovedSelection = false
        updateResults(
            initialResults,
            sectionTitle: initialResults.isEmpty ? nil : "Suggestions",
            skipFrameUpdate: true
        )
        updatePanelFrame(reposition: true)
        panel.orderFrontRegardless()
        panel.makeKey()
        panel.makeFirstResponder(searchField)
    }

    func showSnippetEditor(editing: SnippetRecord?, prefilledName: String? = nil) {
        sessionToken &+= 1
        pendingHideWorkItem?.cancel()
        pendingHideWorkItem = nil
        clearTransientStatusState()

        let wasVisible = panel.isVisible
        let editor = ensureEditorView()
        editor.configure(editing: editing, prefilledName: prefilledName)
        setEditorMode(active: true, editingID: editing?.id)
        refreshDefaultFooterHint()
        updatePanelFrame(reposition: !wasVisible)

        panel.orderFrontRegardless()
        panel.makeKey()
        if editing == nil && (prefilledName?.isEmpty ?? true) {
            panel.makeFirstResponder(editor.nameField)
        } else if editing == nil {
            panel.makeFirstResponder(editor.keywordField)
        } else {
            panel.makeFirstResponder(editor.contentTextView)
        }
    }

    func exitSnippetEditor(setQuery newQuery: String? = nil) {
        guard isEditingSnippet else { return }
        sessionToken &+= 1
        clearTransientStatusState()
        setEditorMode(active: false, editingID: nil)
        if let newQuery {
            searchField.stringValue = newQuery
            modePillContainer.isHidden = !newQuery.trimmingCharacters(in: .whitespaces).hasPrefix(";")
        }
        onQueryChanged?(searchField.stringValue)
        updatePanelFrame(reposition: false)
        panel.makeFirstResponder(searchField)
    }

    private func setEditorMode(active: Bool, editingID: String?) {
        pendingConfirmationResult = nil
        pendingConfirmation = nil
        panel.isConfirmingAction = false
        confirmationView?.isHidden = true

        isEditingSnippet = active
        editingSnippetID = editingID
        panel.isEditingSnippet = active
        searchContainer.isHidden = active
        editorView?.isHidden = !active
    }

    func showActionConfirmation(
        for result: SearchResult,
        confirmation: ActionConfirmation,
        guardDelay: TimeInterval = 0.30
    ) {
        sessionToken &+= 1
        pendingHideWorkItem?.cancel()
        pendingHideWorkItem = nil
        clearTransientStatusState()

        isEditingSnippet = false
        editingSnippetID = nil
        panel.isEditingSnippet = false
        editorView?.isHidden = true

        pendingConfirmationResult = result
        pendingConfirmation = confirmation
        confirmationArmedAt = ProcessInfo.processInfo.systemUptime + guardDelay
        panel.isConfirmingAction = true
        let prompt = ensureConfirmationView()
        prompt.configure(confirmation: confirmation, iconName: result.icon)
        searchContainer.isHidden = true
        prompt.isHidden = false

        refreshDefaultFooterHint()
        updatePanelFrame(reposition: !panel.isVisible)
        panel.orderFrontRegardless()
        panel.makeKey()
        panel.makeFirstResponder(panel)
    }

    func exitConfirmationPrompt() {
        guard pendingConfirmationResult != nil else { return }
        sessionToken &+= 1
        clearTransientStatusState()
        pendingConfirmationResult = nil
        pendingConfirmation = nil
        panel.isConfirmingAction = false
        confirmationView?.isHidden = true
        searchContainer.isHidden = false

        refreshDefaultFooterHint()
        updatePanelFrame(reposition: false)
        panel.makeFirstResponder(searchField)
    }

    @discardableResult
    func confirmPendingAction(fromKeyboard: Bool = false) -> Bool {
        guard let result = pendingConfirmationResult else { return false }
        if fromKeyboard && ProcessInfo.processInfo.systemUptime < confirmationArmedAt {
            return false
        }
        exitConfirmationPrompt()
        onConfirmAction?(result)
        return true
    }

    private func submitSnippetEditor() {
        guard let editor = editorView else { return }
        let name = editor.nameField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let keywordRaw = editor.keywordField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let keyword = keywordRaw.isEmpty ? nil : keywordRaw
        let content = editor.contentTextView.string

        if name.isEmpty {
            showTransientStatus("Enter a snippet name before saving", duration: 2.5)
            panel.makeFirstResponder(editor.nameField)
            return
        }
        if content.isEmpty {
            showTransientStatus("Enter snippet content before saving", duration: 2.5)
            panel.makeFirstResponder(editor.contentTextView)
            return
        }

        onSaveSnippet?(editingSnippetID, name, keyword, content)
    }

    func hide() {
        sessionToken &+= 1
        pendingHideWorkItem?.cancel()
        pendingHideWorkItem = nil
        if isEditingSnippet || pendingConfirmationResult != nil {
            setEditorMode(active: false, editingID: nil)
        }
        guard panel.isVisible else { return }
        panel.orderOut(nil)
        onDismissed?()
    }

    func hideAfter(delay: TimeInterval) {
        pendingHideWorkItem?.cancel()
        let expectedToken = sessionToken
        let work = DispatchWorkItem { [weak self] in
            guard let self, self.sessionToken == expectedToken else { return }
            self.pendingHideWorkItem = nil
            self.hide()
        }
        pendingHideWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    private func clearTransientStatusState() {
        hasActiveTransientStatus = false
        transientStatusResetWorkItem?.cancel()
        transientStatusResetWorkItem = nil
    }

    func showTransientStatus(_ message: String, duration: TimeInterval? = 2.2) {
        transientStatusResetWorkItem?.cancel()
        transientStatusResetWorkItem = nil
        hasActiveTransientStatus = true
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.stringValue = message
        guard let duration else { return }
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.hasActiveTransientStatus = false
            self.transientStatusResetWorkItem = nil
            self.refreshDefaultFooterHint()
        }
        transientStatusResetWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + duration, execute: work)
    }

    func updateResults(
        _ newResults: [SearchResult],
        sectionTitle: String? = nil,
        searchingFiles: Bool = false,
        preserveSelection: Bool = false,
        skipFrameUpdate: Bool = false
    ) {
        let previousSelectedID = selectedResult()?.id
        let effectiveResults: [SearchResult]
        if preserveSelection && userMovedSelection && !results.isEmpty {
            // Once the user is navigating rows during an async refresh, keep existing rows
            // anchored in place (refreshing their metadata from `newResults`) and only append
            // newly discovered items so Enter never hits a surprise row.
            let freshByID = Dictionary(
                newResults.map { ($0.id, $0) },
                uniquingKeysWith: { first, _ in first }
            )
            var merged = results.map { freshByID[$0.id] ?? $0 }
            let existingIDs = Set(merged.map(\.id))
            for item in newResults where !existingIDs.contains(item.id) {
                if merged.count >= maxVisibleRows { break }
                merged.append(item)
            }
            effectiveResults = merged
        } else {
            effectiveResults = newResults
        }

        // Always keep empty-state copy aligned with the current query, even if `results` stayed [].
        if effectiveResults.isEmpty {
            let trimmed = searchField.stringValue.trimmingCharacters(in: .whitespaces)
            if searchingFiles {
                emptyLabel.stringValue = "Searching files…"
            } else if trimmed.hasPrefix(";") {
                emptyLabel.stringValue = trimmed == ";"
                    ? "No snippets yet — press ⌘N to create one"
                    : "No matching snippets — press ⌘N to create one"
            } else {
                emptyLabel.stringValue = "No matching results"
            }
            emptyLabel.isHidden = trimmed.isEmpty
        } else {
            emptyLabel.isHidden = true
        }

        if effectiveResults == results
            && self.sectionTitle == sectionTitle
            && self.isSearchingFiles == searchingFiles
        {
            if !preserveSelection && !results.isEmpty && tableView.selectedRow != 0 {
                isUpdatingSelectionProgrammatically = true
                tableView.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
                tableView.scrollRowToVisible(0)
                isUpdatingSelectionProgrammatically = false
            }
            if !isEditingSnippet {
                refreshDefaultFooterHint()
                if !skipFrameUpdate {
                    updatePanelFrame(reposition: false)
                }
            }
            return
        }

        results = effectiveResults
        self.sectionTitle = sectionTitle
        self.isSearchingFiles = searchingFiles
        tableView.reloadData()

        isUpdatingSelectionProgrammatically = true
        if !results.isEmpty {
            let targetRow: Int
            if preserveSelection,
               userMovedSelection,
               let previousSelectedID,
               let idx = results.firstIndex(where: { $0.id == previousSelectedID })
            {
                targetRow = idx
            } else {
                targetRow = 0
            }
            tableView.selectRowIndexes(IndexSet(integer: targetRow), byExtendingSelection: false)
            tableView.scrollRowToVisible(targetRow)
        } else {
            tableView.deselectAll(nil)
        }
        isUpdatingSelectionProgrammatically = false

        if let title = sectionTitle, !results.isEmpty {
            sectionHeaderLabel.stringValue = title
            sectionHeaderContainer.isHidden = false
        } else {
            sectionHeaderLabel.stringValue = ""
            sectionHeaderContainer.isHidden = true
        }

        if !isEditingSnippet {
            refreshDefaultFooterHint()
            if !skipFrameUpdate {
                updatePanelFrame(reposition: false)
            }
        }
    }

    private func updatePanelFrame(reposition: Bool) {
        let screen = reposition ? activeScreen() : (panel.screen ?? activeScreen())
        let visibleFrame = screen.visibleFrame
        let clampedWidth = min(panelWidth, visibleFrame.width - 32)
        let topAnchor = reposition
            ? visibleFrame.maxY - (visibleFrame.height * 0.21)
            : min(panel.frame.maxY, visibleFrame.maxY - 24)

        let totalHeight: CGFloat
        if pendingConfirmationResult != nil {
            totalHeight = confirmationBodyHeight + footerHeight
        } else if isEditingSnippet {
            totalHeight = editorBodyHeight + footerHeight
        } else {
            let activeSectionHeight: CGFloat = (sectionTitle != nil && !results.isEmpty) ? sectionBarHeight : 0
            sectionHeaderHeightConstraint.constant = activeSectionHeight

            let chromeHeight = searchBarHeight + activeSectionHeight + footerHeight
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
            totalHeight = chromeHeight + clampedListHeight
        }

        let targetFrame: NSRect
        if reposition {
            let x = visibleFrame.midX - (clampedWidth / 2)
            let y = max(visibleFrame.minY + 24, topAnchor - totalHeight)
            targetFrame = NSRect(x: x, y: y, width: clampedWidth, height: totalHeight)
        } else {
            let current = panel.frame
            let clampedTop = min(current.maxY, visibleFrame.maxY - 24)
            let newY = max(visibleFrame.minY + 24, clampedTop - totalHeight)
            targetFrame = NSRect(x: current.minX, y: newY, width: clampedWidth, height: totalHeight)
        }

        let current = panel.frame
        let originChanged = abs(current.origin.x - targetFrame.origin.x) > 0.5
            || abs(current.origin.y - targetFrame.origin.y) > 0.5
        let sizeChanged = abs(current.size.width - targetFrame.size.width) > 0.5
            || abs(current.size.height - targetFrame.size.height) > 0.5

        if originChanged || sizeChanged {
            panel.setFrame(targetFrame, display: sizeChanged)
            if sizeChanged {
                panel.invalidateShadow()
            }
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
        userMovedSelection = true
        let current = tableView.selectedRow
        let next = max(0, min(results.count - 1, (current < 0 ? 0 : current) + delta))
        guard next != current else { return }
        isUpdatingSelectionProgrammatically = true
        tableView.selectRowIndexes(IndexSet(integer: next), byExtendingSelection: false)
        tableView.scrollRowToVisible(next)
        isUpdatingSelectionProgrammatically = false
        onSelectionChanged?()
        refreshDefaultFooterHint()
    }

    private func refreshDefaultFooterHint() {
        func setStatusIfIdle(_ text: String) {
            guard !hasActiveTransientStatus else { return }
            statusLabel.textColor = .tertiaryLabelColor
            statusLabel.stringValue = text
        }

        if let confirmation = pendingConfirmation {
            setStatusIfIdle("Confirmation required")
            primaryHint.isHidden = false
            primaryHint.configure(title: confirmation.confirmLabel, keys: ["↵"])
            secondaryHint.isHidden = false
            secondaryHint.configure(title: "Cancel", keys: ["esc"])
            tertiaryHint.isHidden = true
            return
        }

        if isEditingSnippet {
            setStatusIfIdle(editingSnippetID == nil ? "New snippet" : "⌘⌫ Delete")
            primaryHint.isHidden = false
            primaryHint.configure(title: "Save", keys: ["⌘", "↵"])
            secondaryHint.isHidden = false
            secondaryHint.configure(title: "Cancel", keys: ["esc"])
            if editingSnippetID != nil {
                tertiaryHint.isHidden = false
                tertiaryHint.configure(title: "Delete", keys: ["⌘", "⌫"])
            } else {
                tertiaryHint.isHidden = true
            }
            return
        }

        guard let item = selectedResult() else {
            setStatusIfIdle(isSearchingFiles ? "Searching files…" : "; Snippets")
            primaryHint.isHidden = false
            primaryHint.configure(title: "New Snippet", keys: ["⌘", "N"])
            secondaryHint.isHidden = false
            secondaryHint.configure(title: "Close", keys: ["esc"])
            tertiaryHint.isHidden = true
            return
        }

        switch item.kind {
        case .app:
            setStatusIfIdle("; Snippets  ·  ⌘N New")
            primaryHint.isHidden = false
            primaryHint.configure(
                title: item.isRunning ? "Switch to App" : "Open App",
                keys: ["↵"]
            )
            secondaryHint.isHidden = false
            secondaryHint.configure(title: "Reveal", keys: ["⌘", "↵"])
            tertiaryHint.isHidden = true

        case .snippet:
            setStatusIfIdle("⌘N New  ·  ⌘⌫ Delete")
            primaryHint.isHidden = false
            primaryHint.configure(title: "Paste", keys: ["↵"])
            secondaryHint.isHidden = false
            secondaryHint.configure(title: "Copy", keys: ["⌘", "↵"])
            tertiaryHint.isHidden = false
            tertiaryHint.configure(title: "Edit", keys: ["⌘", "E"])

        case .file:
            setStatusIfIdle("; Snippets  ·  ⌘N New")
            primaryHint.isHidden = false
            primaryHint.configure(
                title: item.isDirectory ? "Open Folder" : "Open File",
                keys: ["↵"]
            )
            secondaryHint.isHidden = false
            secondaryHint.configure(title: "Reveal", keys: ["⌘", "↵"])
            tertiaryHint.isHidden = true

        case .systemAction:
            setStatusIfIdle("; Snippets  ·  ⌘N New")
            primaryHint.isHidden = false
            primaryHint.configure(
                title: item.requiresConfirmation ? "Continue" : "Run Action",
                keys: ["↵"]
            )
            secondaryHint.isHidden = true
            tertiaryHint.isHidden = true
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
        sessionToken &+= 1
        userMovedSelection = false
        clearTransientStatusState()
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
        let identifier = NSUserInterfaceItemIdentifier("GlintResultRow")
        if let reused = tableView.makeView(withIdentifier: identifier, owner: self) as? RoundedSelectionRowView {
            return reused
        }
        let rowView = RoundedSelectionRowView()
        rowView.identifier = identifier
        return rowView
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
        let icon = item.path.flatMap { iconProvider?($0, item.kind, item.isDirectory) }
        cell.configure(with: item, icon: icon)
        return cell
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        if isUpdatingSelectionProgrammatically {
            return
        }
        userMovedSelection = true
        onSelectionChanged?()
        refreshDefaultFooterHint()
    }
}
