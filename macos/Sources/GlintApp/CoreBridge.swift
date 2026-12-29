import CGlintCore
import Foundation

struct CoreError: Error, LocalizedError, Equatable {
    let message: String
    var errorDescription: String? { message }
}

enum ThemeOption: String, Decodable {
    case system
    case dark
    case light
}

enum FallbackMode: String, Decodable {
    case files
    case none
}

struct FallbackConfig: Decodable, Equatable {
    let mode: FallbackMode
    let searchDirs: [String]?

    enum CodingKeys: String, CodingKey {
        case mode
        case searchDirs = "search_dirs"
    }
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
    let fallback: FallbackConfig

    enum CodingKeys: String, CodingKey {
        case hotkey
        case appDirs = "app_dirs"
        case snippetsPath = "snippets_path"
        case appearance
        case fallback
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

struct FileEntry: Encodable, Sendable, Equatable {
    let path: String
    let name: String
    let parent: String
    let isDirectory: Bool

    enum CodingKeys: String, CodingKey {
        case path
        case name
        case parent
        case isDirectory = "is_directory"
    }
}

enum ItemKind: String, Decodable {
    case app
    case snippet
    case file
    case systemAction = "system_action"
}

struct ActionConfirmation: Codable, Equatable, Sendable {
    let title: String
    let message: String
    let confirmLabel: String
    let destructive: Bool

    enum CodingKeys: String, CodingKey {
        case title
        case message
        case confirmLabel = "confirm_label"
        case destructive
    }
}

struct SearchResult: Decodable, Equatable {
    let id: String
    let kind: ItemKind
    let title: String
    let subtitle: String
    let path: String?
    let isRunning: Bool
    let isDirectory: Bool
    let keyword: String?
    let actionKey: String?
    let icon: String?
    let confirmation: ActionConfirmation?
    let matchIndices: [Int]
    let score: Int64

    var requiresConfirmation: Bool {
        confirmation != nil
    }

    enum CodingKeys: String, CodingKey {
        case id
        case kind
        case title
        case subtitle
        case path
        case isRunning = "is_running"
        case isDirectory = "is_directory"
        case keyword
        case actionKey = "action_key"
        case icon
        case confirmation
        case matchIndices = "match_indices"
        case score
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        kind = try c.decode(ItemKind.self, forKey: .kind)
        title = try c.decode(String.self, forKey: .title)
        subtitle = try c.decode(String.self, forKey: .subtitle)
        path = try c.decodeIfPresent(String.self, forKey: .path)
        isRunning = try c.decodeIfPresent(Bool.self, forKey: .isRunning) ?? false
        isDirectory = try c.decodeIfPresent(Bool.self, forKey: .isDirectory) ?? false
        keyword = try c.decodeIfPresent(String.self, forKey: .keyword)
        actionKey = try c.decodeIfPresent(String.self, forKey: .actionKey)
        icon = try c.decodeIfPresent(String.self, forKey: .icon)
        confirmation = try c.decodeIfPresent(ActionConfirmation.self, forKey: .confirmation)
        matchIndices = try c.decodeIfPresent([Int].self, forKey: .matchIndices) ?? []
        score = try c.decode(Int64.self, forKey: .score)
    }
}

struct SnippetRecord: Decodable, Equatable {
    let id: String
    let name: String
    let keyword: String?
    let content: String
}

private struct SnippetInputPayload: Encodable {
    let name: String
    let keyword: String?
    let content: String
}

private struct SnippetMutationResponse: Decodable {
    let ok: SnippetRecord?
    let error: String?
}

private struct DeleteMutationResponse: Decodable {
    let deleted: Bool
    let error: String?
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

    func setSupportedActions(_ actionKeys: [String]) {
        guard let data = try? encoder.encode(actionKeys),
              let json = String(data: data, encoding: .utf8)
        else {
            return
        }
        json.withCString { ptr in
            glint_engine_set_supported_actions_json(handle, ptr)
        }
    }

    func builtinActionKeys() -> [String] {
        guard let raw = takeString(glint_engine_builtin_action_keys_json(handle)),
              let data = raw.data(using: .utf8),
              let keys = try? decoder.decode([String].self, from: data)
        else {
            return []
        }
        return keys
    }

    func recordActivation(appID: String) {
        appID.withCString { ptr in
            glint_engine_record_activation(handle, ptr)
        }
    }

    func setFrontmostApp(appID: String?) {
        if let appID {
            appID.withCString { ptr in
                glint_engine_set_frontmost_app(handle, ptr)
            }
        } else {
            glint_engine_set_frontmost_app(handle, nil)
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

    func rankFiles(query: String, files: [FileEntry]) -> [SearchResult] {
        guard !files.isEmpty,
              let filesData = try? encoder.encode(files),
              let filesJSON = String(data: filesData, encoding: .utf8)
        else {
            return []
        }
        let raw: String? = query.withCString { qPtr in
            filesJSON.withCString { fPtr in
                takeString(glint_engine_rank_files_json(handle, qPtr, fPtr))
            }
        }
        guard let raw,
              let data = raw.data(using: .utf8),
              let results = try? decoder.decode([SearchResult].self, from: data)
        else {
            return []
        }
        return results
    }

    func recordUse(id: String, query: String? = nil) {
        id.withCString { idPtr in
            if let query {
                query.withCString { qPtr in
                    glint_engine_record_use_with_query(handle, idPtr, qPtr)
                }
            } else {
                glint_engine_record_use(handle, idPtr)
            }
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

    func getSnippet(id: String) -> SnippetRecord? {
        let raw: String? = id.withCString { idPtr in
            takeString(glint_engine_get_snippet_json(handle, idPtr))
        }
        guard let raw, let data = raw.data(using: .utf8) else { return nil }
        return try? decoder.decode(SnippetRecord.self, from: data)
    }

    func createSnippet(
        name: String,
        keyword: String?,
        content: String
    ) -> Result<SnippetRecord, CoreError> {
        let payload = SnippetInputPayload(name: name, keyword: keyword, content: content)
        guard let data = try? encoder.encode(payload),
              let json = String(data: data, encoding: .utf8)
        else {
            return .failure(CoreError(message: "Failed to encode snippet"))
        }
        let raw: String? = json.withCString { ptr in
            takeString(glint_engine_create_snippet_json(handle, ptr))
        }
        return decodeSnippetMutation(raw)
    }

    func updateSnippet(
        id: String,
        name: String,
        keyword: String?,
        content: String
    ) -> Result<SnippetRecord, CoreError> {
        let payload = SnippetInputPayload(name: name, keyword: keyword, content: content)
        guard let data = try? encoder.encode(payload),
              let json = String(data: data, encoding: .utf8)
        else {
            return .failure(CoreError(message: "Failed to encode snippet"))
        }
        let raw: String? = id.withCString { idPtr in
            json.withCString { payloadPtr in
                takeString(glint_engine_update_snippet_json(handle, idPtr, payloadPtr))
            }
        }
        return decodeSnippetMutation(raw)
    }

    func deleteSnippet(id: String) -> Result<Bool, CoreError> {
        let raw: String? = id.withCString { idPtr in
            takeString(glint_engine_delete_snippet_json(handle, idPtr))
        }
        guard let raw,
              let data = raw.data(using: .utf8),
              let response = try? decoder.decode(DeleteMutationResponse.self, from: data)
        else {
            return .failure(CoreError(message: "Failed to delete snippet"))
        }
        if let err = response.error {
            return .failure(CoreError(message: err))
        }
        return .success(response.deleted)
    }

    private func decodeSnippetMutation(_ raw: String?) -> Result<SnippetRecord, CoreError> {
        guard let raw,
              let data = raw.data(using: .utf8),
              let response = try? decoder.decode(SnippetMutationResponse.self, from: data)
        else {
            return .failure(CoreError(message: "Failed to save snippet"))
        }
        if let saved = response.ok {
            return .success(saved)
        }
        return .failure(CoreError(message: response.error ?? "Failed to save snippet"))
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

    func effectiveFileSearchDirs() -> [String] {
        guard let raw = takeString(glint_engine_effective_file_search_dirs_json(handle)),
              let data = raw.data(using: .utf8),
              let dirs = try? decoder.decode([String].self, from: data)
        else {
            return [NSHomeDirectory()]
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
