use crate::api::{Feed, Story};
use crate::config::ListDensity;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_STATE_FILE_BYTES: usize = 4 * 1024 * 1024;
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    match fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err)
                .with_context(|| format!("inspecting persisted state {}", path.display()));
        }
    }
    let content = read_bounded_file(&path, MAX_STATE_FILE_BYTES)
        .with_context(|| format!("reading persisted state from {}", path.display()))?;
    let state = serde_json::from_str::<PersistedState>(&content)
        .with_context(|| format!("parsing persisted state from {}", path.display()))?;
    Ok(Some(state))
}

pub fn save_state(state: &PersistedState) -> anyhow::Result<()> {
    let path = state_file_path()?;
    let mut json = serde_json::to_string_pretty(state).context("serializing persisted state")?;
    if json.len() > MAX_STATE_FILE_BYTES {
        json = serde_json::to_string(state).context("serializing compact persisted state")?;
    }
    if json.len() > MAX_STATE_FILE_BYTES {
        anyhow::bail!("persisted state exceeds size limit ({MAX_STATE_FILE_BYTES} bytes)");
    }
    write_atomic(&path, &json)
}

fn read_bounded_file_inner(
    path: &Path,
    max_bytes: usize,
    follow_symlinks: bool,
) -> anyhow::Result<String> {
    #[cfg(not(unix))]
    if !follow_symlinks {
        let meta =
            fs::symlink_metadata(path).with_context(|| format!("inspecting {}", path.display()))?;
        if meta.file_type().is_symlink() {
            anyhow::bail!("refusing to read symlink {}", path.display());
        }
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK prevents hanging on FIFOs/devices; O_NOFOLLOW atomically
        // prevents TOCTOU symlink swaps on state and cache files.
        let mut flags = libc::O_NONBLOCK;
        if !follow_symlinks {
            flags |= libc::O_NOFOLLOW;
        }
        opts.custom_flags(flags);
    }
    let file = opts
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    let meta = file
        .metadata()
        .with_context(|| format!("inspecting {}", path.display()))?;
    if !meta.is_file() {
        anyhow::bail!("refusing to read non-regular file {}", path.display());
    }
    if meta.len() > max_bytes as u64 {
        anyhow::bail!(
            "file {} exceeds size limit ({max_bytes} bytes)",
            path.display()
        );
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    if bytes.len() > max_bytes {
        anyhow::bail!(
            "file {} exceeds size limit ({max_bytes} bytes)",
            path.display()
        );
    }
    String::from_utf8(bytes).with_context(|| format!("decoding UTF-8 from {}", path.display()))
}

pub(crate) fn read_bounded_file(path: &Path, max_bytes: usize) -> anyhow::Result<String> {
    read_bounded_file_inner(path, max_bytes, false)
}

/// Reads user configuration (`config.json`), permitting symlinks (e.g. Stow,
/// Nix, or chezmoi dotfile managers) while still rejecting FIFOs, devices,
/// directories, and oversized files.
pub(crate) fn read_bounded_config_file(path: &Path, max_bytes: usize) -> anyhow::Result<String> {
    read_bounded_file_inner(path, max_bytes, true)
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.path {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn ensure_private_dir(dir: &Path) -> anyhow::Result<()> {
    let existed = match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                anyhow::bail!("refusing to use symlinked directory {}", dir.display());
            }
            if !meta.is_dir() {
                anyhow::bail!("expected directory at {}", dir.display());
            }
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            return Err(err).with_context(|| format!("inspecting directory {}", dir.display()));
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
        if !existed {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("creating private directory {}", dir.display()))?;
        }
        // Open the directory fd with O_NOFOLLOW | O_DIRECTORY, verify ownership,
        // and apply fchmod on the open descriptor to prevent TOCTOU races.
        let dir_fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(dir)
            .with_context(|| format!("opening private directory {}", dir.display()))?;
        let meta = dir_fd
            .metadata()
            .with_context(|| format!("inspecting private directory {}", dir.display()))?;
        // SAFETY: `geteuid()` is a standard POSIX syscall with no preconditions.
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid {
            anyhow::bail!(
                "refusing directory {} not owned by current user",
                dir.display()
            );
        }
        dir_fd
            .set_permissions(fs::Permissions::from_mode(0o700))
            .with_context(|| format!("securing permissions on {}", dir.display()))?;
        let final_mode = dir_fd
            .metadata()
            .with_context(|| format!("verifying permissions on {}", dir.display()))?
            .permissions()
            .mode();
        if (final_mode & 0o077) != 0 {
            anyhow::bail!(
                "refusing directory {} with group/other permissions ({:o})",
                dir.display(),
                final_mode & 0o777
            );
        }
    }
    #[cfg(not(unix))]
    {
        if !existed {
            fs::create_dir_all(dir)
                .with_context(|| format!("creating directory {}", dir.display()))?;
        }
    }
    Ok(())
}

/// Writes via a unique sibling temp file (`O_EXCL`, mode `0600` on Unix) and
/// atomic rename so a crash cannot leave a truncated file behind and symlink
/// clobbering is prevented.
pub(crate) fn write_atomic(path: &Path, contents: &str) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            anyhow::bail!("refusing to overwrite symlink {}", path.display());
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let temp = path.with_file_name(format!(".{file_name}.tmp.{pid}.{nanos}.{seq}"));
    let mut guard = TempFileGuard::new(temp.clone());
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&temp)
            .with_context(|| format!("creating temporary file {}", temp.display()))?;
        file.write_all(contents.as_bytes())
            .with_context(|| format!("writing temporary file {}", temp.display()))?;
        file.sync_all()
            .with_context(|| format!("syncing temporary file {}", temp.display()))?;
    }
    fs::rename(&temp, path)
        .with_context(|| format!("replacing file {} with {}", path.display(), temp.display()))?;
    guard.disarm();
    // Best-effort directory sync so the rename itself is durable.
    if let Some(parent) = path.parent() {
        let mut dir_opts = OpenOptions::new();
        dir_opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            dir_opts.custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY);
        }
        if let Ok(dir) = dir_opts.open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

/// Resolves and validates `$HOME`, rejecting unset, empty, or relative values
/// that would otherwise redirect config, state, and cache into the current
/// working directory.
pub(crate) fn validated_home_dir() -> anyhow::Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    let path = PathBuf::from(&home);
    if home.is_empty() || !path.is_absolute() {
        anyhow::bail!("refusing empty or relative HOME directory");
    }
    Ok(path)
}

fn state_file_path() -> anyhow::Result<PathBuf> {
    Ok(validated_home_dir()?.join(".config/pincer-cli/state.json"))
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

        #[cfg(unix)]
        {
            use std::os::unix::fs::{symlink, PermissionsExt};
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "state file should have 0600 permissions");

            let link = dir.join("link.json");
            symlink(&path, &link).unwrap();
            assert!(write_atomic(&link, "{}").is_err());
            assert!(super::read_bounded_file(&link, 1024).is_err());
            // Config reader allows symlinked dotfiles while still bounding size and regular-file type.
            assert_eq!(
                super::read_bounded_config_file(&link, 1024).unwrap(),
                "{\"value\":2}"
            );
        }

        assert!(super::read_bounded_file(&path, 4).is_err());
        assert!(super::read_bounded_file(&dir, 1024).is_err());
        assert!(super::read_bounded_config_file(&dir, 1024).is_err());

        fs::remove_dir_all(&dir).unwrap();
    }
}
