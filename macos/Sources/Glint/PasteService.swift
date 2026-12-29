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

    func paste(_ text: String, into targetApp: NSRunningApplication?) -> PasteOutcome {
        copyToClipboard(text)

        guard isAccessibilityTrusted() else {
            return .copiedOnlyNeedsAccessibility
        }

        if let targetApp, !targetApp.isTerminated {
            targetApp.activate(options: [])
        }

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.04) {
            Self.sendCommandV()
        }
        return .pasted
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
