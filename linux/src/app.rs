use crate::apps::{
    self, AppCatalog, AppDiscovery, DesktopApp, default_app_dirs, scan_desktop_apps,
};
use crate::compositor::{Compositor, CompositorEvent, HotkeyRegistration, RunningSnapshot};
use crate::file_search::{FileSearcher, is_direct_path_query};
use crate::ipc::{self, IpcCommand, IpcServerGuard};
use crate::paste::{self, PasteOutcome};
use crate::system_actions::{SystemActionExecutor, SystemActionOutcome};
use crate::ui::{LauncherPanel, PanelCallbacks};
use glint_core::config::{FallbackMode, HotkeySpec};
use glint_core::search::{ItemKind, SearchResult};
use glint_core::{Engine, ResolvedConfigSnapshot};
use gtk4::Application;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

const DIRECT_PATH_PLACEHOLDER_DELAY: Duration = Duration::from_millis(55);
const FILE_SEARCH_DEBOUNCE: Duration = Duration::from_millis(30);
const DELETE_CONFIRM_WINDOW: Duration = Duration::from_secs(3);

static SIGNAL_PIPE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

thread_local! {
    static ACTIVE_CONTROLLER: RefCell<Option<GlintController>> = const { RefCell::new(None) };
}

fn dispatch_on_main<F>(f: F)
where
    F: FnOnce(&GlintController) + Send + 'static,
{
    glib::MainContext::default().invoke(move || {
        let ctrl = ACTIVE_CONTROLLER.with(|slot| slot.borrow().clone());
        if let Some(ctrl) = ctrl {
            f(&ctrl);
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupMode {
    ShowPanel,
    ShowNewSnippet,
    DaemonHidden,
}

struct AppState {
    engine: Engine,
    discovery: AppDiscovery,
    catalog: AppCatalog,
    last_loaded_apps: Vec<DesktopApp>,
    running: RunningSnapshot,
    cached_app_dirs: Vec<PathBuf>,
    cached_file_search_dirs: Vec<PathBuf>,
    current_fallback_mode: FallbackMode,
    current_max_results: usize,
    previous_window_address: Option<String>,
    previous_window_class: Option<String>,
    active_hotkey: Option<HotkeySpec>,
    active_hotkey_is_dynamic: bool,
    hotkey_warning: Option<String>,
    pending_action_error: Option<String>,
    pending_delete_snippet_id: Option<String>,
    pending_delete_gen: u64,
    direct_placeholder_gen: u64,
    _ipc_guard: Option<IpcServerGuard>,
}

#[derive(Clone)]
pub struct GlintController {
    inner: Rc<ControllerInner>,
}

struct ControllerInner {
    app: Application,
    panel: LauncherPanel,
    compositor: Compositor,
    file_searcher: FileSearcher,
    system_actions: SystemActionExecutor,
    state: RefCell<AppState>,
}

impl GlintController {
    pub fn start(app: &Application, startup_mode: StartupMode) -> Self {
        let compositor = Compositor::detect();
        let system_actions = SystemActionExecutor::make_default(compositor.clone());

        let mut engine = Engine::from_env();
        engine.set_supported_action_keys(system_actions.registered_action_keys());

        let snapshot = engine.config_snapshot();
        let cached_app_dirs = engine.effective_app_dirs(&default_app_dirs());
        let cached_file_search_dirs = engine.effective_file_search_dirs();

        let mut discovery = AppDiscovery::new();
        discovery.configure_cache_directory(&snapshot.frecency_file);

        let panel = LauncherPanel::new(app);
        panel.apply_appearance(&snapshot.config.appearance);

        let controller = Self {
            inner: Rc::new(ControllerInner {
                app: app.clone(),
                panel,
                compositor,
                file_searcher: FileSearcher::new(),
                system_actions,
                state: RefCell::new(AppState {
                    engine,
                    discovery,
                    catalog: AppCatalog::default(),
                    last_loaded_apps: Vec::new(),
                    running: RunningSnapshot::default(),
                    cached_app_dirs: cached_app_dirs.clone(),
                    cached_file_search_dirs,
                    current_fallback_mode: snapshot.config.fallback.mode,
                    current_max_results: snapshot.config.appearance.max_results,
                    previous_window_address: None,
                    previous_window_class: None,
                    active_hotkey: None,
                    active_hotkey_is_dynamic: false,
                    hotkey_warning: None,
                    pending_action_error: None,
                    pending_delete_snippet_id: None,
                    pending_delete_gen: 0,
                    direct_placeholder_gen: 0,
                    _ipc_guard: None,
                }),
            }),
        };

        ACTIVE_CONTROLLER.with(|slot| {
            *slot.borrow_mut() = Some(controller.clone());
        });

        controller.wire_panel_callbacks();
        controller.start_ipc_server();
        controller.install_signal_handlers();
        controller.sync_hotkey(&snapshot, false);

        // Hydrate desktop catalog from disk cache if valid, else scan off-main.
        let hydrated = controller
            .inner
            .state
            .borrow_mut()
            .discovery
            .load_cache_if_valid(&cached_app_dirs);

        if let Some(apps) = hydrated {
            controller.install_loaded_apps(apps, false);
        } else {
            // Sync running windows immediately so app switching works even before scan finishes.
            controller.sync_running_apps();
            controller.trigger_background_app_refresh();
        }

        // Record currently active window & subscribe to live compositor events.
        controller.start_compositor_observer();

        if let Some(warning) = controller.combined_warning(snapshot.warning.as_deref()) {
            eprintln!("Glint: {warning}");
        }

        // Keep the GTK application alive while the launcher window is hidden.
        let _hold = app.hold();
        // Leak hold guard intentionally until `app.quit()` terminates the process cleanly.
        std::mem::forget(_hold);

        match startup_mode {
            StartupMode::ShowPanel => controller.open_panel(),
            StartupMode::ShowNewSnippet => controller.open_new_snippet_editor(),
            StartupMode::DaemonHidden => {}
        }

        controller
    }

    fn wire_panel_callbacks(&self) {
        let mut cb = PanelCallbacks::default();

        {
            let ctrl = self.clone();
            cb.on_query_changed = Some(Box::new(move |query| {
                ctrl.clear_pending_delete();
                ctrl.handle_query_changed(&query);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_selection_changed = Some(Box::new(move || {
                ctrl.clear_pending_delete();
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_primary_action = Some(Box::new(move |result| {
                ctrl.clear_pending_delete();
                ctrl.execute_primary(result);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_secondary_action = Some(Box::new(move |result| {
                ctrl.clear_pending_delete();
                ctrl.execute_secondary(result);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_reload_requested = Some(Box::new(move || {
                ctrl.clear_pending_delete();
                ctrl.reload_all(true);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_create_snippet_requested = Some(Box::new(move || {
                ctrl.open_new_snippet_editor();
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_edit_snippet_requested = Some(Box::new(move |result| {
                ctrl.open_edit_snippet_editor(&result);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_delete_snippet_requested = Some(Box::new(move |result| {
                ctrl.request_delete_snippet(result.id, result.title, false);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_save_snippet = Some(Box::new(move |editing_id, name, keyword, content| {
                ctrl.save_snippet(editing_id, name, keyword, content);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_delete_editing_snippet = Some(Box::new(move |snippet_id| {
                let name = ctrl
                    .inner
                    .state
                    .borrow()
                    .engine
                    .get_snippet_by_id(&snippet_id)
                    .map(|s| s.name)
                    .unwrap_or_else(|| "snippet".to_string());
                ctrl.request_delete_snippet(snippet_id, name, true);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_confirm_action = Some(Box::new(move |result| {
                ctrl.run_system_action(result);
            }));
        }
        {
            let ctrl = self.clone();
            cb.on_dismissed = Some(Box::new(move || {
                ctrl.clear_pending_delete();
                ctrl.cancel_direct_path_placeholder();
                ctrl.inner.file_searcher.cancel();
            }));
        }

        self.inner.panel.set_callbacks(cb);
    }

    fn start_ipc_server(&self) {
        match ipc::start_server(move |cmd| {
            dispatch_on_main(move |ctrl| ctrl.handle_ipc_command(cmd));
        }) {
            Ok(guard) => {
                self.inner.state.borrow_mut()._ipc_guard = Some(guard);
            }
            Err(err) => {
                eprintln!("Glint: {err}");
            }
        }
    }

    fn install_signal_handlers(&self) {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `pipe` initializes both file descriptors on success.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return;
        }
        let read_fd = fds[0];
        let write_fd = fds[1];
        SIGNAL_PIPE_WRITE_FD.store(write_fd, Ordering::SeqCst);

        extern "C" fn handle_signal(_sig: libc::c_int) {
            let fd = SIGNAL_PIPE_WRITE_FD.load(Ordering::Relaxed);
            if fd >= 0 {
                let byte: u8 = 1;
                // SAFETY: `write(2)` on a pipe fd is async-signal-safe.
                unsafe {
                    let _ = libc::write(fd, (&byte as *const u8).cast::<libc::c_void>(), 1);
                }
            }
        }

        // SAFETY: `handle_signal` only calls atomic load and `write(2)`.
        unsafe {
            libc::signal(
                libc::SIGINT,
                handle_signal as *const () as libc::sighandler_t,
            );
            libc::signal(
                libc::SIGTERM,
                handle_signal as *const () as libc::sighandler_t,
            );
        }

        std::thread::spawn(move || {
            let mut buf = [0u8; 1];
            // SAFETY: blocking `read(2)` on the dedicated signal-pipe read fd.
            let n = unsafe { libc::read(read_fd, buf.as_mut_ptr().cast::<libc::c_void>(), 1) };
            unsafe {
                libc::close(read_fd);
            }
            if n > 0 {
                dispatch_on_main(|ctrl| ctrl.shutdown());
            }
        });
    }

    fn shutdown(&self) {
        self.inner.file_searcher.cancel();
        let dynamic_hotkey = {
            let mut st = self.inner.state.borrow_mut();
            st.engine.flush_frecency();
            st._ipc_guard = None;
            if st.active_hotkey_is_dynamic {
                st.active_hotkey_is_dynamic = false;
                st.active_hotkey.take()
            } else {
                None
            }
        };
        if let Some(spec) = dynamic_hotkey {
            self.inner.compositor.unregister_hotkey(&spec);
        }
        ACTIVE_CONTROLLER.with(|slot| {
            *slot.borrow_mut() = None;
        });
        self.inner.app.quit();
    }

    fn sync_hotkey(&self, snapshot: &ResolvedConfigSnapshot, force_reregister: bool) {
        let (prev_hotkey, prev_dynamic) = {
            let st = self.inner.state.borrow();
            (st.active_hotkey.clone(), st.active_hotkey_is_dynamic)
        };

        if !force_reregister && prev_hotkey.as_ref() == Some(&snapshot.parsed_hotkey) {
            self.inner.state.borrow_mut().hotkey_warning = None;
            return;
        }

        if prev_dynamic && let Some(ref old) = prev_hotkey {
            self.inner.compositor.unregister_hotkey(old);
        }

        let toggle_cmd = self_toggle_command();
        match self
            .inner
            .compositor
            .register_hotkey(&snapshot.parsed_hotkey, &toggle_cmd)
        {
            Ok(HotkeyRegistration::RegisteredDynamic) => {
                let mut st = self.inner.state.borrow_mut();
                st.active_hotkey = Some(snapshot.parsed_hotkey.clone());
                st.active_hotkey_is_dynamic = true;
                st.hotkey_warning = None;
            }
            Ok(HotkeyRegistration::AlreadyBoundToGlint) => {
                let mut st = self.inner.state.borrow_mut();
                st.active_hotkey = Some(snapshot.parsed_hotkey.clone());
                st.active_hotkey_is_dynamic = false;
                st.hotkey_warning = None;
            }
            Ok(HotkeyRegistration::Unsupported) => {
                let mut st = self.inner.state.borrow_mut();
                st.active_hotkey = None;
                st.active_hotkey_is_dynamic = false;
                st.hotkey_warning = None;
            }
            Err(err) => {
                let msg = format!(
                    "failed to register hotkey '{}': {err}",
                    snapshot.config.hotkey
                );
                eprintln!("Glint: {msg}");
                let mut st = self.inner.state.borrow_mut();
                st.active_hotkey = None;
                st.active_hotkey_is_dynamic = false;
                st.hotkey_warning = Some(msg);
            }
        }
    }

    fn combined_warning(&self, core_warning: Option<&str>) -> Option<String> {
        let hotkey_warn = self.inner.state.borrow().hotkey_warning.clone();
        let parts: Vec<&str> = [core_warning, hotkey_warn.as_deref()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("; "))
        }
    }

    fn handle_ipc_command(&self, cmd: IpcCommand) {
        match cmd {
            IpcCommand::Toggle => {
                if self.inner.panel.is_visible() {
                    self.inner.panel.hide();
                } else {
                    self.open_panel();
                }
            }
            IpcCommand::Open => self.open_panel(),
            IpcCommand::Close => self.inner.panel.hide(),
            IpcCommand::NewSnippet => self.open_new_snippet_editor(),
            IpcCommand::Reload => self.reload_all(true),
            IpcCommand::Quit => self.shutdown(),
        }
    }

    fn start_compositor_observer(&self) {
        if let Some(active) = self.inner.compositor.active_window() {
            let mut st = self.inner.state.borrow_mut();
            if let Some(app_id) = st.running.app_id_for_window.get(&active.address).cloned() {
                st.engine.record_activation(&app_id);
            }
        }

        self.inner.compositor.spawn_event_listener(move |evt| {
            dispatch_on_main(move |ctrl| ctrl.handle_compositor_event(evt));
        });
    }

    fn handle_compositor_event(&self, evt: CompositorEvent) {
        match evt {
            CompositorEvent::WindowsChanged => {
                self.sync_running_apps();
            }
            CompositorEvent::ActiveWindowChanged {
                address: Some(addr),
            } => {
                let known_app_id = self
                    .inner
                    .state
                    .borrow()
                    .running
                    .app_id_for_window
                    .get(&addr)
                    .cloned();
                if let Some(app_id) = known_app_id {
                    self.inner
                        .state
                        .borrow_mut()
                        .engine
                        .record_activation(&app_id);
                } else {
                    self.sync_running_apps();
                    let found = self
                        .inner
                        .state
                        .borrow()
                        .running
                        .app_id_for_window
                        .get(&addr)
                        .cloned();
                    if let Some(app_id) = found {
                        self.inner
                            .state
                            .borrow_mut()
                            .engine
                            .record_activation(&app_id);
                    }
                }
            }
            CompositorEvent::ActiveWindowChanged { address: None } => {}
            CompositorEvent::ConfigReloaded => {
                let snap = self.inner.state.borrow().engine.config_snapshot();
                self.sync_hotkey(&snap, true);
            }
        }
    }

    fn apply_config_snapshot(&self, snapshot: &ResolvedConfigSnapshot) {
        {
            let mut st = self.inner.state.borrow_mut();
            st.current_fallback_mode = snapshot.config.fallback.mode;
            st.current_max_results = snapshot.config.appearance.max_results;
            st.cached_app_dirs = st.engine.effective_app_dirs(&default_app_dirs());
            st.cached_file_search_dirs = st.engine.effective_file_search_dirs();
            st.discovery
                .configure_cache_directory(&snapshot.frecency_file);
        }
        self.sync_hotkey(snapshot, false);
        self.inner
            .panel
            .apply_appearance(&snapshot.config.appearance);
    }

    fn install_loaded_apps(&self, apps: Vec<DesktopApp>, refresh_visible: bool) {
        let catalog = AppCatalog::from_apps(apps.clone());
        let entries = catalog.to_app_entries();
        let changed = {
            let mut st = self.inner.state.borrow_mut();
            if st.last_loaded_apps == apps {
                false
            } else {
                st.last_loaded_apps = apps;
                st.catalog = catalog.clone();
                st.engine.set_apps(entries);
                true
            }
        };

        if changed {
            self.inner.panel.set_catalog(catalog);
            self.sync_running_apps();
            if refresh_visible && self.inner.panel.is_visible() {
                let query = self.inner.panel.current_query();
                self.refresh_visible_results_in_place(&query);
            }
        }
    }

    fn sync_running_apps(&self) {
        let catalog = self.inner.state.borrow().catalog.clone();
        let running = self.inner.compositor.running_snapshot(&catalog);
        let mut st = self.inner.state.borrow_mut();
        st.engine
            .set_running_apps(&running.running_ids, running.extra_running.clone());
        st.running = running;
    }

    fn trigger_background_app_refresh(&self) {
        let dirs = self.inner.state.borrow().cached_app_dirs.clone();
        std::thread::spawn(move || {
            let apps = scan_desktop_apps(&dirs);
            dispatch_on_main(move |ctrl| {
                ctrl.inner
                    .state
                    .borrow_mut()
                    .discovery
                    .record_scan_result(&dirs, &apps);
                ctrl.install_loaded_apps(apps, true);
            });
        });
    }

    fn open_panel(&self) {
        self.clear_pending_delete();
        self.inner.file_searcher.cancel();

        // Snapshot currently active window before Glint takes focus.
        let active_window = self.inner.compositor.active_window();
        let focused_monitor = self.inner.compositor.focused_monitor();
        self.sync_running_apps();

        let (initial_results, pending_error, warning, reloaded_snapshot, needs_refresh) = {
            let mut st = self.inner.state.borrow_mut();

            if let Some(ref win) = active_window {
                st.previous_window_address = Some(win.address.clone());
                let best_class = if !win.class.is_empty() {
                    win.class.clone()
                } else {
                    win.initial_class.clone()
                };
                st.previous_window_class = Some(best_class);
                let frontmost_id = st.running.app_id_for_window.get(&win.address).cloned();
                st.engine.set_frontmost_app(frontmost_id);
            } else {
                st.previous_window_address = None;
                st.previous_window_class = None;
                st.engine.set_frontmost_app(None);
            }

            let report = st.engine.reload_if_changed();
            let config_reloaded = report.config_reloaded;
            let snapshot = if config_reloaded {
                Some(st.engine.config_snapshot())
            } else {
                None
            };

            if let Some(ref snap) = snapshot {
                st.current_fallback_mode = snap.config.fallback.mode;
                st.current_max_results = snap.config.appearance.max_results;
                st.cached_app_dirs = st.engine.effective_app_dirs(&default_app_dirs());
                st.cached_file_search_dirs = st.engine.effective_file_search_dirs();
                st.discovery.configure_cache_directory(&snap.frecency_file);
                self.inner.panel.apply_appearance(&snap.config.appearance);
            }

            let needs_refresh =
                config_reloaded || st.discovery.needs_rescan(&st.cached_app_dirs, true);

            let initial = st.engine.search("", None);
            let err = st.pending_action_error.take();
            (initial, err, report.warning, snapshot, needs_refresh)
        };

        if let Some(ref snap) = reloaded_snapshot {
            self.sync_hotkey(snap, false);
        }

        if needs_refresh {
            self.trigger_background_app_refresh();
        }

        self.inner
            .panel
            .show(initial_results, focused_monitor.as_ref());

        if let Some(err) = pending_error {
            self.inner
                .panel
                .show_transient_status(&err, Some(Duration::from_millis(4500)));
        } else if let Some(warn) = self.combined_warning(warning.as_deref()) {
            self.inner.panel.show_transient_status(
                &format!("Warning: {warn}"),
                Some(Duration::from_millis(4500)),
            );
        }
    }

    fn open_new_snippet_editor(&self) {
        self.clear_pending_delete();
        self.inner.file_searcher.cancel();
        let focused_monitor = self.inner.compositor.focused_monitor();

        let needs_refresh = {
            let mut st = self.inner.state.borrow_mut();
            let report = st.engine.reload_if_changed();
            if report.config_reloaded {
                let snap = st.engine.config_snapshot();
                drop(st);
                self.apply_config_snapshot(&snap);
                true
            } else {
                false
            }
        };
        if needs_refresh {
            self.trigger_background_app_refresh();
        }

        let prefilled = if self.inner.panel.is_visible() {
            let query = self.inner.panel.current_query();
            let trimmed = query.trim();
            trimmed
                .strip_prefix(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };

        self.inner
            .panel
            .show_snippet_editor(None, prefilled.as_deref(), focused_monitor.as_ref());
    }

    fn open_edit_snippet_editor(&self, result: &SearchResult) {
        self.clear_pending_delete();
        self.inner.file_searcher.cancel();

        let record = self
            .inner
            .state
            .borrow()
            .engine
            .get_snippet_by_id(&result.id);
        let Some(record) = record else {
            self.inner
                .panel
                .show_transient_status("Snippet not found", Some(Duration::from_secs(2)));
            return;
        };

        let focused_monitor = self.inner.compositor.focused_monitor();
        self.inner
            .panel
            .show_snippet_editor(Some(&record), None, focused_monitor.as_ref());
    }

    fn save_snippet(
        &self,
        editing_id: Option<String>,
        name: String,
        keyword: Option<String>,
        content: String,
    ) {
        self.clear_pending_delete();
        let result = {
            let mut st = self.inner.state.borrow_mut();
            if let Some(ref id) = editing_id {
                st.engine.update_snippet(id, name, keyword, content)
            } else {
                st.engine.create_snippet(name, keyword, content)
            }
        };

        match result {
            Ok(saved) => {
                let was_empty = self.inner.panel.current_query().trim().is_empty();
                let next_query = if editing_id.is_none() && was_empty {
                    Some(";")
                } else {
                    None
                };
                self.inner.panel.exit_snippet_editor(next_query);
                let verb = if editing_id.is_none() {
                    "Created"
                } else {
                    "Saved"
                };
                self.inner.panel.show_transient_status(
                    &format!("{verb} '{}'", saved.name),
                    Some(Duration::from_millis(2200)),
                );
            }
            Err(err) => {
                self.inner.panel.show_transient_status(
                    &format!("Save failed: {err}"),
                    Some(Duration::from_millis(3500)),
                );
            }
        }
    }

    fn request_delete_snippet(&self, id: String, name: String, from_editor: bool) {
        let confirmed = self
            .inner
            .state
            .borrow()
            .pending_delete_snippet_id
            .as_deref()
            == Some(id.as_str());

        if confirmed {
            self.clear_pending_delete();
            let res = self.inner.state.borrow_mut().engine.delete_snippet(&id);
            match res {
                Ok(true) => {
                    if from_editor {
                        self.inner.panel.exit_snippet_editor(None);
                    } else {
                        let q = self.inner.panel.current_query();
                        self.handle_query_changed(&q);
                    }
                    self.inner.panel.show_transient_status(
                        &format!("Deleted '{name}'"),
                        Some(Duration::from_millis(2200)),
                    );
                }
                Ok(false) => {
                    self.inner.panel.show_transient_status(
                        "Snippet already removed",
                        Some(Duration::from_secs(2)),
                    );
                }
                Err(err) => {
                    self.inner.panel.show_transient_status(
                        &format!("Delete failed: {err}"),
                        Some(Duration::from_millis(3500)),
                    );
                }
            }
            return;
        }

        let delete_gen = {
            let mut st = self.inner.state.borrow_mut();
            st.pending_delete_snippet_id = Some(id);
            st.pending_delete_gen = st.pending_delete_gen.wrapping_add(1);
            st.pending_delete_gen
        };
        self.inner.panel.show_transient_status(
            &format!("Press Ctrl+Del again to delete '{name}'"),
            Some(DELETE_CONFIRM_WINDOW),
        );

        let ctrl = self.clone();
        glib::timeout_add_local_once(DELETE_CONFIRM_WINDOW, move || {
            let mut st = ctrl.inner.state.borrow_mut();
            if st.pending_delete_gen == delete_gen {
                st.pending_delete_snippet_id = None;
            }
        });
    }

    fn clear_pending_delete(&self) {
        let mut st = self.inner.state.borrow_mut();
        st.pending_delete_snippet_id = None;
        st.pending_delete_gen = st.pending_delete_gen.wrapping_add(1);
    }

    fn cancel_direct_path_placeholder(&self) {
        let mut st = self.inner.state.borrow_mut();
        st.direct_placeholder_gen = st.direct_placeholder_gen.wrapping_add(1);
    }

    fn refresh_visible_results_in_place(&self, query: &str) {
        let trimmed = query.trim();
        let instant = self.inner.state.borrow().engine.search(query, None);

        if trimmed.is_empty() {
            let section = if instant.is_empty() {
                None
            } else {
                Some("Suggestions")
            };
            self.inner
                .panel
                .update_results(instant, section, false, true);
            return;
        }

        if trimmed.starts_with(';') {
            let section = if instant.is_empty() {
                None
            } else {
                Some("Snippets")
            };
            self.inner
                .panel
                .update_results(instant, section, false, true);
            return;
        }

        if instant.iter().any(|r| r.kind == ItemKind::App) {
            self.inner.file_searcher.cancel();
            self.inner.panel.update_results(instant, None, false, true);
        }
    }

    fn handle_query_changed(&self, query: &str) {
        self.cancel_direct_path_placeholder();
        let search_gen = self.inner.file_searcher.cancel();

        let trimmed = query.trim().to_string();
        let (instant, fallback_mode, search_dirs, home_dir, max_results) = {
            let st = self.inner.state.borrow();
            (
                st.engine.search(query, None),
                st.current_fallback_mode,
                st.cached_file_search_dirs.clone(),
                st.engine.paths().home_dir.clone(),
                st.current_max_results,
            )
        };

        if trimmed.is_empty() {
            let section = if instant.is_empty() {
                None
            } else {
                Some("Suggestions")
            };
            self.inner
                .panel
                .update_results(instant, section, false, false);
            return;
        }

        if trimmed.starts_with(';') {
            let section = if instant.is_empty() {
                None
            } else {
                Some("Snippets")
            };
            self.inner
                .panel
                .update_results(instant, section, false, false);
            return;
        }

        let has_app_match = instant.iter().any(|r| r.kind == ItemKind::App);
        let is_direct = is_direct_path_query(&trimmed);
        let should_run_fallback = fallback_mode == FallbackMode::Files
            && !has_app_match
            && (trimmed.chars().count() >= 2 || is_direct);

        if !should_run_fallback {
            self.inner.panel.update_results(instant, None, false, false);
            return;
        }

        if is_direct && instant.is_empty() {
            let placeholder_gen = {
                let mut st = self.inner.state.borrow_mut();
                st.direct_placeholder_gen = st.direct_placeholder_gen.wrapping_add(1);
                st.direct_placeholder_gen
            };
            let ctrl = self.clone();
            let expected_query = trimmed.clone();
            glib::timeout_add_local_once(DIRECT_PATH_PLACEHOLDER_DELAY, move || {
                if !ctrl.inner.panel.is_visible() {
                    return;
                }
                if ctrl.inner.state.borrow().direct_placeholder_gen != placeholder_gen {
                    return;
                }
                if ctrl.inner.panel.current_query().trim() != expected_query {
                    return;
                }
                ctrl.inner
                    .panel
                    .update_results(Vec::new(), None, true, false);
            });
        } else {
            self.inner
                .panel
                .update_results(instant.clone(), None, instant.is_empty(), false);
        }

        let start_search_now = {
            let ctrl = self.clone();
            let query_owned = trimmed.clone();
            let instant_clone = instant.clone();
            move || {
                if ctrl.inner.file_searcher.generation() != search_gen {
                    return;
                }
                let expected_query = query_owned.clone();
                ctrl.inner.file_searcher.start_search(
                    query_owned,
                    search_dirs,
                    home_dir,
                    search_gen,
                    move |g, candidates, is_final| {
                        let expected_query = expected_query.clone();
                        let instant_clone = instant_clone.clone();
                        dispatch_on_main(move |ctrl| {
                            if ctrl.inner.file_searcher.generation() != g {
                                return;
                            }
                            if !ctrl.inner.panel.is_visible() {
                                return;
                            }
                            if ctrl.inner.panel.current_query().trim() != expected_query {
                                return;
                            }
                            ctrl.cancel_direct_path_placeholder();

                            let ranked_files = ctrl.inner.state.borrow().engine.rank_files(
                                &expected_query,
                                &candidates,
                                None,
                            );
                            let mut merged = instant_clone;
                            merged.extend(ranked_files);
                            merged.truncate(max_results);

                            let title = if merged.iter().all(|r| r.kind == ItemKind::File)
                                && !merged.is_empty()
                            {
                                Some("Files")
                            } else {
                                None
                            };
                            ctrl.inner.panel.update_results(
                                merged.clone(),
                                title,
                                !is_final && merged.is_empty(),
                                true,
                            );
                        });
                    },
                );
            }
        };

        if is_direct {
            start_search_now();
        } else {
            glib::timeout_add_local_once(FILE_SEARCH_DEBOUNCE, start_search_now);
        }
    }

    fn execute_primary(&self, result: SearchResult) {
        let query = self.inner.panel.current_query();

        match result.kind {
            ItemKind::App => {
                self.inner.panel.hide();

                let window_addr = self
                    .inner
                    .state
                    .borrow()
                    .running
                    .window_for_app_id
                    .get(&result.id)
                    .cloned()
                    .or_else(|| {
                        result
                            .path
                            .as_deref()
                            .and_then(|p| p.strip_prefix("window:"))
                            .map(str::to_string)
                    });

                let mut focused = false;
                if let Some(addr) = window_addr
                    && self.inner.compositor.focus_window(&addr).is_ok()
                {
                    focused = true;
                }

                if !focused {
                    let desktop_app = {
                        let st = self.inner.state.borrow();
                        st.catalog
                            .get_by_id(&result.id)
                            .or_else(|| {
                                result
                                    .path
                                    .as_deref()
                                    .and_then(|p| st.catalog.get_by_path(p))
                            })
                            .cloned()
                    };
                    if let Some(app) = desktop_app
                        && let Err(err) = apps::launch_app(&app)
                    {
                        eprintln!("Glint: {err}");
                        self.inner.state.borrow_mut().pending_action_error = Some(err);
                    }
                }

                self.inner
                    .state
                    .borrow_mut()
                    .engine
                    .record_use_with_query_async(&result.id, Some(&query));
            }

            ItemKind::Snippet => {
                let (expanded, prev_addr, prev_class) = {
                    let st = self.inner.state.borrow();
                    let clipboard = if st.engine.snippet_uses_clipboard(&result.id) {
                        paste::current_clipboard_string()
                    } else {
                        None
                    };
                    let expanded = st
                        .engine
                        .render_snippet_by_id(&result.id, clipboard.as_deref());
                    (
                        expanded,
                        st.previous_window_address.clone(),
                        st.previous_window_class.clone(),
                    )
                };

                let Some(expanded) = expanded else {
                    return;
                };

                let outcome = paste::paste_snippet(
                    &expanded,
                    &self.inner.compositor,
                    prev_addr.as_deref(),
                    prev_class.as_deref(),
                );
                match outcome {
                    PasteOutcome::Pasted => {
                        self.inner.panel.hide();
                    }
                    PasteOutcome::CopiedOnly => {
                        self.inner.panel.show_transient_status(
                            "Copied to clipboard",
                            Some(Duration::from_millis(1800)),
                        );
                        self.inner.panel.hide_after(Duration::from_millis(450));
                    }
                }

                self.inner
                    .state
                    .borrow_mut()
                    .engine
                    .record_use_with_query_async(&result.id, Some(&query));
            }

            ItemKind::File => {
                let Some(ref path) = result.path else {
                    return;
                };
                self.inner.panel.hide();
                if let Err(err) = apps::open_file(path) {
                    eprintln!("Glint: {err}");
                    self.inner.state.borrow_mut().pending_action_error = Some(err);
                }
                self.inner
                    .state
                    .borrow_mut()
                    .engine
                    .record_use_with_query_async(&result.id, Some(&query));
            }

            ItemKind::SystemAction => {
                if let Some(confirmation) = result.confirmation.clone() {
                    let focused_monitor = self.inner.compositor.focused_monitor();
                    self.inner.panel.show_action_confirmation(
                        result,
                        confirmation,
                        focused_monitor.as_ref(),
                    );
                } else {
                    self.run_system_action(result);
                }
            }
        }
    }

    fn execute_secondary(&self, result: SearchResult) {
        let query = self.inner.panel.current_query();

        match result.kind {
            ItemKind::App | ItemKind::File => {
                let Some(ref path) = result.path else {
                    return;
                };
                if path.starts_with("window:") {
                    return;
                }
                self.inner.panel.hide();
                apps::reveal_in_file_manager(path);
            }

            ItemKind::Snippet => {
                let expanded = {
                    let st = self.inner.state.borrow();
                    let clipboard = if st.engine.snippet_uses_clipboard(&result.id) {
                        paste::current_clipboard_string()
                    } else {
                        None
                    };
                    st.engine
                        .render_snippet_by_id(&result.id, clipboard.as_deref())
                };
                let Some(expanded) = expanded else {
                    return;
                };
                match paste::copy_to_clipboard(&expanded) {
                    Ok(()) => {
                        self.inner.panel.show_transient_status(
                            "Copied to clipboard",
                            Some(Duration::from_millis(1500)),
                        );
                        self.inner.panel.hide_after(Duration::from_millis(350));
                    }
                    Err(err) => {
                        self.inner
                            .panel
                            .show_transient_status(&err, Some(Duration::from_millis(3500)));
                    }
                }
                self.inner
                    .state
                    .borrow_mut()
                    .engine
                    .record_use_with_query_async(&result.id, Some(&query));
            }

            ItemKind::SystemAction => {}
        }
    }

    fn run_system_action(&self, result: SearchResult) {
        let Some(action_key) = result.action_key.clone() else {
            return;
        };

        if self.inner.system_actions.is_running(&action_key) {
            self.inner.panel.show_transient_status(
                &format!("{} is already running…", result.title),
                Some(Duration::from_secs(2)),
            );
            return;
        }

        let hide_before_run = self
            .inner
            .system_actions
            .hides_panel_before_run(&action_key);
        if hide_before_run {
            self.inner.panel.hide();
        } else {
            self.inner
                .panel
                .show_transient_status(&format!("Running {}…", result.title), None);
        }

        let query = self.inner.panel.current_query();
        self.inner
            .state
            .borrow_mut()
            .engine
            .record_use_with_query_async(&result.id, Some(&query));

        let launch_token = self.inner.panel.session_token();
        let title = result.title.clone();
        self.inner
            .system_actions
            .execute_async(&action_key, move |outcome| {
                dispatch_on_main(move |ctrl| {
                    let still_same_session = !hide_before_run
                        && ctrl.inner.panel.is_visible()
                        && ctrl.inner.panel.session_token() == launch_token;

                    match outcome {
                        SystemActionOutcome::Succeeded(msg) => {
                            if still_same_session {
                                ctrl.inner
                                    .panel
                                    .show_transient_status(&msg, Some(Duration::from_secs(2)));
                                ctrl.inner.panel.hide_after(Duration::from_millis(800));
                            }
                        }
                        SystemActionOutcome::Cancelled(msg) => {
                            if still_same_session {
                                ctrl.inner
                                    .panel
                                    .show_transient_status(&msg, Some(Duration::from_millis(2200)));
                            }
                        }
                        SystemActionOutcome::AlreadyRunning => {
                            if still_same_session {
                                ctrl.inner.panel.show_transient_status(
                                    &format!("{title} is already running…"),
                                    Some(Duration::from_secs(2)),
                                );
                            }
                        }
                        SystemActionOutcome::Failed(err) => {
                            eprintln!("Glint: {err}");
                            if still_same_session {
                                ctrl.inner
                                    .panel
                                    .show_transient_status(&err, Some(Duration::from_millis(4500)));
                            } else {
                                ctrl.inner.state.borrow_mut().pending_action_error = Some(err);
                            }
                        }
                    }
                });
            });
    }

    fn reload_all(&self, show_status: bool) {
        let (report, snapshot) = {
            let mut st = self.inner.state.borrow_mut();
            let report = st.engine.force_reload();
            let snap = st.engine.config_snapshot();
            (report, snap)
        };

        self.apply_config_snapshot(&snapshot);
        self.trigger_background_app_refresh();

        if self.inner.panel.is_visible() {
            let q = self.inner.panel.current_query();
            self.handle_query_changed(&q);
            if show_status {
                if let Some(warning) =
                    self.combined_warning(report.warning.or(snapshot.warning).as_deref())
                {
                    self.inner.panel.show_transient_status(
                        &format!("Warning: {warning}"),
                        Some(Duration::from_millis(4500)),
                    );
                } else {
                    self.inner.panel.show_transient_status(
                        "Reloaded config, snippets, and apps",
                        Some(Duration::from_millis(2200)),
                    );
                }
            }
        }
    }
}

fn self_toggle_command() -> String {
    match std::env::current_exe() {
        Ok(path) => {
            let s = path.to_string_lossy();
            let escaped = s.replace('\'', "'\\''");
            format!("'{escaped}' toggle")
        }
        Err(_) => "glint toggle".to_string(),
    }
}
