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

        if let savedItems {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
                let currentPB = NSPasteboard.general
                guard currentPB.changeCount == snippetChangeCount else { return }
                Self.restorePasteboard(currentPB, items: savedItems)
            }
        }

        return .pasted
    }

    /// Maximum total bytes to snapshot from the clipboard before restoring after a snippet paste.
    /// High enough to preserve Retina screenshots while still guarding against runaway blobs.
    private static let maxSnapshotBytes = 64 * 1024 * 1024

    private func snapshotPasteboard(_ pb: NSPasteboard) -> [[NSPasteboard.PasteboardType: Data]]? {
        guard let items = pb.pasteboardItems else { return [] }
        var totalBytes = 0
        var snapshot: [[NSPasteboard.PasteboardType: Data]] = []
        snapshot.reserveCapacity(items.count)

        for item in items {
            let types = item.types
            // Skip restoring if any item relies on lazy file promises that would trigger cross-app IPC.
            for type in types {
                let raw = type.rawValue
                if raw.contains("promised") || raw == "com.apple.NSFilePromiseItemMetaData" {
                    return nil
                }
            }

            // Skip redundant uncompressed TIFF when a lossless PNG representation is also present
            // (common for screenshots, avoiding multi-tens-of-megabytes TIFF serialization).
            let hasPNG = types.contains(.png)
            var dict: [NSPasteboard.PasteboardType: Data] = [:]
            for type in types {
                if hasPNG && type == .tiff {
                    continue
                }
                if let data = item.data(forType: type) {
                    totalBytes += data.count
                    if totalBytes > Self.maxSnapshotBytes {
                        return nil
                    }
                    dict[type] = data
                }
            }
            if !dict.isEmpty {
                snapshot.append(dict)
            }
        }
        return snapshot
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
