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

struct AppEntry: Encodable, Sendable, Equatable {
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

private struct RunningAppsPayload: Encodable {
    let runningIds: [String]
    let extraRunning: [AppEntry]

    enum CodingKeys: String, CodingKey {
        case runningIds = "running_ids"
        case extraRunning = "extra_running"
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

enum ItemKind: String, Decodable, Sendable {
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

struct SearchResult: Decodable, Equatable, Sendable {
    let id: String
    let kind: ItemKind
    let title: String
    let subtitle: String
    let path: String?
    let isRunning: Bool
    var isDirectory: Bool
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
        guard let snapshot = decodeJSON(ConfigSnapshot.self, from: glint_engine_get_config_json(handle)) else {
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
        withEncodedJSONCString(apps) { ptr in
            glint_engine_set_apps_json(handle, ptr)
        }
    }

    func setRunningApps(runningIDs: [String], extraRunning: [AppEntry]) {
        let payload = RunningAppsPayload(runningIds: runningIDs, extraRunning: extraRunning)
        withEncodedJSONCString(payload) { ptr in
            glint_engine_set_running_apps_json(handle, ptr)
        }
    }

    func setSupportedActions(_ actionKeys: [String]) {
        withEncodedJSONCString(actionKeys) { ptr in
            glint_engine_set_supported_actions_json(handle, ptr)
        }
    }

    func builtinActionKeys() -> [String] {
        decodeJSON([String].self, from: glint_engine_builtin_action_keys_json(handle)) ?? []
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
        query.withCString { ptr in
            decodeJSON([SearchResult].self, from: glint_engine_search_json(handle, ptr)) ?? []
        }
    }

    func rankFiles(query: String, files: [FileEntry]) -> [SearchResult] {
        guard !files.isEmpty else { return [] }
        return withEncodedJSONCString(files) { fPtr in
            query.withCString { qPtr in
                decodeJSON([SearchResult].self, from: glint_engine_rank_files_json(handle, qPtr, fPtr)) ?? []
            }
        } ?? []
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

    func flushFrecency() {
        glint_engine_flush_frecency(handle)
    }

    func snippetUsesClipboard(id: String) -> Bool {
        id.withCString { idPtr in
            glint_engine_snippet_uses_clipboard(handle, idPtr)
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
        id.withCString { idPtr in
            decodeJSON(SnippetRecord.self, from: glint_engine_get_snippet_json(handle, idPtr))
        }
    }

    func createSnippet(
        name: String,
        keyword: String?,
        content: String
    ) -> Result<SnippetRecord, CoreError> {
        let payload = SnippetInputPayload(name: name, keyword: keyword, content: content)
        let ptr: UnsafeMutablePointer<CChar>? = withEncodedJSONCString(payload) { ptr in
            glint_engine_create_snippet_json(handle, ptr)
        } ?? nil
        return decodeSnippetMutation(ptr)
    }

    func updateSnippet(
        id: String,
        name: String,
        keyword: String?,
        content: String
    ) -> Result<SnippetRecord, CoreError> {
        let payload = SnippetInputPayload(name: name, keyword: keyword, content: content)
        let ptr: UnsafeMutablePointer<CChar>? = withEncodedJSONCString(payload) { payloadPtr in
            id.withCString { idPtr in
                glint_engine_update_snippet_json(handle, idPtr, payloadPtr)
            }
        } ?? nil
        return decodeSnippetMutation(ptr)
    }

    func deleteSnippet(id: String) -> Result<Bool, CoreError> {
        let response: DeleteMutationResponse? = id.withCString { idPtr in
            decodeJSON(DeleteMutationResponse.self, from: glint_engine_delete_snippet_json(handle, idPtr))
        }
        guard let response else {
            return .failure(CoreError(message: "Failed to delete snippet"))
        }
        if let err = response.error {
            return .failure(CoreError(message: err))
        }
        return .success(response.deleted)
    }

    private func decodeSnippetMutation(_ ptr: UnsafeMutablePointer<CChar>?) -> Result<SnippetRecord, CoreError> {
        guard let response = decodeJSON(SnippetMutationResponse.self, from: ptr) else {
            return .failure(CoreError(message: "Failed to save snippet"))
        }
        if let saved = response.ok {
            return .success(saved)
        }
        return .failure(CoreError(message: response.error ?? "Failed to save snippet"))
    }

    func effectiveAppDirs(defaults: [String]) -> [String] {
        withEncodedJSONCString(defaults) { ptr in
            decodeJSON([String].self, from: glint_engine_effective_app_dirs_json(handle, ptr)) ?? defaults
        } ?? defaults
    }

    func effectiveFileSearchDirs() -> [String] {
        decodeJSON([String].self, from: glint_engine_effective_file_search_dirs_json(handle))
            ?? [NSHomeDirectory()]
    }

    private func decodeReload(_ ptr: UnsafeMutablePointer<CChar>?) -> ReloadReport {
        decodeJSON(ReloadReport.self, from: ptr)
            ?? ReloadReport(configReloaded: false, snippetsReloaded: false, warning: nil)
    }

    /// Decodes JSON directly from the returned C UTF-8 buffer without intermediate String copies.
    private func decodeJSON<T: Decodable>(_ type: T.Type, from ptr: UnsafeMutablePointer<CChar>?) -> T? {
        guard let ptr else { return nil }
        defer { glint_string_free(ptr) }
        let length = strlen(ptr)
        let data = Data(bytesNoCopy: ptr, count: length, deallocator: .none)
        return try? decoder.decode(type, from: data)
    }

    /// Encodes `value` as NUL-terminated UTF-8 JSON bytes and passes the buffer directly to C.
    @discardableResult
    private func withEncodedJSONCString<T: Encodable, R>(
        _ value: T,
        body: (UnsafePointer<CChar>) -> R
    ) -> R? {
        guard var data = try? encoder.encode(value) else { return nil }
        data.append(0)
        return data.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.bindMemory(to: CChar.self).baseAddress else {
                return nil
            }
            return body(base)
        }
    }

    private func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String? {
        guard let ptr else { return nil }
        defer { glint_string_free(ptr) }
        return String(cString: ptr)
    }
}
