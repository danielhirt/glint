use glint_core::Engine;
use glint_core::search::{AppEntry, FileEntry};
use glint_core::snippets::SnippetPayload;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::{CStr, CString, c_char};
use std::ptr;

#[derive(Debug, Deserialize)]
struct RunningAppsPayload {
    #[serde(default)]
    running_ids: HashSet<String>,
    #[serde(default)]
    extra_running: Vec<AppEntry>,
}

#[derive(Debug, Deserialize)]
struct SnippetInput {
    name: String,
    #[serde(default)]
    keyword: Option<String>,
    content: String,
}

#[derive(Debug, Serialize)]
struct SnippetMutationResponse {
    ok: Option<SnippetPayload>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct DeleteMutationResponse {
    deleted: bool,
    error: Option<String>,
}

pub struct GlintEngine {
    inner: Engine,
}

#[unsafe(no_mangle)]
pub extern "C" fn glint_engine_new() -> *mut GlintEngine {
    let boxed = Box::new(GlintEngine {
        inner: Engine::from_env(),
    });
    Box::into_raw(boxed)
}

/// Frees an engine previously allocated by `glint_engine_new`.
///
/// # Safety
/// `engine` must either be null or a valid pointer returned by `glint_engine_new` that has not
/// been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_free(engine: *mut GlintEngine) {
    if !engine.is_null() {
        drop(unsafe { Box::from_raw(engine) });
    }
}

/// Returns the resolved configuration snapshot serialized as JSON.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_get_config_json(engine: *const GlintEngine) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    json_to_c_string(&engine.inner.config_snapshot())
}

/// Reloads config and snippets if their modification times changed, returning a JSON report.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_reload_if_changed_json(
    engine: *mut GlintEngine,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return ptr::null_mut();
    };
    let report = engine.inner.reload_if_changed();
    json_to_c_string(&report)
}

/// Forces a reload of config and snippets, returning a JSON report.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_force_reload_json(engine: *mut GlintEngine) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return ptr::null_mut();
    };
    let report = engine.inner.force_reload();
    json_to_c_string(&report)
}

/// Replaces the engine's known application list from a JSON array of `AppEntry`.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `apps_json` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_set_apps_json(
    engine: *mut GlintEngine,
    apps_json: *const c_char,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    let Some(raw) = (unsafe { c_str_to_str(apps_json) }) else {
        return;
    };
    if let Ok(apps) = serde_json::from_str::<Vec<AppEntry>>(raw) {
        engine.inner.set_apps(apps);
    }
}

/// Updates running state in-place for indexed apps and replaces any extra running apps
/// outside configured `app_dirs`, using JSON `{"running_ids": [...], "extra_running": [...]}`.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `payload_json` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_set_running_apps_json(
    engine: *mut GlintEngine,
    payload_json: *const c_char,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    let Some(raw) = (unsafe { c_str_to_str(payload_json) }) else {
        return;
    };
    if let Ok(payload) = serde_json::from_str::<RunningAppsPayload>(raw) {
        engine
            .inner
            .set_running_apps(&payload.running_ids, payload.extra_running);
    }
}

/// Restricts searchable system actions to the keys supported by the host platform.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `keys_json` must be null or a valid NUL-terminated UTF-8 string containing a JSON string array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_set_supported_actions_json(
    engine: *mut GlintEngine,
    keys_json: *const c_char,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    let Some(raw) = (unsafe { c_str_to_str(keys_json) }) else {
        return;
    };
    if let Ok(keys) = serde_json::from_str::<Vec<String>>(raw) {
        engine.inner.set_supported_action_keys(keys);
    }
}

/// Returns a JSON array of all built-in system action keys registered in `glint-core`.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_builtin_action_keys_json(
    engine: *const GlintEngine,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    json_to_c_string(&engine.inner.builtin_action_keys())
}

/// Records an OS-wide application activation timestamp for empty-query suggestions.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `app_id` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_record_activation(
    engine: *mut GlintEngine,
    app_id: *const c_char,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    if let Some(id) = unsafe { c_str_to_str(app_id) } {
        engine.inner.record_activation(id);
    }
}

/// Sets or clears the currently frontmost application ID (demoted on empty queries).
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `app_id` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_set_frontmost_app(
    engine: *mut GlintEngine,
    app_id: *const c_char,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    let id = unsafe { c_str_to_str(app_id) }.map(str::to_string);
    engine.inner.set_frontmost_app(id);
}

/// Searches apps and snippets for `query` and returns a JSON array of `SearchResult`.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
/// `query` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_search_json(
    engine: *const GlintEngine,
    query: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    let query_str = unsafe { c_str_to_str(query) }.unwrap_or("");
    let results = engine.inner.search(query_str, None);
    json_to_c_string(&results)
}

/// Ranks candidate `FileEntry` records for fallback file search, returning a JSON array of
/// `SearchResult`.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
/// `query` and `files_json` must be null or valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_rank_files_json(
    engine: *const GlintEngine,
    query: *const c_char,
    files_json: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    let query_str = unsafe { c_str_to_str(query) }.unwrap_or("");
    let files: Vec<FileEntry> = unsafe { c_str_to_str(files_json) }
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    let results = engine.inner.rank_files(query_str, &files, None);
    json_to_c_string(&results)
}

/// Records a use of `item_id` in the frecency store and queues background persistence to disk.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `item_id` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_record_use(engine: *mut GlintEngine, item_id: *const c_char) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    if let Some(id) = unsafe { c_str_to_str(item_id) } {
        engine.inner.record_use_async(id);
    }
}

/// Records a use of `item_id` associated with `query` for per-query memory and global frecency,
/// persisting asynchronously on a background thread.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `item_id` and `query` must be null or valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_record_use_with_query(
    engine: *mut GlintEngine,
    item_id: *const c_char,
    query: *const c_char,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    if let Some(id) = unsafe { c_str_to_str(item_id) } {
        let q = unsafe { c_str_to_str(query) };
        engine.inner.record_use_with_query_async(id, q);
    }
}

/// Waits for any queued background frecency write to complete.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_flush_frecency(engine: *mut GlintEngine) {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return;
    };
    engine.inner.flush_frecency();
}

/// Returns whether the snippet identified by `snippet_id` contains a `{{clipboard}}` placeholder.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
/// `snippet_id` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_snippet_uses_clipboard(
    engine: *const GlintEngine,
    snippet_id: *const c_char,
) -> bool {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return false;
    };
    let Some(id) = (unsafe { c_str_to_str(snippet_id) }) else {
        return false;
    };
    engine.inner.snippet_uses_clipboard(id)
}

/// Renders the snippet identified by `snippet_id`, expanding placeholders.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
/// `snippet_id` and `clipboard_utf8` must be null or valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_render_snippet(
    engine: *const GlintEngine,
    snippet_id: *const c_char,
    clipboard_utf8: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    let Some(id) = (unsafe { c_str_to_str(snippet_id) }) else {
        return ptr::null_mut();
    };
    let clipboard = unsafe { c_str_to_str(clipboard_utf8) };
    let Some(rendered) = engine.inner.render_snippet_by_id(id, clipboard) else {
        return ptr::null_mut();
    };
    string_to_c_char(rendered)
}

/// Returns the raw snippet definition identified by `snippet_id` as JSON, or null if not found.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
/// `snippet_id` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_get_snippet_json(
    engine: *const GlintEngine,
    snippet_id: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    let Some(id) = (unsafe { c_str_to_str(snippet_id) }) else {
        return ptr::null_mut();
    };
    let Some(payload) = engine.inner.get_snippet_by_id(id) else {
        return ptr::null_mut();
    };
    json_to_c_string(&payload)
}

/// Creates a new snippet from JSON `{"name", "keyword", "content"}` and persists it to disk.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `payload_json` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_create_snippet_json(
    engine: *mut GlintEngine,
    payload_json: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return ptr::null_mut();
    };
    let Some(raw) = (unsafe { c_str_to_str(payload_json) }) else {
        return json_to_c_string(&SnippetMutationResponse {
            ok: None,
            error: Some("missing snippet payload".to_string()),
        });
    };
    let input: SnippetInput = match serde_json::from_str(raw) {
        Ok(input) => input,
        Err(err) => {
            return json_to_c_string(&SnippetMutationResponse {
                ok: None,
                error: Some(format!("invalid snippet payload: {err}")),
            });
        }
    };
    match engine
        .inner
        .create_snippet(input.name, input.keyword, input.content)
    {
        Ok(saved) => json_to_c_string(&SnippetMutationResponse {
            ok: Some(saved),
            error: None,
        }),
        Err(err) => json_to_c_string(&SnippetMutationResponse {
            ok: None,
            error: Some(err),
        }),
    }
}

/// Updates an existing snippet identified by `snippet_id` and persists it to disk.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `snippet_id` and `payload_json` must be null or valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_update_snippet_json(
    engine: *mut GlintEngine,
    snippet_id: *const c_char,
    payload_json: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return ptr::null_mut();
    };
    let Some(id) = (unsafe { c_str_to_str(snippet_id) }) else {
        return json_to_c_string(&SnippetMutationResponse {
            ok: None,
            error: Some("missing snippet id".to_string()),
        });
    };
    let Some(raw) = (unsafe { c_str_to_str(payload_json) }) else {
        return json_to_c_string(&SnippetMutationResponse {
            ok: None,
            error: Some("missing snippet payload".to_string()),
        });
    };
    let input: SnippetInput = match serde_json::from_str(raw) {
        Ok(input) => input,
        Err(err) => {
            return json_to_c_string(&SnippetMutationResponse {
                ok: None,
                error: Some(format!("invalid snippet payload: {err}")),
            });
        }
    };
    match engine
        .inner
        .update_snippet(id, input.name, input.keyword, input.content)
    {
        Ok(saved) => json_to_c_string(&SnippetMutationResponse {
            ok: Some(saved),
            error: None,
        }),
        Err(err) => json_to_c_string(&SnippetMutationResponse {
            ok: None,
            error: Some(err),
        }),
    }
}

/// Deletes the snippet identified by `snippet_id` and persists the updated file to disk.
///
/// # Safety
/// `engine` must be null or a valid, exclusively accessed pointer to a live `GlintEngine`.
/// `snippet_id` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_delete_snippet_json(
    engine: *mut GlintEngine,
    snippet_id: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return ptr::null_mut();
    };
    let Some(id) = (unsafe { c_str_to_str(snippet_id) }) else {
        return json_to_c_string(&DeleteMutationResponse {
            deleted: false,
            error: Some("missing snippet id".to_string()),
        });
    };
    match engine.inner.delete_snippet(id) {
        Ok(deleted) => json_to_c_string(&DeleteMutationResponse {
            deleted,
            error: None,
        }),
        Err(err) => json_to_c_string(&DeleteMutationResponse {
            deleted: false,
            error: Some(err),
        }),
    }
}

/// Resolves effective application search directories from config or `defaults_json`.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
/// `defaults_json` must be null or a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_effective_app_dirs_json(
    engine: *const GlintEngine,
    defaults_json: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    let defaults: Vec<String> = unsafe { c_str_to_str(defaults_json) }
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    let dirs: Vec<String> = engine
        .inner
        .effective_app_dirs(&defaults)
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    json_to_c_string(&dirs)
}

/// Resolves effective fallback file search directories from config or home directory.
///
/// # Safety
/// `engine` must be null or a valid pointer to a live `GlintEngine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_effective_file_search_dirs_json(
    engine: *const GlintEngine,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    let dirs: Vec<String> = engine
        .inner
        .effective_file_search_dirs()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    json_to_c_string(&dirs)
}

/// Frees a C string previously returned by this library.
///
/// # Safety
/// `ptr` must either be null or a pointer returned by a `glint_engine_*` function that has not
/// been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(unsafe { CString::from_raw(ptr) });
    }
}

unsafe fn c_str_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }.to_str().ok()
}

fn json_to_c_string<T: serde::Serialize>(value: &T) -> *mut c_char {
    match serde_json::to_string(value) {
        Ok(json) => string_to_c_char(json),
        Err(_) => ptr::null_mut(),
    }
}

fn string_to_c_char(s: String) -> *mut c_char {
    let sanitized = if s.contains('\0') {
        s.replace('\0', "")
    } else {
        s
    };
    match CString::new(sanitized) {
        Ok(c) => c.into_raw(),
        Err(_) => ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_core::config::Paths;
    use std::env;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn ffi_roundtrip_search_config_files_and_snippet_by_id() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("glint-ffi-test-{nanos}"));
        let cfg_dir = root.join("cfg");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("snippets.toml"),
            "[[snippet]]\nname = \"Hi\"\nkeyword = \"hi\"\ncontent = \"Hello {{clipboard}}\"\n",
        )
        .unwrap();
        let paths = Paths::from_roots(cfg_dir, root.join("data"), Some(root.clone()));

        let engine = Box::into_raw(Box::new(GlintEngine {
            inner: Engine::new(paths),
        }));

        let apps_json = CString::new(
            r#"[{"id":"app:/Applications/Safari.app","name":"Safari","path":"/Applications/Safari.app","is_running":true,"keywords":[]}]"#,
        )
        .unwrap();
        let files_json = CString::new(
            r#"[{"path":"/Users/daniel/Documents/Budget.xlsx","name":"Budget.xlsx","parent":"~/Documents","is_directory":false}]"#,
        )
        .unwrap();
        let query = CString::new("saf").unwrap();
        let file_query = CString::new("budget").unwrap();
        let snippet_id = CString::new("snippet:kw:hi").unwrap();
        let clipboard = CString::new("Glint").unwrap();

        unsafe {
            glint_engine_set_apps_json(engine, apps_json.as_ptr());

            let cfg_ptr = glint_engine_get_config_json(engine);
            assert!(!cfg_ptr.is_null());
            let cfg_str = CStr::from_ptr(cfg_ptr).to_str().unwrap();
            assert!(cfg_str.contains("alt+space"));
            glint_string_free(cfg_ptr);

            let res_ptr = glint_engine_search_json(engine, query.as_ptr());
            assert!(!res_ptr.is_null());
            let res_str = CStr::from_ptr(res_ptr).to_str().unwrap();
            assert!(res_str.contains("Safari"));
            glint_string_free(res_ptr);

            let files_ptr =
                glint_engine_rank_files_json(engine, file_query.as_ptr(), files_json.as_ptr());
            assert!(!files_ptr.is_null());
            let files_str = CStr::from_ptr(files_ptr).to_str().unwrap();
            assert!(files_str.contains("Budget.xlsx"));
            glint_string_free(files_ptr);

            let rendered_ptr =
                glint_engine_render_snippet(engine, snippet_id.as_ptr(), clipboard.as_ptr());
            assert!(!rendered_ptr.is_null());
            let rendered_str = CStr::from_ptr(rendered_ptr).to_str().unwrap();
            assert_eq!(rendered_str, "Hello Glint");
            glint_string_free(rendered_ptr);

            assert!(glint_engine_snippet_uses_clipboard(
                engine,
                snippet_id.as_ptr()
            ));

            let running_json = CString::new(
                r#"{"running_ids":[],"extra_running":[{"id":"app:/opt/Tool.app","name":"Tool","path":"/opt/Tool.app","is_running":true,"keywords":[]}]}"#,
            )
            .unwrap();
            glint_engine_set_running_apps_json(engine, running_json.as_ptr());
            let tool_query = CString::new("tool").unwrap();
            let tool_ptr = glint_engine_search_json(engine, tool_query.as_ptr());
            assert!(!tool_ptr.is_null());
            assert!(CStr::from_ptr(tool_ptr).to_str().unwrap().contains("Tool"));
            glint_string_free(tool_ptr);

            glint_engine_record_use_with_query(engine, snippet_id.as_ptr(), query.as_ptr());
            glint_engine_flush_frecency(engine);

            glint_engine_free(engine);
        }

        let _ = fs::remove_dir_all(root);
    }
}
