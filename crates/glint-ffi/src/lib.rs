use glint_core::Engine;
use glint_core::search::AppEntry;
use std::ffi::{CStr, CString, c_char};
use std::ptr;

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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_free(engine: *mut GlintEngine) {
    if !engine.is_null() {
        drop(unsafe { Box::from_raw(engine) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_get_config_json(engine: *const GlintEngine) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    json_to_c_string(&engine.inner.config_snapshot())
}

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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_force_reload_json(engine: *mut GlintEngine) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return ptr::null_mut();
    };
    let report = engine.inner.force_reload();
    json_to_c_string(&report)
}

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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_record_use(
    engine: *mut GlintEngine,
    item_id: *const c_char,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else {
        return;
    };
    if let Some(id) = unsafe { c_str_to_str(item_id) } {
        engine.inner.record_use(id);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn glint_engine_render_snippet(
    engine: *const GlintEngine,
    snippet_index: usize,
    clipboard_utf8: *const c_char,
) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return ptr::null_mut();
    };
    let clipboard = unsafe { c_str_to_str(clipboard_utf8) };
    let Some(rendered) = engine.inner.render_snippet(snippet_index, clipboard) else {
        return ptr::null_mut();
    };
    string_to_c_char(rendered)
}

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
    fn ffi_roundtrip_search_and_config() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("glint-ffi-test-{nanos}"));
        let paths = Paths::from_roots(root.join("cfg"), root.join("data"), Some(root.clone()));

        let engine = Box::into_raw(Box::new(GlintEngine {
            inner: Engine::new(paths),
        }));

        let apps_json = CString::new(
            r#"[{"id":"com.apple.Safari","name":"Safari","path":"/Applications/Safari.app","is_running":true,"keywords":[]}]"#,
        )
        .unwrap();
        let query = CString::new("saf").unwrap();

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

            glint_engine_free(engine);
        }

        let _ = fs::remove_dir_all(root);
    }
}
