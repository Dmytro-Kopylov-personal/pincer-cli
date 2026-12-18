use crate::api::{is_valid_short_id, Comment, Feed, Story, StoryDetail};
use crate::state::{read_bounded_file, write_atomic};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

const TTL_FRESH: Duration = Duration::from_secs(60);
const TTL_STALE_MAX: Duration = Duration::from_secs(300);
const MAX_CACHE_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DISK_CACHE_FILES: usize = 200;
const BG_CACHE_QUEUE_CAPACITY: usize = 64;

struct CacheWriteJob {
    path: PathBuf,
    json: String,
}

fn cache_writer() -> Option<&'static SyncSender<CacheWriteJob>> {
    static WRITER: OnceLock<Option<SyncSender<CacheWriteJob>>> = OnceLock::new();
    WRITER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<CacheWriteJob>(BG_CACHE_QUEUE_CAPACITY);
            let spawn = std::thread::Builder::new()
                .name("pincer-disk-cache".to_string())
                .spawn(move || {
                    let mut writes_since_prune = 0usize;
                    while let Ok(job) = rx.recv() {
                        let _ = write_atomic(&job.path, &job.json);
                        writes_since_prune += 1;
                        if writes_since_prune >= 20 {
                            writes_since_prune = 0;
                            if let Some(dir) = job.path.parent() {
                                prune_cache_dir(dir, MAX_DISK_CACHE_FILES);
                            }
                        }
                    }
                });
            spawn.ok().map(|_| tx)
        })
        .as_ref()
}

fn prune_cache_dir(dir: &Path, max_files: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                return None;
            }
            let meta = fs::symlink_metadata(&path).ok()?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return None;
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((path, mtime))
        })
        .collect();
    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|(_, mtime)| *mtime);
    let to_remove = files.len() - max_files;
    for (path, _) in files.into_iter().take(to_remove) {
        let _ = fs::remove_file(path);
    }
}

// ---------------------------------------------------------------------------
// Cached value wrapper
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CachedStories {
    pub stories: Vec<Story>,
    cached_at: Instant,
}

impl CachedStories {
    pub fn new(stories: Vec<Story>) -> Self {
        Self {
            stories,
            cached_at: Instant::now(),
        }
    }

    /// Fresh enough to serve without any background fetch.
    pub fn is_fresh(&self) -> bool {
        self.cached_at.elapsed() < TTL_FRESH
    }

    /// Too old: treat as cache miss, show loading.
    pub fn is_expired(&self) -> bool {
        self.cached_at.elapsed() >= TTL_STALE_MAX
    }
}

// ---------------------------------------------------------------------------
// Disk cache paths
// ---------------------------------------------------------------------------

fn cache_dir() -> anyhow::Result<PathBuf> {
    let home = std::env::var("HOME").map_err(|_| anyhow::anyhow!("HOME not set"))?;
    Ok(PathBuf::from(home).join(".config/pincer-cli/cache"))
}

fn stories_cache_path(feed: Feed, page: u32) -> anyhow::Result<PathBuf> {
    let dir = cache_dir()?;
    Ok(dir.join(format!("stories_{}_p{}.json", feed.as_str(), page)))
}

fn comments_cache_path(feed: Feed, short_id: &str) -> anyhow::Result<PathBuf> {
    if !is_valid_short_id(short_id) {
        anyhow::bail!("invalid story id for disk cache");
    }
    let dir = cache_dir()?;
    // Source-level, not feed-level: Hottest and Newest share the same story and
    // therefore the same in-memory cache entry.
    let source = match feed.source() {
        Some(crate::api::Source::Lobsters) => "lobsters",
        Some(crate::api::Source::HackerNews) => "hn",
        Some(crate::api::Source::Rss) => "rss",
        None => "all",
    };
    Ok(dir.join(format!("comments_{source}_{short_id}.json")))
}

/// Legacy path used before comment caches were source-scoped.
fn legacy_comments_cache_path(short_id: &str) -> anyhow::Result<PathBuf> {
    if !is_valid_short_id(short_id) {
        anyhow::bail!("invalid story id for legacy disk cache");
    }
    let dir = cache_dir()?;
    Ok(dir.join(format!("comments_{short_id}.json")))
}

// ---------------------------------------------------------------------------
// Disk save/load for story pages
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct SavedStories {
    stories: Vec<Story>,
}

pub fn save_stories_to_disk_bg(feed: Feed, page: u32, stories: Vec<Story>) {
    let Ok(path) = stories_cache_path(feed, page) else {
        return;
    };
    let data = SavedStories { stories };
    let Ok(json) = serde_json::to_string(&data) else {
        return;
    };
    if let Some(writer) = cache_writer() {
        let _ = writer.try_send(CacheWriteJob { path, json });
    }
}

pub fn load_stories_from_disk(feed: Feed, page: u32) -> Option<CachedStories> {
    let path = stories_cache_path(feed, page).ok()?;
    let json = read_bounded_file(&path, MAX_CACHE_FILE_BYTES).ok()?;
    let mut saved: SavedStories = serde_json::from_str(&json).ok()?;
    // Cache files written before per-story source tags existed deserialize the
    // feed as the default. Restore it from the cache key for concrete feeds;
    // mixed-feed entries already carry each story's real source.
    if !feed.is_mixed() {
        for story in &mut saved.stories {
            story.feed = feed;
        }
    }
    Some(CachedStories::new(saved.stories))
}

// ---------------------------------------------------------------------------
// Disk save/load for story details (comments)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct SavedStoryDetail {
    title: String,
    url: String,
    comments: Vec<Comment>,
}

pub fn save_comments_to_disk(feed: Feed, short_id: &str, detail: &StoryDetail) {
    let Ok(path) = comments_cache_path(feed, short_id) else {
        return;
    };
    let data = SavedStoryDetail {
        title: detail.title.clone(),
        url: detail.url.clone(),
        comments: detail.comments.clone(),
    };
    if let Ok(json) = serde_json::to_string(&data) {
        let _ = write_atomic(&path, &json);
    }
}

pub fn save_comments_to_disk_bg(feed: Feed, short_id: String, detail: &StoryDetail) {
    let Ok(path) = comments_cache_path(feed, &short_id) else {
        return;
    };
    let data = SavedStoryDetail {
        title: detail.title.clone(),
        url: detail.url.clone(),
        comments: detail.comments.clone(),
    };
    let Ok(json) = serde_json::to_string(&data) else {
        return;
    };
    if let Some(writer) = cache_writer() {
        let _ = writer.try_send(CacheWriteJob { path, json });
    }
}

pub fn load_comments_from_disk(feed: Feed, short_id: &str) -> Option<StoryDetail> {
    let path = comments_cache_path(feed, short_id)
        .ok()
        .filter(|path| path.exists())
        .or_else(|| legacy_comments_cache_path(short_id).ok())?;
    let json = read_bounded_file(&path, MAX_CACHE_FILE_BYTES).ok()?;
    let saved: SavedStoryDetail = serde_json::from_str(&json).ok()?;
    Some(StoryDetail {
        title: saved.title,
        url: saved.url,
        comments: saved.comments,
    })
}

#[cfg(test)]
mod tests {
    use super::{comments_cache_path, legacy_comments_cache_path};
    use crate::api::Feed;

    #[test]
    fn cache_paths_reject_traversal_and_invalid_ids() {
        assert!(comments_cache_path(Feed::Hottest, "abc123").is_ok());
        assert!(comments_cache_path(Feed::Hottest, "x/../../config").is_err());
        assert!(comments_cache_path(Feed::Hottest, "..").is_err());
        assert!(comments_cache_path(Feed::Hottest, "a/b").is_err());
        assert!(comments_cache_path(Feed::Hottest, "a\\b").is_err());
        assert!(comments_cache_path(Feed::Hottest, "id\0evil").is_err());
        assert!(comments_cache_path(Feed::Hottest, "").is_err());
        assert!(legacy_comments_cache_path("../../etc/passwd").is_err());
    }
}
