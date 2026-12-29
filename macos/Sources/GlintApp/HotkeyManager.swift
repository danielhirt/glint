import Carbon
import Foundation

@MainActor
final class HotkeyManager {
    private static var activeCallback: (@MainActor () -> Void)?

    private var hotKeyRef: EventHotKeyRef?
    private var eventHandlerRef: EventHandlerRef?
    private var registeredSpec: HotkeySpec?
    private var nextID: UInt32 = 1
    private let signature: OSType = 0x474C4E54 // 'GLNT'

    init() {
        installHandlerIfNeeded()
    }

    func unregister() {
        if let ref = hotKeyRef {
            UnregisterEventHotKey(ref)
            hotKeyRef = nil
        }
        registeredSpec = nil
        Self.activeCallback = nil
    }

    /// Registers `spec`. If registration fails, preserves the previously active hotkey so the
    /// launcher never becomes unreachable after a bad config edit.
    @discardableResult
    func register(spec: HotkeySpec, onTrigger: @escaping @MainActor () -> Void) -> Bool {
        guard let keyCode = Self.keyCode(for: spec.key) else {
            return false
        }

        let previousSpec = registeredSpec
        let previousCallback = Self.activeCallback
        let previousRef = hotKeyRef

        if let previousRef {
            UnregisterEventHotKey(previousRef)
            hotKeyRef = nil
        }

        if let newRef = registerCarbonHotKey(spec: spec, keyCode: keyCode) {
            hotKeyRef = newRef
            registeredSpec = spec
            Self.activeCallback = onTrigger
            return true
        }

        // Restore the prior hotkey if one was registered.
        if let previousSpec,
           let prevKeyCode = Self.keyCode(for: previousSpec.key),
           let restoredRef = registerCarbonHotKey(spec: previousSpec, keyCode: prevKeyCode)
        {
            hotKeyRef = restoredRef
            registeredSpec = previousSpec
            Self.activeCallback = previousCallback
        } else {
            registeredSpec = nil
            Self.activeCallback = nil
        }
        return false
    }

    private func registerCarbonHotKey(spec: HotkeySpec, keyCode: UInt32) -> EventHotKeyRef? {
        var carbonModifiers: UInt32 = 0
        if spec.modifiers.command { carbonModifiers |= UInt32(cmdKey) }
        if spec.modifiers.option { carbonModifiers |= UInt32(optionKey) }
        if spec.modifiers.control { carbonModifiers |= UInt32(controlKey) }
        if spec.modifiers.shift { carbonModifiers |= UInt32(shiftKey) }

        let hotKeyID = EventHotKeyID(signature: signature, id: nextID)
        nextID &+= 1
        if nextID == 0 { nextID = 1 }

        var ref: EventHotKeyRef?
        let status = RegisterEventHotKey(
            keyCode,
            carbonModifiers,
            hotKeyID,
            GetApplicationEventTarget(),
            0,
            &ref
        )
        return status == noErr ? ref : nil
    }

    private func installHandlerIfNeeded() {
        guard eventHandlerRef == nil else { return }

        var eventType = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )

        InstallEventHandler(
            GetApplicationEventTarget(),
            { _, _, _ in
                MainActor.assumeIsolated {
                    HotkeyManager.activeCallback?()
                }
                return noErr
            },
            1,
            &eventType,
            nil,
            &eventHandlerRef
        )
    }

    private static func keyCode(for key: String) -> UInt32? {
        let mapping: [String: Int] = [
            "space": kVK_Space,
            "return": kVK_Return,
            "tab": kVK_Tab,
            "escape": kVK_Escape,
            "a": kVK_ANSI_A,
            "b": kVK_ANSI_B,
            "c": kVK_ANSI_C,
            "d": kVK_ANSI_D,
            "e": kVK_ANSI_E,
            "f": kVK_ANSI_F,
            "g": kVK_ANSI_G,
            "h": kVK_ANSI_H,
            "i": kVK_ANSI_I,
            "j": kVK_ANSI_J,
            "k": kVK_ANSI_K,
            "l": kVK_ANSI_L,
            "m": kVK_ANSI_M,
            "n": kVK_ANSI_N,
            "o": kVK_ANSI_O,
            "p": kVK_ANSI_P,
            "q": kVK_ANSI_Q,
            "r": kVK_ANSI_R,
            "s": kVK_ANSI_S,
            "t": kVK_ANSI_T,
            "u": kVK_ANSI_U,
            "v": kVK_ANSI_V,
            "w": kVK_ANSI_W,
            "x": kVK_ANSI_X,
            "y": kVK_ANSI_Y,
            "z": kVK_ANSI_Z,
            "0": kVK_ANSI_0,
            "1": kVK_ANSI_1,
            "2": kVK_ANSI_2,
            "3": kVK_ANSI_3,
            "4": kVK_ANSI_4,
            "5": kVK_ANSI_5,
            "6": kVK_ANSI_6,
            "7": kVK_ANSI_7,
            "8": kVK_ANSI_8,
            "9": kVK_ANSI_9,
            "f1": kVK_F1,
            "f2": kVK_F2,
            "f3": kVK_F3,
            "f4": kVK_F4,
            "f5": kVK_F5,
            "f6": kVK_F6,
            "f7": kVK_F7,
            "f8": kVK_F8,
            "f9": kVK_F9,
            "f10": kVK_F10,
            "f11": kVK_F11,
            "f12": kVK_F12,
            "/": kVK_ANSI_Slash,
            ".": kVK_ANSI_Period,
            ",": kVK_ANSI_Comma,
            ";": kVK_ANSI_Semicolon,
            "'": kVK_ANSI_Quote,
            "[": kVK_ANSI_LeftBracket,
            "]": kVK_ANSI_RightBracket,
            "-": kVK_ANSI_Minus,
            "=": kVK_ANSI_Equal,
            "`": kVK_ANSI_Grave,
            "\\": kVK_ANSI_Backslash,
        ]
        return mapping[key.lowercased()].map(UInt32.init)
    }
}
