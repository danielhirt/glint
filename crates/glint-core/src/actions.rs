use crate::fuzzy::FoldedText;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionConfirmation {
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    #[serde(default)]
    pub destructive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemAction {
    /// Stable cross-platform identifier (e.g. `"system:empty_trash"`).
    pub id: String,
    /// Action key dispatched by platform-specific executors (e.g. `"empty_trash"`).
    pub action_key: String,
    /// Display title shown in the launcher.
    pub title: String,
    /// Short description shown inline as the row subtitle.
    pub subtitle: String,
    /// Platform-agnostic semantic icon name (e.g. `"trash"`, `"sleep"`, `"close_all"`).
    pub icon: String,
    /// Additional searchable aliases and keywords.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Optional secondary confirmation prompt displayed before execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<ActionConfirmation>,
}

/// Pre-indexed system action metadata used during search to avoid per-keystroke
/// Unicode folding, lowercasing, and word tokenization.
#[derive(Debug, Clone)]
pub(crate) struct IndexedActionKeyword {
    pub folded: FoldedText,
    pub lower: String,
    pub words: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct IndexedAction {
    pub action: SystemAction,
    pub folded_title: FoldedText,
    pub lowercase_title: String,
    pub title_words: Vec<String>,
    pub keywords: Vec<IndexedActionKeyword>,
}

impl IndexedAction {
    pub fn from_action(action: SystemAction) -> Self {
        let lowercase_title = action.title.to_lowercase();
        let title_words = split_lowercase_words(&lowercase_title);
        let folded_title = FoldedText::new_target(&action.title);
        let keywords = action
            .keywords
            .iter()
            .map(|kw| {
                let lower = kw.to_lowercase();
                let words = split_lowercase_words(&lower);
                IndexedActionKeyword {
                    folded: FoldedText::new_target(kw),
                    lower,
                    words,
                }
            })
            .collect();
        Self {
            action,
            folded_title,
            lowercase_title,
            title_words,
            keywords,
        }
    }
}

fn split_lowercase_words(lower: &str) -> Vec<String> {
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

impl SystemAction {
    pub fn requires_confirmation(&self) -> bool {
        self.confirmation.is_some()
    }
}

/// Extensible registry of platform-agnostic system actions.
#[derive(Debug, Clone, Default)]
pub struct ActionRegistry {
    actions: Vec<SystemAction>,
}

impl ActionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a registry populated with Glint's built-in system actions.
    pub fn builtin() -> Self {
        let mut registry = Self::new();
        for action in builtin_actions() {
            registry.register(action);
        }
        registry
    }

    /// Registers an action, removing any prior entries matching its `id` or `action_key`.
    pub fn register(&mut self, action: SystemAction) {
        let first_pos = self
            .actions
            .iter()
            .position(|a| a.id == action.id || a.action_key == action.action_key);

        self.actions
            .retain(|a| a.id != action.id && a.action_key != action.action_key);

        match first_pos {
            Some(pos) if pos <= self.actions.len() => self.actions.insert(pos, action),
            _ => self.actions.push(action),
        }
    }

    pub fn actions(&self) -> &[SystemAction] {
        &self.actions
    }

    pub fn action_keys(&self) -> Vec<String> {
        self.actions.iter().map(|a| a.action_key.clone()).collect()
    }

    pub fn get_by_id(&self, id: &str) -> Option<&SystemAction> {
        self.actions.iter().find(|a| a.id == id)
    }

    pub fn get_by_key(&self, key: &str) -> Option<&SystemAction> {
        self.actions.iter().find(|a| a.action_key == key)
    }
}

fn builtin_actions() -> Vec<SystemAction> {
    vec![
        SystemAction {
            id: "system:empty_trash".to_string(),
            action_key: "empty_trash".to_string(),
            title: "Empty Trash".to_string(),
            subtitle: "Permanently delete items in the system trash".to_string(),
            icon: "trash".to_string(),
            keywords: vec!["trash".into(), "empty".into()],
            confirmation: None,
        },
        SystemAction {
            id: "system:sleep".to_string(),
            action_key: "sleep".to_string(),
            title: "Sleep".to_string(),
            subtitle: "Put this computer to sleep".to_string(),
            icon: "sleep".to_string(),
            keywords: vec!["suspend".into(), "standby".into()],
            confirmation: None,
        },
        SystemAction {
            id: "system:close_all_apps".to_string(),
            action_key: "close_all_apps".to_string(),
            title: "Close All Applications".to_string(),
            subtitle: "Quit all running applications".to_string(),
            icon: "close_all".to_string(),
            keywords: vec![
                "quit all".into(),
                "exit all".into(),
                "close apps".into(),
                "quit apps".into(),
            ],
            confirmation: Some(ActionConfirmation {
                title: "Close All Applications?".to_string(),
                message: "This asks every running application to quit. Apps with unsaved changes may prompt you to save.".to_string(),
                confirm_label: "Close All".to_string(),
                destructive: true,
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_registry_contains_initial_system_actions() {
        let registry = ActionRegistry::builtin();
        assert_eq!(registry.actions().len(), 3);

        let trash = registry.get_by_key("empty_trash").unwrap();
        assert!(!trash.requires_confirmation());

        let sleep = registry.get_by_key("sleep").unwrap();
        assert!(!sleep.requires_confirmation());

        let close_all = registry.get_by_key("close_all_apps").unwrap();
        assert!(close_all.requires_confirmation());
        assert!(close_all.confirmation.as_ref().unwrap().destructive);
    }

    #[test]
    fn registry_replaces_all_conflicting_ids_and_keys_without_duplicates() {
        let mut registry = ActionRegistry::builtin();
        registry.register(SystemAction {
            id: "system:lock_screen".into(),
            action_key: "lock_screen".into(),
            title: "Lock Screen".into(),
            subtitle: "Lock this computer".into(),
            icon: "lock".into(),
            keywords: vec!["lock".into()],
            confirmation: None,
        });
        assert_eq!(registry.actions().len(), 4);

        // An action matching one entry's `id` and another entry's `action_key` must leave no duplicates.
        registry.register(SystemAction {
            id: "system:sleep".into(),
            action_key: "lock_screen".into(),
            title: "Sleep & Lock".into(),
            subtitle: "Sleep and lock".into(),
            icon: "sleep".into(),
            keywords: vec![],
            confirmation: None,
        });
        assert_eq!(registry.actions().len(), 3);
        assert_eq!(
            registry.get_by_key("lock_screen").unwrap().title,
            "Sleep & Lock"
        );
        assert!(registry.get_by_key("sleep").is_none());
    }
}
