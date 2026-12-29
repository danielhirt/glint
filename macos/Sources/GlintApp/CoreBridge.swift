import CGlintCore
import Foundation

enum ThemeOption: String, Decodable {
    case system
    case dark
    case light
}

struct AppearanceConfig: Decodable, Equatable {
    let width: Int
    let maxResults: Int
    let theme: ThemeOption
    let showMenuBarIcon: Bool

    enum CodingKeys: String, CodingKey {
        case width
        case maxResults = "max_results"
        case theme
        case showMenuBarIcon = "show_menu_bar_icon"
    }
}

struct GlintConfig: Decodable, Equatable {
    let hotkey: String
    let appDirs: [String]?
    let snippetsPath: String?
    let appearance: AppearanceConfig

    enum CodingKeys: String, CodingKey {
        case hotkey
        case appDirs = "app_dirs"
        case snippetsPath = "snippets_path"
        case appearance
    }
}

struct HotkeyModifiers: Decodable, Equatable {
    let command: Bool
    let option: Bool
    let control: Bool
    let shift: Bool
}

struct HotkeySpec: Decodable, Equatable {
    let modifiers: HotkeyModifiers
    let key: String
}

struct ConfigSnapshot: Decodable {
    let config: GlintConfig
    let parsedHotkey: HotkeySpec
    let configFile: String
    let snippetsFile: String
    let frecencyFile: String
    let warning: String?

    enum CodingKeys: String, CodingKey {
        case config
        case parsedHotkey = "parsed_hotkey"
        case configFile = "config_file"
        case snippetsFile = "snippets_file"
        case frecencyFile = "frecency_file"
        case warning
    }
}

struct ReloadReport: Decodable {
    let configReloaded: Bool
    let snippetsReloaded: Bool
    let warning: String?

    enum CodingKeys: String, CodingKey {
        case configReloaded = "config_reloaded"
        case snippetsReloaded = "snippets_reloaded"
        case warning
    }
}

struct AppEntry: Encodable {
    let id: String
    let name: String
    let path: String
    let isRunning: Bool
    let keywords: [String]

    enum CodingKeys: String, CodingKey {
        case id
        case name
        case path
        case isRunning = "is_running"
        case keywords
    }
}

enum ItemKind: String, Decodable {
    case app
    case snippet
}

struct SearchResult: Decodable, Equatable {
    let id: String
    let kind: ItemKind
    let title: String
    let subtitle: String
    let path: String?
    let isRunning: Bool
    let keyword: String?
    let matchIndices: [Int]
    let score: Int64

    enum CodingKeys: String, CodingKey {
        case id
        case kind
        case title
        case subtitle
        case path
        case isRunning = "is_running"
        case keyword
        case matchIndices = "match_indices"
        case score
    }
}

@MainActor
final class CoreBridge {
    nonisolated(unsafe) private let handle: OpaquePointer
    private let decoder = JSONDecoder()
    private let encoder = JSONEncoder()

    init() {
        guard let ptr = glint_engine_new() else {
            fatalError("Failed to initialize glint-core engine")
        }
        self.handle = ptr
    }

    deinit {
        glint_engine_free(handle)
    }

    func configSnapshot() -> ConfigSnapshot {
        guard let raw = takeString(glint_engine_get_config_json(handle)),
              let data = raw.data(using: .utf8),
              let snapshot = try? decoder.decode(ConfigSnapshot.self, from: data)
        else {
            fatalError("Failed to decode config snapshot from glint-core")
        }
        return snapshot
    }

    func reloadIfChanged() -> ReloadReport {
        decodeReload(glint_engine_reload_if_changed_json(handle))
    }

    func forceReload() -> ReloadReport {
        decodeReload(glint_engine_force_reload_json(handle))
    }

    func setApps(_ apps: [AppEntry]) {
        guard let data = try? encoder.encode(apps),
              let json = String(data: data, encoding: .utf8)
        else {
            return
        }
        json.withCString { ptr in
            glint_engine_set_apps_json(handle, ptr)
        }
    }

    func search(_ query: String) -> [SearchResult] {
        let raw: String? = query.withCString { ptr in
            takeString(glint_engine_search_json(handle, ptr))
        }
        guard let raw,
              let data = raw.data(using: .utf8),
              let results = try? decoder.decode([SearchResult].self, from: data)
        else {
            return []
        }
        return results
    }

    func recordUse(id: String) {
        id.withCString { ptr in
            glint_engine_record_use(handle, ptr)
        }
    }

    func renderSnippet(id: String, clipboard: String?) -> String? {
        id.withCString { idPtr in
            if let clipboard {
                return clipboard.withCString { clipPtr in
                    takeString(glint_engine_render_snippet(handle, idPtr, clipPtr))
                }
            }
            return takeString(glint_engine_render_snippet(handle, idPtr, nil))
        }
    }

    func effectiveAppDirs(defaults: [String]) -> [String] {
        guard let data = try? encoder.encode(defaults),
              let json = String(data: data, encoding: .utf8)
        else {
            return defaults
        }
        let raw: String? = json.withCString { ptr in
            takeString(glint_engine_effective_app_dirs_json(handle, ptr))
        }
        guard let raw,
              let outData = raw.data(using: .utf8),
              let dirs = try? decoder.decode([String].self, from: outData)
        else {
            return defaults
        }
        return dirs
    }

    private func decodeReload(_ ptr: UnsafeMutablePointer<CChar>?) -> ReloadReport {
        guard let raw = takeString(ptr),
              let data = raw.data(using: .utf8),
              let report = try? decoder.decode(ReloadReport.self, from: data)
        else {
            return ReloadReport(configReloaded: false, snippetsReloaded: false, warning: nil)
        }
        return report
    }

    private func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String? {
        guard let ptr else { return nil }
        defer { glint_string_free(ptr) }
        return String(cString: ptr)
    }
}
