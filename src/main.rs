use anyhow::Result;
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use pincer_cli::api;
use pincer_cli::app::{
    osc52_clipboard_sequence, App, ListSource, NavMode, Overlay, StatusLevel, View,
    INLINE_IMAGE_MAX_COLS, INLINE_IMAGE_MAX_ROWS,
};
use pincer_cli::cache;
use pincer_cli::config::{self, ListDensity};
use pincer_cli::keymap::{KeyAction, KeyContext, Keymap};
use pincer_cli::settings;
use pincer_cli::state;
use pincer_cli::ui;
use pincer_cli::worker::WorkerPool;
use ratatui::{backend::CrosstermBackend, layout::Size, Terminal};
use ratatui_image::{picker::Picker, sliced::SlicedProtocol, Resize};
use std::collections::HashSet;
use std::io::{self, IsTerminal, Write};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use std::time::Instant;

/// Bounded worker pool for user-driven fetches (stories, comments, articles, search).
fn interactive_pool() -> &'static WorkerPool {
    static POOL: OnceLock<WorkerPool> = OnceLock::new();
    POOL.get_or_init(|| WorkerPool::new("pincer-io", 6, 32))
}

/// Bounded worker pool for speculative background tasks (prefetch, keepalive,
/// hover previews, and inline article images) so background work never starves
/// interactive fetches or spawns unbounded OS threads.
fn background_pool() -> &'static WorkerPool {
    static POOL: OnceLock<WorkerPool> = OnceLock::new();
    POOL.get_or_init(|| WorkerPool::new("pincer-bg", 4, 48))
}

const MAX_SEARCH_INPUT_CHARS: usize = 256;

/// Original tmux pane `allow-passthrough` value captured before `ratatui-image`
/// may toggle it, so `TerminalRestore` can restore pane isolation on exit.
static SAVED_TMUX_PASSTHROUGH: Mutex<Option<Option<String>>> = Mutex::new(None);

fn snapshot_tmux_passthrough_once() {
    if std::env::var_os("TMUX").is_none() {
        return;
    }
    let Ok(mut guard) = SAVED_TMUX_PASSTHROUGH.lock() else {
        return;
    };
    if guard.is_some() {
        return;
    }
    let current = Command::new("tmux")
        .args(["show-options", "-p", "-v", "allow-passthrough"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    *guard = Some(current);
}

fn restore_tmux_passthrough() {
    let saved = SAVED_TMUX_PASSTHROUGH
        .lock()
        .ok()
        .and_then(|mut g| g.take());
    let Some(original) = saved else {
        return;
    };
    match original {
        Some(val) => {
            let _ = Command::new("tmux")
                .args(["set-option", "-p", "allow-passthrough", &val])
                .output();
        }
        None => {
            let _ = Command::new("tmux")
                .args(["set-option", "-p", "-u", "allow-passthrough"])
                .output();
        }
    }
}

/// Ensures raw mode is disabled if a pre-TUI `Picker::from_query_stdio()` probe
/// fails or unwinds before `TerminalRestore` is constructed.
struct RawModeProbeGuard {
    active: bool,
}

impl Drop for RawModeProbeGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = disable_raw_mode();
        }
    }
}

const ALL_FEEDS: [api::Feed; 4] = [
    api::Feed::Hottest,
    api::Feed::Newest,
    api::Feed::HnTop,
    api::Feed::HnNew,
];

struct CommentsLoadResult {
    request_id: u64,
    feed: api::Feed,
    short_id: String,
    stage: CommentsLoadStage,
    result: Result<api::StoryDetail, String>,
    elapsed_ms: u128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommentsLoadStage {
    Partial,
    Final,
}

struct StoriesLoadResult {
    request_id: u64,
    feed: api::Feed,
    requested_page: u32,
    resolved_page: u32,
    fell_back_to_first_page: bool,
    result: Result<Vec<api::Story>, String>,
    batch_complete: bool,
}

struct StoriesPrefetchResult {
    feed: api::Feed,
    page: u32,
    stories: Vec<api::Story>,
}

struct ArticleLoadResult {
    request_id: u64,
    feed: api::Feed,
    short_id: String,
    result: Result<api::ArticleText, String>,
    elapsed_ms: u128,
}

struct ArticleImageLoadResult {
    request_id: u64,
    feed: api::Feed,
    short_id: String,
    image_idx: usize,
    url: String,
    result: Result<(image::DynamicImage, Option<SlicedProtocol>, u16), String>,
}

struct GlobalSearchResult {
    request_id: u64,
    query: String,
    result: Result<Vec<api::Story>, String>,
}

struct PreviewCommentsResult {
    feed: api::Feed,
    short_id: String,
    detail: Option<api::StoryDetail>,
    is_full: bool,
}

/// Input-related settings bundled to keep the key handler signature small.
#[derive(Clone, Copy)]
struct InputConfig {
    keymap: Keymap,
    settings: settings::RuntimeSettings,
}

/// Session selection to restore once the first feed page arrives.
struct RestoredState {
    selection: Option<usize>,
    story: Option<String>,
}

/// Restores the terminal on normal exit and during panic unwinding.
struct TerminalRestore;

impl Drop for TerminalRestore {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        restore_tmux_passthrough();
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        match args[1].as_str() {
            "--version" | "-V" => {
                println!("pincer-cli {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!(
                    "pincer-cli {} — terminal client for Lobsters and Hacker News\n\nUsage: pincer-cli [OPTIONS]\n\nOptions:\n  --version, -V  Print version\n  --help, -h     Print help",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            _ => {}
        }
    }

    let mut app = App::new();
    let loaded_config = match config::load_config() {
        Ok(cfg) => cfg,
        Err(e) => {
            app.push_startup_warning(format!(
                "Config load warning: {}",
                api::sanitize_single_line_text(&e.to_string())
            ));
            None
        }
    };
    let (keymap, settings) = settings::resolve(&mut app, loaded_config.as_ref());
    app.high_contrast = settings.high_contrast;
    app.theme = settings.theme;
    app.list_density = settings.density;
    app.images_enabled = settings.images;
    app.split_pane = settings.split_pane;
    api::set_runtime_config(api::ApiRuntimeConfig {
        connect_timeout_ms: settings.connect_timeout_ms,
        request_timeout_ms: settings.request_timeout_ms,
        retry_attempts: settings.retry_attempts,
        retry_backoff_ms: settings.retry_backoff_ms,
        hn_comments_fetch_concurrency: settings.hn_comments_fetch_concurrency,
    });
    app.feed = settings.startup_feed;
    app.page = settings.startup_page;

    // Detect terminal graphics protocol only when images are enabled and stdio
    // is a real TTY. When images are disabled we leave `app.picker` as `None`
    // so `Picker::halfblocks()` never invokes `tmux set -p allow-passthrough on`.
    let picker_probed = settings.images && io::stdin().is_terminal() && io::stdout().is_terminal();
    if picker_probed {
        snapshot_tmux_passthrough_once();
        let mut probe_guard = RawModeProbeGuard { active: true };
        let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
        probe_guard.active = false;
        let _ = disable_raw_mode();
        app.set_image_picker(picker);
    }

    let result = {
        enable_raw_mode()?;
        let _terminal_restore = TerminalRestore;
        let mut stdout = io::stdout();
        execute!(
            stdout,
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste
        )?;
        let backend = CrosstermBackend::new(stdout);
        let mut terminal = Terminal::new(backend)?;

        let mut restored_selection: Option<usize> = None;
        let mut restored_story: Option<String> = None;
        let mut recent_story_keys: Vec<String> = Vec::new();
        match state::load_state() {
            Ok(Some(saved)) => {
                if settings.restore_feed_page {
                    app.feed = saved.feed;
                    app.page = saved.page.clamp(1, 1_000);
                }
                restored_selection = Some(saved.selected);
                restored_story = saved.selected_story;
                app.hide_read = saved.hide_read;
                recent_story_keys = saved.recent_story_keys;
                recent_story_keys.truncate(10);
                app.load_read_history(saved.read_stories);
                app.load_bookmarks(saved.bookmarks);
                if !settings.density_explicit {
                    app.list_density = saved.list_density;
                }
                if !settings.split_pane_explicit {
                    app.split_pane = saved.split_pane;
                }
            }
            Ok(None) => {}
            Err(e) => {
                app.push_startup_warning(format!(
                    "State load warning: {}",
                    api::sanitize_single_line_text(&e.to_string())
                ));
            }
        }
        // Preload recently viewed comments from disk.
        for key in &recent_story_keys {
            let Some((feed, short_id)) = parse_story_key(key) else {
                continue;
            };
            if let Some(detail) = cache::load_comments_from_disk(feed, short_id) {
                app.cache_story_detail(feed, short_id.to_string(), detail);
            }
        }
        app.recent_story_keys = recent_story_keys;
        let (comments_tx, comments_rx) = mpsc::channel::<CommentsLoadResult>();
        run(
            &mut terminal,
            &mut app,
            keymap,
            &comments_tx,
            &comments_rx,
            RestoredState {
                selection: restored_selection,
                story: restored_story,
            },
            settings,
        )
    };
    // `_terminal_restore` has already left the alternate screen and disabled
    // raw mode before any shutdown warning is written to stderr.
    if let Err(e) = persist_state(&app) {
        eprintln!(
            "Failed to save state: {}",
            api::sanitize_single_line_text(&e.to_string())
        );
    }

    result
}

fn probe_image_picker_live(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> Option<Picker> {
    snapshot_tmux_passthrough_once();
    let _ = execute!(
        terminal.backend_mut(),
        DisableBracketedPaste,
        DisableMouseCapture
    );
    let _ = disable_raw_mode();
    let picker = Picker::from_query_stdio().ok();
    let _ = enable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        EnableMouseCapture,
        EnableBracketedPaste
    );
    let _ = terminal.clear();
    picker
}

fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    keymap: Keymap,
    comments_tx: &Sender<CommentsLoadResult>,
    comments_rx: &Receiver<CommentsLoadResult>,
    restored: RestoredState,
    settings: settings::RuntimeSettings,
) -> Result<()> {
    let mut picker_probed =
        settings.images && io::stdin().is_terminal() && io::stdout().is_terminal();
    let RestoredState {
        selection: restored_selection,
        story: restored_story,
    } = restored;
    let (stories_tx, stories_rx) = mpsc::channel::<StoriesLoadResult>();
    let (prefetch_tx, prefetch_rx) = mpsc::channel::<StoriesPrefetchResult>();
    let (article_tx, article_rx) = mpsc::channel::<ArticleLoadResult>();
    let (image_tx, image_rx) = mpsc::channel::<ArticleImageLoadResult>();
    let (search_tx, search_rx) = mpsc::channel::<GlobalSearchResult>();
    let (preview_tx, preview_rx) = mpsc::channel::<PreviewCommentsResult>();
    // Seed cache from disk so stale-while-revalidate has data on startup.
    // Also pre-populate feed states so the first Tab to any feed is instant.
    for feed in [
        api::Feed::Hottest,
        api::Feed::Newest,
        api::Feed::HnTop,
        api::Feed::HnNew,
    ] {
        if let Some(disk) = cache::load_stories_from_disk(feed, 1) {
            app.cache_stories_entry(feed, 1, disk);
        }
        app.seed_feed_state(feed);
    }
    refresh_stories(
        app,
        &stories_tx,
        &prefetch_tx,
        true,
        settings.prefetch_max_pages,
    );
    if !app.startup_warnings.is_empty() {
        let joined = app.startup_warnings.join(" | ");
        app.set_status(StatusLevel::Warning, joined);
    }
    // Background preload: start fetching all feeds' subsequent pages so
    // Tab is instant and scroll-triggered lookahead finds them cached.
    // For the current feed, pages 1-4 are already loading via
    // refresh_stories above, so we start from page 5.
    for feed in ALL_FEEDS {
        if feed == app.feed {
            // Deep preload for current feed (pages 5..max)
            let count = settings
                .prefetch_max_pages
                .saturating_sub(5)
                .saturating_add(1);
            ensure_feed_prefetch(app, feed, &prefetch_tx, 5, count);
        } else {
            // Only keep page 2 warm for other tabs — page 1 is already cached from disk.
            // Prioritize freshness over depth so Tab switches are instant.
            ensure_feed_prefetch(app, feed, &prefetch_tx, 2, 1);
        }
    }
    let mut pending_restored_selection = restored_selection;
    let mut pending_restored_story = restored_story;
    let mut last_keepalive = Instant::now();
    let mut last_tab_top_refresh = Instant::now();
    let mut last_autosave = Instant::now();
    let mut state_dirty = false;
    let mut preview_last_key: Option<String> = None;
    let mut preview_settled_at = Instant::now();
    let mut preview_in_flight: HashSet<String> = HashSet::new();
    let mut tab_refresh_in_flight: HashSet<api::Feed> = HashSet::new();

    loop {
        app.tick_frame();
        apply_stories_load_results(app, &stories_rx, &prefetch_tx, settings.prefetch_max_pages);
        // Fire queued refresh now that loading finished
        if app.pending_refresh && !app.stories_loading {
            app.pending_refresh = false;
            if app.nav_mode == NavMode::Infinite {
                app.reset_stories();
            } else {
                app.invalidate_feed_story_cache(app.feed);
            }
            refresh_stories(
                app,
                &stories_tx,
                &prefetch_tx,
                false,
                settings.prefetch_max_pages,
            );
        }
        // Silent keepalive: re-fetch current page every 60s while not loading
        if app.nav_mode != NavMode::Infinite
            && app.is_feed_view()
            && !app.stories_loading
            && !app.stories.is_empty()
            && last_keepalive.elapsed() > Duration::from_secs(60)
        {
            last_keepalive = Instant::now();
            app.invalidate_page_cache(app.feed, app.page);
            refresh_stories(
                app,
                &stories_tx,
                &prefetch_tx,
                false,
                settings.prefetch_max_pages,
            );
        }
        // Keep other tabs' page 1 fresh every 30s so Tab switches always show fresh content.
        // Uses the prefetch channel (no request-id matching) — just silently updates the cache.
        if last_tab_top_refresh.elapsed() > Duration::from_secs(30) && !app.stories_loading {
            last_tab_top_refresh = Instant::now();
            for feed in ALL_FEEDS {
                if feed == app.feed || tab_refresh_in_flight.contains(&feed) {
                    continue;
                }
                let stale = app.cached_stories(feed, 1).is_none_or(|c| !c.is_fresh());
                if stale {
                    let sender = prefetch_tx.clone();
                    let queued = background_pool().try_spawn(move || {
                        let stories = match fetch_stories_with_fallback(feed, 1) {
                            (_, _, Ok(stories)) => stories,
                            _ => Vec::new(),
                        };
                        let _ = sender.send(StoriesPrefetchResult {
                            feed,
                            page: 1,
                            stories,
                        });
                    });
                    if queued {
                        tab_refresh_in_flight.insert(feed);
                    }
                }
            }
        }
        apply_prefetch_results(app, &prefetch_rx, &mut tab_refresh_in_flight);
        // Auto-preload: chain pages in infinite mode without waiting for scroll.
        if app.should_preload_next_page(settings.prefetch_max_pages) {
            app.page = app.page.saturating_add(1);
            refresh_stories(
                app,
                &stories_tx,
                &prefetch_tx,
                true,
                settings.prefetch_max_pages,
            );
        }
        if !app.stories_loading {
            let visible = app.visible_story_count();
            if visible > 0
                && (pending_restored_story.is_some() || pending_restored_selection.is_some())
            {
                let fallback = pending_restored_selection.unwrap_or(0);
                app.restore_selection(pending_restored_story.as_deref(), fallback);
                pending_restored_story = None;
                pending_restored_selection = None;
                app.mark_needs_redraw();
            }
        }
        if state_dirty && last_autosave.elapsed() >= Duration::from_secs(5) {
            last_autosave = Instant::now();
            state_dirty = false;
            if let Err(error) = persist_state(app) {
                app.status = format!(
                    "State save warning: {}",
                    api::sanitize_single_line_text(&error.to_string())
                );
                app.mark_needs_redraw();
            }
        }
        apply_comments_load_results(app, comments_rx);
        apply_article_load_results(app, &article_rx, &image_tx);
        apply_article_image_results(app, &image_rx);
        apply_global_search_results(app, &search_rx);
        apply_preview_results(app, &preview_rx, &mut preview_in_flight);

        // Debounced live preview fetch for split-pane mode (~300ms dwell).
        if app.split_pane && matches!(app.current_view(), View::List) {
            let current_key = app.selected_story().map(|s| s.key());
            if current_key != preview_last_key {
                preview_last_key = current_key;
                preview_settled_at = Instant::now();
            } else if let Some(story) = app.selected_story().cloned() {
                let key = story.key();
                let needs_fetch = story.description_plain.trim().is_empty()
                    && story.comment_count > 0
                    && !matches!(story.feed.source(), Some(api::Source::Rss) | None)
                    && app
                        .cached_preview_detail(story.feed, &story.short_id)
                        .is_none()
                    && app.cached_article(story.feed, &story.short_id).is_none()
                    && !preview_in_flight.contains(&key)
                    && preview_in_flight.len() < 4
                    && preview_settled_at.elapsed() >= Duration::from_millis(300);
                if needs_fetch {
                    let sender = preview_tx.clone();
                    let feed = story.feed;
                    let short_id = story.short_id.clone();
                    let queued = background_pool().try_spawn(move || {
                        let is_full = matches!(feed.source(), Some(api::Source::Lobsters));
                        let detail = api::fetch_story_detail_preview(feed, &short_id, 6).ok();
                        let _ = sender.send(PreviewCommentsResult {
                            feed,
                            short_id,
                            detail,
                            is_full,
                        });
                    });
                    if queued {
                        preview_in_flight.insert(key);
                    }
                }
            }
        }

        app.clear_expired_toast();
        if app.is_quitting() {
            break;
        }

        let loading = app.stories_loading
            || app.comments_loading
            || app.background_refreshing
            || app.article_loading
            || app.article_images_loading()
            || app.global_search_loading
            || app.active_toast().is_some();
        let poll_duration = if loading {
            Duration::from_millis(80)
        } else {
            Duration::from_millis(200)
        };

        let had_input = event::poll(poll_duration)?;
        if had_input {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                    {
                        app.request_quit();
                        continue;
                    }
                    if key
                        .modifiers
                        .intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META)
                    {
                        continue;
                    }
                    let allow_alt_symbol = app.is_search_mode()
                        && matches!(key.code, KeyCode::Char(ch) if !ch.is_control());
                    if key.modifiers.contains(KeyModifiers::CONTROL) {
                        // Allow AltGr (Ctrl+Alt) printable symbols in search mode.
                        if !(allow_alt_symbol && key.modifiers.contains(KeyModifiers::ALT)) {
                            continue;
                        }
                    } else if key.modifiers.contains(KeyModifiers::ALT) && !allow_alt_symbol {
                        continue;
                    }
                    // If the user started with `images = false` and activates
                    // images or the lightbox in Article view, probe the
                    // terminal graphics protocol once before fetching images.
                    if !picker_probed
                        && matches!(app.current_view(), View::Article)
                        && !app.is_search_mode()
                        && matches!(app.active_overlay(), Overlay::None | Overlay::ImageLightbox)
                        && io::stdin().is_terminal()
                        && io::stdout().is_terminal()
                    {
                        let action = keymap.action_for(KeyContext::Article, key.code);
                        let activating_images = (matches!(action, Some(KeyAction::ToggleImages))
                            && !app.images_enabled)
                            || (matches!(action, Some(KeyAction::ToggleImageLightbox))
                                && !app.article_images.is_empty());
                        if activating_images {
                            picker_probed = true;
                            if let Some(picker) = probe_image_picker_live(terminal) {
                                app.set_image_picker(picker);
                            }
                        }
                    }
                    handle_key(
                        app,
                        key.code,
                        &stories_tx,
                        &prefetch_tx,
                        comments_tx,
                        &article_tx,
                        &image_tx,
                        &search_tx,
                        InputConfig { keymap, settings },
                    );
                    state_dirty = true;
                    // Reload after mode toggle
                    if app.needs_initial_load {
                        app.needs_initial_load = false;
                        refresh_stories(
                            app,
                            &stories_tx,
                            &prefetch_tx,
                            false,
                            settings.prefetch_max_pages,
                        );
                    }
                    // Infinite scroll: preload next page when approaching bottom
                    if app.needs_more_stories() {
                        app.page = app.page.saturating_add(1);
                        refresh_stories(
                            app,
                            &stories_tx,
                            &prefetch_tx,
                            true,
                            settings.prefetch_max_pages,
                        );
                    }
                }
                Event::Mouse(mouse) => {
                    let mutates_state = matches!(
                        mouse.kind,
                        MouseEventKind::Down(MouseButton::Left)
                            | MouseEventKind::ScrollUp
                            | MouseEventKind::ScrollDown
                    );
                    handle_mouse(
                        app,
                        mouse,
                        &stories_tx,
                        &prefetch_tx,
                        comments_tx,
                        &article_tx,
                        &image_tx,
                        settings,
                    );
                    if mutates_state {
                        state_dirty = true;
                    }
                    if app.needs_more_stories() {
                        app.page = app.page.saturating_add(1);
                        refresh_stories(
                            app,
                            &stories_tx,
                            &prefetch_tx,
                            true,
                            settings.prefetch_max_pages,
                        );
                    }
                }
                Event::Paste(text) => {
                    if app.is_search_mode() && !app.is_help_visible() {
                        let cleaned = api::sanitize_single_line_text(&text);
                        let current_chars = app.search_input.chars().count();
                        let remaining = MAX_SEARCH_INPUT_CHARS.saturating_sub(current_chars);
                        if remaining > 0 && !cleaned.is_empty() {
                            app.search_input.extend(cleaned.chars().take(remaining));
                            if !app.is_global_search_input()
                                && matches!(app.current_view(), View::List)
                            {
                                app.sync_live_list_search();
                            }
                            app.mark_needs_redraw();
                        }
                    }
                }
                Event::Resize(_, _) => {
                    app.mark_needs_redraw();
                }
                _ => {}
            }
        }

        if had_input || app.needs_redraw() || loading {
            terminal.draw(|f| ui::draw(f, app))?;
            app.consume_redraw();
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_key(
    app: &mut App,
    code: KeyCode,
    stories_tx: &Sender<StoriesLoadResult>,
    prefetch_tx: &Sender<StoriesPrefetchResult>,
    comments_tx: &Sender<CommentsLoadResult>,
    article_tx: &Sender<ArticleLoadResult>,
    image_tx: &Sender<ArticleImageLoadResult>,
    search_tx: &Sender<GlobalSearchResult>,
    config: InputConfig,
) {
    let keymap = config.keymap;
    let settings = config.settings;
    match app.active_overlay() {
        Overlay::Help => {
            match code {
                KeyCode::Esc | KeyCode::Char('?') => app.toggle_help(),
                KeyCode::Char('q') => app.request_quit(),
                _ => {}
            }
            return;
        }
        Overlay::ThemePicker => {
            match code {
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('T') | KeyCode::Tab => {
                    let next = app.step_theme_picker(1);
                    app.status = format!("Preview theme: {}", next.as_str());
                }
                KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                    let prev = app.step_theme_picker(-1);
                    app.status = format!("Preview theme: {}", prev.as_str());
                }
                KeyCode::Enter => {
                    let chosen = app.confirm_theme_picker();
                    let label = format!("Theme: {}", chosen.as_str());
                    app.set_status(StatusLevel::Success, label.clone());
                    app.show_toast(StatusLevel::Success, label);
                }
                KeyCode::Esc | KeyCode::Backspace => {
                    let restored = app.cancel_theme_picker();
                    app.set_status(StatusLevel::Info, format!("Theme: {}", restored.as_str()));
                }
                KeyCode::Char('q') => app.request_quit(),
                _ => {}
            }
            return;
        }
        Overlay::LinkPicker => {
            match code {
                KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('L') => app.close_link_picker(),
                KeyCode::Down | KeyCode::Char('j') => app.move_link_picker(1),
                KeyCode::Up | KeyCode::Char('k') => app.move_link_picker(-1),
                KeyCode::Enter | KeyCode::Char('o') => {
                    if let Some(link) = app.selected_picker_link().cloned() {
                        app.close_link_picker();
                        open_web_url(
                            app,
                            &link.url,
                            "Opened link in browser",
                            "Error opening link",
                        );
                    }
                }
                KeyCode::Char('a') => {
                    if let Some(link) = app.selected_picker_link().cloned() {
                        app.close_link_picker();
                        open_url_in_article_reader(
                            app,
                            &link.label,
                            &link.url,
                            article_tx,
                            image_tx,
                        );
                    }
                }
                KeyCode::Char('y') => {
                    if let Some(link) = app.selected_picker_link().cloned() {
                        copy_url_to_clipboard(app, &link.url, "link URL");
                    }
                }
                KeyCode::Char('q') => app.request_quit(),
                _ => {}
            }
            return;
        }
        Overlay::ImageLightbox => {
            match code {
                KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('i') => {
                    app.close_image_lightbox()
                }
                KeyCode::Left
                | KeyCode::Char('h')
                | KeyCode::Up
                | KeyCode::Char('k')
                | KeyCode::Char('[') => app.step_image_lightbox(-1),
                KeyCode::Right
                | KeyCode::Char('l')
                | KeyCode::Down
                | KeyCode::Char('j')
                | KeyCode::Char(']')
                | KeyCode::Char(' ') => app.step_image_lightbox(1),
                KeyCode::Char('o') => {
                    if let Some(img) = app.article_images.get(app.image_lightbox_index).cloned() {
                        open_web_url(
                            app,
                            &img.url,
                            "Opened image in browser",
                            "Error opening image",
                        );
                    }
                }
                KeyCode::Char('y') => {
                    if let Some(img) = app.article_images.get(app.image_lightbox_index).cloned() {
                        copy_url_to_clipboard(app, &img.url, "image URL");
                    }
                }
                KeyCode::Char('q') => app.request_quit(),
                _ => {}
            }
            return;
        }
        Overlay::None => {}
    }

    if app.is_search_mode() {
        let is_global = app.is_global_search_input();
        match keymap.action_for(KeyContext::Search, code) {
            Some(KeyAction::SearchCancel) => {
                if is_global {
                    app.cancel_global_search();
                } else {
                    match app.current_view() {
                        View::List => app.clear_list_search(),
                        View::Article => app.clear_article_search(),
                        View::Comments => app.clear_search_mode(),
                    }
                }
            }
            Some(KeyAction::SearchApply) => {
                if is_global {
                    let query = app.search_input.trim().to_string();
                    if query.is_empty() {
                        app.cancel_global_search();
                    } else {
                        start_global_hn_search(app, query, search_tx);
                    }
                } else {
                    match app.current_view() {
                        View::List => app.apply_list_search(),
                        View::Article => app.apply_article_search(),
                        View::Comments => app.apply_search(),
                    }
                }
            }
            Some(KeyAction::SearchBackspace) => {
                app.search_input.pop();
                if !is_global && matches!(app.current_view(), View::List) {
                    app.sync_live_list_search();
                }
            }
            _ if matches!(code, KeyCode::Char(_)) => {
                if let KeyCode::Char(ch) = code {
                    if app.search_input.chars().count() < MAX_SEARCH_INPUT_CHARS
                        && !ch.is_control()
                        && !('\u{0080}'..='\u{009f}').contains(&ch)
                        && (ch == ' ' || !api::sanitize_terminal_text(&ch.to_string()).is_empty())
                    {
                        app.search_input.push(ch);
                        if !is_global && matches!(app.current_view(), View::List) {
                            app.sync_live_list_search();
                        }
                    }
                }
            }
            _ => {}
        }
        return;
    }

    let context = match app.current_view() {
        View::List => KeyContext::List,
        View::Comments => KeyContext::Comments,
        View::Article => KeyContext::Article,
    };

    let Some(action) = keymap.action_for(context, code) else {
        return;
    };

    if app.stories_loading
        && matches!(app.current_view(), View::List)
        && !matches!(
            action,
            KeyAction::Quit
                | KeyAction::ToggleHelp
                | KeyAction::Escape
                | KeyAction::ToggleProfiling
                | KeyAction::ToggleNavMode
                | KeyAction::CycleTheme
                | KeyAction::ToggleDensity
                | KeyAction::ToggleSplitPane
                | KeyAction::PreviewScrollDown
                | KeyAction::PreviewScrollUp
                | KeyAction::CopyLink
                | KeyAction::StartSearch
                | KeyAction::StartGlobalSearch
                | KeyAction::CycleFeed
                | KeyAction::SelectFeed(_)
                | KeyAction::ToggleHideRead
                | KeyAction::ToggleBookmarksView
                | KeyAction::Refresh
        )
        && !(app.nav_mode == NavMode::Infinite
            && matches!(action, KeyAction::MoveDown | KeyAction::MoveUp))
    {
        return;
    }

    match action {
        KeyAction::ToggleHelp => app.toggle_help(),
        KeyAction::ToggleProfiling => {
            app.toggle_profiling();
            app.status = if app.profiling_enabled {
                String::from("Profiling mode enabled")
            } else {
                String::from("Profiling mode disabled")
            };
        }
        KeyAction::ToggleNavMode => app.toggle_nav_mode(),
        KeyAction::CycleTheme => {
            app.open_theme_picker();
            app.status = format!("Theme picker ({} active)", app.theme.as_str());
        }
        KeyAction::ToggleDensity => {
            if matches!(app.current_view(), View::List) {
                let next = app.toggle_list_density();
                app.status = format!("List density: {}", next.as_str());
                app.show_toast(StatusLevel::Info, format!("Density: {}", next.as_str()));
            }
        }
        KeyAction::ToggleSplitPane => {
            if matches!(app.current_view(), View::List) {
                let enabled = app.toggle_split_pane();
                app.status = if enabled {
                    String::from("Split-pane preview enabled (wide terminals)")
                } else {
                    String::from("Split-pane preview disabled")
                };
                app.show_toast(
                    StatusLevel::Info,
                    if enabled {
                        "Split preview: on"
                    } else {
                        "Split preview: off"
                    },
                );
            }
        }
        KeyAction::PreviewScrollDown => {
            if matches!(app.current_view(), View::List) && app.split_pane {
                app.scroll_preview(3);
            }
        }
        KeyAction::PreviewScrollUp => {
            if matches!(app.current_view(), View::List) && app.split_pane {
                app.scroll_preview(-3);
            }
        }
        KeyAction::StartGlobalSearch => {
            if matches!(app.current_view(), View::List) {
                app.start_global_search();
            }
        }
        KeyAction::OpenLinkPicker => {
            if matches!(app.current_view(), View::Comments | View::Article)
                && !app.open_link_picker()
            {
                app.status = String::from("No links found here");
            }
        }
        KeyAction::CopyLink => copy_current_link(app),
        KeyAction::Quit => app.request_quit(),
        KeyAction::Escape => {
            if app.is_help_visible() {
                app.toggle_help();
            } else if matches!(app.current_view(), View::Comments | View::Article) {
                app.return_to_list();
                app.status = String::from("Ready");
            } else if app.list_search_query.is_some() {
                app.clear_list_search();
                app.status = String::from("Cleared list filter");
            } else if app.is_global_search_view() {
                app.leave_global_search_view();
                app.status = format!("Showing {}", app.feed.label());
            } else if app.is_bookmarks_view() {
                app.toggle_bookmarks_view();
                app.status = format!("Showing {}", app.feed.label());
            } else {
                app.request_quit();
            }
        }
        KeyAction::MoveDown => app.move_selection(1),
        KeyAction::MoveUp => app.move_selection(-1),
        KeyAction::JumpTop => app.jump_top(),
        KeyAction::JumpBottom => app.jump_bottom(),
        KeyAction::Refresh => {
            if matches!(app.current_view(), View::List) {
                match app.list_source {
                    ListSource::Bookmarks => {
                        app.set_status(
                            StatusLevel::Info,
                            "Bookmarks are stored locally; press B to return to the feed",
                        );
                    }
                    ListSource::GlobalSearch => {
                        if let Some(query) = app.global_search_query.clone() {
                            app.global_search_loading = false;
                            start_global_hn_search(app, query, search_tx);
                        }
                    }
                    ListSource::Feed if app.stories_loading => {
                        app.pending_refresh = true;
                        app.set_status(StatusLevel::Loading, "Refresh queued…");
                    }
                    ListSource::Feed => {
                        if app.nav_mode == NavMode::Infinite {
                            app.reset_stories();
                        } else {
                            app.invalidate_feed_story_cache(app.feed);
                        }
                        refresh_stories(
                            app,
                            stories_tx,
                            prefetch_tx,
                            false,
                            settings.prefetch_max_pages,
                        );
                    }
                }
            } else if matches!(app.current_view(), View::Article) {
                refresh_current_article(app, article_tx, image_tx);
            } else {
                refresh_current_comments(app, comments_tx, settings);
            }
        }
        KeyAction::NextPage => {
            if matches!(app.current_view(), View::List) {
                if !app.is_feed_view() {
                    // Bookmarks and global search are static lists; paging does not apply.
                } else if app.nav_mode == NavMode::Infinite {
                    let visible = app.visible_story_count();
                    let jump = 25.min(visible.saturating_sub(1));
                    app.selected = (app.selected + jump).min(visible.saturating_sub(1));
                    // Preload if we jumped near the bottom
                    if app.selected + 15 >= visible && !app.stories_loading {
                        app.page = app.page.saturating_add(1);
                        app.status = String::from("Preloading more stories...");
                        refresh_stories(
                            app,
                            stories_tx,
                            prefetch_tx,
                            true,
                            settings.prefetch_max_pages,
                        );
                    }
                } else {
                    app.next_page();
                    refresh_stories(
                        app,
                        stories_tx,
                        prefetch_tx,
                        true,
                        settings.prefetch_max_pages,
                    );
                }
            } else if matches!(app.current_view(), View::Article) {
                app.article_page(1);
            } else {
                app.page_comments(true);
            }
        }
        KeyAction::PrevPage => {
            if matches!(app.current_view(), View::List) {
                if !app.is_feed_view() {
                    // No paging in bookmarks or global search view.
                } else if app.nav_mode == NavMode::Infinite {
                    app.selected = app.selected.saturating_sub(25);
                } else {
                    app.prev_page();
                    refresh_stories(
                        app,
                        stories_tx,
                        prefetch_tx,
                        true,
                        settings.prefetch_max_pages,
                    );
                }
            } else if matches!(app.current_view(), View::Article) {
                app.article_page(-1);
            } else {
                app.page_comments(false);
            }
        }
        KeyAction::CycleFeed => {
            if matches!(app.current_view(), View::List) {
                if app.is_bookmarks_view() {
                    app.toggle_bookmarks_view();
                } else if app.is_global_search_view() {
                    app.leave_global_search_view();
                }
                activate_feed(app, app.feed.cycle(), stories_tx, prefetch_tx, settings);
            }
        }
        KeyAction::SelectFeed(index) => {
            if matches!(app.current_view(), View::List) {
                if let Some(feed) = api::Feed::from_tab_index(index as usize) {
                    if app.is_bookmarks_view() {
                        app.toggle_bookmarks_view();
                    } else if app.is_global_search_view() {
                        app.leave_global_search_view();
                    }
                    activate_feed(app, feed, stories_tx, prefetch_tx, settings);
                }
            }
        }
        KeyAction::ToggleHideRead => {
            if matches!(app.current_view(), View::List) && !app.is_bookmarks_view() {
                let hiding = app.toggle_hide_read();
                app.status = if hiding {
                    format!(
                        "Hiding read stories ({} unread visible)",
                        app.visible_story_count()
                    )
                } else {
                    String::from("Showing read and unread stories")
                };
                app.show_toast(
                    StatusLevel::Info,
                    if hiding {
                        "Unread filter: on"
                    } else {
                        "Unread filter: off"
                    },
                );
            }
        }
        KeyAction::ToggleBookmark => {
            if matches!(app.current_view(), View::List) {
                match app.toggle_selected_bookmark() {
                    Some(true) => {
                        app.status = format!("Saved story ({} bookmarked)", app.bookmarks.len());
                        app.show_toast(StatusLevel::Success, "★ Saved story");
                    }
                    Some(false) => {
                        app.status =
                            format!("Removed bookmark ({} bookmarked)", app.bookmarks.len());
                        app.show_toast(StatusLevel::Info, "Removed bookmark");
                    }
                    None => app.status = String::from("No story selected"),
                }
            }
        }
        KeyAction::ToggleBookmarksView => {
            if matches!(app.current_view(), View::List) {
                if app.toggle_bookmarks_view() {
                    app.status = format!("Bookmarks ({} saved)", app.bookmarks.len());
                } else {
                    app.status = format!("Showing {}", app.feed.label());
                }
            }
        }
        KeyAction::OpenComments => {
            if matches!(app.current_view(), View::List) {
                if app
                    .selected_story()
                    .is_some_and(|s| matches!(s.feed.source(), Some(api::Source::Rss)))
                {
                    open_article(app, article_tx, image_tx);
                } else {
                    open_comments(app, comments_tx, settings);
                }
            }
        }
        KeyAction::OpenArticle => {
            if matches!(app.current_view(), View::List) {
                open_article(app, article_tx, image_tx);
            }
        }
        KeyAction::ToggleImageLightbox => {
            if matches!(app.current_view(), View::Article) {
                if app.article_images.is_empty() {
                    app.status = String::from("No images found in this article");
                } else if app.toggle_image_lightbox() {
                    start_article_image_fetches(app, image_tx);
                }
            }
        }
        KeyAction::ToggleImages => {
            if matches!(app.current_view(), View::Article) {
                let enabled = app.toggle_images_enabled();
                if enabled {
                    start_article_image_fetches(app, image_tx);
                    app.status = format!("Article images enabled ({})", app.image_protocol_label());
                    app.show_toast(
                        StatusLevel::Info,
                        format!("Images: on ({})", app.image_protocol_label()),
                    );
                } else {
                    app.status = String::from("Article images disabled");
                    app.show_toast(StatusLevel::Info, "Images: off");
                }
            }
        }
        KeyAction::OpenStoryLink => open_main_link(app),
        KeyAction::OpenCommentsThread => open_comments_in_browser(app),
        KeyAction::OpenCommentPermalink => {
            if matches!(app.current_view(), View::Comments) {
                open_comment_permalink(app);
            }
        }
        KeyAction::ToggleCommentCollapse => {
            if matches!(app.current_view(), View::Comments) {
                app.toggle_selected_comment_collapsed();
            }
        }
        KeyAction::NextRootComment => {
            if matches!(app.current_view(), View::Comments) && !app.next_root_comment() {
                app.status = String::from("Already at last top-level comment");
            }
        }
        KeyAction::PrevRootComment => {
            if matches!(app.current_view(), View::Comments) && !app.prev_root_comment() {
                app.status = String::from("Already at first top-level comment");
            }
        }
        KeyAction::ParentComment => {
            if matches!(app.current_view(), View::Comments) && !app.jump_to_parent_comment() {
                app.status = String::from("Already at top-level comment");
            }
        }
        KeyAction::StartSearch => {
            if matches!(app.current_view(), View::List) {
                app.start_list_search();
            } else if matches!(app.current_view(), View::Comments) {
                app.start_search_mode();
            } else if matches!(app.current_view(), View::Article) {
                app.start_article_search();
            }
        }
        KeyAction::NextMatch => {
            if matches!(app.current_view(), View::Comments) {
                app.next_matching_comment();
            } else if matches!(app.current_view(), View::Article) && !app.next_article_match() {
                app.status = String::from("No matching lines in article");
            }
        }
        KeyAction::NextHighScore => {
            if matches!(app.current_view(), View::Comments) && !app.next_high_score_comment(5) {
                app.status = String::from("No matching high-score comment found");
            }
        }
        KeyAction::SearchCancel | KeyAction::SearchApply | KeyAction::SearchBackspace => {}
    }
}

fn apply_comments_load_results(app: &mut App, comments_rx: &Receiver<CommentsLoadResult>) {
    // Coalesce queued partial snapshots so the UI only applies the newest
    // partial state per tick instead of re-wrapping hundreds of stale snapshots.
    let mut latest_partial: Option<(api::Feed, String, api::StoryDetail, u128)> = None;
    loop {
        match comments_rx.try_recv() {
            Ok(loaded) => {
                let CommentsLoadResult {
                    request_id,
                    feed,
                    short_id,
                    stage,
                    result,
                    elapsed_ms,
                } = loaded;
                let is_current = request_id == app.pending_comments_request_id
                    && app.pending_comment_feed == Some(feed)
                    && app.pending_comment_story_id.as_deref() == Some(short_id.as_str());
                match (is_current, stage, result) {
                    // Cancelled load (user pressed Esc): still cache the final
                    // data so re-entering the story is a cache hit, but never
                    // touch the UI.
                    (false, CommentsLoadStage::Final, Ok(detail)) => {
                        cache::save_comments_to_disk_bg(feed, short_id.clone(), &detail);
                        app.cache_story_detail(feed, short_id, detail);
                    }
                    (true, CommentsLoadStage::Partial, Ok(detail)) => {
                        latest_partial = Some((feed, short_id, detail, elapsed_ms));
                    }
                    (true, CommentsLoadStage::Final, Ok(detail)) => {
                        latest_partial = None;
                        let comments_len = detail.comments.len();
                        cache::save_comments_to_disk_bg(feed, short_id.clone(), &detail);
                        app.cache_story_detail(feed, short_id.clone(), detail.clone());
                        track_recent_story(app, feed, &short_id);
                        app.load_comments_detail(feed, &short_id, detail);
                        app.last_comments_load_ms = Some(elapsed_ms);
                        app.status =
                            format!("{} comments loaded in {}ms", comments_len, elapsed_ms);
                    }
                    (true, CommentsLoadStage::Final, Err(error_message)) => {
                        latest_partial = None;
                        app.clear_comments_loading();
                        app.set_status(
                            StatusLevel::Error,
                            format!(
                                "Error fetching comments: {}",
                                api::sanitize_single_line_text(&error_message)
                            ),
                        );
                    }
                    _ => {}
                }
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => break,
        }
    }
    if let Some((feed, short_id, detail, elapsed_ms)) = latest_partial {
        let comments_len = detail.comments.len();
        app.load_comments_partial(feed, &short_id, detail);
        app.status = format!(
            "{} comments loaded in {}ms (loading more...)",
            comments_len, elapsed_ms
        );
    }
}

fn refresh_current_comments(
    app: &mut App,
    comments_tx: &Sender<CommentsLoadResult>,
    settings: settings::RuntimeSettings,
) {
    if app.comments_loading {
        return;
    }
    let Some(story) = app.current_story().cloned() else {
        app.status = String::from("No story open");
        return;
    };
    app.invalidate_story_cache(story.feed, &story.short_id);
    open_comments_for_story(app, story, comments_tx, settings);
}

fn refresh_stories(
    app: &mut App,
    stories_tx: &Sender<StoriesLoadResult>,
    prefetch_tx: &Sender<StoriesPrefetchResult>,
    use_cache: bool,
    prefetch_max_pages: u32,
) {
    let count = if app.nav_mode == NavMode::Infinite && app.stories.is_empty() {
        4 // Load 4 pages (100 stories) to fill several screens, auto-preload chains the rest
    } else {
        1
    };

    // Serve-while-revalidate: always serve cached stories immediately (even expired),
    // then refresh silently in background. Only show loading when cache is truly empty.
    if use_cache {
        // Collect as many cached pages as available for the current feed starting from
        // the current page. For infinite mode this merges multiple prefetched pages
        // so the user sees 100 stories instantly (matching the network batch path).
        let pages_to_check = if app.nav_mode == NavMode::Infinite && app.stories.is_empty() {
            4
        } else {
            1
        };

        let mut served_from_cache = false;
        let mut cached_pages_served = 0u32;
        let mut all_fresh = true;
        for offset in 0..pages_to_check {
            let page = app.page.saturating_add(offset);
            if let Some(cached) = app.cached_stories(app.feed, page) {
                if !cached.is_fresh() {
                    all_fresh = false;
                }
                if app.nav_mode == NavMode::Infinite {
                    app.append_stories(cached.stories);
                } else {
                    app.stories = cached.stories;
                    if app.is_feed_view() {
                        app.selected = 0;
                    }
                    app.page = page;
                }
                served_from_cache = true;
                cached_pages_served += 1;
            } else {
                all_fresh = false;
                break;
            }
        }
        if served_from_cache {
            if app.is_feed_view() {
                app.set_status(
                    StatusLevel::Success,
                    format!("Loaded {} stories (cached)", app.stories.len()),
                );
            }
            if all_fresh {
                let next_page = if app.nav_mode == NavMode::Infinite {
                    app.page.saturating_add(pages_to_check)
                } else {
                    app.page.saturating_add(1)
                };
                let count = prefetch_max_pages
                    .saturating_sub(next_page)
                    .saturating_add(1);
                ensure_feed_prefetch(app, app.feed, prefetch_tx, next_page, count);
                return;
            }
        }
        if cached_pages_served < pages_to_check {
            // In Infinite mode when only page 1 was cached on disk, fetch the
            // remaining initial pages in the foreground so pages 2..4 render.
            app.background_refreshing = false;
        }
    }

    if app.stories_loading && count == 1 {
        // Still loading from a previous fetch — don't stack threads
        return;
    }

    let had_cache = use_cache && count == 1 && app.cached_stories(app.feed, app.page).is_some();
    if had_cache && app.background_refreshing {
        return;
    }
    let request_id = if had_cache {
        // Silent background refresh — we already showed cached content
        app.background_refreshing = true;
        app.allocate_request_id()
    } else {
        app.begin_stories_loading()
    };
    let feed = app.feed;
    let start_page = app.page;
    let sender = stories_tx.clone();
    let pool = if had_cache {
        background_pool()
    } else {
        interactive_pool()
    };
    let queued = pool.try_spawn(move || {
        if count <= 1 {
            // Single page: simple fetch
            let (resolved_page, fell_back_to_first_page, result) =
                fetch_stories_with_fallback(feed, start_page);
            let _ = sender.send(StoriesLoadResult {
                request_id,
                feed,
                requested_page: start_page,
                resolved_page,
                fell_back_to_first_page,
                result: result.map_err(|e| e.to_string()),
                batch_complete: true,
            });
        } else {
            // Batch: fetch all pages — use the batch API (HN fetches IDs once)
            let results = api::fetch_stories_batch(feed, start_page, count);
            let total = results.len();
            if total == 0 {
                let _ = sender.send(StoriesLoadResult {
                    request_id,
                    feed,
                    requested_page: start_page,
                    resolved_page: start_page,
                    fell_back_to_first_page: false,
                    result: Ok(Vec::new()),
                    batch_complete: true,
                });
                return;
            }
            for (i, result) in results.into_iter().enumerate() {
                let page = start_page.saturating_add(i as u32);
                let is_last = i + 1 == total;
                match result {
                    Ok(stories) => {
                        let _ = sender.send(StoriesLoadResult {
                            request_id,
                            feed,
                            requested_page: page,
                            resolved_page: page,
                            fell_back_to_first_page: false,
                            result: Ok(stories),
                            batch_complete: is_last,
                        });
                    }
                    Err(e) => {
                        // Always send `batch_complete: true` on early abort so
                        // `stories_loading` never hangs indefinitely.
                        let _ = sender.send(StoriesLoadResult {
                            request_id,
                            feed,
                            requested_page: start_page,
                            resolved_page: page,
                            fell_back_to_first_page: false,
                            result: Err(e.to_string()),
                            batch_complete: true,
                        });
                        break;
                    }
                }
            }
        }
    });
    if !queued {
        app.finish_stories_loading();
        app.background_refreshing = false;
        if !had_cache {
            app.set_status(StatusLevel::Warning, "Request queue busy; press r to retry");
        }
    }
}

fn should_fallback_to_first_page(error: &anyhow::Error) -> bool {
    api::is_not_found_error(error)
}

fn fetch_stories_with_fallback(
    feed: api::Feed,
    requested_page: u32,
) -> (u32, bool, anyhow::Result<Vec<api::Story>>) {
    match api::fetch_stories(feed, requested_page) {
        Ok(stories) if requested_page > 1 && stories.is_empty() => {
            let fallback = api::fetch_stories(feed, 1);
            (1, true, fallback)
        }
        Ok(stories) => (requested_page, false, Ok(stories)),
        Err(err) if requested_page > 1 && should_fallback_to_first_page(&err) => {
            let fallback = api::fetch_stories(feed, 1);
            (1, true, fallback)
        }
        Err(err) => (requested_page, false, Err(err)),
    }
}

fn apply_stories_load_results(
    app: &mut App,
    stories_rx: &Receiver<StoriesLoadResult>,
    prefetch_tx: &Sender<StoriesPrefetchResult>,
    prefetch_max_pages: u32,
) {
    loop {
        match stories_rx.try_recv() {
            Ok(loaded) => {
                if !app.is_current_stories_request(loaded.request_id) {
                    continue;
                }
                let is_bg_refresh = app.background_refreshing;
                if loaded.batch_complete {
                    app.finish_stories_loading();
                    app.background_refreshing = false;
                }
                match loaded.result {
                    Ok(stories) => {
                        app.cache_stories(loaded.feed, loaded.resolved_page, &stories);
                        cache::save_stories_to_disk_bg(
                            loaded.feed,
                            loaded.resolved_page,
                            stories.clone(),
                        );
                        // Background refresh: only update cache silently, don't touch display.
                        // The user is already seeing cached content — we just revalidated.
                        if is_bg_refresh {
                            continue;
                        }
                        if app.nav_mode == NavMode::Infinite {
                            // Infinite mode: always append — one seamless list, no page concept
                            // Stories are already cleared by reset_stories() on feed switch
                            if !app.stories.is_empty() && loaded.feed != app.feed {
                                app.stories.clear();
                                app.selected = 0;
                            }
                            app.page = loaded.resolved_page;
                            app.append_stories(stories);
                            // Prefetch subsequent pages for current feed
                            let start = loaded.resolved_page.saturating_add(1);
                            let count = prefetch_max_pages.saturating_sub(start).saturating_add(1);
                            ensure_feed_prefetch(app, loaded.feed, prefetch_tx, start, count);
                            // Keep page 1 fresh for other tabs (1 page each, not deep)
                            for feed in ALL_FEEDS {
                                if feed != loaded.feed {
                                    ensure_feed_prefetch(app, feed, prefetch_tx, 1, 1);
                                }
                            }
                        } else {
                            app.page = loaded.resolved_page;
                            app.stories = stories;
                            if app.is_feed_view() {
                                app.selected = 0;
                            }
                            let count = prefetch_max_pages.saturating_sub(2).saturating_add(1);
                            ensure_feed_prefetch(app, loaded.feed, prefetch_tx, 2, count);
                            for feed in ALL_FEEDS {
                                if feed != loaded.feed {
                                    ensure_feed_prefetch(app, feed, prefetch_tx, 1, 1);
                                }
                            }
                            if app.is_feed_view() {
                                if loaded.fell_back_to_first_page {
                                    app.set_status(
                                        StatusLevel::Info,
                                        format!(
                                            "Page {} unavailable; loaded page 1 ({} stories)",
                                            loaded.requested_page,
                                            app.stories.len()
                                        ),
                                    );
                                } else {
                                    app.set_status(
                                        StatusLevel::Success,
                                        format!("Loaded {} stories", app.stories.len()),
                                    );
                                }
                            }
                        }
                    }
                    Err(error_message) => {
                        if app.nav_mode != NavMode::Infinite && app.is_feed_view() {
                            app.set_status(
                                StatusLevel::Error,
                                format!(
                                    "Error fetching stories: {}",
                                    api::sanitize_single_line_text(&error_message)
                                ),
                            );
                        }
                    }
                }
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => break,
        }
    }
}

fn ensure_feed_prefetch(
    app: &mut App,
    feed: api::Feed,
    prefetch_tx: &Sender<StoriesPrefetchResult>,
    start_page: u32,
    count: u32,
) {
    // Prefetching the mixed feed would duplicate every provider request; its
    // pages are fetched on demand by the normal refresh path instead.
    let target_max_page = start_page.saturating_add(count.saturating_sub(1));
    if feed.is_mixed() || count == 0 || !app.begin_feed_prefetch(feed, target_max_page) {
        return;
    }
    let sender = prefetch_tx.clone();
    let _ = background_pool().try_spawn(move || {
        let results = api::fetch_stories_batch(feed, start_page, count);
        for (i, result) in results.into_iter().enumerate() {
            match result {
                Ok(stories) => {
                    if stories.is_empty() {
                        break;
                    }
                    let _ = sender.send(StoriesPrefetchResult {
                        feed,
                        page: start_page.saturating_add(i as u32),
                        stories,
                    });
                }
                Err(_) => break,
            }
        }
    });
}

fn apply_prefetch_results(
    app: &mut App,
    prefetch_rx: &Receiver<StoriesPrefetchResult>,
    tab_refresh_in_flight: &mut HashSet<api::Feed>,
) {
    loop {
        match prefetch_rx.try_recv() {
            Ok(prefetched) => {
                if prefetched.page == 1 {
                    tab_refresh_in_flight.remove(&prefetched.feed);
                }
                if prefetched.stories.is_empty() {
                    continue;
                }
                app.cache_stories(prefetched.feed, prefetched.page, &prefetched.stories);
                cache::save_stories_to_disk_bg(
                    prefetched.feed,
                    prefetched.page,
                    prefetched.stories,
                );
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => break,
        }
    }
}

fn activate_feed(
    app: &mut App,
    next: api::Feed,
    stories_tx: &Sender<StoriesLoadResult>,
    prefetch_tx: &Sender<StoriesPrefetchResult>,
    settings: settings::RuntimeSettings,
) {
    if next == app.feed {
        app.status = format!("Already on {}", next.label());
        return;
    }
    app.finish_stories_loading();
    app.switch_feed(next);

    if app.stories.is_empty() {
        // First visit to this feed — load from cache or network.
        refresh_stories(
            app,
            stories_tx,
            prefetch_tx,
            true,
            settings.prefetch_max_pages,
        );
    } else {
        // Already have stories from a previous visit — show instantly. If page
        // 1 is stale, refresh it silently in the background.
        let page1_stale = app
            .cached_stories(app.feed, 1)
            .is_none_or(|c| !c.is_fresh());
        if page1_stale {
            let request_id = app.allocate_request_id();
            let feed = app.feed;
            let sender = stories_tx.clone();
            let queued = background_pool().try_spawn(move || {
                let (resolved_page, fell_back, result) = fetch_stories_with_fallback(feed, 1);
                let _ = sender.send(StoriesLoadResult {
                    request_id,
                    feed,
                    requested_page: 1,
                    resolved_page,
                    fell_back_to_first_page: fell_back,
                    result: result.map_err(|e| e.to_string()),
                    batch_complete: true,
                });
            });
            app.background_refreshing = queued;
        }
        let start = app.page.saturating_add(1);
        let count = settings
            .prefetch_max_pages
            .saturating_sub(start)
            .saturating_add(1);
        ensure_feed_prefetch(app, app.feed, prefetch_tx, start, count);
    }

    // Predictive prefetch: keep page 1 fresh for the feed after next.
    let next_feed = app.feed.cycle();
    let next_cache = app.cached_stories(next_feed, 1);
    if next_cache.is_none_or(|c| c.is_expired()) {
        ensure_feed_prefetch(app, next_feed, prefetch_tx, 1, 1);
    }
}

/// Opens the article view for the selected story.
///
/// Text posts (Ask HN, Lobsters stories without a URL, or stories whose URL is
/// their own comments page) render their story body locally. Everything else
/// fetches the linked page in a background thread and extracts the readable
/// article body.
fn open_article(
    app: &mut App,
    article_tx: &Sender<ArticleLoadResult>,
    image_tx: &Sender<ArticleImageLoadResult>,
) {
    let Some(story) = app.selected_story().cloned() else {
        app.status = String::from("No story selected");
        return;
    };
    open_article_for_story(app, story, article_tx, image_tx);
}

fn refresh_current_article(
    app: &mut App,
    article_tx: &Sender<ArticleLoadResult>,
    image_tx: &Sender<ArticleImageLoadResult>,
) {
    if app.article_loading {
        return;
    }
    let Some(story) = app.current_story().cloned() else {
        app.status = String::from("No article open");
        return;
    };
    app.invalidate_article_cache(story.feed, &story.short_id);
    open_article_for_story(app, story, article_tx, image_tx);
}

fn open_article_for_story(
    app: &mut App,
    story: api::Story,
    article_tx: &Sender<ArticleLoadResult>,
    image_tx: &Sender<ArticleImageLoadResult>,
) {
    let short_id = story.short_id.clone();
    let title = story.title.clone();
    let url = story.url.clone();
    let comments_url = story.comments_url.clone();
    let description_plain = story.description_plain.clone();
    let feed = story.feed;
    app.set_current_story(story);
    app.mark_story_read(feed, &short_id);
    let is_local_text =
        url.is_empty() || (!matches!(feed.source(), Some(api::Source::Rss)) && url == comments_url);

    app.begin_article(feed, short_id.clone(), title.clone());
    if is_local_text {
        let text = description_plain.trim().to_string();
        if text.is_empty() {
            app.fail_article(String::from(
                "This story has no external article and no text body. Press Esc to go back.",
            ));
        } else {
            app.load_article_text(title, text);
            app.status = String::from("Loaded story text");
        }
        return;
    }

    if let Some(cached) = app.cached_article(feed, &short_id) {
        let img_count = cached.images.len();
        app.load_article_full(cached.title, cached.text, cached.images, cached.links);
        if img_count > 0 && app.images_enabled {
            start_article_image_fetches(app, image_tx);
        }
        app.status = if img_count > 0 {
            format!("Loaded article (cached, {img_count} images)")
        } else {
            String::from("Loaded article (cached)")
        };
        return;
    }

    app.begin_article_fetch(url.clone());
    let request_id = app.allocate_article_request_id();
    let sender = article_tx.clone();
    let queued = interactive_pool().try_spawn(move || {
        let started = Instant::now();
        let result = api::fetch_article(&url).map_err(|e| e.to_string());
        let _ = sender.send(ArticleLoadResult {
            request_id,
            feed,
            short_id,
            result,
            elapsed_ms: started.elapsed().as_millis(),
        });
    });
    if !queued {
        app.fail_article("Request queue busy; press r to retry".to_string());
    }
}

fn start_article_image_fetches(app: &mut App, image_tx: &Sender<ArticleImageLoadResult>) {
    let Some(feed) = app.article_story_feed else {
        return;
    };
    let Some(short_id) = app.article_story_short_id.clone() else {
        return;
    };
    let request_id = app.pending_article_request_id;
    let picker = app.ensure_image_picker();
    let total = app.article_images.len();
    for idx in 0..total {
        let is_pending = matches!(
            app.article_image_states.get(idx),
            Some(pincer_cli::app::ArticleImageState::Pending)
        );
        if !is_pending {
            continue;
        }
        let url = app.article_images[idx].url.clone();
        if let Some(cached) = app.cached_image(&url) {
            let target = Size::new(INLINE_IMAGE_MAX_COLS, INLINE_IMAGE_MAX_ROWS);
            let inline =
                SlicedProtocol::new_with_resize(&picker, cached.clone(), target, Resize::Fit(None))
                    .ok();
            app.apply_article_image_loaded(idx, url, cached, inline, INLINE_IMAGE_MAX_COLS);
            continue;
        }
        let sender = image_tx.clone();
        let picker_bg = picker.clone();
        let story_id = short_id.clone();
        let queued = background_pool().try_spawn(move || {
            let result = api::fetch_article_image(&url)
                .map(|decoded| {
                    let target = Size::new(INLINE_IMAGE_MAX_COLS, INLINE_IMAGE_MAX_ROWS);
                    let inline = SlicedProtocol::new_with_resize(
                        &picker_bg,
                        decoded.clone(),
                        target,
                        Resize::Fit(None),
                    )
                    .ok();
                    (decoded, inline, INLINE_IMAGE_MAX_COLS)
                })
                .map_err(|e| e.to_string());
            let _ = sender.send(ArticleImageLoadResult {
                request_id,
                feed,
                short_id: story_id,
                image_idx: idx,
                url,
                result,
            });
        });
        if queued {
            app.set_article_image_loading(idx);
        } else {
            app.apply_article_image_failed(idx, "image queue busy".to_string());
        }
    }
}

fn apply_article_load_results(
    app: &mut App,
    article_rx: &Receiver<ArticleLoadResult>,
    image_tx: &Sender<ArticleImageLoadResult>,
) {
    loop {
        match article_rx.try_recv() {
            Ok(loaded) => {
                // Only apply UI updates when the user is still waiting on this
                // exact article request; if they pressed Esc or refreshed,
                // silently cache successful fetches without touching UI state.
                let is_current = loaded.request_id == app.pending_article_request_id
                    && matches!(app.current_view(), View::Article)
                    && app.article_loading
                    && app.article_story_feed == Some(loaded.feed)
                    && app.article_story_short_id.as_deref() == Some(loaded.short_id.as_str());
                if !is_current {
                    if let Ok(article) = loaded.result {
                        app.cache_article(loaded.feed, loaded.short_id, article);
                    }
                    continue;
                }
                app.clear_article_loading();
                match loaded.result {
                    Ok(article) => {
                        let img_count = article.images.len();
                        app.cache_article(loaded.feed, loaded.short_id, article.clone());
                        app.load_article_full(
                            article.title,
                            article.text,
                            article.images,
                            article.links,
                        );
                        if img_count > 0 && app.images_enabled {
                            start_article_image_fetches(app, image_tx);
                        }
                        let msg = if img_count > 0 {
                            format!(
                                "Loaded article in {}ms ({img_count} images, i=lightbox)",
                                loaded.elapsed_ms
                            )
                        } else {
                            format!("Loaded article in {}ms", loaded.elapsed_ms)
                        };
                        app.set_status(StatusLevel::Success, msg);
                    }
                    Err(error_message) => {
                        app.fail_article(format!("Error loading article: {error_message}"));
                    }
                }
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => break,
        }
    }
}

fn apply_article_image_results(app: &mut App, image_rx: &Receiver<ArticleImageLoadResult>) {
    loop {
        match image_rx.try_recv() {
            Ok(loaded) => {
                // Cache decoded images even if the user left the article, so
                // reopening the story displays images immediately.
                let is_current = loaded.request_id == app.pending_article_request_id
                    && app.article_story_feed == Some(loaded.feed)
                    && app.article_story_short_id.as_deref() == Some(loaded.short_id.as_str());
                match loaded.result {
                    Ok((decoded, inline, cols)) => {
                        if is_current {
                            app.apply_article_image_loaded(
                                loaded.image_idx,
                                loaded.url,
                                decoded,
                                inline,
                                cols,
                            );
                        } else {
                            app.cache_image(loaded.url, decoded);
                        }
                    }
                    Err(err) => {
                        if is_current {
                            app.apply_article_image_failed(loaded.image_idx, err);
                        }
                    }
                }
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => break,
        }
    }
}

fn track_recent_story(app: &mut App, feed: api::Feed, short_id: &str) {
    app.record_recent_story(feed, short_id);
}

/// Parses a `<source>:<short_id>` key. The concrete feed matters only for
/// disk-cache path selection; both feeds of a source share the same cache key.
fn parse_story_key(key: &str) -> Option<(api::Feed, &str)> {
    let (source, short_id) = key.split_once(':')?;
    let feed = match source {
        "lobsters" => api::Feed::Hottest,
        "hn" => api::Feed::HnTop,
        _ => return None,
    };
    api::is_valid_short_id(short_id).then_some((feed, short_id))
}

fn persist_state(app: &App) -> Result<()> {
    state::save_state(&state::PersistedState {
        feed: app.feed,
        page: app.page,
        selected: app.feed_selection(),
        selected_story: app.feed_selected_story_key(),
        hide_read: app.hide_read,
        recent_story_keys: app.recent_story_keys.clone(),
        read_stories: app.read_history(),
        bookmarks: app.bookmarks.clone(),
        list_density: app.list_density,
        split_pane: app.split_pane,
    })
}

fn open_comments(
    app: &mut App,
    comments_tx: &Sender<CommentsLoadResult>,
    settings: settings::RuntimeSettings,
) {
    let Some(story) = app.selected_story().cloned() else {
        app.status = String::from("No story selected");
        return;
    };
    open_comments_for_story(app, story, comments_tx, settings);
}

fn open_comments_for_story(
    app: &mut App,
    story: api::Story,
    comments_tx: &Sender<CommentsLoadResult>,
    settings: settings::RuntimeSettings,
) {
    let short_id = story.short_id.clone();
    let feed = story.feed;
    let loading_title = story.title.clone();
    let expected_comments = usize::try_from(story.comment_count).ok().filter(|&n| n > 0);
    // Pin the open story so read-filtering/navigation cannot retarget this
    // view or its permalinks at a different story.
    app.set_current_story(story);
    app.mark_story_read(feed, &short_id);

    if let Some(detail) = app.cached_story_detail(feed, &short_id) {
        track_recent_story(app, feed, &short_id);
        app.load_comments_detail(feed, &short_id, detail);
        app.status = format!("{} comments (cached)", app.comments.len());
        return;
    }

    app.begin_comments_loading(feed, short_id.clone(), loading_title);
    app.comments_expected_total = expected_comments;
    let request_id = app.allocate_comments_request_id();
    let sender = comments_tx.clone();
    let queued = interactive_pool().try_spawn(move || {
        let started = Instant::now();
        if matches!(feed.source(), Some(api::Source::HackerNews)) {
            let final_result = api::fetch_story_detail_progressive(
                feed,
                &short_id,
                settings.hn_progressive_initial_comments,
                settings.hn_progressive_step_comments,
                |partial| {
                    let _ = sender.send(CommentsLoadResult {
                        request_id,
                        feed,
                        short_id: short_id.clone(),
                        stage: CommentsLoadStage::Partial,
                        result: Ok(partial),
                        elapsed_ms: started.elapsed().as_millis(),
                    });
                },
            )
            .map_err(|e| e.to_string());

            let _ = sender.send(CommentsLoadResult {
                request_id,
                feed,
                short_id,
                stage: CommentsLoadStage::Final,
                result: final_result,
                elapsed_ms: started.elapsed().as_millis(),
            });
            return;
        }

        let final_result = api::fetch_story_detail(feed, &short_id).map_err(|e| e.to_string());
        let _ = sender.send(CommentsLoadResult {
            request_id,
            feed,
            short_id,
            stage: CommentsLoadStage::Final,
            result: final_result,
            elapsed_ms: started.elapsed().as_millis(),
        });
    });
    if !queued {
        app.clear_comments_loading();
        app.set_status(StatusLevel::Warning, "Request queue busy; press r to retry");
    }
}

/// The story a global action (open link/thread/permalink) should target.
/// In the comments view the pinned `current_story` wins, because the list
/// selection can change underneath an open thread.
fn story_for_open(app: &App) -> Option<&api::Story> {
    match app.current_view() {
        View::List => app.selected_story(),
        View::Comments | View::Article => app.current_story().or_else(|| app.selected_story()),
    }
}

/// Opens a provider-supplied URL only when it is a canonical HTTP(S) URL
/// free of control characters or raw whitespace. Passes the normalized URL to
/// the OS opener. Returns true when accepted.
fn open_web_url(app: &mut App, url: &str, opened: &str, error_prefix: &str) -> bool {
    let Some(canonical) = api::normalize_web_url(url) else {
        app.status = String::from("Refusing to open a non-HTTP(S) URL");
        return false;
    };
    match open::that(&canonical) {
        Ok(_) => {
            app.status = opened.to_string();
            true
        }
        Err(error) => {
            app.status = format!(
                "{error_prefix}: {}",
                api::sanitize_single_line_text(&error.to_string())
            );
            false
        }
    }
}

fn open_main_link(app: &mut App) {
    let story = match story_for_open(app) {
        Some(story) => story,
        None => {
            app.status = String::from("No story selected");
            return;
        }
    };
    let url = story.url.clone();
    if url.is_empty() {
        app.status = String::from("No link URL for this story");
        return;
    }
    let feed = story.feed;
    let short_id = story.short_id.clone();
    if open_web_url(app, &url, "Opened story link", "Error opening story link") {
        app.mark_story_read(feed, &short_id);
    }
}

fn open_comments_in_browser(app: &mut App) {
    let story = match story_for_open(app) {
        Some(story) => story,
        None => {
            app.status = String::from("No story selected");
            return;
        }
    };
    let feed = story.feed;
    let short_id = story.short_id.clone();
    let url = story.comments_url.clone();
    if url.is_empty() {
        app.status = String::from("No comments thread for this story; press o to open in browser");
        return;
    }
    if open_web_url(
        app,
        &url,
        "Opened comments page",
        "Error opening comments page",
    ) {
        app.mark_story_read(feed, &short_id);
    }
}

fn open_comment_permalink(app: &mut App) {
    let story = match story_for_open(app) {
        Some(story) => story,
        None => {
            app.status = String::from("No story selected");
            return;
        }
    };
    let feed = story.feed;
    let story_short_id = story.short_id.clone();
    let comment = match app.comments.get(app.comment_selected) {
        Some(comment) => comment,
        None => {
            app.status = String::from("No comment selected");
            return;
        }
    };
    let url = api::comment_permalink_url(feed, &story_short_id, &comment.short_id);
    open_web_url(
        app,
        &url,
        "Opened comment permalink",
        "Error opening comment permalink",
    );
}

fn copy_current_link(app: &mut App) {
    match app.current_view() {
        View::Comments => {
            let Some(story) = story_for_open(app).cloned() else {
                app.status = String::from("No story selected");
                return;
            };
            let Some(comment) = app.comments.get(app.comment_selected) else {
                app.status = String::from("No comment selected");
                return;
            };
            let url = api::comment_permalink_url(story.feed, &story.short_id, &comment.short_id);
            copy_url_to_clipboard(app, &url, "comment permalink");
        }
        View::Article | View::List => {
            let Some(story) = story_for_open(app).cloned() else {
                app.status = String::from("No story selected");
                return;
            };
            let url = if !story.url.is_empty() {
                story.url
            } else {
                story.comments_url
            };
            if url.is_empty() {
                app.status = String::from("No URL available to copy");
                return;
            }
            copy_url_to_clipboard(app, &url, "story URL");
        }
    }
}

fn copy_url_to_clipboard(app: &mut App, url: &str, label: &str) {
    let Some(canonical) = api::normalize_web_url(url) else {
        app.status = String::from("Refusing to copy a non-HTTP(S) URL");
        return;
    };
    let in_tmux = std::env::var("TMUX").is_ok_and(|v| !v.is_empty())
        && std::env::var("TERM").is_ok_and(|t| t.starts_with("tmux") || t.starts_with("screen"));
    let seq = osc52_clipboard_sequence(&canonical, in_tmux);
    let mut stdout = io::stdout();
    match stdout
        .write_all(seq.as_bytes())
        .and_then(|_| stdout.flush())
    {
        Ok(()) => {
            app.set_status(StatusLevel::Success, format!("Copied {label}: {canonical}"));
            app.show_toast(StatusLevel::Success, format!("Copied {label}"));
        }
        Err(err) => {
            app.status = format!(
                "Error copying {label}: {}",
                api::sanitize_single_line_text(&err.to_string())
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_mouse(
    app: &mut App,
    mouse: MouseEvent,
    stories_tx: &Sender<StoriesLoadResult>,
    prefetch_tx: &Sender<StoriesPrefetchResult>,
    comments_tx: &Sender<CommentsLoadResult>,
    article_tx: &Sender<ArticleLoadResult>,
    image_tx: &Sender<ArticleImageLoadResult>,
    settings: settings::RuntimeSettings,
) {
    let over_preview = app
        .hit_regions
        .preview_inner
        .is_some_and(|(px, py, pw, ph)| {
            mouse.column >= px
                && mouse.column < px.saturating_add(pw)
                && mouse.row >= py
                && mouse.row < py.saturating_add(ph)
        });
    match mouse.kind {
        MouseEventKind::ScrollDown => match app.active_overlay() {
            Overlay::Help => {}
            Overlay::ThemePicker => {
                let next = app.step_theme_picker(1);
                app.status = format!("Preview theme: {}", next.as_str());
            }
            Overlay::LinkPicker => app.move_link_picker(1),
            Overlay::ImageLightbox => app.step_image_lightbox(1),
            Overlay::None => {
                if matches!(app.current_view(), View::List) && over_preview {
                    app.scroll_preview(3);
                } else if matches!(app.current_view(), View::Article) {
                    app.move_selection(3);
                } else {
                    app.move_selection(1);
                }
            }
        },
        MouseEventKind::ScrollUp => match app.active_overlay() {
            Overlay::Help => {}
            Overlay::ThemePicker => {
                let prev = app.step_theme_picker(-1);
                app.status = format!("Preview theme: {}", prev.as_str());
            }
            Overlay::LinkPicker => app.move_link_picker(-1),
            Overlay::ImageLightbox => app.step_image_lightbox(-1),
            Overlay::None => {
                if matches!(app.current_view(), View::List) && over_preview {
                    app.scroll_preview(-3);
                } else if matches!(app.current_view(), View::Article) {
                    app.move_selection(-3);
                } else {
                    app.move_selection(-1);
                }
            }
        },
        MouseEventKind::Down(MouseButton::Left) => {
            match app.active_overlay() {
                Overlay::Help => {
                    app.toggle_help();
                    return;
                }
                Overlay::ThemePicker => {
                    let chosen = app.confirm_theme_picker();
                    app.show_toast(StatusLevel::Success, format!("Theme: {}", chosen.as_str()));
                    return;
                }
                Overlay::LinkPicker => {
                    app.close_link_picker();
                    return;
                }
                Overlay::ImageLightbox => {
                    app.close_image_lightbox();
                    return;
                }
                Overlay::None => {}
            }
            if !matches!(app.current_view(), View::List) || app.is_search_mode() {
                return;
            }
            // Check top feed tab bar clicks (tabs 1..8 and Saved at index 8)
            for (idx, region) in app.hit_regions.tab_rects.iter().enumerate() {
                if let Some((x0, x1, y)) = *region {
                    if mouse.row == y && mouse.column >= x0 && mouse.column < x1 {
                        if idx == 8 {
                            if app.toggle_bookmarks_view() {
                                app.status = format!("Bookmarks ({} saved)", app.bookmarks.len());
                            } else {
                                app.status = format!("Showing {}", app.feed.label());
                            }
                        } else if let Some(feed) = api::Feed::from_tab_index(idx) {
                            if app.is_bookmarks_view() {
                                app.toggle_bookmarks_view();
                            } else if app.is_global_search_view() {
                                app.leave_global_search_view();
                            }
                            activate_feed(app, feed, stories_tx, prefetch_tx, settings);
                        }
                        return;
                    }
                }
            }
            // Check story list row clicks (click selects; re-clicking selected row opens comments/article)
            if let Some((lx, ly, lw, lh)) = app.hit_regions.list_inner {
                if mouse.column >= lx
                    && mouse.column < lx.saturating_add(lw)
                    && mouse.row >= ly
                    && mouse.row < ly.saturating_add(lh)
                {
                    let rows_per_item = match app.list_density {
                        ListDensity::Compact => 1,
                        ListDensity::Cozy => 2,
                    };
                    let clicked =
                        app.hit_regions.list_offset + ((mouse.row - ly) as usize) / rows_per_item;
                    let visible = app.visible_story_count();
                    if clicked < visible {
                        if clicked == app.selected {
                            if app
                                .selected_story()
                                .is_some_and(|s| matches!(s.feed.source(), Some(api::Source::Rss)))
                            {
                                open_article(app, article_tx, image_tx);
                            } else {
                                open_comments(app, comments_tx, settings);
                            }
                        } else {
                            app.selected = clicked;
                            app.preview_scroll = 0;
                            app.mark_needs_redraw();
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn start_global_hn_search(app: &mut App, query: String, search_tx: &Sender<GlobalSearchResult>) {
    if app.global_search_loading && app.global_search_query.as_deref() == Some(query.as_str()) {
        return;
    }
    app.begin_global_search_fetch(query.clone());
    let request_id = app.allocate_search_request_id();
    let sender = search_tx.clone();
    let query_for_worker = query.clone();
    let queued = interactive_pool().try_spawn(move || {
        let result = api::search_hn_algolia(&query_for_worker).map_err(|e| e.to_string());
        let _ = sender.send(GlobalSearchResult {
            request_id,
            query: query_for_worker,
            result,
        });
    });
    if !queued {
        app.fail_global_search(query, "request queue busy; press r to retry".to_string());
    }
}

fn apply_global_search_results(app: &mut App, search_rx: &Receiver<GlobalSearchResult>) {
    while let Ok(done) = search_rx.try_recv() {
        if done.request_id != app.pending_search_request_id {
            continue;
        }
        match done.result {
            Ok(stories) => app.apply_global_search_results(done.query, stories),
            Err(err) => app.fail_global_search(done.query, err),
        }
    }
}

fn apply_preview_results(
    app: &mut App,
    preview_rx: &Receiver<PreviewCommentsResult>,
    preview_in_flight: &mut HashSet<String>,
) {
    while let Ok(loaded) = preview_rx.try_recv() {
        let key = api::story_key(loaded.feed, &loaded.short_id);
        preview_in_flight.remove(&key);
        if let Some(detail) = loaded.detail {
            if loaded.is_full {
                app.cache_story_detail(loaded.feed, loaded.short_id, detail);
            } else {
                app.cache_preview_detail(loaded.feed, loaded.short_id, detail);
            }
            app.mark_needs_redraw();
        }
    }
}

fn hash_url_id(url: &str) -> String {
    let mut hash: u64 = 14695981039346656037;
    for b in url.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(1099511628211);
    }
    format!("link_{hash:016x}")
}

fn open_url_in_article_reader(
    app: &mut App,
    label: &str,
    url: &str,
    article_tx: &Sender<ArticleLoadResult>,
    image_tx: &Sender<ArticleImageLoadResult>,
) {
    let synthetic = api::Story {
        short_id: hash_url_id(url),
        title: if label.trim().is_empty() {
            url.to_string()
        } else {
            label.to_string()
        },
        url: url.to_string(),
        score: 0,
        comment_count: 0,
        tags: Vec::new(),
        submitter_user: String::new(),
        comments_url: String::new(),
        description_plain: String::new(),
        feed: api::Feed::All,
    };
    open_article_for_story(app, synthetic, article_tx, image_tx);
}
