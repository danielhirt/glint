use crate::fuzzy::FoldedText;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Snippet {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyword: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct IndexedSnippet {
    pub id: String,
    pub snippet: Snippet,
    pub(crate) preview: String,
    pub(crate) lowercase_name: String,
    pub(crate) normalized_keyword: Option<String>,
    pub(crate) folded_name: FoldedText,
    pub(crate) folded_keyword: Option<FoldedText>,
    pub(crate) uses_clipboard: bool,
}

impl PartialEq for IndexedSnippet {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.snippet == other.snippet
    }
}

impl Eq for IndexedSnippet {}

impl IndexedSnippet {
    pub fn uses_clipboard(&self) -> bool {
        self.uses_clipboard
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnippetPayload {
    pub id: String,
    pub name: String,
    pub keyword: Option<String>,
    pub content: String,
}

impl From<&IndexedSnippet> for SnippetPayload {
    fn from(entry: &IndexedSnippet) -> Self {
        Self {
            id: entry.id.clone(),
            name: entry.snippet.name.clone(),
            keyword: entry.normalized_keyword.clone(),
            content: entry.snippet.content.clone(),
        }
    }
}

impl Snippet {
    pub fn validated(
        name: String,
        keyword: Option<String>,
        content: String,
    ) -> Result<Self, String> {
        let trimmed_name = name.trim().to_string();
        if trimmed_name.is_empty() {
            return Err("snippet name cannot be empty".to_string());
        }
        if content.is_empty() {
            return Err("snippet content cannot be empty".to_string());
        }
        let normalized_kw = keyword
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());

        Ok(Self {
            name: trimmed_name,
            keyword: normalized_kw,
            content,
        })
    }

    pub fn base_id(&self, index: usize) -> String {
        if let Some(kw) = self.normalized_keyword() {
            return format!("snippet:kw:{}", kw.to_lowercase());
        }
        let name = self.name.trim();
        if !name.is_empty() {
            return format!("snippet:name:{}", name.to_lowercase());
        }
        format!("snippet:idx:{index}")
    }

    pub fn normalized_keyword(&self) -> Option<&str> {
        self.keyword
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn preview(&self) -> String {
        let mut out = String::new();
        let mut prev_space = false;
        let mut count = 0usize;
        for ch in self.content.trim().chars() {
            let mapped = if ch.is_whitespace() { ' ' } else { ch };
            if mapped == ' ' {
                if prev_space {
                    continue;
                }
                prev_space = true;
            } else {
                prev_space = false;
            }
            if count >= 72 {
                out.push('…');
                break;
            }
            out.push(mapped);
            count += 1;
        }
        out
    }
}

pub fn template_uses_clipboard(template: &str) -> bool {
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            return false;
        };
        if after_open[..end].trim() == "clipboard" {
            return true;
        }
        rest = &after_open[end + 2..];
    }
    false
}

pub fn index_snippets(snippets: Vec<Snippet>) -> Vec<IndexedSnippet> {
    let mut counts: HashMap<String, usize> = HashMap::with_capacity(snippets.len());
    snippets
        .into_iter()
        .enumerate()
        .map(|(index, snippet)| {
            let base = snippet.base_id(index);
            let seen = counts.entry(base.clone()).or_insert(0);
            *seen += 1;
            let id = if *seen == 1 {
                base
            } else {
                format!("{base}#{seen}")
            };
            let preview = snippet.preview();
            let lowercase_name = snippet.name.to_lowercase();
            let normalized_keyword = snippet.normalized_keyword().map(str::to_string);
            let folded_name = FoldedText::new_target(&snippet.name);
            let folded_keyword = normalized_keyword.as_deref().map(FoldedText::new_target);
            let uses_clipboard = template_uses_clipboard(&snippet.content);

            IndexedSnippet {
                id,
                snippet,
                preview,
                lowercase_name,
                normalized_keyword,
                folded_name,
                folded_keyword,
                uses_clipboard,
            }
        })
        .collect()
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct SnippetsFile {
    #[serde(default, alias = "snippets")]
    snippet: Vec<Snippet>,
}

pub fn load_snippets(path: &Path) -> Result<Vec<IndexedSnippet>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("failed to read {}: {err}", path.display())),
    };
    let parsed: SnippetsFile =
        toml::from_str(&raw).map_err(|err| format!("failed to parse {}: {err}", path.display()))?;
    Ok(index_snippets(parsed.snippet))
}

/// Atomically writes snippets to `path` as clean TOML (`[[snippet]]` entries).
pub fn save_snippets(path: &Path, snippets: &[Snippet]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }

    let encoded = if snippets.is_empty() {
        String::new()
    } else {
        let doc = SnippetsFile {
            snippet: snippets.to_vec(),
        };
        toml::to_string_pretty(&doc)
            .map_err(|err| format!("failed to serialize snippets: {err}"))?
    };

    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("snippets.toml"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, encoded)
        .map_err(|err| format!("failed to write {}: {err}", tmp_path.display()))?;
    fs::rename(&tmp_path, path)
        .map_err(|err| format!("failed to replace {}: {err}", path.display()))?;
    Ok(())
}

pub struct RenderContext<'a> {
    pub clipboard: Option<&'a str>,
    pub now: DateTime<Local>,
}

impl<'a> RenderContext<'a> {
    pub fn now_with_clipboard(clipboard: Option<&'a str>) -> Self {
        Self {
            clipboard,
            now: Local::now(),
        }
    }
}

/// Expands built-in placeholders in a single pass so clipboard contents are never re-expanded.
/// Supported placeholders: `{{date}}`, `{{time}}`, `{{datetime}}`, `{{clipboard}}`.
pub fn render_snippet(template: &str, ctx: &RenderContext<'_>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };

        let token = after_open[..end].trim();
        match token {
            "date" => out.push_str(&ctx.now.format("%Y-%m-%d").to_string()),
            "time" => out.push_str(&ctx.now.format("%H:%M").to_string()),
            "datetime" => out.push_str(&ctx.now.format("%Y-%m-%d %H:%M").to_string()),
            "clipboard" => {
                if let Some(clip) = ctx.clipboard {
                    out.push_str(clip);
                }
            }
            _ => {
                out.push_str(&rest[start..start + 2 + end + 2]);
            }
        }

        rest = &after_open[end + 2..];
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::env;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn loads_toml_snippets_and_disambiguates_duplicate_ids() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("glint-snippets-test-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("snippets.toml");

        fs::write(
            &path,
            r#"
[[snippet]]
name = "Sign-off"
keyword = "sig"
content = """
Best,
Daniel"""

[[snippet]]
name = "Alt Sign-off"
keyword = "sig"
content = "Cheers"

[[snippet]]
name = "ISO Date"
content = "{{date}}"
"#,
        )
        .unwrap();

        let snippets = load_snippets(&path).unwrap();
        assert_eq!(snippets.len(), 3);
        assert_eq!(snippets[0].id, "snippet:kw:sig");
        assert_eq!(snippets[1].id, "snippet:kw:sig#2");
        assert_eq!(snippets[2].id, "snippet:name:iso date");
        assert_eq!(snippets[0].snippet.content, "Best,\nDaniel");
        assert_eq!(snippets[0].snippet.preview(), "Best, Daniel");
        assert!(!snippets[0].uses_clipboard());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn detects_clipboard_placeholder_accurately() {
        assert!(template_uses_clipboard("Hello {{clipboard}}!"));
        assert!(template_uses_clipboard("Hello {{ clipboard }}!"));
        assert!(!template_uses_clipboard(
            "Hello {{date}} and clipboard text"
        ));
        assert!(!template_uses_clipboard("Unclosed {{clipboard"));
    }

    #[test]
    fn saves_and_round_trips_multiline_and_special_snippets() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("glint-snippets-save-{nanos}"));
        let path = dir.join("nested").join("snippets.toml");

        let input = vec![
            Snippet::validated(
                "Sign-off".into(),
                Some("sig".into()),
                "Best,\n\"Daniel\" \\ {{date}}".into(),
            )
            .unwrap(),
            Snippet::validated("No Keyword".into(), Some("   ".into()), "Plain text".into())
                .unwrap(),
        ];

        save_snippets(&path, &input).unwrap();
        let loaded = load_snippets(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].snippet, input[0]);
        assert_eq!(loaded[1].snippet.keyword, None);
        assert_eq!(loaded[1].snippet.content, "Plain text");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn renders_placeholders_without_reexpanding_clipboard() {
        let now = Local.with_ymd_and_hms(2026, 12, 29, 14, 5, 0).unwrap();
        let ctx = RenderContext {
            clipboard: Some("literal {{date}} text"),
            now,
        };
        let rendered = render_snippet(
            "Date={{date}} Time={{time}} Full={{datetime}} Clip={{clipboard}} Unknown={{foo}}",
            &ctx,
        );
        assert_eq!(
            rendered,
            "Date=2026-12-29 Time=14:05 Full=2026-12-29 14:05 Clip=literal {{date}} text Unknown={{foo}}"
        );
    }
}
