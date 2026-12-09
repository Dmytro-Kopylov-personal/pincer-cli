use crate::api::{Feed, Story};
use crate::config::ListDensity;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedState {
    pub feed: Feed,
    pub page: u32,
    /// Visible-list index, kept as a fallback for older state files and for
    /// cases where the selected story is no longer in the feed.
    pub selected: usize,
    /// Source-scoped identity of the selected story (`<source>:<short_id>`).
    #[serde(default)]
    pub selected_story: Option<String>,
    /// Persisted so selection indices keep the same meaning across restarts.
    #[serde(default)]
    pub hide_read: bool,
    /// Recently viewed story keys (`<source>:<short_id>`), newest first.
    #[serde(default)]
    pub recent_story_keys: Vec<String>,
    /// Read-story keys (`<source>:<short_id>`), oldest first.
    #[serde(default)]
    pub read_stories: Vec<String>,
    /// Stories the user saved for later, with enough metadata to render the
    /// bookmarks view without a network request.
    #[serde(default)]
    pub bookmarks: Vec<Story>,
    /// Visual density for the story list view (`compact` or `cozy`).
    #[serde(default)]
    pub list_density: ListDensity,
    /// Whether the list view opens in split-pane preview mode on wide screens.
    #[serde(default)]
    pub split_pane: bool,
}

pub fn load_state() -> anyhow::Result<Option<PersistedState>> {
    let path = state_file_path()?;
    if !path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(&path)
        .with_context(|| format!("reading persisted state from {}", path.display()))?;
    let state = serde_json::from_str::<PersistedState>(&content)
        .with_context(|| format!("parsing persisted state from {}", path.display()))?;
    Ok(Some(state))
}

pub fn save_state(state: &PersistedState) -> anyhow::Result<()> {
    let path = state_file_path()?;
    let json = serde_json::to_string_pretty(state).context("serializing persisted state")?;
    write_atomic(&path, &json)
}

/// Writes via a sibling temp file and rename so a crash cannot leave a
/// truncated state file behind. The rename is atomic on the same filesystem.
fn write_atomic(path: &Path, contents: &str) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating state directory {}", parent.display()))?;
    }
    let temp = path.with_extension(format!("tmp.{}", std::process::id()));
    {
        let mut file = fs::File::create(&temp)
            .with_context(|| format!("creating temporary state file {}", temp.display()))?;
        file.write_all(contents.as_bytes())
            .with_context(|| format!("writing temporary state file {}", temp.display()))?;
        file.sync_all()
            .with_context(|| format!("syncing temporary state file {}", temp.display()))?;
    }
    fs::rename(&temp, path).with_context(|| {
        format!(
            "replacing state file {} with {}",
            path.display(),
            temp.display()
        )
    })?;
    // Best-effort directory sync so the rename itself is durable.
    if let Some(parent) = path.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

fn state_file_path() -> anyhow::Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".config/pincer-cli/state.json"))
}

#[cfg(test)]
mod tests {
    use super::{write_atomic, PersistedState};
    use crate::api::{Feed, Story};
    use crate::config::ListDensity;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn saved_story() -> Story {
        Story {
            short_id: "42".to_string(),
            title: "Saved story".to_string(),
            url: "https://example.com/42".to_string(),
            score: 7,
            comment_count: 3,
            tags: vec!["rust".to_string()],
            submitter_user: "alice".to_string(),
            comments_url: "https://example.com/42/comments".to_string(),
            description_plain: String::new(),
            feed: Feed::HnTop,
        }
    }

    fn unique_temp_dir() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir().join(format!("pincer-state-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn old_state_files_without_new_fields_still_load() {
        let json = r#"{"feed":"HnTop","page":2,"selected":4,"recent_story_ids":["s1"]}"#;
        let state: PersistedState = serde_json::from_str(json).unwrap();
        assert_eq!(state.feed, Feed::HnTop);
        assert_eq!(state.page, 2);
        assert_eq!(state.selected, 4);
        assert_eq!(state.selected_story, None);
        assert!(!state.hide_read);
        assert!(state.recent_story_keys.is_empty());
        assert!(state.read_stories.is_empty());
        assert!(state.bookmarks.is_empty());
    }

    #[test]
    fn identity_and_filter_state_round_trip() {
        let state = PersistedState {
            feed: Feed::All,
            page: 1,
            selected: 0,
            selected_story: Some("lobsters:abc123".to_string()),
            hide_read: true,
            recent_story_keys: vec!["hn:41234567".to_string()],
            read_stories: vec!["hn:123".to_string()],
            bookmarks: vec![saved_story()],
            list_density: ListDensity::Cozy,
            split_pane: true,
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed: PersistedState = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.feed, Feed::All);
        assert_eq!(parsed.selected_story.as_deref(), Some("lobsters:abc123"));
        assert!(parsed.hide_read);
        assert_eq!(parsed.recent_story_keys, vec!["hn:41234567"]);
        assert_eq!(parsed.read_stories, vec!["hn:123"]);
        assert_eq!(parsed.bookmarks.len(), 1);
        assert_eq!(parsed.bookmarks[0].feed, Feed::HnTop);
        assert_eq!(parsed.bookmarks[0].title, "Saved story");
    }

    #[test]
    fn atomic_write_replaces_the_file_without_leftovers() {
        let dir = unique_temp_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");

        write_atomic(&path, "{\"value\":1}").unwrap();
        write_atomic(&path, "{\"value\":2}").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"value\":2}");
        let files: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, vec!["state.json".to_string()]);

        fs::remove_dir_all(&dir).unwrap();
    }
}
