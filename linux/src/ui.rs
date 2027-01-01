use crate::apps::AppCatalog;
use crate::compositor::MonitorInfo;
use crate::system_actions::symbolic_icon_name;
use glint_core::actions::ActionConfirmation;
use glint_core::config::{AppearanceConfig, Theme};
use glint_core::search::{ItemKind, SearchResult};
use glint_core::snippets::SnippetPayload;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, CenterBox, ContentFit,
    CssProvider, Entry, EventControllerKey, GestureClick, Image, Label, ListBox, ListBoxRow,
    Orientation, Picture, PolicyType, PropagationPhase, ScrolledWindow, SelectionMode, TextView,
    Widget, WrapMode,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

const CSS: &str = include_str!("style.css");
const ROW_HEIGHT: i32 = 40;
const CONFIRM_GUARD_DELAY: Duration = Duration::from_millis(300);
const SHOW_FOCUS_GRACE: Duration = Duration::from_millis(160);

pub type SaveSnippetCallback = Box<dyn Fn(Option<String>, String, Option<String>, String)>;

#[derive(Default)]
pub struct PanelCallbacks {
    pub on_query_changed: Option<Box<dyn Fn(String)>>,
    pub on_selection_changed: Option<Box<dyn Fn()>>,
    pub on_primary_action: Option<Box<dyn Fn(SearchResult)>>,
    pub on_secondary_action: Option<Box<dyn Fn(SearchResult)>>,
    pub on_reload_requested: Option<Box<dyn Fn()>>,
    pub on_create_snippet_requested: Option<Box<dyn Fn()>>,
    pub on_edit_snippet_requested: Option<Box<dyn Fn(SearchResult)>>,
    pub on_delete_snippet_requested: Option<Box<dyn Fn(SearchResult)>>,
    pub on_save_snippet: Option<SaveSnippetCallback>,
    pub on_delete_editing_snippet: Option<Box<dyn Fn(String)>>,
    pub on_confirm_action: Option<Box<dyn Fn(SearchResult)>>,
    pub on_dismissed: Option<Box<dyn Fn()>>,
}

struct ActionHintWidgets {
    container: GtkBox,
    title_label: Label,
    keycaps_box: GtkBox,
    current_title: RefCell<String>,
    current_keys: RefCell<Vec<String>>,
}

impl ActionHintWidgets {
    fn new() -> Self {
        let container = GtkBox::new(Orientation::Horizontal, 6);
        container.set_valign(Align::Center);

        let title_label = Label::new(None);
        title_label.add_css_class("glint-hint-title");

        let keycaps_box = GtkBox::new(Orientation::Horizontal, 3);
        keycaps_box.set_valign(Align::Center);

        container.append(&title_label);
        container.append(&keycaps_box);

        Self {
            container,
            title_label,
            keycaps_box,
            current_title: RefCell::new(String::new()),
            current_keys: RefCell::new(Vec::new()),
        }
    }

    fn set_visible(&self, visible: bool) {
        self.container.set_visible(visible);
    }

    fn configure(&self, title: &str, keys: &[&str]) {
        if *self.current_title.borrow() != title {
            self.title_label.set_text(title);
            *self.current_title.borrow_mut() = title.to_string();
        }
        let keys_vec: Vec<String> = keys.iter().map(|s| (*s).to_string()).collect();
        if *self.current_keys.borrow() != keys_vec {
            while let Some(child) = self.keycaps_box.first_child() {
                self.keycaps_box.remove(&child);
            }
            for key in &keys_vec {
                let cap = Label::new(Some(key));
                cap.add_css_class("glint-keycap");
                cap.set_halign(Align::Center);
                self.keycaps_box.append(&cap);
            }
            *self.current_keys.borrow_mut() = keys_vec;
        }
    }
}

struct PanelState {
    results: Vec<SearchResult>,
    section_title: Option<String>,
    is_searching_files: bool,
    is_editing_snippet: bool,
    editing_snippet_id: Option<String>,
    user_moved_selection: bool,
    updating_selection_programmatically: bool,
    updating_query_programmatically: bool,
    pending_confirmation_result: Option<SearchResult>,
    pending_confirmation: Option<ActionConfirmation>,
    confirmation_armed_at: Option<Instant>,
    shown_at: Option<Instant>,
    session_token: u64,
    panel_width: i32,
    max_visible_rows: usize,
    last_appearance: Option<AppearanceConfig>,
    has_active_transient_status: bool,
    transient_status_gen: u64,
    pending_hide_gen: u64,
    catalog: AppCatalog,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            results: Vec::new(),
            section_title: None,
            is_searching_files: false,
            is_editing_snippet: false,
            editing_snippet_id: None,
            user_moved_selection: false,
            updating_selection_programmatically: false,
            updating_query_programmatically: false,
            pending_confirmation_result: None,
            pending_confirmation: None,
            confirmation_armed_at: None,
            shown_at: None,
            session_token: 0,
            panel_width: 640,
            max_visible_rows: 8,
            last_appearance: None,
            has_active_transient_status: false,
            transient_status_gen: 0,
            pending_hide_gen: 0,
            catalog: AppCatalog::default(),
        }
    }
}

#[derive(Clone)]
pub struct LauncherPanel {
    inner: Rc<LauncherPanelInner>,
}

struct LauncherPanelInner {
    window: ApplicationWindow,
    use_layer_shell: bool,
    surface: GtkBox,

    // Search body
    search_container: GtkBox,
    search_header: GtkBox,
    search_entry: Entry,
    mode_pill: Label,
    section_header: Label,
    results_scroll: ScrolledWindow,
    results_list: ListBox,
    empty_label: Label,

    // Inline snippet editor
    editor_container: GtkBox,
    editor_title: Label,
    editor_name_entry: Entry,
    editor_keyword_entry: Entry,
    editor_content_view: TextView,

    // Inline confirmation prompt
    confirm_container: GtkBox,
    confirm_badge: CenterBox,
    confirm_icon: Image,
    confirm_title: Label,
    confirm_message: Label,
    confirm_button: Button,

    // Shared footer
    status_label: Label,
    primary_hint: ActionHintWidgets,
    secondary_hint: ActionHintWidgets,
    tertiary_hint: ActionHintWidgets,

    state: RefCell<PanelState>,
    callbacks: RefCell<PanelCallbacks>,
    is_visible_flag: Cell<bool>,
}

impl LauncherPanel {
    pub fn new(app: &Application) -> Self {
        install_css();

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Glint")
            .decorated(false)
            .resizable(false)
            .hide_on_close(true)
            .build();
        window.add_css_class("glint-window");

        let use_layer_shell = gtk4_layer_shell::is_supported();
        if use_layer_shell {
            window.init_layer_shell();
            window.set_namespace(Some("glint"));
            window.set_layer(Layer::Overlay);
            window.set_anchor(Edge::Top, true);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::None);
        }

        let surface = GtkBox::new(Orientation::Vertical, 0);
        surface.add_css_class("glint-surface");
        surface.set_overflow(gtk4::Overflow::Hidden);
        surface.set_width_request(640);

        // --- Search view hierarchy ---
        let search_container = GtkBox::new(Orientation::Vertical, 0);

        let search_header = GtkBox::new(Orientation::Horizontal, 0);
        search_header.add_css_class("glint-search-header");
        search_header.set_valign(Align::Center);

        let search_icon = Image::from_icon_name("system-search-symbolic");
        search_icon.set_pixel_size(16);
        search_icon.add_css_class("glint-search-icon");
        search_icon.set_valign(Align::Center);

        let search_entry = Entry::new();
        search_entry.add_css_class("glint-search-entry");
        search_entry.set_hexpand(true);
        search_entry.set_valign(Align::Center);
        search_entry.set_placeholder_text(Some("Search apps, actions, snippets, or files…"));

        let mode_pill = Label::new(Some("Snippets"));
        mode_pill.add_css_class("glint-mode-pill");
        mode_pill.set_valign(Align::Center);
        mode_pill.set_visible(false);

        search_header.append(&search_icon);
        search_header.append(&search_entry);
        search_header.append(&mode_pill);

        let section_header = Label::new(None);
        section_header.add_css_class("glint-section-header");
        section_header.set_halign(Align::Start);
        section_header.set_visible(false);

        let results_list = ListBox::new();
        results_list.add_css_class("glint-results-list");
        results_list.set_selection_mode(SelectionMode::Single);
        results_list.set_activate_on_single_click(false);
        results_list.set_can_focus(false);

        let results_scroll = ScrolledWindow::new();
        results_scroll.add_css_class("glint-results-scroll");
        results_scroll.set_policy(PolicyType::Never, PolicyType::Never);
        results_scroll.set_child(Some(&results_list));
        results_scroll.set_propagate_natural_height(true);
        results_scroll.set_visible(false);

        let empty_label = Label::new(Some("No matching results"));
        empty_label.add_css_class("glint-empty-label");
        empty_label.set_halign(Align::Center);
        empty_label.set_visible(false);

        search_container.append(&search_header);
        search_container.append(&section_header);
        search_container.append(&results_scroll);
        search_container.append(&empty_label);

        // --- Inline Snippet Editor ---
        let editor_container = GtkBox::new(Orientation::Vertical, 0);
        editor_container.add_css_class("glint-editor");
        editor_container.set_visible(false);

        let editor_header = GtkBox::new(Orientation::Horizontal, 8);
        editor_header.set_margin_bottom(14);
        let editor_icon = Image::from_icon_name("document-edit-symbolic");
        editor_icon.set_pixel_size(15);
        editor_icon.add_css_class("glint-editor-icon");
        let editor_title = Label::new(Some("New Snippet"));
        editor_title.add_css_class("glint-editor-title");
        editor_title.set_halign(Align::Start);
        editor_title.set_hexpand(true);
        let editor_subtitle = Label::new(Some("Saved in snippets.toml"));
        editor_subtitle.add_css_class("glint-editor-subtitle");
        editor_header.append(&editor_icon);
        editor_header.append(&editor_title);
        editor_header.append(&editor_subtitle);

        let fields_row = GtkBox::new(Orientation::Horizontal, 10);
        fields_row.set_margin_bottom(12);

        let name_col = GtkBox::new(Orientation::Vertical, 5);
        name_col.set_hexpand(true);
        let name_caption = Label::new(Some("Name"));
        name_caption.add_css_class("glint-caption");
        name_caption.set_halign(Align::Start);
        let name_box = GtkBox::new(Orientation::Horizontal, 0);
        name_box.add_css_class("glint-input-box");
        let editor_name_entry = Entry::new();
        editor_name_entry.add_css_class("glint-editor-entry");
        editor_name_entry.set_hexpand(true);
        editor_name_entry.set_placeholder_text(Some("Email sign-off"));
        name_box.append(&editor_name_entry);
        name_col.append(&name_caption);
        name_col.append(&name_box);

        let kw_col = GtkBox::new(Orientation::Vertical, 5);
        kw_col.set_hexpand(false);
        kw_col.set_width_request(190);
        let kw_caption = Label::new(Some("Keyword (optional)"));
        kw_caption.add_css_class("glint-caption");
        kw_caption.set_halign(Align::Start);
        let kw_box = GtkBox::new(Orientation::Horizontal, 0);
        kw_box.add_css_class("glint-input-box");
        let editor_keyword_entry = Entry::new();
        editor_keyword_entry.add_css_class("glint-editor-entry");
        editor_keyword_entry.add_css_class("glint-mono");
        editor_keyword_entry.set_hexpand(true);
        editor_keyword_entry.set_placeholder_text(Some("sig"));
        kw_box.append(&editor_keyword_entry);
        kw_col.append(&kw_caption);
        kw_col.append(&kw_box);

        fields_row.append(&name_col);
        fields_row.append(&kw_col);

        let content_caption = Label::new(Some("Content"));
        content_caption.add_css_class("glint-caption");
        content_caption.set_halign(Align::Start);
        content_caption.set_margin_bottom(5);

        let editor_content_view = TextView::new();
        editor_content_view.add_css_class("glint-content-view");
        editor_content_view.set_wrap_mode(WrapMode::WordChar);
        editor_content_view.set_top_margin(8);
        editor_content_view.set_bottom_margin(8);
        editor_content_view.set_left_margin(10);
        editor_content_view.set_right_margin(10);
        editor_content_view.set_accepts_tab(false);

        let content_scroll = ScrolledWindow::new();
        content_scroll.add_css_class("glint-content-box");
        content_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        content_scroll.set_min_content_height(124);
        content_scroll.set_max_content_height(124);
        content_scroll.set_child(Some(&editor_content_view));
        content_scroll.set_margin_bottom(7);

        let placeholder_help = Label::new(Some(
            "Placeholders: {{date}}, {{time}}, {{datetime}}, {{clipboard}}",
        ));
        placeholder_help.add_css_class("glint-placeholder-help");
        placeholder_help.set_halign(Align::Start);

        editor_container.append(&editor_header);
        editor_container.append(&fields_row);
        editor_container.append(&content_caption);
        editor_container.append(&content_scroll);
        editor_container.append(&placeholder_help);

        // --- Inline Confirmation Prompt ---
        let confirm_container = GtkBox::new(Orientation::Vertical, 14);
        confirm_container.add_css_class("glint-confirm");
        confirm_container.set_visible(false);

        let confirm_body = GtkBox::new(Orientation::Horizontal, 14);
        confirm_body.set_valign(Align::Start);

        let confirm_badge = CenterBox::new();
        confirm_badge.add_css_class("glint-confirm-badge");
        confirm_badge.set_size_request(36, 36);
        confirm_badge.set_hexpand(false);
        confirm_badge.set_vexpand(false);
        confirm_badge.set_halign(Align::Start);
        confirm_badge.set_valign(Align::Start);

        let confirm_icon = Image::from_icon_name("system-run-symbolic");
        confirm_icon.set_pixel_size(18);
        confirm_icon.set_halign(Align::Center);
        confirm_icon.set_valign(Align::Center);
        confirm_badge.set_center_widget(Some(&confirm_icon));

        let confirm_text_col = GtkBox::new(Orientation::Vertical, 4);
        confirm_text_col.set_hexpand(true);

        let confirm_title = Label::new(None);
        confirm_title.add_css_class("glint-confirm-title");
        confirm_title.set_halign(Align::Start);

        let confirm_message = Label::new(None);
        confirm_message.add_css_class("glint-confirm-message");
        confirm_message.set_halign(Align::Start);
        confirm_message.set_xalign(0.0);
        confirm_message.set_wrap(true);
        confirm_message.set_max_width_chars(64);

        confirm_text_col.append(&confirm_title);
        confirm_text_col.append(&confirm_message);
        confirm_body.append(&confirm_badge);
        confirm_body.append(&confirm_text_col);

        let confirm_buttons = GtkBox::new(Orientation::Horizontal, 8);
        confirm_buttons.set_halign(Align::End);
        let cancel_button = Button::with_label("Cancel");
        cancel_button.add_css_class("glint-btn-cancel");
        let confirm_button = Button::with_label("Confirm");
        confirm_button.add_css_class("glint-btn-confirm");
        confirm_buttons.append(&cancel_button);
        confirm_buttons.append(&confirm_button);

        confirm_container.append(&confirm_body);
        confirm_container.append(&confirm_buttons);

        // --- Shared Footer ---
        let footer = GtkBox::new(Orientation::Horizontal, 7);
        footer.add_css_class("glint-footer");

        let footer_mark = Label::new(Some("✦"));
        footer_mark.add_css_class("glint-footer-mark");
        footer_mark.set_valign(Align::Center);

        let status_label = Label::new(None);
        status_label.add_css_class("glint-status-label");
        status_label.set_halign(Align::Start);
        status_label.set_valign(Align::Fill);
        status_label.set_xalign(0.0);
        status_label.set_yalign(0.5);
        status_label.set_hexpand(true);
        status_label.set_ellipsize(pango::EllipsizeMode::End);

        let primary_hint = ActionHintWidgets::new();
        let secondary_hint = ActionHintWidgets::new();
        let tertiary_hint = ActionHintWidgets::new();

        let actions_box = GtkBox::new(Orientation::Horizontal, 12);
        actions_box.set_valign(Align::Center);
        actions_box.append(&primary_hint.container);
        actions_box.append(&secondary_hint.container);
        actions_box.append(&tertiary_hint.container);

        footer.append(&footer_mark);
        footer.append(&status_label);
        footer.append(&actions_box);

        surface.append(&search_container);
        surface.append(&editor_container);
        surface.append(&confirm_container);
        surface.append(&footer);

        window.set_child(Some(&surface));

        let panel = Self {
            inner: Rc::new(LauncherPanelInner {
                window,
                use_layer_shell,
                surface,
                search_container,
                search_header,
                search_entry,
                mode_pill,
                section_header,
                results_scroll,
                results_list,
                empty_label,
                editor_container,
                editor_title,
                editor_name_entry,
                editor_keyword_entry,
                editor_content_view,
                confirm_container,
                confirm_badge,
                confirm_icon,
                confirm_title,
                confirm_message,
                confirm_button,
                status_label,
                primary_hint,
                secondary_hint,
                tertiary_hint,
                state: RefCell::new(PanelState::default()),
                callbacks: RefCell::new(PanelCallbacks::default()),
                is_visible_flag: Cell::new(false),
            }),
        };

        panel.apply_theme(Theme::System);
        panel.wire_signals(&cancel_button);
        panel
    }

    pub fn set_callbacks(&self, callbacks: PanelCallbacks) {
        *self.inner.callbacks.borrow_mut() = callbacks;
    }

    pub fn set_catalog(&self, catalog: AppCatalog) {
        self.inner.state.borrow_mut().catalog = catalog;
    }

    pub fn is_visible(&self) -> bool {
        self.inner.is_visible_flag.get() && self.inner.window.is_visible()
    }

    pub fn current_query(&self) -> String {
        self.inner.search_entry.text().to_string()
    }

    pub fn session_token(&self) -> u64 {
        self.inner.state.borrow().session_token
    }

    pub fn apply_appearance(&self, appearance: &AppearanceConfig) {
        {
            let mut st = self.inner.state.borrow_mut();
            if st.last_appearance.as_ref() == Some(appearance) {
                return;
            }
            st.last_appearance = Some(appearance.clone());
            st.panel_width = appearance.width as i32;
            st.max_visible_rows = appearance.max_results;
        }

        self.inner
            .surface
            .set_width_request(appearance.width as i32);
        self.apply_theme(appearance.theme);
        self.update_panel_height();
    }

    fn apply_theme(&self, theme: Theme) {
        let dark = match theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => detect_system_prefers_dark(),
        };
        self.inner.window.remove_css_class("glint-dark");
        self.inner.window.remove_css_class("glint-light");
        self.inner
            .window
            .add_css_class(if dark { "glint-dark" } else { "glint-light" });
    }

    pub fn show(&self, initial_results: Vec<SearchResult>, monitor: Option<&MonitorInfo>) {
        {
            let mut st = self.inner.state.borrow_mut();
            st.session_token = st.session_token.wrapping_add(1);
            st.pending_hide_gen = st.pending_hide_gen.wrapping_add(1);
            st.has_active_transient_status = false;
            st.transient_status_gen = st.transient_status_gen.wrapping_add(1);
            st.is_searching_files = false;
            st.user_moved_selection = false;
            st.updating_query_programmatically = true;
            st.shown_at = Some(Instant::now());
        }

        self.inner
            .status_label
            .remove_css_class("glint-status-active");
        self.set_mode_search();
        self.inner.search_entry.set_text("");
        self.inner
            .state
            .borrow_mut()
            .updating_query_programmatically = false;
        self.inner.mode_pill.set_visible(false);

        let section = if initial_results.is_empty() {
            None
        } else {
            Some("Suggestions")
        };
        self.update_results(initial_results, section, false, false);

        self.configure_monitor_and_placement(monitor);
        if self.inner.use_layer_shell {
            self.inner.window.set_keyboard_mode(KeyboardMode::Exclusive);
        }
        self.inner.is_visible_flag.set(true);
        self.inner.window.set_visible(true);
        self.inner.window.present();
        self.inner.search_entry.grab_focus();
    }

    pub fn show_snippet_editor(
        &self,
        editing: Option<&SnippetPayload>,
        prefilled_name: Option<&str>,
        monitor: Option<&MonitorInfo>,
    ) {
        let was_visible = self.is_visible();
        {
            let mut st = self.inner.state.borrow_mut();
            st.session_token = st.session_token.wrapping_add(1);
            st.pending_hide_gen = st.pending_hide_gen.wrapping_add(1);
            st.has_active_transient_status = false;
            st.transient_status_gen = st.transient_status_gen.wrapping_add(1);
            st.shown_at = Some(Instant::now());
        }
        self.inner
            .status_label
            .remove_css_class("glint-status-active");

        if let Some(record) = editing {
            self.inner.editor_title.set_text("Edit Snippet");
            self.inner.editor_name_entry.set_text(&record.name);
            self.inner
                .editor_keyword_entry
                .set_text(record.keyword.as_deref().unwrap_or(""));
            self.inner
                .editor_content_view
                .buffer()
                .set_text(&record.content);
        } else {
            self.inner.editor_title.set_text("New Snippet");
            self.inner
                .editor_name_entry
                .set_text(prefilled_name.unwrap_or(""));
            self.inner.editor_keyword_entry.set_text("");
            self.inner.editor_content_view.buffer().set_text("");
        }

        self.set_mode_editor(editing.map(|e| e.id.clone()));
        self.refresh_footer_hints();
        self.update_panel_height();

        if !was_visible {
            self.configure_monitor_and_placement(monitor);
            if self.inner.use_layer_shell {
                self.inner.window.set_keyboard_mode(KeyboardMode::Exclusive);
            }
            self.inner.is_visible_flag.set(true);
            self.inner.window.set_visible(true);
            self.inner.window.present();
        }

        if editing.is_none() && prefilled_name.map(|s| s.is_empty()).unwrap_or(true) {
            self.inner.editor_name_entry.grab_focus();
        } else if editing.is_none() {
            self.inner.editor_keyword_entry.grab_focus();
        } else {
            self.inner.editor_content_view.grab_focus();
        }
    }

    pub fn exit_snippet_editor(&self, set_query: Option<&str>) {
        if !self.inner.state.borrow().is_editing_snippet {
            return;
        }
        {
            let mut st = self.inner.state.borrow_mut();
            st.session_token = st.session_token.wrapping_add(1);
            st.has_active_transient_status = false;
            st.transient_status_gen = st.transient_status_gen.wrapping_add(1);
        }
        self.inner
            .status_label
            .remove_css_class("glint-status-active");
        self.set_mode_search();

        if let Some(new_q) = set_query {
            self.inner
                .state
                .borrow_mut()
                .updating_query_programmatically = true;
            self.inner.search_entry.set_text(new_q);
            self.inner.search_entry.set_position(-1);
            self.inner
                .state
                .borrow_mut()
                .updating_query_programmatically = false;
            self.inner
                .mode_pill
                .set_visible(new_q.trim().starts_with(';'));
        }

        let query = self.current_query();
        self.emit_query_changed(query);
        self.update_panel_height();
        self.inner.search_entry.grab_focus();
    }

    pub fn show_action_confirmation(
        &self,
        result: SearchResult,
        confirmation: ActionConfirmation,
        monitor: Option<&MonitorInfo>,
    ) {
        let was_visible = self.is_visible();
        {
            let mut st = self.inner.state.borrow_mut();
            st.session_token = st.session_token.wrapping_add(1);
            st.pending_hide_gen = st.pending_hide_gen.wrapping_add(1);
            st.has_active_transient_status = false;
            st.transient_status_gen = st.transient_status_gen.wrapping_add(1);
            st.is_editing_snippet = false;
            st.editing_snippet_id = None;
            st.pending_confirmation_result = Some(result.clone());
            st.pending_confirmation = Some(confirmation.clone());
            st.confirmation_armed_at = Some(Instant::now() + CONFIRM_GUARD_DELAY);
            st.shown_at = Some(Instant::now());
        }
        self.inner
            .status_label
            .remove_css_class("glint-status-active");

        self.inner
            .confirm_icon
            .set_icon_name(Some(symbolic_icon_name(result.icon.as_deref())));
        self.inner.confirm_title.set_text(&confirmation.title);
        self.inner.confirm_message.set_text(&confirmation.message);
        self.inner
            .confirm_button
            .set_label(&confirmation.confirm_label);

        if confirmation.destructive {
            self.inner.confirm_badge.add_css_class("glint-destructive");
            self.inner.confirm_button.add_css_class("glint-destructive");
        } else {
            self.inner
                .confirm_badge
                .remove_css_class("glint-destructive");
            self.inner
                .confirm_button
                .remove_css_class("glint-destructive");
        }

        self.inner.search_container.set_visible(false);
        self.inner.editor_container.set_visible(false);
        self.inner.confirm_container.set_visible(true);

        self.refresh_footer_hints();
        self.update_panel_height();

        if !was_visible {
            self.configure_monitor_and_placement(monitor);
            if self.inner.use_layer_shell {
                self.inner.window.set_keyboard_mode(KeyboardMode::Exclusive);
            }
            self.inner.is_visible_flag.set(true);
            self.inner.window.set_visible(true);
            self.inner.window.present();
        }
        self.inner.confirm_button.grab_focus();
    }

    pub fn exit_confirmation_prompt(&self) {
        if self
            .inner
            .state
            .borrow()
            .pending_confirmation_result
            .is_none()
        {
            return;
        }
        {
            let mut st = self.inner.state.borrow_mut();
            st.session_token = st.session_token.wrapping_add(1);
            st.has_active_transient_status = false;
            st.transient_status_gen = st.transient_status_gen.wrapping_add(1);
        }
        self.inner
            .status_label
            .remove_css_class("glint-status-active");
        self.set_mode_search();
        self.refresh_footer_hints();
        self.update_panel_height();
        self.inner.search_entry.grab_focus();
    }

    pub fn confirm_pending_action(&self, from_keyboard: bool) -> bool {
        let result = {
            let st = self.inner.state.borrow();
            let Some(ref res) = st.pending_confirmation_result else {
                return false;
            };
            if from_keyboard
                && let Some(armed_at) = st.confirmation_armed_at
                && Instant::now() < armed_at
            {
                return false;
            }
            res.clone()
        };

        self.exit_confirmation_prompt();
        if let Some(ref cb) = self.inner.callbacks.borrow().on_confirm_action {
            cb(result);
        }
        true
    }

    pub fn hide(&self) {
        let was_visible = self.inner.is_visible_flag.replace(false);
        {
            let mut st = self.inner.state.borrow_mut();
            st.session_token = st.session_token.wrapping_add(1);
            st.pending_hide_gen = st.pending_hide_gen.wrapping_add(1);
        }
        self.set_mode_search();
        if self.inner.use_layer_shell {
            self.inner.window.set_keyboard_mode(KeyboardMode::None);
        }
        if self.inner.window.is_visible() {
            self.inner.window.set_visible(false);
        }
        if was_visible && let Some(ref cb) = self.inner.callbacks.borrow().on_dismissed {
            cb();
        }
    }

    pub fn hide_after(&self, delay: Duration) {
        let (expected_token, hide_gen) = {
            let mut st = self.inner.state.borrow_mut();
            st.pending_hide_gen = st.pending_hide_gen.wrapping_add(1);
            (st.session_token, st.pending_hide_gen)
        };
        let panel = self.clone();
        glib::timeout_add_local_once(delay, move || {
            let matches = {
                let st = panel.inner.state.borrow();
                st.session_token == expected_token && st.pending_hide_gen == hide_gen
            };
            if matches {
                panel.hide();
            }
        });
    }

    pub fn show_transient_status(&self, message: &str, duration: Option<Duration>) {
        let status_gen = {
            let mut st = self.inner.state.borrow_mut();
            st.has_active_transient_status = true;
            st.transient_status_gen = st.transient_status_gen.wrapping_add(1);
            st.transient_status_gen
        };
        self.inner.status_label.add_css_class("glint-status-active");
        self.inner.status_label.set_text(message);

        if let Some(dur) = duration {
            let panel = self.clone();
            glib::timeout_add_local_once(dur, move || {
                let still_active = {
                    let mut st = panel.inner.state.borrow_mut();
                    if st.transient_status_gen == status_gen {
                        st.has_active_transient_status = false;
                        true
                    } else {
                        false
                    }
                };
                if still_active {
                    panel
                        .inner
                        .status_label
                        .remove_css_class("glint-status-active");
                    panel.refresh_footer_hints();
                }
            });
        }
    }

    pub fn update_results(
        &self,
        new_results: Vec<SearchResult>,
        section_title: Option<&str>,
        searching_files: bool,
        preserve_selection: bool,
    ) {
        let previous_selected_id = self.selected_result().map(|r| r.id);

        let (effective_results, is_same, max_visible, user_moved, is_editing) = {
            let st = self.inner.state.borrow();
            let effective =
                if preserve_selection && st.user_moved_selection && !st.results.is_empty() {
                    let mut fresh_by_id: HashMap<&str, &SearchResult> =
                        HashMap::with_capacity(new_results.len());
                    for item in &new_results {
                        fresh_by_id.entry(item.id.as_str()).or_insert(item);
                    }
                    let mut merged: Vec<SearchResult> = st
                        .results
                        .iter()
                        .map(|old| {
                            fresh_by_id
                                .get(old.id.as_str())
                                .map(|&fresh| fresh.clone())
                                .unwrap_or_else(|| old.clone())
                        })
                        .collect();
                    let existing_ids: HashSet<String> =
                        merged.iter().map(|r| r.id.clone()).collect();
                    for item in &new_results {
                        if !existing_ids.contains(&item.id) {
                            if merged.len() >= st.max_visible_rows {
                                break;
                            }
                            merged.push(item.clone());
                        }
                    }
                    merged
                } else {
                    new_results
                };

            let same = effective == st.results
                && st.section_title.as_deref() == section_title
                && st.is_searching_files == searching_files;
            (
                effective,
                same,
                st.max_visible_rows,
                st.user_moved_selection,
                st.is_editing_snippet,
            )
        };

        let trimmed_query = self.current_query().trim().to_string();
        if effective_results.is_empty() {
            if searching_files {
                self.inner.empty_label.set_text("Searching files…");
            } else if trimmed_query.starts_with(';') {
                let text = if trimmed_query == ";" {
                    "No snippets yet — press Ctrl+N to create one"
                } else {
                    "No matching snippets — press Ctrl+N to create one"
                };
                self.inner.empty_label.set_text(text);
            } else {
                self.inner.empty_label.set_text("No matching results");
            }
            self.inner
                .empty_label
                .set_visible(!trimmed_query.is_empty());
        } else {
            self.inner.empty_label.set_visible(false);
        }

        if is_same {
            if !preserve_selection && !effective_results.is_empty() {
                self.select_row_index(0);
            }
            if !is_editing {
                self.refresh_footer_hints();
                self.update_panel_height();
            }
            return;
        }

        {
            let mut st = self.inner.state.borrow_mut();
            st.results = effective_results.clone();
            st.section_title = section_title.map(str::to_string);
            st.is_searching_files = searching_files;
        }

        // Rebuild rows cleanly.
        self.inner
            .state
            .borrow_mut()
            .updating_selection_programmatically = true;
        while let Some(child) = self.inner.results_list.first_child() {
            self.inner.results_list.remove(&child);
        }

        let catalog = self.inner.state.borrow().catalog.clone();
        for item in &effective_results {
            let row = build_result_row(item, &catalog);
            self.inner.results_list.append(&row);
        }

        if !effective_results.is_empty() {
            let target_idx = if preserve_selection
                && user_moved
                && let Some(prev_id) = previous_selected_id
                && let Some(pos) = effective_results.iter().position(|r| r.id == prev_id)
            {
                pos
            } else {
                0
            };
            if let Some(row) = self.inner.results_list.row_at_index(target_idx as i32) {
                self.inner.results_list.select_row(Some(&row));
            }
        } else {
            self.inner.results_list.unselect_all();
        }
        self.inner
            .state
            .borrow_mut()
            .updating_selection_programmatically = false;

        if let Some(title) = section_title
            && !effective_results.is_empty()
        {
            self.inner.section_header.set_text(title);
            self.inner.section_header.set_visible(true);
        } else {
            self.inner.section_header.set_text("");
            self.inner.section_header.set_visible(false);
        }

        let has_body = !effective_results.is_empty() || !trimmed_query.is_empty();
        if has_body {
            self.inner.search_header.add_css_class("glint-has-body");
        } else {
            self.inner.search_header.remove_css_class("glint-has-body");
        }

        let visible_rows = effective_results.len().min(max_visible);
        if visible_rows > 0 {
            if effective_results.len() > max_visible {
                let list_height = (max_visible as i32) * ROW_HEIGHT + 10;
                self.inner
                    .results_scroll
                    .set_policy(PolicyType::Never, PolicyType::Automatic);
                self.inner
                    .results_scroll
                    .set_min_content_height(list_height);
                self.inner
                    .results_scroll
                    .set_max_content_height(list_height);
            } else {
                self.inner
                    .results_scroll
                    .set_policy(PolicyType::Never, PolicyType::Never);
                self.inner.results_scroll.set_min_content_height(-1);
                self.inner.results_scroll.set_max_content_height(-1);
            }
            self.inner.results_scroll.set_visible(true);
        } else {
            self.inner
                .results_scroll
                .set_policy(PolicyType::Never, PolicyType::Never);
            self.inner.results_scroll.set_min_content_height(0);
            self.inner.results_scroll.set_max_content_height(0);
            self.inner.results_scroll.set_visible(false);
        }

        if !is_editing {
            self.refresh_footer_hints();
            self.update_panel_height();
        }
    }

    fn set_mode_search(&self) {
        {
            let mut st = self.inner.state.borrow_mut();
            st.is_editing_snippet = false;
            st.editing_snippet_id = None;
            st.pending_confirmation_result = None;
            st.pending_confirmation = None;
            st.confirmation_armed_at = None;
        }
        self.inner.confirm_container.set_visible(false);
        self.inner.editor_container.set_visible(false);
        self.inner.search_container.set_visible(true);
    }

    fn set_mode_editor(&self, editing_id: Option<String>) {
        {
            let mut st = self.inner.state.borrow_mut();
            st.pending_confirmation_result = None;
            st.pending_confirmation = None;
            st.confirmation_armed_at = None;
            st.is_editing_snippet = true;
            st.editing_snippet_id = editing_id;
        }
        self.inner.confirm_container.set_visible(false);
        self.inner.search_container.set_visible(false);
        self.inner.editor_container.set_visible(true);
    }

    fn configure_monitor_and_placement(&self, focused: Option<&MonitorInfo>) {
        let mut monitor_width = 1920;
        let mut monitor_height = 1080;

        if let Some(display) = gdk::Display::default() {
            let monitors = display.monitors();
            let mut matched_gdk_monitor: Option<gdk::Monitor> = None;

            if let Some(target) = focused {
                for i in 0..monitors.n_items() {
                    if let Some(obj) = monitors.item(i)
                        && let Ok(mon) = obj.downcast::<gdk::Monitor>()
                        && mon.connector().as_deref() == Some(target.name.as_str())
                    {
                        matched_gdk_monitor = Some(mon);
                        break;
                    }
                }
            }

            if matched_gdk_monitor.is_none()
                && let Some(obj) = monitors.item(0)
                && let Ok(mon) = obj.downcast::<gdk::Monitor>()
            {
                matched_gdk_monitor = Some(mon);
            }

            if let Some(mon) = matched_gdk_monitor {
                let geo = mon.geometry();
                monitor_width = geo.width().max(480);
                monitor_height = geo.height().max(480);
                if self.inner.use_layer_shell {
                    self.inner.window.set_monitor(Some(&mon));
                }
            } else if let Some(target) = focused {
                let scale = target.scale.max(1.0);
                monitor_width = ((target.width as f64) / scale).round() as i32;
                monitor_height = ((target.height as f64) / scale).round() as i32;
            }
        }

        let panel_width = self.inner.state.borrow().panel_width;
        let clamped_width = panel_width.min((monitor_width - 32).max(360));
        self.inner.surface.set_width_request(clamped_width);

        if self.inner.use_layer_shell {
            let top_margin = ((monitor_height as f64) * 0.19).round() as i32;
            self.inner
                .window
                .set_margin(Edge::Top, top_margin.clamp(48, 360));
        }

        self.update_panel_height();
    }

    fn update_panel_height(&self) {
        let width = self.inner.surface.width_request();
        self.inner.window.set_default_size(width, 1);
    }

    fn selected_result(&self) -> Option<SearchResult> {
        let row = self.inner.results_list.selected_row()?;
        let idx = row.index();
        if idx < 0 {
            return None;
        }
        self.inner.state.borrow().results.get(idx as usize).cloned()
    }

    fn select_row_index(&self, index: usize) {
        self.inner
            .state
            .borrow_mut()
            .updating_selection_programmatically = true;
        if let Some(row) = self.inner.results_list.row_at_index(index as i32) {
            self.inner.results_list.select_row(Some(&row));
            scroll_row_into_view(&self.inner.results_scroll, index);
        }
        self.inner
            .state
            .borrow_mut()
            .updating_selection_programmatically = false;
    }

    fn move_selection(&self, delta: i32) {
        let count = self.inner.state.borrow().results.len();
        if count == 0 {
            return;
        }
        let current = self
            .inner
            .results_list
            .selected_row()
            .map(|r| r.index())
            .unwrap_or(0);
        let next = (current + delta).clamp(0, (count as i32) - 1);
        if next == current {
            return;
        }
        self.inner.state.borrow_mut().user_moved_selection = true;
        self.select_row_index(next as usize);
        if let Some(ref cb) = self.inner.callbacks.borrow().on_selection_changed {
            cb();
        }
        self.refresh_footer_hints();
    }

    fn submit_snippet_editor(&self) {
        let name = self.inner.editor_name_entry.text().trim().to_string();
        let kw_raw = self.inner.editor_keyword_entry.text().trim().to_string();
        let keyword = if kw_raw.is_empty() {
            None
        } else {
            Some(kw_raw)
        };
        let buf = self.inner.editor_content_view.buffer();
        let content = buf
            .text(&buf.start_iter(), &buf.end_iter(), true)
            .to_string();

        if name.is_empty() {
            self.show_transient_status(
                "Enter a snippet name before saving",
                Some(Duration::from_millis(2500)),
            );
            self.inner.editor_name_entry.grab_focus();
            return;
        }
        if content.is_empty() {
            self.show_transient_status(
                "Enter snippet content before saving",
                Some(Duration::from_millis(2500)),
            );
            self.inner.editor_content_view.grab_focus();
            return;
        }

        let editing_id = self.inner.state.borrow().editing_snippet_id.clone();
        if let Some(ref cb) = self.inner.callbacks.borrow().on_save_snippet {
            cb(editing_id, name, keyword, content);
        }
    }

    fn refresh_footer_hints(&self) {
        let (has_transient, is_editing, editing_id, pending_confirm, is_searching) = {
            let st = self.inner.state.borrow();
            (
                st.has_active_transient_status,
                st.is_editing_snippet,
                st.editing_snippet_id.clone(),
                st.pending_confirmation.clone(),
                st.is_searching_files,
            )
        };

        let set_status_if_idle = |text: &str| {
            if !has_transient {
                self.inner
                    .status_label
                    .remove_css_class("glint-status-active");
                self.inner.status_label.set_text(text);
            }
        };

        if let Some(confirmation) = pending_confirm {
            set_status_if_idle("Confirmation required");
            self.inner.primary_hint.set_visible(true);
            self.inner
                .primary_hint
                .configure(&confirmation.confirm_label, &["↵"]);
            self.inner.secondary_hint.set_visible(true);
            self.inner.secondary_hint.configure("Cancel", &["esc"]);
            self.inner.tertiary_hint.set_visible(false);
            return;
        }

        if is_editing {
            set_status_if_idle(if editing_id.is_none() {
                "New snippet"
            } else {
                "Ctrl+Del Delete"
            });
            self.inner.primary_hint.set_visible(true);
            self.inner.primary_hint.configure("Save", &["Ctrl", "↵"]);
            self.inner.secondary_hint.set_visible(true);
            self.inner.secondary_hint.configure("Cancel", &["esc"]);
            if editing_id.is_some() {
                self.inner.tertiary_hint.set_visible(true);
                self.inner
                    .tertiary_hint
                    .configure("Delete", &["Ctrl", "Del"]);
            } else {
                self.inner.tertiary_hint.set_visible(false);
            }
            return;
        }

        let Some(item) = self.selected_result() else {
            set_status_if_idle(if is_searching {
                "Searching files…"
            } else {
                "; Snippets"
            });
            self.inner.primary_hint.set_visible(true);
            self.inner
                .primary_hint
                .configure("New Snippet", &["Ctrl", "N"]);
            self.inner.secondary_hint.set_visible(true);
            self.inner.secondary_hint.configure("Close", &["esc"]);
            self.inner.tertiary_hint.set_visible(false);
            return;
        };

        match item.kind {
            ItemKind::App => {
                set_status_if_idle("; Snippets  ·  Ctrl+N New");
                self.inner.primary_hint.set_visible(true);
                self.inner.primary_hint.configure(
                    if item.is_running {
                        "Switch to App"
                    } else {
                        "Open App"
                    },
                    &["↵"],
                );
                self.inner.secondary_hint.set_visible(true);
                self.inner
                    .secondary_hint
                    .configure("Reveal", &["Ctrl", "↵"]);
                self.inner.tertiary_hint.set_visible(false);
            }
            ItemKind::Snippet => {
                set_status_if_idle("Ctrl+N New  ·  Ctrl+Del Delete");
                self.inner.primary_hint.set_visible(true);
                self.inner.primary_hint.configure("Paste", &["↵"]);
                self.inner.secondary_hint.set_visible(true);
                self.inner.secondary_hint.configure("Copy", &["Ctrl", "↵"]);
                self.inner.tertiary_hint.set_visible(true);
                self.inner.tertiary_hint.configure("Edit", &["Ctrl", "E"]);
            }
            ItemKind::File => {
                set_status_if_idle("; Snippets  ·  Ctrl+N New");
                self.inner.primary_hint.set_visible(true);
                self.inner.primary_hint.configure(
                    if item.is_directory {
                        "Open Folder"
                    } else {
                        "Open File"
                    },
                    &["↵"],
                );
                self.inner.secondary_hint.set_visible(true);
                self.inner
                    .secondary_hint
                    .configure("Reveal", &["Ctrl", "↵"]);
                self.inner.tertiary_hint.set_visible(false);
            }
            ItemKind::SystemAction => {
                set_status_if_idle("; Snippets  ·  Ctrl+N New");
                self.inner.primary_hint.set_visible(true);
                self.inner.primary_hint.configure(
                    if item.confirmation.is_some() {
                        "Continue"
                    } else {
                        "Run Action"
                    },
                    &["↵"],
                );
                self.inner.secondary_hint.set_visible(false);
                self.inner.tertiary_hint.set_visible(false);
            }
        }
    }

    fn emit_query_changed(&self, query: String) {
        if let Some(ref cb) = self.inner.callbacks.borrow().on_query_changed {
            cb(query);
        }
    }

    fn wire_signals(&self, cancel_button: &Button) {
        // Search text changed
        {
            let panel = self.clone();
            self.inner.search_entry.connect_changed(move |entry| {
                if panel.inner.state.borrow().updating_query_programmatically {
                    return;
                }
                {
                    let mut st = panel.inner.state.borrow_mut();
                    st.session_token = st.session_token.wrapping_add(1);
                    st.user_moved_selection = false;
                    st.has_active_transient_status = false;
                    st.transient_status_gen = st.transient_status_gen.wrapping_add(1);
                }
                panel
                    .inner
                    .status_label
                    .remove_css_class("glint-status-active");
                let query = entry.text().to_string();
                panel
                    .inner
                    .mode_pill
                    .set_visible(query.trim().starts_with(';'));
                panel.emit_query_changed(query);
            });
        }

        // Row selection changed (mouse click)
        {
            let panel = self.clone();
            self.inner
                .results_list
                .connect_selected_rows_changed(move |_| {
                    if panel
                        .inner
                        .state
                        .borrow()
                        .updating_selection_programmatically
                    {
                        return;
                    }
                    panel.inner.state.borrow_mut().user_moved_selection = true;
                    if let Some(ref cb) = panel.inner.callbacks.borrow().on_selection_changed {
                        cb();
                    }
                    panel.refresh_footer_hints();
                });
        }

        // Double click row -> primary action
        {
            let panel = self.clone();
            let click = GestureClick::new();
            click.connect_released(move |_, n_press, _, _| {
                if n_press == 2
                    && let Some(item) = panel.selected_result()
                    && let Some(ref cb) = panel.inner.callbacks.borrow().on_primary_action
                {
                    cb(item);
                }
            });
            self.inner.results_list.add_controller(click);
        }

        // Confirmation buttons
        {
            let panel = self.clone();
            cancel_button.connect_clicked(move |_| {
                panel.exit_confirmation_prompt();
            });
        }
        {
            let panel = self.clone();
            self.inner.confirm_button.connect_clicked(move |_| {
                panel.confirm_pending_action(false);
            });
        }

        // Focus loss -> dismiss panel (with brief grace window after show)
        {
            let panel = self.clone();
            self.inner.window.connect_is_active_notify(move |win| {
                if !win.is_active() && panel.is_visible() {
                    let within_grace = panel
                        .inner
                        .state
                        .borrow()
                        .shown_at
                        .is_some_and(|t| t.elapsed() < SHOW_FOCUS_GRACE);
                    if !within_grace {
                        panel.hide();
                    }
                }
            });
        }

        // Capture-phase keyboard controller on window
        {
            let panel = self.clone();
            let key_controller = EventControllerKey::new();
            key_controller.set_propagation_phase(PropagationPhase::Capture);
            key_controller.connect_key_pressed(move |_, key, _keycode, modifiers| {
                panel.handle_key_pressed(key, modifiers)
            });
            self.inner.window.add_controller(key_controller);
        }
    }

    fn handle_key_pressed(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
        let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let alt = modifiers.contains(gdk::ModifierType::ALT_MASK);
        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        let super_mod = modifiers.contains(gdk::ModifierType::SUPER_MASK);
        let no_mods = !ctrl && !alt && !shift && !super_mod;
        let ctrl_only = ctrl && !alt && !shift && !super_mod;
        let ctrl_shift = ctrl && shift && !alt && !super_mod;

        // Escape cancels current sub-view or closes panel.
        if key == gdk::Key::Escape && no_mods {
            let (confirming, editing) = {
                let st = self.inner.state.borrow();
                (
                    st.pending_confirmation_result.is_some(),
                    st.is_editing_snippet,
                )
            };
            if confirming {
                self.exit_confirmation_prompt();
            } else if editing {
                self.exit_snippet_editor(None);
            } else {
                self.hide();
            }
            return glib::Propagation::Stop;
        }

        let (confirming, editing, editing_id) = {
            let st = self.inner.state.borrow();
            (
                st.pending_confirmation_result.is_some(),
                st.is_editing_snippet,
                st.editing_snippet_id.clone(),
            )
        };

        // --- Confirmation prompt mode ---
        if confirming {
            if no_mods && matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
                self.confirm_pending_action(true);
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }

        // --- Inline snippet editor mode ---
        if editing {
            if ctrl_only && matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
                self.submit_snippet_editor();
                return glib::Propagation::Stop;
            }
            if (ctrl_only && key == gdk::Key::Delete) || (ctrl_shift && key == gdk::Key::BackSpace)
            {
                if let Some(id) = editing_id
                    && let Some(ref cb) = self.inner.callbacks.borrow().on_delete_editing_snippet
                {
                    cb(id);
                }
                return glib::Propagation::Stop;
            }
            if no_mods && matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
                if self.inner.editor_name_entry.has_focus() {
                    self.inner.editor_keyword_entry.grab_focus();
                    return glib::Propagation::Stop;
                }
                if self.inner.editor_keyword_entry.has_focus() {
                    self.inner.editor_content_view.grab_focus();
                    return glib::Propagation::Stop;
                }
            }
            return glib::Propagation::Proceed;
        }

        // --- Search mode ---
        if (no_mods && key == gdk::Key::Up)
            || (ctrl_only && matches!(key, gdk::Key::k | gdk::Key::K | gdk::Key::p | gdk::Key::P))
        {
            self.move_selection(-1);
            return glib::Propagation::Stop;
        }

        if (no_mods && key == gdk::Key::Down)
            || (ctrl_only && matches!(key, gdk::Key::j | gdk::Key::J))
        {
            self.move_selection(1);
            return glib::Propagation::Stop;
        }

        if no_mods && matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
            if let Some(item) = self.selected_result()
                && let Some(ref cb) = self.inner.callbacks.borrow().on_primary_action
            {
                cb(item);
            }
            return glib::Propagation::Stop;
        }

        if ctrl_only && matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
            if let Some(item) = self.selected_result()
                && let Some(ref cb) = self.inner.callbacks.borrow().on_secondary_action
            {
                cb(item);
            }
            return glib::Propagation::Stop;
        }

        if ctrl_only && matches!(key, gdk::Key::n | gdk::Key::N) {
            if let Some(ref cb) = self.inner.callbacks.borrow().on_create_snippet_requested {
                cb();
            }
            return glib::Propagation::Stop;
        }

        if ctrl_only && matches!(key, gdk::Key::e | gdk::Key::E) {
            if let Some(item) = self.selected_result()
                && item.kind == ItemKind::Snippet
                && let Some(ref cb) = self.inner.callbacks.borrow().on_edit_snippet_requested
            {
                cb(item);
            }
            return glib::Propagation::Stop;
        }

        if ctrl_only && matches!(key, gdk::Key::r | gdk::Key::R) {
            if let Some(ref cb) = self.inner.callbacks.borrow().on_reload_requested {
                cb();
            }
            return glib::Propagation::Stop;
        }

        if (ctrl_only && key == gdk::Key::Delete) || (ctrl_shift && key == gdk::Key::BackSpace) {
            if let Some(item) = self.selected_result()
                && item.kind == ItemKind::Snippet
                && let Some(ref cb) = self.inner.callbacks.borrow().on_delete_snippet_requested
            {
                cb(item);
            }
            return glib::Propagation::Stop;
        }

        glib::Propagation::Proceed
    }
}

fn build_result_row(item: &SearchResult, catalog: &AppCatalog) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.set_can_focus(false);

    let hbox = GtkBox::new(Orientation::Horizontal, 0);
    hbox.set_hexpand(true);
    hbox.set_vexpand(true);
    hbox.set_valign(Align::Fill);

    let icon_box = CenterBox::new();
    icon_box.add_css_class("glint-icon-box");
    icon_box.set_size_request(22, 22);
    icon_box.set_hexpand(false);
    icon_box.set_vexpand(false);
    icon_box.set_halign(Align::Start);
    icon_box.set_valign(Align::Center);
    icon_box.set_margin_end(11);

    let is_tinted = matches!(item.kind, ItemKind::Snippet | ItemKind::SystemAction);
    if is_tinted {
        icon_box.add_css_class("glint-icon-tinted");
    }
    let icon_widget = resolve_row_icon(item, catalog, if is_tinted { 13 } else { 20 });
    icon_box.set_center_widget(Some(&icon_widget));

    let text_box = GtkBox::new(Orientation::Horizontal, 8);
    text_box.set_hexpand(true);
    text_box.set_vexpand(true);
    text_box.set_halign(Align::Fill);
    text_box.set_valign(Align::Fill);

    let has_subtitle = item.kind != ItemKind::App && !item.subtitle.is_empty();

    let title_label = Label::new(None);
    title_label.add_css_class("glint-row-title");
    title_label.set_halign(Align::Start);
    title_label.set_valign(Align::Fill);
    title_label.set_xalign(0.0);
    title_label.set_yalign(0.5);
    title_label.set_hexpand(!has_subtitle);
    title_label.set_ellipsize(pango::EllipsizeMode::End);
    title_label.set_markup(&highlighted_title_markup(&item.title, &item.match_indices));
    text_box.append(&title_label);

    if has_subtitle {
        let subtitle_label = Label::new(Some(&item.subtitle));
        subtitle_label.add_css_class("glint-row-subtitle");
        subtitle_label.set_halign(Align::Start);
        subtitle_label.set_valign(Align::Fill);
        subtitle_label.set_xalign(0.0);
        subtitle_label.set_yalign(0.5);
        subtitle_label.set_hexpand(true);
        subtitle_label.set_ellipsize(pango::EllipsizeMode::Middle);
        text_box.append(&subtitle_label);
    }

    let trailing_box = GtkBox::new(Orientation::Horizontal, 7);
    trailing_box.set_hexpand(false);
    trailing_box.set_halign(Align::End);
    trailing_box.set_valign(Align::Center);
    trailing_box.set_margin_start(12);

    if item.kind == ItemKind::App && item.is_running {
        let dot = GtkBox::new(Orientation::Horizontal, 0);
        dot.add_css_class("glint-running-dot");
        dot.set_size_request(5, 5);
        dot.set_hexpand(false);
        dot.set_vexpand(false);
        dot.set_valign(Align::Center);
        trailing_box.append(&dot);
    }

    if item.kind == ItemKind::Snippet
        && let Some(ref kw) = item.keyword
        && !kw.is_empty()
    {
        let kw_label = Label::new(Some(kw));
        kw_label.add_css_class("glint-keyword-pill");
        kw_label.set_valign(Align::Center);
        trailing_box.append(&kw_label);
    }

    let badge_text = match item.kind {
        ItemKind::App if item.is_running => "Running",
        ItemKind::App => "Application",
        ItemKind::Snippet => "Snippet",
        ItemKind::File if item.is_directory => "Folder",
        ItemKind::File => "File",
        ItemKind::SystemAction => "System",
    };
    let badge_label = Label::new(Some(badge_text));
    badge_label.add_css_class("glint-row-badge");
    badge_label.set_valign(Align::Center);
    trailing_box.append(&badge_label);

    hbox.append(&icon_box);
    hbox.append(&text_box);
    hbox.append(&trailing_box);

    row.set_child(Some(&hbox));
    row
}

fn resolve_row_icon(item: &SearchResult, catalog: &AppCatalog, size: i32) -> Widget {
    match item.kind {
        ItemKind::App => {
            if let Some(app) = catalog
                .get_by_id(&item.id)
                .or_else(|| item.path.as_deref().and_then(|p| catalog.get_by_path(p)))
                && let Some(ref icon_spec) = app.icon
            {
                let path = Path::new(icon_spec);
                if path.is_absolute() && path.is_file() {
                    let pic = Picture::for_filename(path);
                    pic.set_content_fit(ContentFit::Contain);
                    pic.set_can_shrink(true);
                    pic.set_size_request(size, size);
                    pic.set_hexpand(false);
                    pic.set_vexpand(false);
                    pic.set_halign(Align::Center);
                    pic.set_valign(Align::Center);
                    return pic.upcast();
                }
                return sized_icon_image(Image::from_icon_name(icon_spec), size);
            }
            sized_icon_image(Image::from_icon_name("application-x-executable"), size)
        }
        ItemKind::Snippet => {
            sized_icon_image(Image::from_icon_name("document-edit-symbolic"), size)
        }
        ItemKind::SystemAction => sized_icon_image(
            Image::from_icon_name(symbolic_icon_name(item.icon.as_deref())),
            size,
        ),
        ItemKind::File => {
            if item.is_directory {
                sized_icon_image(Image::from_icon_name("folder"), size)
            } else if let Some(ref path) = item.path {
                let (content_type, _uncertain) = gio::content_type_guess(Some(path), None);
                let gicon = gio::content_type_get_icon(&content_type);
                sized_icon_image(Image::from_gicon(&gicon), size)
            } else {
                sized_icon_image(Image::from_icon_name("text-x-generic"), size)
            }
        }
    }
}

fn sized_icon_image(img: Image, size: i32) -> Widget {
    img.set_pixel_size(size);
    img.set_size_request(size, size);
    img.set_hexpand(false);
    img.set_vexpand(false);
    img.set_halign(Align::Center);
    img.set_valign(Align::Center);
    img.upcast()
}

fn scroll_row_into_view(scroll: &ScrolledWindow, index: usize) {
    let vadj = scroll.vadjustment();
    let row_top = (index as f64) * (ROW_HEIGHT as f64);
    let row_bottom = row_top + (ROW_HEIGHT as f64);
    let view_top = vadj.value();
    let view_bottom = view_top + vadj.page_size();

    if row_top < view_top {
        vadj.set_value(row_top);
    } else if row_bottom > view_bottom {
        vadj.set_value((row_bottom - vadj.page_size()).max(0.0));
    }
}

/// Highlights matched Unicode scalar indices returned by `glint-core` using Pango markup.
pub fn highlighted_title_markup(title: &str, match_indices: &[usize]) -> String {
    if match_indices.is_empty() {
        return glib::markup_escape_text(title).to_string();
    }

    let matched: HashSet<usize> = match_indices.iter().copied().collect();
    let mut out = String::with_capacity(title.len() + 64);
    let mut run = String::new();
    let mut run_is_match: Option<bool> = None;

    let flush = |out: &mut String, buf: &mut String, is_match: bool| {
        if buf.is_empty() {
            return;
        }
        let escaped = glib::markup_escape_text(buf);
        if is_match {
            out.push_str("<span weight=\"semibold\">");
            out.push_str(&escaped);
            out.push_str("</span>");
        } else {
            out.push_str("<span alpha=\"72%\">");
            out.push_str(&escaped);
            out.push_str("</span>");
        }
        buf.clear();
    };

    for (idx, ch) in title.chars().enumerate() {
        let is_match = matched.contains(&idx);
        if let Some(prev) = run_is_match
            && prev != is_match
        {
            flush(&mut out, &mut run, prev);
        }
        run_is_match = Some(is_match);
        run.push(ch);
    }
    if let Some(prev) = run_is_match {
        flush(&mut out, &mut run, prev);
    }
    out
}

fn install_css() {
    let provider = CssProvider::new();
    provider.load_from_string(CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
    }
}

fn detect_system_prefers_dark() -> bool {
    if let Some(settings) = gtk4::Settings::default() {
        if settings.is_gtk_application_prefer_dark_theme() {
            return true;
        }
        if let Some(theme_name) = settings.gtk_theme_name()
            && theme_name.to_ascii_lowercase().contains("dark")
        {
            return true;
        }
    }

    if let Ok(output) = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
        if stdout.contains("prefer-dark") {
            return true;
        }
        if stdout.contains("prefer-light") {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_scalar_indices_with_escaped_pango_markup() {
        let markup = highlighted_title_markup("A & B", &[0, 4]);
        assert_eq!(
            markup,
            "<span weight=\"semibold\">A</span><span alpha=\"72%\"> &amp; </span><span weight=\"semibold\">B</span>"
        );
    }
}
