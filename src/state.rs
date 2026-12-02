use crate::api::{Feed, Story};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedState {
    pub feed: Feed,
    pub page: u32,
    pub selected: usize,
    #[serde(default)]
    pub recent_story_ids: Vec<String>,
    /// Read-story keys (`<source>:<short_id>`), oldest first.
    #[serde(default)]
    pub read_stories: Vec<String>,
    /// Stories the user saved for later, with enough metadata to render the
    /// bookmarks view without a network request.
    #[serde(default)]
    pub bookmarks: Vec<Story>,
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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating state directory {}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(state).context("serializing persisted state")?;
    fs::write(&path, json).with_context(|| format!("writing state file {}", path.display()))?;
    Ok(())
}

fn state_file_path() -> anyhow::Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".config/pincer-cli/state.json"))
}

#[cfg(test)]
mod tests {
    use super::PersistedState;
    use crate::api::{Feed, Story};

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

    #[test]
    fn old_state_files_without_read_or_bookmarks_still_load() {
        let json = r#"{"feed":"HnTop","page":2,"selected":4,"recent_story_ids":["s1"]}"#;
        let state: PersistedState = serde_json::from_str(json).unwrap();
        assert_eq!(state.feed, Feed::HnTop);
        assert_eq!(state.page, 2);
        assert_eq!(state.selected, 4);
        assert!(state.read_stories.is_empty());
        assert!(state.bookmarks.is_empty());
    }

    #[test]
    fn read_and_bookmark_state_round_trips() {
        let state = PersistedState {
            feed: Feed::All,
            page: 1,
            selected: 0,
            recent_story_ids: Vec::new(),
            read_stories: vec!["hn:123".to_string()],
            bookmarks: vec![saved_story()],
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed: PersistedState = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.feed, Feed::All);
        assert_eq!(parsed.read_stories, vec!["hn:123"]);
        assert_eq!(parsed.bookmarks.len(), 1);
        assert_eq!(parsed.bookmarks[0].feed, Feed::HnTop);
        assert_eq!(parsed.bookmarks[0].title, "Saved story");
    }
}
