import AppKit
import ApplicationServices
import Carbon

enum PasteOutcome {
    case pasted
    case copiedOnlyNeedsAccessibility
}

@MainActor
final class PasteService {
    func currentClipboardString() -> String? {
        NSPasteboard.general.string(forType: .string)
    }

    func copyToClipboard(_ text: String) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)
    }

    func isAccessibilityTrusted() -> Bool {
        AXIsProcessTrusted()
    }

    /// Pastes `text` into `targetApp` when Accessibility is granted, then restores the previous
    /// clipboard contents so subsequent `{{clipboard}}` snippets still see what you copied.
    /// Without Accessibility access, leaves `text` on the clipboard for manual pasting.
    func paste(_ text: String, into targetApp: NSRunningApplication?) -> PasteOutcome {
        guard isAccessibilityTrusted() else {
            copyToClipboard(text)
            return .copiedOnlyNeedsAccessibility
        }

        let pb = NSPasteboard.general
        let savedItems = snapshotPasteboard(pb)

        pb.clearContents()
        pb.setString(text, forType: .string)
        let snippetChangeCount = pb.changeCount

        if let targetApp, !targetApp.isTerminated {
            targetApp.activate(options: [])
        }

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.04) {
            Self.sendCommandV()
        }

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
            let currentPB = NSPasteboard.general
            guard currentPB.changeCount == snippetChangeCount else { return }
            Self.restorePasteboard(currentPB, items: savedItems)
        }

        return .pasted
    }

    private func snapshotPasteboard(_ pb: NSPasteboard) -> [[NSPasteboard.PasteboardType: Data]] {
        guard let items = pb.pasteboardItems else { return [] }
        return items.compactMap { item in
            var dict: [NSPasteboard.PasteboardType: Data] = [:]
            for type in item.types {
                if let data = item.data(forType: type) {
                    dict[type] = data
                }
            }
            return dict.isEmpty ? nil : dict
        }
    }

    private static func restorePasteboard(
        _ pb: NSPasteboard,
        items: [[NSPasteboard.PasteboardType: Data]]
    ) {
        pb.clearContents()
        guard !items.isEmpty else { return }
        let restored: [NSPasteboardItem] = items.map { entry in
            let item = NSPasteboardItem()
            for (type, data) in entry {
                item.setData(data, forType: type)
            }
            return item
        }
        pb.writeObjects(restored)
    }

    private static func sendCommandV() {
        guard let source = CGEventSource(stateID: .combinedSessionState) else { return }
        let vKey = CGKeyCode(kVK_ANSI_V)
        guard let keyDown = CGEvent(keyboardEventSource: source, virtualKey: vKey, keyDown: true),
              let keyUp = CGEvent(keyboardEventSource: source, virtualKey: vKey, keyDown: false)
        else {
            return
        }
        keyDown.flags = .maskCommand
        keyUp.flags = .maskCommand
        keyDown.post(tap: .cghidEventTap)
        keyUp.post(tap: .cghidEventTap)
    }
}
