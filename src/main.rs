use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use pincer_cli::api;
use pincer_cli::app::{App, NavMode, View, INLINE_IMAGE_MAX_COLS, INLINE_IMAGE_MAX_ROWS};
use pincer_cli::cache;
use pincer_cli::config;
use pincer_cli::keymap::{KeyAction, KeyContext, Keymap};
use pincer_cli::settings;
use pincer_cli::state;
use pincer_cli::ui;
use ratatui::{backend::CrosstermBackend, layout::Size, Terminal};
use ratatui_image::{picker::Picker, sliced::SlicedProtocol, Resize};
use std::io;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;
use std::time::Instant;

const ALL_FEEDS: [api::Feed; 4] = [
    api::Feed::Hottest,
    api::Feed::Newest,
    api::Feed::HnTop,
    api::Feed::HnNew,
];

struct CommentsLoadResult {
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
    feed: api::Feed,
    short_id: String,
    result: Result<api::ArticleText, String>,
    elapsed_ms: u128,
}

struct ArticleImageLoadResult {
    feed: api::Feed,
    short_id: String,
    image_idx: usize,
    url: String,
    result: Result<(image::DynamicImage, Option<SlicedProtocol>, u16), String>,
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
        let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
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

    // Detect terminal graphics protocol (Ghostty -> Kitty, iTerm2 -> iTerm2,
    // Sixel, or Halfblocks fallback) before enabling our own raw mode.
    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());

    enable_raw_mode()?;
    let _terminal_restore = TerminalRestore;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();
    app.set_image_picker(picker);
    let loaded_config = match config::load_config() {
        Ok(cfg) => cfg,
        Err(e) => {
            app.status = format!("Config load warning: {}", e);
            None
        }
    };
    let (keymap, settings) = settings::resolve(&mut app, loaded_config.as_ref());
    app.high_contrast = settings.high_contrast;
    app.theme = settings.theme;
    app.list_density = settings.density;
    app.images_enabled = settings.images;
    api::set_runtime_config(api::ApiRuntimeConfig {
        connect_timeout_ms: settings.connect_timeout_ms,
        request_timeout_ms: settings.request_timeout_ms,
        retry_attempts: settings.retry_attempts,
        retry_backoff_ms: settings.retry_backoff_ms,
        hn_comments_fetch_concurrency: settings.hn_comments_fetch_concurrency,
    });
    app.feed = settings.startup_feed;
    app.page = settings.startup_page;
    let mut restored_selection: Option<usize> = None;
    let mut restored_story: Option<String> = None;
    let mut recent_story_keys: Vec<String> = Vec::new();
    match state::load_state() {
        Ok(Some(saved)) => {
            if settings.restore_feed_page {
                app.feed = saved.feed;
                app.page = saved.page.max(1);
            }
            restored_selection = Some(saved.selected);
            restored_story = saved.selected_story;
            app.hide_read = saved.hide_read;
            recent_story_keys = saved.recent_story_keys;
            app.load_read_history(saved.read_stories);
            app.load_bookmarks(saved.bookmarks);
            if loaded_config
                .as_ref()
                .and_then(|c| c.ui.as_ref())
                .and_then(|u| u.density)
                .is_none()
                && std::env::var("PINCER_DENSITY").is_err()
            {
                app.list_density = saved.list_density;
            }
        }
        Ok(None) => {}
        Err(e) => app.status = format!("State load warning: {}", e),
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
    let result = run(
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
    );
    if let Err(e) = persist_state(&app) {
        eprintln!("Failed to save state: {e}");
    }

    result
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
    let RestoredState {
        selection: restored_selection,
        story: restored_story,
    } = restored;
    let (stories_tx, stories_rx) = mpsc::channel::<StoriesLoadResult>();
    let (prefetch_tx, prefetch_rx) = mpsc::channel::<StoriesPrefetchResult>();
    let (article_tx, article_rx) = mpsc::channel::<ArticleLoadResult>();
    let (image_tx, image_rx) = mpsc::channel::<ArticleImageLoadResult>();
    // Seed cache from disk so stale-while-revalidate has data on startup.
    // Also pre-populate feed states so the first Tab to any feed is instant.
    for feed in [
        api::Feed::Hottest,
        api::Feed::Newest,
        api::Feed::HnTop,
        api::Feed::HnNew,
    ] {
        if let Some(disk) = cache::load_stories_from_disk(feed, 1) {
            app.cache_stories(feed, 1, &disk.stories);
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

    loop {
        app.tick_frame();
        apply_stories_load_results(app, &stories_rx, &prefetch_tx, settings.prefetch_max_pages);
        // Fire queued refresh now that loading finished
        if app.pending_refresh && !app.stories_loading {
            app.pending_refresh = false;
            if app.nav_mode == NavMode::Infinite {
                app.reset_stories();
            } else {
                app.invalidate_page_cache(app.feed, app.page);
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
            && !app.bookmarks_view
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
                if feed == app.feed {
                    continue;
                }
                let stale = app.cached_stories(feed, 1).is_none_or(|c| !c.is_fresh());
                if stale {
                    let sender = prefetch_tx.clone();
                    thread::spawn(move || match fetch_stories_with_fallback(feed, 1) {
                        (_, _, Ok(stories)) if !stories.is_empty() => {
                            let _ = sender.send(StoriesPrefetchResult {
                                feed,
                                page: 1,
                                stories,
                            });
                        }
                        _ => {}
                    });
                }
            }
        }
        apply_prefetch_results(app, &prefetch_rx);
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
                app.status = format!("State save warning: {error}");
                app.mark_needs_redraw();
            }
        }
        apply_comments_load_results(app, comments_rx);
        apply_article_load_results(app, &article_rx, &image_tx);
        apply_article_image_results(app, &image_rx);

        if app.is_quitting() {
            break;
        }

        let loading = app.stories_loading
            || app.comments_loading
            || app.background_refreshing
            || app.article_loading
            || app.article_images_loading();
        let poll_duration = if loading {
            Duration::from_millis(80)
        } else {
            Duration::from_millis(200)
        };

        let had_input = event::poll(poll_duration)?;
        if had_input {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    handle_key(
                        app,
                        key.code,
                        &stories_tx,
                        &prefetch_tx,
                        comments_tx,
                        &article_tx,
                        &image_tx,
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
    config: InputConfig,
) {
    let keymap = config.keymap;
    let settings = config.settings;
    if app.is_help_visible() {
        match code {
            KeyCode::Esc | KeyCode::Char('?') => app.toggle_help(),
            KeyCode::Char('q') => app.request_quit(),
            _ => {}
        }
        return;
    }

    if app.image_lightbox_open && matches!(app.current_view(), View::Article) {
        match code {
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('i') => app.close_image_lightbox(),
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
            KeyCode::Char('q') => app.request_quit(),
            _ => {}
        }
        return;
    }

    if app.is_search_mode() && matches!(app.current_view(), View::Comments | View::Article) {
        match keymap.action_for(KeyContext::Search, code) {
            Some(KeyAction::SearchCancel) => {
                if matches!(app.current_view(), View::Article) {
                    app.clear_article_search();
                } else {
                    app.clear_search_mode();
                }
            }
            Some(KeyAction::SearchApply) => {
                if matches!(app.current_view(), View::Article) {
                    app.apply_article_search();
                } else {
                    app.apply_search();
                }
            }
            Some(KeyAction::SearchBackspace) => {
                app.search_input.pop();
            }
            _ if matches!(code, KeyCode::Char(_)) => {
                if let KeyCode::Char(ch) = code {
                    app.search_input.push(ch);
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
            let next = app.cycle_theme();
            app.status = format!("Theme: {}", next.as_str());
        }
        KeyAction::ToggleDensity => {
            if matches!(app.current_view(), View::List) {
                let next = app.toggle_list_density();
                app.status = format!("List density: {}", next.as_str());
            }
        }
        KeyAction::Quit => app.request_quit(),
        KeyAction::Escape => {
            if app.is_help_visible() {
                app.toggle_help();
            } else if matches!(app.current_view(), View::Comments | View::Article) {
                app.return_to_list();
                app.status = String::from("Ready");
            } else if app.bookmarks_view {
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
                if app.bookmarks_view {
                    app.status =
                        String::from("Bookmarks are stored locally; press B to return to the feed");
                } else if app.stories_loading {
                    app.pending_refresh = true;
                    app.status = String::from("Refresh queued…");
                } else {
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
            } else if matches!(app.current_view(), View::Article) {
                refresh_current_article(app, article_tx, image_tx);
            } else {
                refresh_current_comments(app, comments_tx, settings);
            }
        }
        KeyAction::NextPage => {
            if matches!(app.current_view(), View::List) {
                if app.bookmarks_view {
                    // Bookmarks are a static local list; paging does not apply.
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
                if app.bookmarks_view {
                    // No paging in the bookmarks view.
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
                if app.bookmarks_view {
                    app.toggle_bookmarks_view();
                }
                activate_feed(app, app.feed.cycle(), stories_tx, prefetch_tx, settings);
            }
        }
        KeyAction::SelectFeed(index) => {
            if matches!(app.current_view(), View::List) {
                if let Some(feed) = api::Feed::from_tab_index(index as usize) {
                    if app.bookmarks_view {
                        app.toggle_bookmarks_view();
                    }
                    activate_feed(app, feed, stories_tx, prefetch_tx, settings);
                }
            }
        }
        KeyAction::ToggleHideRead => {
            if matches!(app.current_view(), View::List) && !app.bookmarks_view {
                let hiding = app.toggle_hide_read();
                app.status = if hiding {
                    format!(
                        "Hiding read stories ({} unread visible)",
                        app.visible_story_count()
                    )
                } else {
                    String::from("Showing read and unread stories")
                };
            }
        }
        KeyAction::ToggleBookmark => {
            if matches!(app.current_view(), View::List) {
                match app.toggle_selected_bookmark() {
                    Some(true) => {
                        app.status = format!("Saved story ({} bookmarked)", app.bookmarks.len());
                    }
                    Some(false) => {
                        app.status =
                            format!("Removed bookmark ({} bookmarked)", app.bookmarks.len());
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
                open_comments(app, comments_tx, settings);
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
                } else {
                    app.status = String::from("Article images disabled");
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
        KeyAction::StartSearch => {
            if matches!(app.current_view(), View::Comments) {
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
    loop {
        match comments_rx.try_recv() {
            Ok(loaded) => {
                let CommentsLoadResult {
                    feed,
                    short_id,
                    stage,
                    result,
                    elapsed_ms,
                } = loaded;
                let is_current = app.pending_comment_feed == Some(feed)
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
                        let comments_len = detail.comments.len();
                        app.load_comments_partial(feed, &short_id, detail);
                        app.status = format!(
                            "{} comments loaded in {}ms (loading more...)",
                            comments_len, elapsed_ms
                        );
                    }
                    (true, CommentsLoadStage::Final, Ok(detail)) => {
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
                        app.clear_comments_loading();
                        app.status = format!("Error fetching comments: {}", error_message);
                    }
                    _ => {}
                }
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => break,
        }
    }
}

fn refresh_current_comments(
    app: &mut App,
    comments_tx: &Sender<CommentsLoadResult>,
    settings: settings::RuntimeSettings,
) {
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
                    if !app.bookmarks_view {
                        app.selected = 0;
                    }
                    app.page = page;
                }
                served_from_cache = true;
            } else {
                all_fresh = false;
                break;
            }
        }
        if served_from_cache {
            app.status = format!("Loaded {} stories (cached)", app.stories.len());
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
    }

    if app.stories_loading && count == 1 {
        // Still loading from a previous fetch — don't stack threads
        return;
    }

    let had_cache = use_cache && app.cached_stories(app.feed, app.page).is_some();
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
    thread::spawn(move || {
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
            let mut had_data = false;
            for (i, result) in results.into_iter().enumerate() {
                let page = start_page + i as u32;
                let is_last = i + 1 == total;
                match result {
                    Ok(stories) => {
                        had_data = true;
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
                        if !had_data {
                            let _ = sender.send(StoriesLoadResult {
                                request_id,
                                feed,
                                requested_page: start_page,
                                resolved_page: page,
                                fell_back_to_first_page: false,
                                result: Err(e.to_string()),
                                batch_complete: true,
                            });
                        }
                        break;
                    }
                }
            }
        }
    });
}

fn should_fallback_to_first_page(error: &anyhow::Error) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("404") || message.contains("not found")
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
                            if !app.bookmarks_view {
                                app.selected = 0;
                            }
                            let count = prefetch_max_pages.saturating_sub(2).saturating_add(1);
                            ensure_feed_prefetch(app, loaded.feed, prefetch_tx, 2, count);
                            for feed in ALL_FEEDS {
                                if feed != loaded.feed {
                                    ensure_feed_prefetch(app, feed, prefetch_tx, 1, 1);
                                }
                            }
                            if loaded.fell_back_to_first_page {
                                app.status = format!(
                                    "Page {} unavailable; loaded page 1 ({} stories)",
                                    loaded.requested_page,
                                    app.stories.len()
                                );
                            } else {
                                app.status = format!("Loaded {} stories", app.stories.len());
                            }
                        }
                    }
                    Err(error_message) => {
                        if app.nav_mode != NavMode::Infinite {
                            app.status = format!("Error fetching stories: {}", error_message);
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
    if feed.is_mixed() || count == 0 || !app.begin_feed_prefetch(feed) {
        return;
    }
    let sender = prefetch_tx.clone();
    thread::spawn(move || {
        let results = api::fetch_stories_batch(feed, start_page, count);
        for (i, result) in results.into_iter().enumerate() {
            match result {
                Ok(stories) => {
                    if stories.is_empty() {
                        break;
                    }
                    let _ = sender.send(StoriesPrefetchResult {
                        feed,
                        page: start_page + i as u32,
                        stories,
                    });
                }
                Err(_) => break,
            }
        }
    });
}

fn apply_prefetch_results(app: &mut App, prefetch_rx: &Receiver<StoriesPrefetchResult>) {
    loop {
        match prefetch_rx.try_recv() {
            Ok(prefetched) => {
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
            app.background_refreshing = true;
            let request_id = app.allocate_request_id();
            let feed = app.feed;
            let sender = stories_tx.clone();
            thread::spawn(move || {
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
    let is_local_text = url.is_empty() || url == comments_url;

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
        app.load_article_content(cached.title, cached.text, cached.images);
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
    let sender = article_tx.clone();
    thread::spawn(move || {
        let started = Instant::now();
        let result = api::fetch_article(&url).map_err(|e| e.to_string());
        let _ = sender.send(ArticleLoadResult {
            feed,
            short_id,
            result,
            elapsed_ms: started.elapsed().as_millis(),
        });
    });
}

fn start_article_image_fetches(app: &mut App, image_tx: &Sender<ArticleImageLoadResult>) {
    let Some(feed) = app.article_story_feed else {
        return;
    };
    let Some(short_id) = app.article_story_short_id.clone() else {
        return;
    };
    let picker = app.picker.clone();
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
        app.set_article_image_loading(idx);
        let sender = image_tx.clone();
        let picker_bg = picker.clone();
        let story_id = short_id.clone();
        thread::spawn(move || {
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
                feed,
                short_id: story_id,
                image_idx: idx,
                url,
                result,
            });
        });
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
                // Only apply results for the story whose article view is
                // currently open; stale fetches are dropped.
                if app.article_story_feed != Some(loaded.feed)
                    || app.article_story_short_id.as_deref() != Some(loaded.short_id.as_str())
                {
                    continue;
                }
                app.clear_article_loading();
                match loaded.result {
                    Ok(article) => {
                        let img_count = article.images.len();
                        app.cache_article(loaded.feed, loaded.short_id, article.clone());
                        app.load_article_content(article.title, article.text, article.images);
                        if img_count > 0 && app.images_enabled {
                            start_article_image_fetches(app, image_tx);
                        }
                        app.status = if img_count > 0 {
                            format!(
                                "Loaded article in {}ms ({img_count} images, i=lightbox)",
                                loaded.elapsed_ms
                            )
                        } else {
                            format!("Loaded article in {}ms", loaded.elapsed_ms)
                        };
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
                let is_current = app.article_story_feed == Some(loaded.feed)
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
    (!short_id.is_empty()).then_some((feed, short_id))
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
    let sender = comments_tx.clone();
    thread::spawn(move || {
        let started = Instant::now();
        if matches!(feed.source(), Some(api::Source::HackerNews)) {
            let final_result = api::fetch_story_detail_progressive(
                feed,
                &short_id,
                settings.hn_progressive_initial_comments,
                settings.hn_progressive_step_comments,
                |partial| {
                    let _ = sender.send(CommentsLoadResult {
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
            feed,
            short_id,
            stage: CommentsLoadStage::Final,
            result: final_result,
            elapsed_ms: started.elapsed().as_millis(),
        });
    });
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

/// Opens a provider-supplied URL only when it is HTTP(S). Returns true when the
/// OS opener accepted it.
fn open_web_url(app: &mut App, url: &str, opened: &str, error_prefix: &str) -> bool {
    if !api::is_web_url(url) {
        app.status = String::from("Refusing to open a non-HTTP(S) URL");
        return false;
    }
    match open::that(url) {
        Ok(_) => {
            app.status = opened.to_string();
            true
        }
        Err(error) => {
            app.status = format!("{error_prefix}: {error}");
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
