use crate::api::{
    deserialize_null_default, is_valid_short_id, sanitize_story, sanitize_story_detail, Comment,
    Feed, Story, StoryDetail, MAX_HN_COMMENTS,
};
use crate::state::{read_bounded_file, validated_home_dir, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

const TTL_FRESH: Duration = Duration::from_secs(60);
const TTL_STALE_MAX: Duration = Duration::from_secs(300);
const MAX_CACHE_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DISK_CACHE_FILES: usize = 200;
const MAX_DISK_CACHE_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_RECENT_TEMP_FILES: usize = 16;
const PRUNE_EVERY_N_WRITES: usize = 20;
const STALE_TEMP_FILE_AGE: Duration = Duration::from_secs(3600);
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
                    // Start at PRUNE_EVERY_N_WRITES so even short sessions (<20
                    // writes) trigger a prune on their first cache write.
                    let mut writes_since_prune = PRUNE_EVERY_N_WRITES;
                    while let Ok(job) = rx.recv() {
                        let _ = write_atomic(&job.path, &job.json);
                        writes_since_prune += 1;
                        if writes_since_prune >= PRUNE_EVERY_N_WRITES {
                            writes_since_prune = 0;
                            if let Some(dir) = job.path.parent() {
                                prune_cache_dir(
                                    dir,
                                    MAX_DISK_CACHE_FILES,
                                    MAX_DISK_CACHE_TOTAL_BYTES,
                                );
                            }
                        }
                    }
                });
            spawn.ok().map(|_| tx)
        })
        .as_ref()
}

fn prune_cache_dir(dir: &Path, max_files: usize, max_total_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut files: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    let mut recent_temps: Vec<(PathBuf, SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        // Reap orphaned atomic temp files left behind by crashed processes.
        if file_name.starts_with('.') && file_name.contains(".tmp.") {
            if now
                .duration_since(mtime)
                .is_ok_and(|age| age >= STALE_TEMP_FILE_AGE)
            {
                let _ = fs::remove_file(&path);
            } else {
                recent_temps.push((path, mtime));
            }
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            let size = meta.len();
            total_bytes = total_bytes.saturating_add(size);
            files.push((path, mtime, size));
        }
    }
    if recent_temps.len() > MAX_RECENT_TEMP_FILES {
        recent_temps.sort_by_key(|(_, mtime)| *mtime);
        let excess = recent_temps.len() - MAX_RECENT_TEMP_FILES;
        for (path, _) in recent_temps.into_iter().take(excess) {
            let _ = fs::remove_file(path);
        }
    }
    if files.len() <= max_files && total_bytes <= max_total_bytes {
        return;
    }
    files.sort_by_key(|(_, mtime, _)| *mtime);
    let mut remaining = files.len();
    for (path, _, size) in files {
        if remaining <= max_files && total_bytes <= max_total_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            remaining = remaining.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

// ---------------------------------------------------------------------------
// Generic bounded in-memory cache (entry cap + optional byte budget)
// ---------------------------------------------------------------------------

/// Recency-ordered bounded cache that evicts the oldest entries whenever
/// either the entry count exceeds `max_entries` or (when configured) total
/// estimated memory exceeds `max_bytes`.
#[derive(Debug, Clone)]
pub struct BoundedCache<K, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    max_entries: usize,
    max_bytes: Option<usize>,
    size_fn: Option<fn(&V) -> usize>,
    total_bytes: usize,
}

impl<K, V> BoundedCache<K, V>
where
    K: Eq + Hash + Clone,
{
    #[must_use]
    pub fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(1),
            max_bytes: None,
            size_fn: None,
            total_bytes: 0,
        }
    }

    #[must_use]
    pub fn with_byte_budget(
        max_entries: usize,
        max_bytes: usize,
        size_fn: fn(&V) -> usize,
    ) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(1),
            max_bytes: Some(max_bytes),
            size_fn: Some(size_fn),
            total_bytes: 0,
        }
    }

    #[must_use]
    pub fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn insert(&mut self, key: K, value: V) {
        let entry_bytes = self.size_fn.map_or(0, |f| f(&value));
        if let Some(prev) = self.map.remove(&key) {
            if let Some(f) = self.size_fn {
                self.total_bytes = self.total_bytes.saturating_sub(f(&prev));
            }
            self.order.retain(|existing| existing != &key);
        }
        if let Some(limit) = self.max_bytes {
            if entry_bytes > limit {
                return;
            }
        }
        self.map.insert(key.clone(), value);
        self.order.push_back(key);
        self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        self.evict_excess();
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let removed = self.map.remove(key)?;
        if let Some(f) = self.size_fn {
            self.total_bytes = self.total_bytes.saturating_sub(f(&removed));
        }
        self.order.retain(|existing| existing != key);
        Some(removed)
    }

    pub fn retain(&mut self, mut predicate: impl FnMut(&K, &V) -> bool) {
        let size_fn = self.size_fn;
        let mut kept_bytes = 0usize;
        self.map.retain(|k, v| {
            let keep = predicate(k, v);
            if keep {
                if let Some(f) = size_fn {
                    kept_bytes = kept_bytes.saturating_add(f(v));
                }
            }
            keep
        });
        self.total_bytes = kept_bytes;
        let map = &self.map;
        self.order.retain(|k| map.contains_key(k));
    }

    fn evict_excess(&mut self) {
        while self.order.len() > self.max_entries
            || self.max_bytes.is_some_and(|limit| self.total_bytes > limit)
        {
            let Some(evicted) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.map.remove(&evicted) {
                if let Some(f) = self.size_fn {
                    self.total_bytes = self.total_bytes.saturating_sub(f(&old));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Cached value wrapper
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CachedStories {
    pub stories: Vec<Story>,
    loaded_at: Instant,
    initial_age: Duration,
}

impl CachedStories {
    pub fn new(stories: Vec<Story>) -> Self {
        Self::with_age(stories, Duration::ZERO)
    }

    /// Creates a cache entry that already had `initial_age` elapsed when loaded
    /// from disk, avoiding clock-underflow panics on freshly booted systems.
    pub fn with_age(stories: Vec<Story>, initial_age: Duration) -> Self {
        Self {
            stories,
            loaded_at: Instant::now(),
            initial_age,
        }
    }

    fn elapsed(&self) -> Duration {
        self.initial_age.saturating_add(self.loaded_at.elapsed())
    }

    /// Fresh enough to serve without any background fetch.
    pub fn is_fresh(&self) -> bool {
        self.elapsed() < TTL_FRESH
    }

    /// Too old: treat as cache miss, show loading.
    pub fn is_expired(&self) -> bool {
        self.elapsed() >= TTL_STALE_MAX
    }
}

// ---------------------------------------------------------------------------
// Disk cache paths
// ---------------------------------------------------------------------------

fn cache_dir() -> anyhow::Result<PathBuf> {
    Ok(validated_home_dir()?.join(".config/pincer-cli/cache"))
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
    let source = feed.concrete().map_or("all", |c| c.source_key());
    Ok(dir.join(format!("comments_{source}_{short_id}.json")))
}

// ---------------------------------------------------------------------------
// Disk save/load for story pages
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct SavedStories {
    stories: Vec<Story>,
    #[serde(default)]
    cached_at_unix_secs: Option<u64>,
}

pub fn save_stories_to_disk_bg(feed: Feed, page: u32, stories: Vec<Story>) {
    let Ok(path) = stories_cache_path(feed, page) else {
        return;
    };
    let cached_at_unix_secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    let data = SavedStories {
        stories,
        cached_at_unix_secs,
    };
    let Ok(json) = serde_json::to_string(&data) else {
        return;
    };
    if json.len() > MAX_CACHE_FILE_BYTES {
        return;
    }
    if let Some(writer) = cache_writer() {
        let _ = writer.try_send(CacheWriteJob { path, json });
    }
}

pub fn load_stories_from_disk(feed: Feed, page: u32) -> Option<CachedStories> {
    let path = stories_cache_path(feed, page).ok()?;
    let json = read_bounded_file(&path, MAX_CACHE_FILE_BYTES).ok()?;
    let mut saved: SavedStories = serde_json::from_str(&json).ok()?;
    saved.stories.retain(|s| is_valid_short_id(&s.short_id));
    // Cache files written before per-story source tags existed deserialize the
    // feed as the default. Restore it from the cache key for concrete feeds;
    // mixed-feed entries already carry each story's real source.
    for story in &mut saved.stories {
        if !feed.is_mixed() {
            story.feed = feed;
        }
        sanitize_story(story);
    }
    let now = SystemTime::now();
    let age = saved
        .cached_at_unix_secs
        .and_then(|secs| {
            let saved_at = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs))?;
            now.duration_since(saved_at).ok()
        })
        .or_else(|| {
            fs::metadata(&path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| now.duration_since(mtime).ok())
        })
        .unwrap_or(TTL_STALE_MAX);
    Some(CachedStories::with_age(saved.stories, age))
}

// ---------------------------------------------------------------------------
// Disk save/load for story details (comments)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct SavedStoryDetail {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    title: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    url: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    comments: Vec<Comment>,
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
    if json.len() > MAX_CACHE_FILE_BYTES {
        return;
    }
    if let Some(writer) = cache_writer() {
        let _ = writer.try_send(CacheWriteJob { path, json });
    }
}

pub fn load_comments_from_disk(feed: Feed, short_id: &str) -> Option<StoryDetail> {
    let path = comments_cache_path(feed, short_id).ok()?;
    let json = read_bounded_file(&path, MAX_CACHE_FILE_BYTES).ok()?;
    let mut saved: SavedStoryDetail = serde_json::from_str(&json).ok()?;
    saved
        .comments
        .retain(|c| c.short_id.is_empty() || is_valid_short_id(&c.short_id));
    saved.comments.truncate(MAX_HN_COMMENTS);
    let mut detail = StoryDetail {
        title: saved.title,
        url: saved.url,
        comments: saved.comments,
    };
    sanitize_story_detail(&mut detail);
    Some(detail)
}

#[cfg(test)]
mod tests {
    use super::comments_cache_path;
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
        assert!(comments_cache_path(Feed::HnTop, "../../etc/passwd").is_err());
    }

    #[test]
    fn saved_story_detail_tolerates_null_fields() {
        let detail: super::SavedStoryDetail =
            serde_json::from_str(r#"{"title":null,"url":null,"comments":null}"#).unwrap();
        assert!(detail.title.is_empty());
        assert!(detail.url.is_empty());
        assert!(detail.comments.is_empty());
    }

    #[test]
    fn prune_cache_dir_enforces_total_byte_budget_and_temp_file_cap() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir =
            std::env::temp_dir().join(format!("pincer-cache-prune-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..4 {
            let p = dir.join(format!("stories_hottest_p{i}.json"));
            std::fs::write(&p, "x".repeat(100)).unwrap();
        }
        for i in 0..20 {
            let p = dir.join(format!(".stories.json.tmp.1.{i}"));
            std::fs::write(&p, "tmp").unwrap();
        }
        super::prune_cache_dir(&dir, 100, 250);
        let mut json_count = 0usize;
        let mut tmp_count = 0usize;
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".json") {
                json_count += 1;
            } else if name.contains(".tmp.") {
                tmp_count += 1;
            }
        }
        assert!(
            json_count <= 2,
            "expected <=2 json files under 250B budget, got {json_count}"
        );
        assert!(
            tmp_count <= super::MAX_RECENT_TEMP_FILES,
            "expected <= {} temp files, got {tmp_count}",
            super::MAX_RECENT_TEMP_FILES
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cached_stories_with_age_respects_fresh_and_expired_ttls() {
        let fresh = super::CachedStories::with_age(Vec::new(), std::time::Duration::from_secs(5));
        assert!(fresh.is_fresh());
        assert!(!fresh.is_expired());

        let stale = super::CachedStories::with_age(Vec::new(), std::time::Duration::from_secs(120));
        assert!(!stale.is_fresh());
        assert!(!stale.is_expired());

        let expired =
            super::CachedStories::with_age(Vec::new(), std::time::Duration::from_secs(600));
        assert!(!expired.is_fresh());
        assert!(expired.is_expired());
    }

    #[test]
    fn bounded_cache_evicts_oldest_promotes_updates_and_enforces_byte_budget() {
        let mut cache = super::BoundedCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        // Re-inserting "a" promotes it ahead of "b".
        cache.insert("a", 10);
        cache.insert("c", 3);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&"a"), Some(&10));
        assert_eq!(cache.get(&"b"), None);
        assert_eq!(cache.get(&"c"), Some(&3));

        cache.retain(|k, _| *k == "c");
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&"c"), Some(&3));

        let mut sized = super::BoundedCache::<&str, Vec<u8>>::with_byte_budget(10, 10, Vec::len);
        sized.insert("k1", vec![0; 6]);
        sized.insert("k2", vec![0; 6]);
        // Budget is 10 bytes, so k1 must be evicted to fit k2.
        assert_eq!(sized.get(&"k1"), None);
        assert_eq!(sized.get(&"k2").map(Vec::len), Some(6));
        assert_eq!(sized.total_bytes(), 6);
        // Single item larger than budget is rejected without evicting valid items.
        sized.insert("huge", vec![0; 20]);
        assert_eq!(sized.get(&"huge"), None);
        assert_eq!(sized.get(&"k2").map(Vec::len), Some(6));
        assert_eq!(sized.total_bytes(), 6);
    }
}
