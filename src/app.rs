use crate::api::{
    extract_web_urls, is_valid_short_id, parse_article_image_marker, sanitize_single_line_text,
    sanitize_story, story_key, ArticleImage, ArticleLink, ArticleText, Comment, Feed, Story,
    StoryDetail,
};
use crate::cache::CachedStories;
use crate::config::{ListDensity, Theme};
use image::DynamicImage;
use ratatui::layout::Size;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::Protocol;
use ratatui_image::sliced::SlicedProtocol;
use ratatui_image::Resize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

const COMMENTS_CACHE_CAPACITY: usize = 24;
const STORIES_CACHE_CAPACITY: usize = 50;
const ARTICLE_CACHE_CAPACITY: usize = 8;
const IMAGE_CACHE_CAPACITY: usize = 32;
const IMAGE_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_INFINITE_STORIES: usize = 1_500;
const MAX_BOOKMARKS: usize = 500;
const PREFETCH_COOLDOWN: Duration = Duration::from_secs(300);
pub const INLINE_IMAGE_MAX_ROWS: u16 = 14;
pub const INLINE_IMAGE_MAX_COLS: u16 = 68;
const INFINITE_SCROLL_LOOKAHEAD: usize = 15;
/// Upper bound for persisted read history so state.json cannot grow forever.
const READ_HISTORY_CAPACITY: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusLevel {
    #[default]
    Info,
    Loading,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    List,
    Comments,
    Article,
}

/// Explicit UI flow for the terminal app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppFlowState {
    List,
    SearchingList,
    SearchingGlobal,
    Comments,
    SearchingComments,
    Article,
    SearchingArticle,
    HelpList,
    HelpSearchingList,
    HelpSearchingGlobal,
    HelpComments,
    HelpSearchingComments,
    HelpArticle,
    HelpSearchingArticle,
    Quitting,
}

/// Interactive hit-test regions recorded during rendering for mouse support.
#[derive(Debug, Clone, Copy, Default)]
pub struct UiHitRegions {
    /// `(x_start, x_end, y)` for numbered feed tabs 1..8 (`0..8`) and Saved (`8`).
    pub tab_rects: [Option<(u16, u16, u16)>; 9],
    /// Inner list content rectangle `(x, y, width, height)` for row clicks.
    pub list_inner: Option<(u16, u16, u16, u16)>,
    /// Inner split-pane preview rectangle `(x, y, width, height)` for mouse scroll.
    pub preview_inner: Option<(u16, u16, u16, u16)>,
    /// Top visible item index in the story list (from `ListState::offset()`).
    pub list_offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiMode {
    List,
    Comments,
    Article,
    Search,
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavMode {
    Paged,
    Infinite,
}

impl NavMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paged => "paged",
            Self::Infinite => "infinite",
        }
    }
}

#[derive(Debug, Clone)]
struct FeedState {
    stories: Vec<Story>,
    page: u32,
    selected: usize,
}

/// One comment block inside the flattened line list of the comments pane.
/// A block is: 1 header line + `body` body lines + 1 trailing blank line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentSpan {
    pub index: usize,
    pub start: usize,
    pub body: usize,
}

impl CommentSpan {
    /// Header + body lines (no trailing blank).
    #[must_use]
    pub fn content_lines(&self) -> usize {
        self.body + 1
    }

    /// Header + body + trailing blank.
    #[must_use]
    pub fn block_lines(&self) -> usize {
        self.body + 2
    }

    /// First line after this block's content (the separator line index).
    #[must_use]
    pub fn content_end(&self) -> usize {
        self.start + self.body + 1
    }
}

/// Flattened geometry of the comments pane, in filtered display order.
pub struct CommentLayout {
    pub spans: Vec<CommentSpan>,
    pub selected: Option<usize>,
    pub total_lines: usize,
}

impl CommentLayout {
    /// Comment whose content covers `line`; a separator line belongs to the
    /// following comment.
    #[must_use]
    pub fn span_at(&self, line: usize) -> Option<CommentSpan> {
        self.spans
            .iter()
            .copied()
            .find(|s| s.content_end() > line)
            .or_else(|| self.spans.last().copied())
    }
}

/// One visual row inside the article reader viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArticleDisplayRow {
    Text(String),
    ImageBody {
        image_idx: usize,
        row_in_image: usize,
    },
    ImageCaption {
        image_idx: usize,
    },
    ImagePlaceholder {
        image_idx: usize,
    },
}

/// Lifecycle state of an image referenced by the currently open article.
pub enum ArticleImageState {
    Pending,
    Loading,
    Loaded {
        image: DynamicImage,
        inline: Option<SlicedProtocol>,
        inline_cols: u16,
        lightbox: Option<Protocol>,
        lightbox_size: (u16, u16),
    },
    Failed(String),
}

pub struct App {
    pub feed: Feed,
    pub page: u32,
    pub stories: Vec<Story>,
    feed_states: HashMap<Feed, FeedState>,
    pub selected: usize,
    /// Whether read stories are hidden from the feed list.
    pub hide_read: bool,
    read_story_keys: HashSet<String>,
    read_order: VecDeque<String>,
    /// Saved stories, persisted across restarts.
    pub bookmarks: Vec<Story>,
    /// Whether the list view currently shows bookmarks instead of the feed.
    pub bookmarks_view: bool,
    /// Selection to restore when leaving the bookmarks view.
    feed_selected: usize,
    pub stories_loading: bool,
    flow: AppFlowState,
    pub comments: Vec<Comment>,
    pub comment_selected: usize,
    pub comments_loading: bool,
    /// Expected total comment count from the story metadata while a thread is
    /// progressively streaming in (used for the loading progress gauge).
    pub comments_expected_total: Option<usize>,
    pub pending_comment_story_id: Option<String>,
    pub pending_comment_feed: Option<Feed>,
    comment_story_id: Option<String>,
    comment_story_feed: Option<Feed>,
    /// The story whose comments/article are open. Kept separately from the
    /// list selection so mixed/bookmarked feeds and filters cannot retarget an
    /// in-flight view.
    pub current_story: Option<Story>,
    comments_scroll: usize,
    comments_viewport_height: usize,
    pending_stories_request_id: u64,
    /// The story whose article is (being) shown in the article view.
    pub article_story_short_id: Option<String>,
    pub article_story_feed: Option<Feed>,
    pub article_loading: bool,
    /// URL of the in-flight article fetch, if any.
    pub article_pending_url: Option<String>,
    pub article_title: String,
    /// Last article load failure reason, displayed inside the article pane.
    pub article_error: Option<String>,
    /// The article body as plain text; empty while loading or after a failed
    /// fetch (the UI shows loading/error states from the flags).
    article_text: String,
    article_lines: Vec<String>,
    article_lines_width: Option<usize>,
    /// Flattened display rows for the article reader (text + inline image rows).
    article_rows: Vec<ArticleDisplayRow>,
    article_rows_key: Option<(usize, bool, u64)>,
    /// Images extracted from the currently open article.
    pub article_images: Vec<ArticleImage>,
    /// Hyperlinks extracted from the currently open article for the `L` picker.
    pub article_links: Vec<ArticleLink>,
    pub article_image_states: Vec<ArticleImageState>,
    article_images_version: u64,
    /// Full-screen image lightbox state inside Article view.
    pub image_lightbox_open: bool,
    pub image_lightbox_index: usize,
    /// Inline link picker modal state (`L` in Comments or Article view).
    pub link_picker_open: bool,
    pub link_picker_title: String,
    pub link_picker_links: Vec<ArticleLink>,
    pub link_picker_selected: usize,
    /// Whether inline article images are enabled (`I` toggles live).
    pub images_enabled: bool,
    /// Terminal graphics protocol picker, lazily initialized only when pixel
    /// images are enabled so `Picker::halfblocks()` does not mutate tmux
    /// `allow-passthrough` when images are disabled or non-TTY.
    pub picker: Option<Picker>,
    image_cache: HashMap<String, DynamicImage>,
    image_cache_order: VecDeque<String>,
    image_cache_bytes: usize,
    /// Top line of the visible article window.
    pub article_scroll: usize,
    /// Number of text rows visible in the article viewport (set by the UI
    /// each frame, used to clamp scrolling and size page steps).
    pub article_viewport: usize,
    /// Active search query in the article view, if any.
    pub article_active_search: Option<String>,
    article_cache: HashMap<String, ArticleText>,
    article_cache_order: VecDeque<String>,
    comments_cache: HashMap<String, StoryDetail>,
    comments_cache_order: VecDeque<String>,
    preview_comments_cache: HashMap<String, StoryDetail>,
    preview_comments_cache_order: VecDeque<String>,
    wrapped_comments_width: Option<usize>,
    wrapped_comments: Vec<Vec<String>>,
    collapsed_comment_ids: HashSet<String>,
    pub search_input: String,
    pub active_search: Option<String>,
    /// Active story-list filter query (`/` in List view; matches title, domain,
    /// submitter, or `#tag`).
    pub list_search_query: Option<String>,
    /// Global HN Algolia search results (`S` in List view).
    pub global_search_query: Option<String>,
    pub global_search_results: Vec<Story>,
    pub global_search_view: bool,
    pub global_search_loading: bool,
    /// Whether split-pane preview mode is enabled on wide terminals (`w` toggles).
    pub split_pane: bool,
    /// Vertical scroll offset inside the split-pane preview panel.
    pub preview_scroll: usize,
    /// Click targets recorded during the last draw pass for mouse interaction.
    pub hit_regions: UiHitRegions,
    pub profiling_enabled: bool,
    pub frame_count: u64,
    pub last_comments_load_ms: Option<u128>,
    pub story_detail_title: String,
    pub status: String,
    pub status_level: StatusLevel,
    /// Startup config/state warnings collected before the initial render so
    /// the first feed fetch does not wipe them before frame 1.
    pub startup_warnings: Vec<String>,
    pub pending_comments_request_id: u64,
    pub pending_article_request_id: u64,
    pub pending_search_request_id: u64,
    pub high_contrast: bool,
    pub theme: Theme,
    pub list_density: ListDensity,
    pub nav_mode: NavMode,
    pub needs_initial_load: bool,
    pub pending_refresh: bool,
    pub background_refreshing: bool,
    /// Recently viewed story keys (`<source>:<short_id>`), newest first.
    pub recent_story_keys: Vec<String>,
    stories_cache: HashMap<(Feed, u32), CachedStories>,
    stories_cache_order: VecDeque<(Feed, u32)>,
    prefetch_started_feeds: HashMap<Feed, (u32, Instant)>,
    filtered_indices_cache: Vec<usize>,
    filtered_indices_dirty: bool,
    stories_version: u64,
    comments_version: u64,
    needs_redraw: bool,
}

impl App {
    pub fn new() -> Self {
        Self {
            feed: Feed::Hottest,
            page: 1,
            stories: Vec::new(),
            selected: 0,
            hide_read: false,
            read_story_keys: HashSet::new(),
            read_order: VecDeque::new(),
            bookmarks: Vec::new(),
            bookmarks_view: false,
            feed_selected: 0,
            stories_loading: false,
            flow: AppFlowState::List,
            comments: Vec::new(),
            comment_selected: 0,
            comments_loading: false,
            comments_expected_total: None,
            pending_comment_story_id: None,
            pending_comment_feed: None,
            comment_story_id: None,
            comment_story_feed: None,
            current_story: None,
            comments_scroll: 0,
            comments_viewport_height: 0,
            pending_stories_request_id: 0,
            article_story_short_id: None,
            article_story_feed: None,
            article_loading: false,
            article_pending_url: None,
            article_title: String::new(),
            article_error: None,
            article_text: String::new(),
            article_lines: Vec::new(),
            article_lines_width: None,
            article_rows: Vec::new(),
            article_rows_key: None,
            article_images: Vec::new(),
            article_links: Vec::new(),
            article_image_states: Vec::new(),
            article_images_version: 0,
            image_lightbox_open: false,
            image_lightbox_index: 0,
            link_picker_open: false,
            link_picker_title: String::new(),
            link_picker_links: Vec::new(),
            link_picker_selected: 0,
            images_enabled: true,
            picker: None,
            image_cache: HashMap::new(),
            image_cache_order: VecDeque::new(),
            image_cache_bytes: 0,
            article_scroll: 0,
            article_viewport: 1,
            article_active_search: None,
            article_cache: HashMap::new(),
            article_cache_order: VecDeque::new(),
            comments_cache: HashMap::new(),
            comments_cache_order: VecDeque::new(),
            preview_comments_cache: HashMap::new(),
            preview_comments_cache_order: VecDeque::new(),
            wrapped_comments_width: None,
            wrapped_comments: Vec::new(),
            collapsed_comment_ids: HashSet::new(),
            search_input: String::new(),
            active_search: None,
            list_search_query: None,
            global_search_query: None,
            global_search_results: Vec::new(),
            global_search_view: false,
            global_search_loading: false,
            split_pane: false,
            preview_scroll: 0,
            hit_regions: UiHitRegions::default(),
            profiling_enabled: false,
            frame_count: 0,
            last_comments_load_ms: None,
            story_detail_title: String::new(),
            status: String::from("Loading..."),
            status_level: StatusLevel::Loading,
            startup_warnings: Vec::new(),
            pending_comments_request_id: 0,
            pending_article_request_id: 0,
            pending_search_request_id: 0,
            high_contrast: false,
            theme: Theme::default(),
            list_density: ListDensity::default(),
            nav_mode: NavMode::Paged,
            needs_initial_load: false,
            pending_refresh: false,
            background_refreshing: false,
            recent_story_keys: Vec::new(),
            stories_cache: HashMap::new(),
            stories_cache_order: VecDeque::new(),
            prefetch_started_feeds: HashMap::new(),
            feed_states: HashMap::new(),
            filtered_indices_cache: Vec::new(),
            filtered_indices_dirty: true,
            stories_version: 0,
            comments_version: 0,
            needs_redraw: true,
        }
    }

    /// The raw story collection backing the list view.
    #[must_use]
    pub fn active_stories(&self) -> &[Story] {
        if self.bookmarks_view {
            &self.bookmarks
        } else if self.global_search_view {
            &self.global_search_results
        } else {
            &self.stories
        }
    }

    /// Indices of the stories currently visible, honoring both the unread
    /// filter and any active list search query. Bookmarks are never hidden by
    /// the unread filter, but still respond to list search.
    #[must_use]
    pub fn visible_story_indices(&self) -> Vec<usize> {
        let stories = self.active_stories();
        let filter_unread = !self.bookmarks_view && self.hide_read;
        let query = self.list_search_query.as_deref();
        if !filter_unread && query.is_none() {
            return (0..stories.len()).collect();
        }
        stories
            .iter()
            .enumerate()
            .filter(|(_, story)| {
                (!filter_unread || !self.is_story_read(story))
                    && query.is_none_or(|q| story_matches_query(story, q))
            })
            .map(|(index, _)| index)
            .collect()
    }

    #[must_use]
    pub fn visible_story_count(&self) -> usize {
        let stories = self.active_stories();
        let filter_unread = !self.bookmarks_view && self.hide_read;
        let query = self.list_search_query.as_deref();
        if !filter_unread && query.is_none() {
            return stories.len();
        }
        stories
            .iter()
            .filter(|story| {
                (!filter_unread || !self.is_story_read(story))
                    && query.is_none_or(|q| story_matches_query(story, q))
            })
            .count()
    }

    /// Maps the visible-list selection onto the active story collection.
    fn selected_story_index(&self) -> Option<usize> {
        let stories = self.active_stories();
        let filter_unread = !self.bookmarks_view && self.hide_read;
        let query = self.list_search_query.as_deref();
        if !filter_unread && query.is_none() {
            return (self.selected < stories.len()).then_some(self.selected);
        }
        stories
            .iter()
            .enumerate()
            .filter(|(_, story)| {
                (!filter_unread || !self.is_story_read(story))
                    && query.is_none_or(|q| story_matches_query(story, q))
            })
            .map(|(index, _)| index)
            .nth(self.selected)
    }

    pub fn start_list_search(&mut self) {
        if matches!(self.flow, AppFlowState::List) {
            self.flow = AppFlowState::SearchingList;
            self.search_input = self.list_search_query.clone().unwrap_or_default();
            self.needs_redraw = true;
        }
    }

    /// Updates live incremental filtering while typing in list search mode.
    pub fn sync_live_list_search(&mut self) {
        let trimmed = self.search_input.trim().to_lowercase();
        self.list_search_query = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        self.clamp_list_selection();
        self.needs_redraw = true;
    }

    pub fn apply_list_search(&mut self) {
        self.sync_live_list_search();
        self.flow = match self.flow {
            AppFlowState::SearchingList => AppFlowState::List,
            AppFlowState::HelpSearchingList => AppFlowState::HelpList,
            flow => flow,
        };
        self.needs_redraw = true;
    }

    pub fn clear_list_search(&mut self) {
        self.flow = match self.flow {
            AppFlowState::SearchingList => AppFlowState::List,
            AppFlowState::HelpSearchingList => AppFlowState::HelpList,
            flow => flow,
        };
        self.search_input.clear();
        self.list_search_query = None;
        self.clamp_list_selection();
        self.needs_redraw = true;
    }

    pub fn toggle_split_pane(&mut self) -> bool {
        self.split_pane = !self.split_pane;
        self.preview_scroll = 0;
        self.needs_redraw = true;
        self.split_pane
    }

    pub fn scroll_preview(&mut self, delta: i32) {
        self.preview_scroll = self.preview_scroll.saturating_add_signed(delta as isize);
        self.needs_redraw = true;
    }

    pub fn is_global_search_input(&self) -> bool {
        matches!(
            self.flow,
            AppFlowState::SearchingGlobal | AppFlowState::HelpSearchingGlobal
        )
    }

    pub fn start_global_search(&mut self) {
        if matches!(self.flow, AppFlowState::List) {
            self.flow = AppFlowState::SearchingGlobal;
            self.search_input = self.global_search_query.clone().unwrap_or_default();
            self.needs_redraw = true;
        }
    }

    pub fn cancel_global_search(&mut self) {
        self.flow = match self.flow {
            AppFlowState::SearchingGlobal => AppFlowState::List,
            AppFlowState::HelpSearchingGlobal => AppFlowState::HelpList,
            flow => flow,
        };
        self.search_input.clear();
        self.needs_redraw = true;
    }

    pub fn set_status(&mut self, level: StatusLevel, text: impl Into<String>) {
        self.status = text.into();
        self.status_level = level;
        self.needs_redraw = true;
    }

    pub fn push_startup_warning(&mut self, warning: impl Into<String>) {
        let msg = warning.into();
        self.status = msg.clone();
        self.status_level = StatusLevel::Warning;
        self.startup_warnings.push(msg);
        self.needs_redraw = true;
    }

    pub fn allocate_comments_request_id(&mut self) -> u64 {
        self.pending_comments_request_id = self.pending_comments_request_id.saturating_add(1);
        self.pending_comments_request_id
    }

    pub fn allocate_article_request_id(&mut self) -> u64 {
        self.pending_article_request_id = self.pending_article_request_id.saturating_add(1);
        self.pending_article_request_id
    }

    pub fn allocate_search_request_id(&mut self) -> u64 {
        self.pending_search_request_id = self.pending_search_request_id.saturating_add(1);
        self.pending_search_request_id
    }

    pub fn begin_global_search_fetch(&mut self, query: String) {
        if !self.global_search_view && !self.bookmarks_view {
            self.feed_selected = self.selected;
        }
        self.flow = AppFlowState::List;
        self.bookmarks_view = false;
        self.global_search_view = true;
        self.global_search_loading = true;
        self.global_search_query = Some(query.clone());
        self.global_search_results.clear();
        self.list_search_query = None;
        self.selected = 0;
        self.preview_scroll = 0;
        self.set_status(
            StatusLevel::Loading,
            format!("Searching HN for \"{query}\"..."),
        );
    }

    pub fn apply_global_search_results(&mut self, query: String, stories: Vec<Story>) {
        if self.global_search_query.as_deref() != Some(query.as_str()) {
            return;
        }
        let count = stories.len();
        self.global_search_loading = false;
        self.global_search_results = stories;
        self.selected = 0;
        self.preview_scroll = 0;
        self.set_status(
            StatusLevel::Success,
            format!("HN search \"{query}\": {count} stories"),
        );
    }

    pub fn fail_global_search(&mut self, query: String, err: String) {
        if self.global_search_query.as_deref() != Some(query.as_str()) {
            return;
        }
        self.global_search_loading = false;
        self.set_status(
            StatusLevel::Error,
            format!("Error searching HN: {}", sanitize_single_line_text(&err)),
        );
    }

    pub fn leave_global_search_view(&mut self) {
        if self.global_search_view {
            self.global_search_view = false;
            self.global_search_loading = false;
            let max = self.visible_story_count().saturating_sub(1);
            self.selected = self.feed_selected.min(max);
            self.preview_scroll = 0;
            self.needs_redraw = true;
        }
    }

    pub fn open_link_picker(&mut self) -> bool {
        let (title, links) = match self.current_view() {
            View::Article => {
                let links = if !self.article_links.is_empty() {
                    self.article_links.clone()
                } else {
                    extract_web_urls(&self.article_text)
                };
                ("Article Links".to_string(), links)
            }
            View::Comments => {
                let selected_links = self
                    .selected_comment()
                    .map(|c| extract_web_urls(&c.comment_plain))
                    .unwrap_or_default();
                if !selected_links.is_empty() {
                    ("Comment Links".to_string(), selected_links)
                } else {
                    let mut all = Vec::new();
                    let mut seen = HashSet::new();
                    for c in &self.comments {
                        for link in extract_web_urls(&c.comment_plain) {
                            if seen.insert(link.url.clone()) {
                                all.push(link);
                                if all.len() >= crate::api::MAX_PICKER_LINKS {
                                    break;
                                }
                            }
                        }
                        if all.len() >= crate::api::MAX_PICKER_LINKS {
                            break;
                        }
                    }
                    ("Thread Links".to_string(), all)
                }
            }
            View::List => return false,
        };
        if links.is_empty() {
            self.link_picker_open = false;
            return false;
        }
        self.link_picker_title = title;
        self.link_picker_links = links;
        self.link_picker_selected = 0;
        self.link_picker_open = true;
        self.needs_redraw = true;
        true
    }

    pub fn close_link_picker(&mut self) {
        if self.link_picker_open {
            self.link_picker_open = false;
            self.needs_redraw = true;
        }
    }

    pub fn move_link_picker(&mut self, delta: i32) {
        let len = self.link_picker_links.len();
        if len == 0 {
            return;
        }
        let next = (self.link_picker_selected as i32 + delta).clamp(0, len as i32 - 1) as usize;
        self.link_picker_selected = next;
        self.needs_redraw = true;
    }

    #[must_use]
    pub fn selected_picker_link(&self) -> Option<&ArticleLink> {
        self.link_picker_links.get(self.link_picker_selected)
    }

    #[must_use]
    pub fn selected_story(&self) -> Option<&Story> {
        self.selected_story_index()
            .and_then(|index| self.active_stories().get(index))
    }

    pub fn clamp_list_selection(&mut self) {
        let count = self.visible_story_count();
        self.selected = if count == 0 {
            0
        } else {
            self.selected.min(count - 1)
        };
    }

    pub fn toggle_hide_read(&mut self) -> bool {
        self.hide_read = !self.hide_read;
        self.clamp_list_selection();
        self.needs_redraw = true;
        self.hide_read
    }

    #[must_use]
    pub fn is_story_read(&self, story: &Story) -> bool {
        self.read_story_keys
            .contains(&story_key(story.feed, &story.short_id))
    }

    pub fn mark_story_read(&mut self, feed: Feed, short_id: &str) {
        let key = story_key(feed, short_id);
        if !self.read_story_keys.insert(key.clone()) {
            return;
        }
        self.read_order.push_back(key);
        while self.read_order.len() > READ_HISTORY_CAPACITY {
            if let Some(evicted) = self.read_order.pop_front() {
                self.read_story_keys.remove(&evicted);
            }
        }
        self.needs_redraw = true;
    }

    pub fn load_read_history(&mut self, keys: Vec<String>) {
        let skip = keys.len().saturating_sub(READ_HISTORY_CAPACITY);
        for key in keys.into_iter().skip(skip) {
            if key.len() > 80 {
                continue;
            }
            if self.read_story_keys.insert(key.clone()) {
                self.read_order.push_back(key);
            }
        }
        while self.read_order.len() > READ_HISTORY_CAPACITY {
            if let Some(evicted) = self.read_order.pop_front() {
                self.read_story_keys.remove(&evicted);
            }
        }
    }

    #[must_use]
    pub fn read_history(&self) -> Vec<String> {
        self.read_order.iter().cloned().collect()
    }

    /// Records a viewed story for startup comment preloading. Keys are
    /// source-scoped so a Lobsters id and an HN id cannot collide.
    pub fn record_recent_story(&mut self, feed: Feed, short_id: &str) {
        let key = story_key(feed, short_id);
        self.recent_story_keys.retain(|existing| existing != &key);
        self.recent_story_keys.insert(0, key);
        self.recent_story_keys.truncate(10);
    }

    pub fn load_bookmarks(&mut self, mut bookmarks: Vec<Story>) {
        bookmarks.retain(|s| is_valid_short_id(&s.short_id));
        for story in &mut bookmarks {
            sanitize_story(story);
        }
        bookmarks.truncate(MAX_BOOKMARKS);
        self.bookmarks = bookmarks;
    }

    #[must_use]
    pub fn is_bookmarked(&self, story: &Story) -> bool {
        self.bookmarks.iter().any(|saved| same_story(saved, story))
    }

    /// Saves/unsaves the selected story. Returns `Some(true)` when the story
    /// was added, `Some(false)` when it was removed, and `None` if nothing is
    /// selected.
    pub fn toggle_selected_bookmark(&mut self) -> Option<bool> {
        let story = self.selected_story()?.clone();
        if let Some(index) = self
            .bookmarks
            .iter()
            .position(|saved| same_story(saved, &story))
        {
            self.bookmarks.remove(index);
            if self.bookmarks_view {
                self.clamp_list_selection();
            }
            self.needs_redraw = true;
            Some(false)
        } else {
            if self.bookmarks.len() >= MAX_BOOKMARKS {
                self.status = format!("Bookmark limit reached ({MAX_BOOKMARKS} max)");
                self.needs_redraw = true;
                return None;
            }
            self.bookmarks.push(story);
            self.needs_redraw = true;
            Some(true)
        }
    }

    /// Enters/leaves the bookmarks view, remembering the feed selection.
    /// Mutually exclusive with `global_search_view` so both cannot be active.
    pub fn toggle_bookmarks_view(&mut self) -> bool {
        self.bookmarks_view = !self.bookmarks_view;
        if self.bookmarks_view {
            if self.global_search_view {
                // Keep the original `feed_selected` saved before entering global search.
                self.global_search_view = false;
                self.global_search_loading = false;
            } else {
                self.feed_selected = self.selected;
            }
            self.selected = 0;
        } else {
            let max = self.visible_story_count().saturating_sub(1);
            self.selected = self.feed_selected.min(max);
        }
        self.preview_scroll = 0;
        self.needs_redraw = true;
        self.bookmarks_view
    }

    /// Selection to persist: the feed selection is what matters when the user
    /// quits while browsing bookmarks or global HN search results.
    #[must_use]
    pub fn feed_selection(&self) -> usize {
        if self.bookmarks_view || self.global_search_view {
            self.feed_selected
        } else {
            self.selected
        }
    }

    /// Visible feed indices, independent of the bookmarks view.
    fn feed_visible_indices(&self) -> Vec<usize> {
        if !self.hide_read {
            (0..self.stories.len()).collect()
        } else {
            self.stories
                .iter()
                .enumerate()
                .filter(|(_, story)| !self.is_story_read(story))
                .map(|(index, _)| index)
                .collect()
        }
    }

    /// Identity of the currently selected story, used to restore selection
    /// across restarts even if the list order or unread filter changed.
    #[must_use]
    pub fn selected_story_key(&self) -> Option<String> {
        self.selected_story().map(|story| story.key())
    }

    /// Identity of the selected story in the *feed* (not the bookmarks view).
    #[must_use]
    pub fn feed_selected_story_key(&self) -> Option<String> {
        let index = self.feed_selection();
        self.feed_visible_indices()
            .get(index)
            .and_then(|&raw| self.stories.get(raw))
            .map(|story| story.key())
    }

    /// Selects a story by source-scoped key. Returns false when the story is
    /// not in the current visible list (for example, filtered out as read).
    pub fn select_story_by_key(&mut self, key: &str) -> bool {
        let position = self.visible_story_indices().into_iter().position(|raw| {
            self.active_stories()
                .get(raw)
                .is_some_and(|story| story.key() == key)
        });
        match position {
            Some(position) => {
                self.selected = position;
                self.needs_redraw = true;
                true
            }
            None => false,
        }
    }

    /// Restores the session selection: prefer the source-scoped story key and
    /// fall back to the saved visible index. Returns true when the key matched.
    pub fn restore_selection(&mut self, story_key: Option<&str>, fallback: usize) -> bool {
        let visible = self.visible_story_count();
        if visible == 0 {
            return false;
        }
        if story_key.is_some_and(|key| self.select_story_by_key(key)) {
            return true;
        }
        self.selected = fallback.min(visible - 1);
        self.needs_redraw = true;
        false
    }

    // ---- Article view ----

    /// Enters the article view for a story and resets its per-view state.
    pub fn begin_article(&mut self, feed: Feed, short_id: String, title: String) {
        self.article_story_short_id = Some(short_id);
        self.article_story_feed = Some(feed);
        self.article_title = title;
        self.article_error = None;
        self.article_loading = false;
        self.article_pending_url = None;
        self.article_text.clear();
        self.article_lines.clear();
        self.article_lines_width = None;
        self.article_rows.clear();
        self.article_rows_key = None;
        self.article_images.clear();
        self.article_links.clear();
        self.article_image_states.clear();
        self.article_images_version = self.article_images_version.wrapping_add(1);
        self.image_lightbox_open = false;
        self.image_lightbox_index = 0;
        self.link_picker_open = false;
        self.article_scroll = 0;
        self.article_active_search = None;
        self.search_input.clear();
        self.flow = AppFlowState::Article;
        self.needs_redraw = true;
    }

    /// Marks an external article fetch as in flight.
    pub fn begin_article_fetch(&mut self, url: String) {
        self.article_loading = true;
        self.article_pending_url = Some(url);
        self.status = String::from("Loading article...");
        self.needs_redraw = true;
    }

    /// Applies fetched (or locally available) article text (without images).
    pub fn load_article_text(&mut self, title: String, text: String) {
        self.load_article_content(title, text, Vec::new());
    }

    /// Applies fetched article text together with extracted image metadata.
    pub fn load_article_content(&mut self, title: String, text: String, images: Vec<ArticleImage>) {
        let links = extract_web_urls(&text);
        self.load_article_full(title, text, images, links);
    }

    /// Applies fetched article text together with extracted images and hyperlinks.
    pub fn load_article_full(
        &mut self,
        title: String,
        text: String,
        images: Vec<ArticleImage>,
        links: Vec<ArticleLink>,
    ) {
        if !title.trim().is_empty() {
            self.article_title = title;
        }
        self.article_text = text;
        self.article_error = None;
        self.article_lines.clear();
        self.article_lines_width = None;
        self.article_rows.clear();
        self.article_rows_key = None;
        self.article_images = images;
        self.article_links = links;
        self.article_image_states = (0..self.article_images.len())
            .map(|_| ArticleImageState::Pending)
            .collect();
        self.article_images_version = self.article_images_version.wrapping_add(1);
        self.image_lightbox_open = false;
        self.image_lightbox_index = 0;
        self.link_picker_open = false;
        self.article_scroll = 0;
        self.clear_article_loading();
        self.flow = AppFlowState::Article;
        self.needs_redraw = true;
    }

    /// Records a failed article load; the view shows an error + recovery hint.
    pub fn fail_article(&mut self, message: String) {
        self.article_text.clear();
        self.article_lines.clear();
        self.article_lines_width = None;
        self.article_rows.clear();
        self.article_rows_key = None;
        self.article_images.clear();
        self.article_image_states.clear();
        self.image_lightbox_open = false;
        self.article_scroll = 0;
        self.clear_article_loading();
        let clean = sanitize_single_line_text(&message);
        self.article_error = Some(clean.clone());
        self.set_status(StatusLevel::Error, clean);
    }

    pub fn set_image_picker(&mut self, picker: Picker) {
        self.picker = Some(picker);
        self.article_rows_key = None;
    }

    pub fn ensure_image_picker(&mut self) -> Picker {
        self.picker.get_or_insert_with(Picker::halfblocks).clone()
    }

    #[must_use]
    pub fn image_protocol_label(&self) -> &'static str {
        match self.picker.as_ref().map(Picker::protocol_type) {
            Some(ProtocolType::Kitty) => "Kitty",
            Some(ProtocolType::Iterm2) => "iTerm2",
            Some(ProtocolType::Sixel) => "Sixel",
            Some(ProtocolType::Halfblocks) | None => "Halfblocks",
        }
    }

    /// Whether the UI should render pixel/halfblock images inline and in the
    /// lightbox. Disabled in `Theme::Ansi` (strictly 16-color, no RGB) and
    /// `high_contrast` mode so accessibility contracts always hold.
    #[must_use]
    pub fn can_render_pixel_images(&self) -> bool {
        self.images_enabled && !self.high_contrast && self.theme != Theme::Ansi
    }

    #[must_use]
    pub fn article_images_loading(&self) -> bool {
        self.article_image_states
            .iter()
            .any(|s| matches!(s, ArticleImageState::Loading))
    }

    #[must_use]
    pub fn cached_image(&self, url: &str) -> Option<DynamicImage> {
        self.image_cache.get(url).cloned()
    }

    pub fn cache_image(&mut self, url: String, image: DynamicImage) {
        let img_bytes = image_approx_bytes(&image);
        if let Some(prev) = self.image_cache.remove(&url) {
            self.image_cache_bytes = self
                .image_cache_bytes
                .saturating_sub(image_approx_bytes(&prev));
            self.image_cache_order.retain(|existing| existing != &url);
        }
        if img_bytes > IMAGE_CACHE_MAX_BYTES {
            return;
        }
        self.image_cache.insert(url.clone(), image);
        self.image_cache_order.push_back(url);
        self.image_cache_bytes = self.image_cache_bytes.saturating_add(img_bytes);
        while self.image_cache_order.len() > IMAGE_CACHE_CAPACITY
            || self.image_cache_bytes > IMAGE_CACHE_MAX_BYTES
        {
            if let Some(evicted) = self.image_cache_order.pop_front() {
                if let Some(old) = self.image_cache.remove(&evicted) {
                    self.image_cache_bytes = self
                        .image_cache_bytes
                        .saturating_sub(image_approx_bytes(&old));
                }
            } else {
                break;
            }
        }
    }

    pub fn set_article_image_loading(&mut self, idx: usize) {
        if let Some(slot) = self.article_image_states.get_mut(idx) {
            *slot = ArticleImageState::Loading;
            self.article_images_version = self.article_images_version.wrapping_add(1);
            self.needs_redraw = true;
        }
    }

    pub fn apply_article_image_loaded(
        &mut self,
        idx: usize,
        url: String,
        image: DynamicImage,
        inline: Option<SlicedProtocol>,
        inline_cols: u16,
    ) {
        self.cache_image(url, image.clone());
        if let Some(slot) = self.article_image_states.get_mut(idx) {
            *slot = ArticleImageState::Loaded {
                image,
                inline,
                inline_cols,
                lightbox: None,
                lightbox_size: (0, 0),
            };
            self.article_images_version = self.article_images_version.wrapping_add(1);
            self.article_rows_key = None;
            self.needs_redraw = true;
        }
    }

    pub fn apply_article_image_failed(&mut self, idx: usize, error: String) {
        if let Some(slot) = self.article_image_states.get_mut(idx) {
            *slot = ArticleImageState::Failed(sanitize_single_line_text(&error));
            self.article_images_version = self.article_images_version.wrapping_add(1);
            self.article_rows_key = None;
            self.needs_redraw = true;
        }
    }

    /// Encodes a cached/loaded image into an inline `SlicedProtocol` fitting
    /// `max_cols` × `INLINE_IMAGE_MAX_ROWS` if needed.
    pub fn ensure_inline_image_encoded(&mut self, idx: usize, max_cols: u16) {
        let target_cols = max_cols.clamp(8, INLINE_IMAGE_MAX_COLS);
        // Only re-encode when the target width changed (setting `inline_cols`
        // even on Err prevents infinite per-frame encode retries).
        let needs_encode = match self.article_image_states.get(idx) {
            Some(ArticleImageState::Loaded { inline_cols, .. }) => *inline_cols != target_cols,
            _ => false,
        };
        if !needs_encode {
            return;
        }
        let picker = self.ensure_image_picker();
        if let Some(ArticleImageState::Loaded {
            image,
            inline,
            inline_cols,
            ..
        }) = self.article_image_states.get_mut(idx)
        {
            let target = Size::new(target_cols, INLINE_IMAGE_MAX_ROWS);
            *inline =
                SlicedProtocol::new_with_resize(&picker, image.clone(), target, Resize::Fit(None))
                    .ok();
            *inline_cols = target_cols;
            self.article_images_version = self.article_images_version.wrapping_add(1);
            self.article_rows_key = None;
        }
    }

    /// Lazily encodes a full-resolution `Protocol` for the lightbox modal at
    /// exact cell dimensions `(width, height)`, evicting non-active lightbox
    /// buffers so only one full-screen protocol is retained in memory.
    pub fn ensure_lightbox_protocol(&mut self, idx: usize, width: u16, height: u16) {
        if width < 4 || height < 2 {
            return;
        }
        let needs_encode = match self.article_image_states.get(idx) {
            Some(ArticleImageState::Loaded {
                lightbox,
                lightbox_size,
                ..
            }) => lightbox.is_none() || *lightbox_size != (width, height),
            _ => false,
        };
        if !needs_encode {
            return;
        }
        let picker = self.ensure_image_picker();
        for (i, slot) in self.article_image_states.iter_mut().enumerate() {
            if i != idx {
                if let ArticleImageState::Loaded {
                    lightbox,
                    lightbox_size,
                    ..
                } = slot
                {
                    *lightbox = None;
                    *lightbox_size = (0, 0);
                }
            }
        }
        if let Some(ArticleImageState::Loaded {
            image,
            lightbox,
            lightbox_size,
            ..
        }) = self.article_image_states.get_mut(idx)
        {
            *lightbox = picker
                .new_protocol(image.clone(), Size::new(width, height), Resize::Fit(None))
                .ok();
            *lightbox_size = (width, height);
        }
    }

    pub fn toggle_image_lightbox(&mut self) -> bool {
        if self.article_images.is_empty() {
            self.image_lightbox_open = false;
            return false;
        }
        self.image_lightbox_open = !self.image_lightbox_open;
        if self.image_lightbox_open {
            // Default to the image currently visible near the scroll position,
            // or keep the last valid index.
            if let Some(visible_idx) = self.first_visible_article_image() {
                self.image_lightbox_index = visible_idx;
            } else {
                self.image_lightbox_index = self
                    .image_lightbox_index
                    .min(self.article_images.len().saturating_sub(1));
            }
        } else {
            self.clear_lightbox_protocols();
        }
        self.needs_redraw = true;
        self.image_lightbox_open
    }

    pub fn clear_lightbox_protocols(&mut self) {
        for slot in &mut self.article_image_states {
            if let ArticleImageState::Loaded {
                lightbox,
                lightbox_size,
                ..
            } = slot
            {
                *lightbox = None;
                *lightbox_size = (0, 0);
            }
        }
    }

    pub fn close_image_lightbox(&mut self) {
        if self.image_lightbox_open {
            self.image_lightbox_open = false;
            self.clear_lightbox_protocols();
            self.needs_redraw = true;
        }
    }

    pub fn step_image_lightbox(&mut self, delta: i32) {
        let len = self.article_images.len();
        if len == 0 {
            return;
        }
        let next = (self.image_lightbox_index as i32 + delta).rem_euclid(len as i32) as usize;
        self.image_lightbox_index = next;
        self.needs_redraw = true;
    }

    pub fn toggle_images_enabled(&mut self) -> bool {
        self.images_enabled = !self.images_enabled;
        self.article_rows_key = None;
        if !self.images_enabled {
            self.image_lightbox_open = false;
            self.clear_lightbox_protocols();
        }
        self.needs_redraw = true;
        self.images_enabled
    }

    fn first_visible_article_image(&self) -> Option<usize> {
        let start = self.article_scroll;
        let end = (start + self.article_viewport.max(1)).min(self.article_rows.len());
        for row in self.article_rows.get(start..end).unwrap_or_default() {
            match *row {
                ArticleDisplayRow::ImageBody { image_idx, .. }
                | ArticleDisplayRow::ImageCaption { image_idx }
                | ArticleDisplayRow::ImagePlaceholder { image_idx } => return Some(image_idx),
                ArticleDisplayRow::Text(_) => {}
            }
        }
        None
    }

    pub fn clear_article_loading(&mut self) {
        self.article_loading = false;
        self.article_pending_url = None;
    }

    /// Cancels an in-flight article load (e.g. when returning to the story
    /// list) so late results cannot re-enter Article view or overwrite status.
    pub fn cancel_article_loading(&mut self) {
        self.clear_article_loading();
        self.article_story_feed = None;
        self.article_story_short_id = None;
    }

    #[must_use]
    pub fn cached_article(&self, feed: Feed, short_id: &str) -> Option<ArticleText> {
        self.article_cache.get(&story_key(feed, short_id)).cloned()
    }

    pub fn cache_article(&mut self, feed: Feed, short_id: String, article: ArticleText) {
        let key = story_key(feed, &short_id);
        if self.article_cache.contains_key(&key) {
            self.article_cache_order.retain(|id| id != &key);
        }
        self.article_cache.insert(key.clone(), article);
        self.article_cache_order.push_back(key);

        while self.article_cache_order.len() > ARTICLE_CACHE_CAPACITY {
            if let Some(evicted) = self.article_cache_order.pop_front() {
                self.article_cache.remove(&evicted);
            }
        }
    }

    pub fn invalidate_article_cache(&mut self, feed: Feed, short_id: &str) {
        let key = story_key(feed, short_id);
        self.article_cache.remove(&key);
        self.article_cache_order.retain(|id| id != &key);
    }

    /// Wraps the article text and expands inline image markers for the current
    /// viewport width (cached by width + image renderability + image version).
    pub fn ensure_article_lines(&mut self, width: usize) {
        let can_render_images = self.can_render_pixel_images();
        let target_cols = (width as u16).clamp(8, INLINE_IMAGE_MAX_COLS);
        if can_render_images {
            for idx in 0..self.article_images.len() {
                self.ensure_inline_image_encoded(idx, target_cols);
            }
        }
        let key = (width, can_render_images, self.article_images_version);
        if self.article_rows_key == Some(key) {
            return;
        }
        self.article_rows_key = Some(key);
        self.article_lines_width = Some(width);

        let wrap_options = textwrap::Options::new(width.max(1))
            .break_words(true)
            .word_splitter(textwrap::WordSplitter::NoHyphenation);
        let mut rows: Vec<ArticleDisplayRow> = Vec::new();
        let mut plain_lines: Vec<String> = Vec::new();

        for paragraph in self.article_text.replace('\r', "").lines() {
            if let Some(image_idx) = parse_article_image_marker(paragraph) {
                if image_idx < self.article_images.len() {
                    if can_render_images {
                        if let Some(ArticleImageState::Loaded {
                            inline: Some(sliced),
                            ..
                        }) = self.article_image_states.get(image_idx)
                        {
                            let h = sliced.size().height.max(1) as usize;
                            for r in 0..h {
                                rows.push(ArticleDisplayRow::ImageBody {
                                    image_idx,
                                    row_in_image: r,
                                });
                                plain_lines.push(String::new());
                            }
                            rows.push(ArticleDisplayRow::ImageCaption { image_idx });
                            plain_lines.push(String::new());
                            continue;
                        }
                    }
                    rows.push(ArticleDisplayRow::ImagePlaceholder { image_idx });
                    plain_lines.push(String::new());
                }
                continue;
            }
            let cleaned = crate::api::sanitize_terminal_text(paragraph);
            let normalized = cleaned.replace('\t', "    ");
            let trimmed = normalized.trim_end();
            if trimmed.is_empty() {
                rows.push(ArticleDisplayRow::Text(String::new()));
                plain_lines.push(String::new());
                continue;
            }
            for wrapped in textwrap::wrap(trimmed, &wrap_options) {
                let s = wrapped.into_owned();
                plain_lines.push(s.clone());
                rows.push(ArticleDisplayRow::Text(s));
            }
        }
        self.article_rows = rows;
        self.article_lines = plain_lines;
    }

    #[must_use]
    pub fn article_lines(&self) -> &[String] {
        &self.article_lines
    }

    #[must_use]
    pub fn article_rows(&self) -> &[ArticleDisplayRow] {
        &self.article_rows
    }

    #[must_use]
    pub fn article_lines_len(&self) -> usize {
        self.article_rows.len()
    }

    #[must_use]
    pub fn article_text_is_empty(&self) -> bool {
        self.article_text.is_empty()
    }

    /// Rough reading time in whole minutes (~220 wpm, minimum 1 min when non-empty).
    #[must_use]
    pub fn article_estimated_read_minutes(&self) -> Option<usize> {
        let words: usize = self
            .article_text
            .lines()
            .filter(|l| parse_article_image_marker(l).is_none())
            .map(|l| l.split_whitespace().count())
            .sum();
        if words == 0 {
            return None;
        }
        Some(words.div_ceil(220).max(1))
    }

    /// Keeps the scroll offset inside the article's content.
    pub fn clamp_article_scroll(&mut self) {
        let max_scroll = self
            .article_rows
            .len()
            .saturating_sub(self.article_viewport.max(1));
        self.article_scroll = self.article_scroll.min(max_scroll);
    }

    /// Scrolls the article by one viewport height per step.
    pub fn article_page(&mut self, delta: i32) {
        let step = self.article_viewport.max(1) as i32;
        self.article_scroll = self
            .article_scroll
            .saturating_add_signed((delta * step) as isize);
        self.clamp_article_scroll();
        self.needs_redraw = true;
    }

    pub fn start_article_search(&mut self) {
        if matches!(self.flow, AppFlowState::Article) {
            self.flow = AppFlowState::SearchingArticle;
            self.search_input = self.article_active_search.clone().unwrap_or_default();
            self.needs_redraw = true;
        }
    }

    pub fn apply_article_search(&mut self) {
        let query = self.search_input.trim().to_lowercase();
        self.article_active_search = if query.is_empty() { None } else { Some(query) };
        self.flow = match self.flow {
            AppFlowState::SearchingArticle => AppFlowState::Article,
            AppFlowState::HelpSearchingArticle => AppFlowState::HelpArticle,
            flow => flow,
        };
        if let Some(first) = self.article_matching_lines().first().copied() {
            self.article_scroll = first;
        }
        self.needs_redraw = true;
    }

    pub fn clear_article_search(&mut self) {
        self.flow = match self.flow {
            AppFlowState::SearchingArticle => AppFlowState::Article,
            AppFlowState::HelpSearchingArticle => AppFlowState::HelpArticle,
            flow => flow,
        };
        self.search_input.clear();
        self.needs_redraw = true;
    }

    #[must_use]
    pub fn article_matching_lines(&self) -> Vec<usize> {
        let Some(query) = self.article_active_search.as_ref() else {
            return Vec::new();
        };
        self.article_lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.to_lowercase().contains(query.as_str()))
            .map(|(index, _)| index)
            .collect()
    }

    /// Moves the article scroll to the next matching line, wrapping around.
    pub fn next_article_match(&mut self) -> bool {
        let matches = self.article_matching_lines();
        if matches.is_empty() {
            return false;
        }
        self.article_scroll = matches
            .iter()
            .copied()
            .find(|&index| index > self.article_scroll)
            .unwrap_or(matches[0]);
        self.needs_redraw = true;
        true
    }

    pub fn set_current_story(&mut self, story: Story) {
        self.current_story = Some(story);
    }

    #[must_use]
    pub fn current_story(&self) -> Option<&Story> {
        self.current_story.as_ref()
    }

    #[must_use]
    pub fn selected_comment(&self) -> Option<&Comment> {
        self.comments.get(self.comment_selected)
    }

    #[must_use]
    pub fn comments_scroll(&self) -> usize {
        self.comments_scroll
    }

    #[must_use]
    pub fn comments_viewport_height(&self) -> usize {
        self.comments_viewport_height
    }

    #[must_use]
    pub fn comment_story_id(&self) -> Option<&str> {
        self.comment_story_id.as_deref()
    }

    #[must_use]
    pub fn current_view(&self) -> View {
        match self.flow {
            AppFlowState::List
            | AppFlowState::SearchingList
            | AppFlowState::SearchingGlobal
            | AppFlowState::HelpList
            | AppFlowState::HelpSearchingList
            | AppFlowState::HelpSearchingGlobal => View::List,
            AppFlowState::Comments
            | AppFlowState::SearchingComments
            | AppFlowState::HelpComments
            | AppFlowState::HelpSearchingComments => View::Comments,
            AppFlowState::Article
            | AppFlowState::SearchingArticle
            | AppFlowState::HelpArticle
            | AppFlowState::HelpSearchingArticle => View::Article,
            AppFlowState::Quitting => View::List,
        }
    }

    #[must_use]
    pub fn is_help_visible(&self) -> bool {
        matches!(
            self.flow,
            AppFlowState::HelpList
                | AppFlowState::HelpSearchingList
                | AppFlowState::HelpSearchingGlobal
                | AppFlowState::HelpComments
                | AppFlowState::HelpSearchingComments
                | AppFlowState::HelpArticle
                | AppFlowState::HelpSearchingArticle
        )
    }

    #[must_use]
    pub fn is_search_mode(&self) -> bool {
        matches!(
            self.flow,
            AppFlowState::SearchingList
                | AppFlowState::HelpSearchingList
                | AppFlowState::SearchingGlobal
                | AppFlowState::HelpSearchingGlobal
                | AppFlowState::SearchingComments
                | AppFlowState::HelpSearchingComments
                | AppFlowState::SearchingArticle
                | AppFlowState::HelpSearchingArticle
        )
    }

    #[must_use]
    pub fn is_quitting(&self) -> bool {
        matches!(self.flow, AppFlowState::Quitting)
    }

    pub fn move_selection(&mut self, delta: i32) {
        match self.current_view() {
            View::List => {
                let len = self.visible_story_count();
                if len == 0 {
                    return;
                }
                let mut idx = self.selected as i32 + delta;
                if idx < 0 {
                    idx = 0;
                }
                if idx >= len as i32 {
                    idx = len as i32 - 1;
                }
                if self.selected != idx as usize {
                    self.selected = idx as usize;
                    self.preview_scroll = 0;
                }
            }
            View::Comments => self.move_comment_selection(delta),
            View::Article => {
                self.article_scroll = self.article_scroll.saturating_add_signed(delta as isize);
                self.clamp_article_scroll();
            }
        }
        self.needs_redraw = true;
    }

    fn hop_comment(&mut self, delta: i32) {
        let filtered = self.filtered_comment_indices();
        if filtered.is_empty() {
            return;
        }
        let pos = filtered
            .iter()
            .position(|&i| i == self.comment_selected)
            .unwrap_or(0) as i32;
        let mut new_pos = pos + delta;
        if new_pos < 0 {
            new_pos = 0;
        }
        if new_pos >= filtered.len() as i32 {
            new_pos = filtered.len() as i32 - 1;
        }
        self.comment_selected = filtered[new_pos as usize];
    }

    /// Pager-style movement: when the selected comment is taller than the
    /// viewport, first scroll within it line by line; only when its content is
    /// exhausted does the selection move to the adjacent comment.
    fn move_comment_selection(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let Some(layout) = self.comment_layout() else {
            self.hop_comment(delta);
            self.reconcile_comments_scroll();
            return;
        };
        let v = self.comments_viewport_height;
        let Some(pos) = layout.selected else {
            self.hop_comment(delta);
            self.reconcile_comments_scroll();
            return;
        };
        if v == 0 || delta.unsigned_abs() != 1 {
            self.hop_comment(delta);
            self.reconcile_comments_scroll();
            return;
        }
        let sel = layout.spans[pos];
        if delta > 0 {
            if sel.content_end() > self.comments_scroll + v {
                self.comments_scroll =
                    (self.comments_scroll + 1).min(layout.total_lines.saturating_sub(v));
                return;
            }
            self.hop_comment(1);
        } else {
            if sel.start < self.comments_scroll {
                self.comments_scroll -= 1;
                return;
            }
            self.hop_comment(-1);
        }
        self.reconcile_comments_scroll();
    }

    /// Page by one viewport within the selected comment, advancing to the
    /// comment that covers the new window top once the block is passed.
    pub fn page_comments(&mut self, forward: bool) {
        let v = self.comments_viewport_height;
        let step: i32 = if forward { 1 } else { -1 };
        let Some(layout) = self.comment_layout() else {
            self.hop_comment(step);
            self.reconcile_comments_scroll();
            self.needs_redraw = true;
            return;
        };
        if v == 0 {
            self.hop_comment(step);
            self.reconcile_comments_scroll();
            self.needs_redraw = true;
            return;
        }
        let max_scroll = layout.total_lines.saturating_sub(v);
        self.comments_scroll = if forward {
            (self.comments_scroll + v).min(max_scroll)
        } else {
            self.comments_scroll.saturating_sub(v)
        };
        if let Some(span) = layout.span_at(self.comments_scroll) {
            self.comment_selected = span.index;
        }
        self.reconcile_comments_scroll();
        self.needs_redraw = true;
    }

    pub fn jump_top(&mut self) {
        match self.current_view() {
            View::List => {
                self.selected = 0;
                self.preview_scroll = 0;
            }
            View::Comments => {
                if let Some(first) = self.filtered_comment_indices().first().copied() {
                    self.comment_selected = first;
                }
                self.reconcile_comments_scroll();
            }
            View::Article => self.article_scroll = 0,
        }
        self.needs_redraw = true;
    }

    pub fn jump_bottom(&mut self) {
        match self.current_view() {
            View::List => {
                self.selected = self.visible_story_count().saturating_sub(1);
                self.preview_scroll = 0;
            }
            View::Comments => {
                if let Some(last) = self.filtered_comment_indices().last().copied() {
                    self.comment_selected = last;
                }
                self.reconcile_comments_scroll();
            }
            View::Article => {
                self.article_scroll = usize::MAX;
                self.clamp_article_scroll();
            }
        }
        self.needs_redraw = true;
    }

    pub fn next_page(&mut self) {
        self.page = self.page.saturating_add(1);
    }

    pub fn prev_page(&mut self) {
        self.page = self.page.saturating_sub(1).max(1);
    }

    pub fn begin_stories_loading(&mut self) -> u64 {
        self.stories_loading = true;
        // Explicit user-driven load supersedes any in-flight background refresh.
        self.background_refreshing = false;
        self.pending_stories_request_id = self.pending_stories_request_id.saturating_add(1);
        self.status_level = StatusLevel::Loading;
        self.status = if self.nav_mode == NavMode::Infinite {
            if self.stories.is_empty() {
                "Loading stories...".to_string()
            } else {
                "Loading more stories...".to_string()
            }
        } else {
            format!("Loading {} page {}...", self.feed.label(), self.page)
        };
        self.pending_stories_request_id
    }

    pub fn is_current_stories_request(&self, request_id: u64) -> bool {
        request_id == self.pending_stories_request_id
    }

    pub fn allocate_request_id(&mut self) -> u64 {
        self.pending_stories_request_id = self.pending_stories_request_id.saturating_add(1);
        self.pending_stories_request_id
    }

    pub fn finish_stories_loading(&mut self) {
        self.stories_loading = false;
    }

    #[must_use]
    pub fn needs_more_stories(&self) -> bool {
        let visible = self.visible_story_count();
        self.nav_mode == NavMode::Infinite
            && !self.bookmarks_view
            && !self.global_search_view
            && self.feed != Feed::Rss
            && visible > 0
            && !self.stories_loading
            && self.selected + INFINITE_SCROLL_LOOKAHEAD >= visible
    }

    /// Auto-preload: should we immediately chain-load the next page?
    /// Unlike needs_more_stories (which requires lookahead from scroll position),
    /// this fires on every frame after a page finishes, creating a continuous
    /// chain: page 1 → page 2 → ... → prefetch_max_pages.
    #[must_use]
    pub fn should_preload_next_page(&self, prefetch_max_pages: u32) -> bool {
        self.nav_mode == NavMode::Infinite
            && !self.bookmarks_view
            && !self.global_search_view
            && self.feed != Feed::Rss
            && !self.stories.is_empty()
            && !self.stories_loading
            && self.page < prefetch_max_pages
    }

    pub fn append_stories(&mut self, stories: Vec<Story>) {
        let remaining = MAX_INFINITE_STORIES.saturating_sub(self.stories.len());
        if remaining > 0 {
            self.stories.extend(stories.into_iter().take(remaining));
        }
        self.status = format!("Loaded {} stories", self.stories.len());
        self.stories_version = self.stories_version.wrapping_add(1);
        self.needs_redraw = true;
    }

    pub fn reset_stories(&mut self) {
        self.stories.clear();
        self.selected = 0;
        self.page = 1;
        self.feed_states.remove(&self.feed);
        self.prefetch_started_feeds.remove(&self.feed);
        self.stories_version = self.stories_version.wrapping_add(1);
        self.needs_redraw = true;
    }

    /// Switch to another feed, preserving the current feed's stories/page/selection
    /// so that cycling back is instant (no cache lookup or network fetch needed).
    pub fn switch_feed(&mut self, next: Feed) {
        if next == self.feed {
            return;
        }
        self.feed_states.insert(
            self.feed,
            FeedState {
                stories: std::mem::take(&mut self.stories),
                page: self.page,
                selected: self.selected,
            },
        );
        if let Some(state) = self.feed_states.remove(&next) {
            self.stories = state.stories;
            self.page = state.page;
            self.selected = state
                .selected
                .min(self.visible_story_count().saturating_sub(1));
        } else {
            self.stories = Vec::new();
            self.page = 1;
            self.selected = 0;
        }
        self.feed = next;
        self.background_refreshing = false;
        self.pending_stories_request_id = self.pending_stories_request_id.wrapping_add(1);
        self.stories_loading = false;
        self.stories_version = self.stories_version.wrapping_add(1);
        self.needs_redraw = true;
    }

    #[must_use]
    pub fn cached_stories(&self, feed: Feed, page: u32) -> Option<CachedStories> {
        self.stories_cache.get(&(feed, page)).cloned()
    }

    pub fn cache_stories(&mut self, feed: Feed, page: u32, stories: &[Story]) {
        self.cache_stories_entry(feed, page, CachedStories::new(stories.to_vec()));
    }

    pub fn cache_stories_entry(&mut self, feed: Feed, page: u32, entry: CachedStories) {
        // Update insertion order (move to back if exists)
        self.stories_cache_order.retain(|k| k != &(feed, page));
        self.stories_cache_order.push_back((feed, page));
        self.stories_cache.insert((feed, page), entry);
        // Evict oldest entries when over capacity
        while self.stories_cache_order.len() > STORIES_CACHE_CAPACITY {
            if let Some(evicted) = self.stories_cache_order.pop_front() {
                self.stories_cache.remove(&evicted);
            }
        }
    }

    /// Returns `true` if a prefetch up to `target_max_page` should be spawned
    /// for `feed`. Allows upgrading a shallow startup prefetch (e.g. page 2)
    /// to a deep prefetch (e.g. page 20) on first visit, and re-enables
    /// prefetching once the 300s cache TTL expires, while preventing duplicate
    /// thread storms on rapid tab switching.
    #[must_use]
    pub fn begin_feed_prefetch(&mut self, feed: Feed, target_max_page: u32) -> bool {
        let now = Instant::now();
        if let Some(&(prev_max, started_at)) = self.prefetch_started_feeds.get(&feed) {
            if target_max_page <= prev_max && started_at.elapsed() < PREFETCH_COOLDOWN {
                return false;
            }
        }
        self.prefetch_started_feeds
            .insert(feed, (target_max_page, now));
        true
    }

    pub fn invalidate_feed_story_cache(&mut self, feed: Feed) {
        self.stories_cache
            .retain(|(cached_feed, _), _| *cached_feed != feed);
        self.stories_cache_order.retain(|(f, _)| *f != feed);
        self.prefetch_started_feeds.remove(&feed);
        self.feed_states.remove(&feed);
    }

    /// Seed the feed state from in-memory cache so the first Tab to this feed is instant.
    pub fn seed_feed_state(&mut self, feed: Feed) {
        if self.feed_states.contains_key(&feed) || feed == self.feed {
            return;
        }
        if let Some(cached) = self.cached_stories(feed, 1) {
            self.feed_states.insert(
                feed,
                FeedState {
                    stories: cached.stories,
                    page: 1,
                    selected: 0,
                },
            );
        }
    }

    pub fn invalidate_page_cache(&mut self, feed: Feed, page: u32) {
        self.stories_cache.remove(&(feed, page));
        self.stories_cache_order.retain(|k| *k != (feed, page));
    }

    pub fn clear_comments_loading(&mut self) {
        self.comments_loading = false;
        self.comments_expected_total = None;
        self.pending_comment_story_id = None;
        self.pending_comment_feed = None;
    }

    /// Records the story the comments pane belongs to. Returns true when the
    /// story changed, in which case per-story state (selection, scroll, search,
    /// collapses) is reset.
    fn adopt_comments_story(&mut self, feed: Feed, short_id: &str) -> bool {
        if self.comment_story_feed == Some(feed)
            && self.comment_story_id.as_deref() == Some(short_id)
        {
            return false;
        }
        self.comment_story_feed = Some(feed);
        self.comment_story_id = Some(short_id.to_string());
        self.comment_selected = 0;
        self.comments_scroll = 0;
        self.active_search = None;
        self.search_input.clear();
        self.collapsed_comment_ids.clear();
        true
    }

    pub fn begin_comments_loading(
        &mut self,
        feed: Feed,
        story_short_id: String,
        loading_title: String,
    ) {
        self.comments_loading = true;
        self.pending_comment_story_id = Some(story_short_id.clone());
        self.pending_comment_feed = Some(feed);
        self.adopt_comments_story(feed, &story_short_id);
        self.story_detail_title = loading_title;
        self.comments.clear();
        self.clear_wrapped_comments();
        self.flow = AppFlowState::Comments;
        self.status = String::from("Loading comments...");
        self.mark_filtered_indices_dirty();
        self.comments_version = self.comments_version.wrapping_add(1);
        self.needs_redraw = true;
    }

    pub fn load_comments_detail(&mut self, feed: Feed, short_id: &str, detail: StoryDetail) {
        self.adopt_comments_story(feed, short_id);
        self.story_detail_title = detail.title;
        self.comments = detail.comments;
        self.comment_selected = self
            .comment_selected
            .min(self.comments.len().saturating_sub(1));
        self.clear_wrapped_comments();
        self.flow = AppFlowState::Comments;
        self.clear_comments_loading();
        self.status = format!("{} comments", self.comments.len());
        self.mark_filtered_indices_dirty();
        self.comments_version = self.comments_version.wrapping_add(1);
        self.needs_redraw = true;
    }

    pub fn load_comments_partial(&mut self, feed: Feed, short_id: &str, detail: StoryDetail) {
        self.adopt_comments_story(feed, short_id);
        let previous_selected = self.comment_selected;
        self.story_detail_title = detail.title;
        self.comments = detail.comments;
        self.comment_selected = if self.comments.is_empty() {
            0
        } else {
            previous_selected.min(self.comments.len() - 1)
        };
        self.clear_wrapped_comments();
        self.flow = AppFlowState::Comments;
        self.mark_filtered_indices_dirty();
        self.comments_version = self.comments_version.wrapping_add(1);
        self.needs_redraw = true;
    }

    #[must_use]
    pub fn cached_story_detail(&self, feed: Feed, short_id: &str) -> Option<StoryDetail> {
        self.comments_cache.get(&story_key(feed, short_id)).cloned()
    }

    pub fn cache_story_detail(&mut self, feed: Feed, short_id: String, detail: StoryDetail) {
        let key = story_key(feed, &short_id);
        if self.comments_cache.contains_key(&key) {
            self.comments_cache_order.retain(|id| id != &key);
        }
        self.comments_cache.insert(key.clone(), detail);
        self.comments_cache_order.push_back(key);

        while self.comments_cache_order.len() > COMMENTS_CACHE_CAPACITY {
            if let Some(evicted_id) = self.comments_cache_order.pop_front() {
                self.comments_cache.remove(&evicted_id);
            }
        }
    }

    #[must_use]
    pub fn cached_preview_detail(&self, feed: Feed, short_id: &str) -> Option<StoryDetail> {
        let key = story_key(feed, short_id);
        self.comments_cache
            .get(&key)
            .or_else(|| self.preview_comments_cache.get(&key))
            .cloned()
    }

    pub fn cache_preview_detail(&mut self, feed: Feed, short_id: String, detail: StoryDetail) {
        let key = story_key(feed, &short_id);
        if self.preview_comments_cache.contains_key(&key) {
            self.preview_comments_cache_order.retain(|id| id != &key);
        }
        self.preview_comments_cache.insert(key.clone(), detail);
        self.preview_comments_cache_order.push_back(key);
        while self.preview_comments_cache_order.len() > COMMENTS_CACHE_CAPACITY {
            if let Some(evicted_id) = self.preview_comments_cache_order.pop_front() {
                self.preview_comments_cache.remove(&evicted_id);
            }
        }
    }

    pub fn invalidate_story_cache(&mut self, feed: Feed, short_id: &str) {
        let key = story_key(feed, short_id);
        self.comments_cache.remove(&key);
        self.comments_cache_order.retain(|id| id != &key);
        self.preview_comments_cache.remove(&key);
        self.preview_comments_cache_order.retain(|id| id != &key);
    }

    #[must_use]
    pub fn wrapped_comment_lines(&self, index: usize) -> Option<&Vec<String>> {
        self.wrapped_comments.get(index)
    }

    pub fn ensure_wrapped_comments(&mut self, inner_width: usize, max_indent_level: usize) {
        if self.wrapped_comments_width == Some(inner_width)
            && self.wrapped_comments.len() == self.comments.len()
        {
            return;
        }
        const BODY_INDENTS: [&str; 7] = [
            "  ",
            "    ",
            "      ",
            "        ",
            "          ",
            "            ",
            "              ",
        ];
        let compute_one = |comment: &Comment| {
            let d = comment.depth.min(max_indent_level);
            let body_indent = BODY_INDENTS[d];
            let wrap_width = inner_width.saturating_sub(body_indent.len()).max(1);
            wrap_comment_text(
                &comment.comment_plain,
                comment.is_deleted,
                body_indent,
                wrap_width,
            )
        };
        // Width unchanged: only compute newly arrived comments (progressive loading)
        if self.wrapped_comments_width == Some(inner_width)
            && self.wrapped_comments.len() < self.comments.len()
        {
            for i in self.wrapped_comments.len()..self.comments.len() {
                self.wrapped_comments.push(compute_one(&self.comments[i]));
            }
            return;
        }
        // Width changed or reset: full recompute
        self.wrapped_comments_width = Some(inner_width);
        self.wrapped_comments = self.comments.iter().map(compute_one).collect();
    }

    /// Line geometry of the filtered comments. Returns None while the wrap
    /// cache is stale (comments changed since the last ensure_wrapped_comments).
    #[must_use]
    pub fn comment_layout(&mut self) -> Option<CommentLayout> {
        if self.wrapped_comments_width.is_none()
            || self.wrapped_comments.len() != self.comments.len()
        {
            return None;
        }
        let indices = self.filtered_comment_indices();
        let mut spans = Vec::with_capacity(indices.len());
        let mut start = 0;
        let mut selected = None;
        for (pos, &i) in indices.iter().enumerate() {
            let collapsed = self
                .comments
                .get(i)
                .is_some_and(|c| self.collapsed_comment_ids.contains(&c.short_id));
            let body = if collapsed {
                1
            } else {
                self.wrapped_comments.get(i).map_or(0, Vec::len)
            };
            if i == self.comment_selected {
                selected = Some(pos);
            }
            spans.push(CommentSpan {
                index: i,
                start,
                body,
            });
            start += body + 2;
        }
        Some(CommentLayout {
            spans,
            selected,
            total_lines: start,
        })
    }

    /// Stores the pane's content height (set by the renderer every frame) and
    /// keeps the scroll window anchored to the selected comment.
    pub fn sync_comments_viewport(&mut self, content_height: usize) {
        self.comments_viewport_height = content_height;
        self.reconcile_comments_scroll();
    }

    /// Clamps the scroll window so the selected comment stays visible. Runs
    /// inside draw, so it must not request a redraw.
    fn reconcile_comments_scroll(&mut self) {
        let Some(layout) = self.comment_layout() else {
            return;
        };
        let v = self.comments_viewport_height;
        if v == 0 {
            self.comments_scroll = 0;
            return;
        }
        let max_scroll = layout.total_lines.saturating_sub(v);
        self.comments_scroll = self.comments_scroll.min(max_scroll);

        let Some(pos) = layout.selected else { return };
        let sel = layout.spans[pos];
        let content = sel.content_lines();
        if content > v {
            // Taller than the pane: keep the window inside this comment,
            // top-anchored the moment it becomes selected.
            let lo = sel.start.min(max_scroll);
            let hi = (sel.start + content - v).min(max_scroll);
            self.comments_scroll = self.comments_scroll.clamp(lo, hi);
        } else if sel.start < self.comments_scroll {
            self.comments_scroll = sel.start;
        } else if sel.content_end() > self.comments_scroll + v {
            self.comments_scroll = sel.content_end() - v;
        }
    }

    #[must_use]
    pub fn comment_display_data(&mut self) -> (Vec<usize>, Option<usize>) {
        let indices = self.filtered_comment_indices();
        let pos = indices.iter().position(|&i| i == self.comment_selected);
        (indices, pos)
    }

    pub fn toggle_selected_comment_collapsed(&mut self) {
        let short_id = match self.selected_comment() {
            Some(c) => c.short_id.clone(),
            None => return,
        };
        if !self.collapsed_comment_ids.remove(&short_id) {
            self.collapsed_comment_ids.insert(short_id);
        }
        self.mark_filtered_indices_dirty();
        self.reconcile_comments_scroll();
        self.comments_version = self.comments_version.wrapping_add(1);
        self.needs_redraw = true;
    }

    /// Jumps to the next visible top-level (`depth == 0`) comment.
    pub fn next_root_comment(&mut self) -> bool {
        let filtered = self.filtered_comment_indices();
        let current_pos = filtered
            .iter()
            .position(|&i| i == self.comment_selected)
            .unwrap_or(0);
        for &idx in filtered.iter().skip(current_pos + 1) {
            if self.comments.get(idx).is_some_and(|c| c.depth == 0) {
                self.comment_selected = idx;
                self.reconcile_comments_scroll();
                self.needs_redraw = true;
                return true;
            }
        }
        false
    }

    /// Jumps to the current thread's root comment, or the previous root comment
    /// if already on a top-level comment.
    pub fn prev_root_comment(&mut self) -> bool {
        let filtered = self.filtered_comment_indices();
        let current_pos = filtered
            .iter()
            .position(|&i| i == self.comment_selected)
            .unwrap_or(0);
        for &idx in filtered[..current_pos].iter().rev() {
            if self.comments.get(idx).is_some_and(|c| c.depth == 0) {
                self.comment_selected = idx;
                self.reconcile_comments_scroll();
                self.needs_redraw = true;
                return true;
            }
        }
        false
    }

    /// Jumps to the nearest ancestor comment (`depth < current.depth`).
    pub fn jump_to_parent_comment(&mut self) -> bool {
        let Some(current_depth) = self.selected_comment().map(|c| c.depth) else {
            return false;
        };
        if current_depth == 0 {
            return false;
        }
        let filtered = self.filtered_comment_indices();
        let current_pos = filtered
            .iter()
            .position(|&i| i == self.comment_selected)
            .unwrap_or(0);
        for &idx in filtered[..current_pos].iter().rev() {
            if self
                .comments
                .get(idx)
                .is_some_and(|c| c.depth < current_depth)
            {
                self.comment_selected = idx;
                self.reconcile_comments_scroll();
                self.needs_redraw = true;
                return true;
            }
        }
        false
    }

    pub fn is_comment_collapsed(&self, actual_index: usize) -> bool {
        self.comments
            .get(actual_index)
            .map(|c| self.collapsed_comment_ids.contains(&c.short_id))
            .unwrap_or(false)
    }

    /// Counts direct and nested replies immediately following `actual_index`
    /// in the thread tree (`depth > comment.depth`).
    #[must_use]
    pub fn comment_reply_count(&self, actual_index: usize) -> usize {
        let Some(base_depth) = self.comments.get(actual_index).map(|c| c.depth) else {
            return 0;
        };
        self.comments
            .iter()
            .skip(actual_index + 1)
            .take_while(|c| c.depth > base_depth)
            .count()
    }

    pub fn start_search_mode(&mut self) {
        if matches!(self.flow, AppFlowState::Comments) {
            self.flow = AppFlowState::SearchingComments;
            self.search_input = self.active_search.clone().unwrap_or_default();
            self.needs_redraw = true;
        }
    }

    pub fn apply_search(&mut self) {
        let query = self.search_input.trim().to_lowercase();
        self.active_search = if query.is_empty() { None } else { Some(query) };
        self.flow = match self.flow {
            AppFlowState::SearchingComments => AppFlowState::Comments,
            AppFlowState::HelpSearchingComments => AppFlowState::HelpComments,
            flow => flow,
        };
        self.mark_filtered_indices_dirty();
        if let Some(first) = self.filtered_comment_indices().first().copied() {
            self.comment_selected = first;
        }
        self.reconcile_comments_scroll();
        self.needs_redraw = true;
    }

    pub fn clear_search_mode(&mut self) {
        self.flow = match self.flow {
            AppFlowState::SearchingComments => AppFlowState::Comments,
            AppFlowState::HelpSearchingComments => AppFlowState::HelpComments,
            flow => flow,
        };
        self.search_input.clear();
        self.needs_redraw = true;
    }

    pub fn next_matching_comment(&mut self) {
        let filtered = self.filtered_comment_indices();
        if filtered.is_empty() {
            return;
        }
        let current_pos = filtered
            .iter()
            .position(|&i| i == self.comment_selected)
            .unwrap_or(0);
        let next_pos = (current_pos + 1) % filtered.len();
        self.comment_selected = filtered[next_pos];
        self.reconcile_comments_scroll();
        self.needs_redraw = true;
    }

    pub fn next_high_score_comment(&mut self, min_score: i32) -> bool {
        let filtered = self.filtered_comment_indices();
        if filtered.is_empty() {
            return false;
        }

        let start_pos = filtered
            .iter()
            .position(|&i| i == self.comment_selected)
            .map(|p| p + 1)
            .unwrap_or(0);

        for offset in 0..filtered.len() {
            let pos = (start_pos + offset) % filtered.len();
            let idx = filtered[pos];
            if self
                .comments
                .get(idx)
                .map(|c| c.score >= min_score)
                .unwrap_or(false)
            {
                self.comment_selected = idx;
                self.reconcile_comments_scroll();
                self.needs_redraw = true;
                return true;
            }
        }
        false
    }

    pub fn toggle_help(&mut self) {
        self.flow = match self.flow {
            AppFlowState::List => AppFlowState::HelpList,
            AppFlowState::SearchingList => AppFlowState::HelpSearchingList,
            AppFlowState::SearchingGlobal => AppFlowState::HelpSearchingGlobal,
            AppFlowState::Comments => AppFlowState::HelpComments,
            AppFlowState::SearchingComments => AppFlowState::HelpSearchingComments,
            AppFlowState::Article => AppFlowState::HelpArticle,
            AppFlowState::SearchingArticle => AppFlowState::HelpSearchingArticle,
            AppFlowState::HelpList => AppFlowState::List,
            AppFlowState::HelpSearchingList => AppFlowState::SearchingList,
            AppFlowState::HelpSearchingGlobal => AppFlowState::SearchingGlobal,
            AppFlowState::HelpComments => AppFlowState::Comments,
            AppFlowState::HelpSearchingComments => AppFlowState::SearchingComments,
            AppFlowState::HelpArticle => AppFlowState::Article,
            AppFlowState::HelpSearchingArticle => AppFlowState::SearchingArticle,
            AppFlowState::Quitting => AppFlowState::Quitting,
        };
        self.needs_redraw = true;
    }

    pub fn return_to_list(&mut self) {
        self.flow = AppFlowState::List;
        self.image_lightbox_open = false;
        self.clear_lightbox_protocols();
        self.link_picker_open = false;
        // The read filter can shrink the visible list while a story is open,
        // so clamp the selection before rendering it again.
        self.clamp_list_selection();
        // Cancel any in-flight comments/article load so late results are
        // dropped instead of yanking the user back into that view.
        self.clear_comments_loading();
        self.cancel_article_loading();
        self.pending_comments_request_id = self.pending_comments_request_id.saturating_add(1);
        self.pending_article_request_id = self.pending_article_request_id.saturating_add(1);
        self.needs_redraw = true;
    }

    pub fn enter_comments_view(&mut self) {
        self.flow = AppFlowState::Comments;
        self.needs_redraw = true;
    }

    pub fn request_quit(&mut self) {
        self.flow = AppFlowState::Quitting;
        self.needs_redraw = true;
    }

    #[must_use]
    pub fn mode(&self) -> UiMode {
        match self.flow {
            AppFlowState::List => UiMode::List,
            AppFlowState::Comments => UiMode::Comments,
            AppFlowState::Article => UiMode::Article,
            AppFlowState::SearchingList
            | AppFlowState::SearchingGlobal
            | AppFlowState::SearchingComments
            | AppFlowState::SearchingArticle => UiMode::Search,
            AppFlowState::HelpList
            | AppFlowState::HelpSearchingList
            | AppFlowState::HelpSearchingGlobal
            | AppFlowState::HelpComments
            | AppFlowState::HelpSearchingComments
            | AppFlowState::HelpArticle
            | AppFlowState::HelpSearchingArticle => UiMode::Help,
            AppFlowState::Quitting => UiMode::List,
        }
    }

    #[must_use]
    pub fn mode_label(&self) -> &'static str {
        match self.mode() {
            UiMode::List => "LIST",
            UiMode::Comments => "COMMENTS",
            UiMode::Article => "ARTICLE",
            UiMode::Search => "SEARCH",
            UiMode::Help => "HELP",
        }
    }

    #[must_use]
    pub fn mode_banner_text(&self) -> String {
        let contrast_mode = if self.high_contrast {
            "HIGH"
        } else {
            "DEFAULT"
        };
        let unread_filter = if self.hide_read { " | UNREAD" } else { "" };
        format!(
            " MODE {} | {} | THEME {} | CONTRAST {}{} ",
            self.mode_label(),
            self.nav_mode.as_str().to_uppercase(),
            self.theme.as_str().to_uppercase(),
            contrast_mode,
            unread_filter
        )
    }

    pub fn tick_frame(&mut self) {
        self.frame_count = self.frame_count.saturating_add(1);
    }

    #[must_use]
    pub fn spinner_char(&self) -> char {
        const FRAMES: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        FRAMES[self.frame_count as usize % FRAMES.len()]
    }

    pub fn toggle_profiling(&mut self) {
        self.profiling_enabled = !self.profiling_enabled;
        self.needs_redraw = true;
    }

    pub fn cycle_theme(&mut self) -> Theme {
        self.theme = self.theme.cycle();
        self.needs_redraw = true;
        self.theme
    }

    pub fn toggle_list_density(&mut self) -> ListDensity {
        self.list_density = self.list_density.toggle();
        self.needs_redraw = true;
        self.list_density
    }

    pub fn toggle_nav_mode(&mut self) {
        self.nav_mode = match self.nav_mode {
            NavMode::Paged => NavMode::Infinite,
            NavMode::Infinite => NavMode::Paged,
        };
        self.stories.clear();
        self.selected = 0;
        self.page = 1;
        self.feed_states.clear();
        self.stories_loading = false;
        self.background_refreshing = false;
        self.pending_stories_request_id = self.pending_stories_request_id.saturating_add(1);
        self.needs_initial_load = true;
        self.set_status(
            StatusLevel::Info,
            format!("Navigation mode: {}", self.nav_mode.as_str()),
        );
        self.stories_version = self.stories_version.wrapping_add(1);
    }

    #[must_use]
    pub fn needs_redraw(&self) -> bool {
        self.needs_redraw
    }

    pub fn consume_redraw(&mut self) {
        self.needs_redraw = false;
    }

    pub fn mark_needs_redraw(&mut self) {
        self.needs_redraw = true;
    }

    fn filtered_comment_indices(&mut self) -> Vec<usize> {
        if self.filtered_indices_dirty {
            let mut result = Vec::with_capacity(self.comments.len());
            let mut hidden_below_depth: Option<usize> = None;
            for (i, c) in self.comments.iter().enumerate() {
                if let Some(base_depth) = hidden_below_depth {
                    if c.depth > base_depth {
                        continue;
                    }
                    hidden_below_depth = None;
                }
                let matches_search = match self.active_search.as_ref() {
                    None => true,
                    Some(query) => comment_matches_query(c, query),
                };
                if matches_search {
                    result.push(i);
                }
                if self.collapsed_comment_ids.contains(&c.short_id) {
                    hidden_below_depth = Some(c.depth);
                }
            }
            self.filtered_indices_cache = result;
            self.filtered_indices_dirty = false;
        }
        self.filtered_indices_cache.clone()
    }

    fn mark_filtered_indices_dirty(&mut self) {
        self.filtered_indices_dirty = true;
    }

    fn clear_wrapped_comments(&mut self) {
        self.wrapped_comments_width = None;
        self.wrapped_comments.clear();
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

fn comment_matches_query(comment: &Comment, query: &str) -> bool {
    comment.comment_plain.to_lowercase().contains(query)
        || comment.commenting_user.to_lowercase().contains(query)
}

/// Matches a story against a list-search query. Every whitespace-separated term
/// must match: `#tag` matches tags specifically, while plain terms match title,
/// tags, URL/domain, or submitter (case-insensitive).
#[must_use]
pub fn story_matches_query(story: &Story, query: &str) -> bool {
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return true;
    }
    let title = story.title.to_lowercase();
    let url = story.url.to_lowercase();
    let user = story.submitter_user.to_lowercase();
    let tags: Vec<String> = story.tags.iter().map(|t| t.to_lowercase()).collect();

    terms.iter().all(|raw| {
        let term = raw.to_lowercase();
        if let Some(tag_q) = term.strip_prefix('#') {
            !tag_q.is_empty() && tags.iter().any(|t| t.contains(tag_q))
        } else {
            title.contains(&term)
                || url.contains(&term)
                || user.contains(&term)
                || tags.iter().any(|t| t.contains(&term))
        }
    })
}

/// Encodes `text` as an OSC 52 terminal clipboard escape sequence (works in
/// Ghostty, iTerm2, Kitty, WezTerm, Alacritty, and over SSH with zero OS deps).
#[must_use]
pub fn osc52_clipboard_sequence(text: &str, in_tmux: bool) -> String {
    let encoded = base64_encode(text.as_bytes());
    if in_tmux {
        format!("\x1bPtmux;\x1b\x1b]52;c;{encoded}\x07\x1b\\")
    } else {
        format!("\x1b]52;c;{encoded}\x07")
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn image_approx_bytes(image: &DynamicImage) -> usize {
    image.as_bytes().len()
}

fn same_story(a: &Story, b: &Story) -> bool {
    a.feed.source() == b.feed.source() && a.short_id == b.short_id
}

/// Wraps arbitrary plain text to a fixed width, hard-wrapping long words so
/// nothing can overflow the terminal frame. Paragraph breaks on empty lines
/// are preserved.
#[must_use]
pub fn wrap_plain_text(text: &str, width: usize) -> Vec<String> {
    let wrap_options = textwrap::Options::new(width.max(1))
        .break_words(true)
        .word_splitter(textwrap::WordSplitter::NoHyphenation);
    let mut lines = Vec::new();
    for paragraph in text.replace('\r', "").lines() {
        let cleaned = crate::api::sanitize_terminal_text(paragraph);
        let normalized = cleaned.replace('\t', "    ");
        let trimmed = normalized.trim_end();
        if trimmed.is_empty() {
            lines.push(String::new());
            continue;
        }
        lines.extend(
            textwrap::wrap(trimmed, &wrap_options)
                .into_iter()
                .map(|cow| cow.into_owned()),
        );
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn wrap_comment_text(
    body: &str,
    is_deleted: bool,
    body_indent: &str,
    wrap_width: usize,
) -> Vec<String> {
    let base_body = if is_deleted {
        "[deleted]".to_string()
    } else {
        crate::api::sanitize_terminal_text(body.trim())
    };
    let clean = base_body.replace('\r', "");
    let wrap_options = textwrap::Options::new(wrap_width)
        .break_words(true)
        .word_splitter(textwrap::WordSplitter::NoHyphenation);

    let mut lines = Vec::new();
    for paragraph in clean.lines() {
        let normalized = paragraph.replace('\t', "    ");
        let trimmed = normalized.trim_end();
        if trimmed.is_empty() {
            lines.push(body_indent.to_string());
            continue;
        }
        for wrapped in textwrap::wrap(trimmed, &wrap_options) {
            lines.push(format!("{}{}", body_indent, wrapped));
        }
    }

    if lines.is_empty() {
        lines.push(body_indent.to_string());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{App, NavMode, UiMode, View};
    use crate::api::{ArticleText, Comment, Feed, Story, StoryDetail};

    fn story(short_id: &str, feed: Feed, title: &str) -> Story {
        Story {
            short_id: short_id.to_string(),
            title: title.to_string(),
            url: format!("https://example.com/{short_id}"),
            score: 1,
            comment_count: 2,
            tags: Vec::new(),
            submitter_user: "alice".to_string(),
            comments_url: format!("https://example.com/{short_id}/comments"),
            description_plain: String::new(),
            feed,
        }
    }

    #[test]
    fn page_navigation_stays_one_based() {
        let mut app = App::new();
        app.prev_page();
        assert_eq!(app.page, 1);

        app.next_page();
        app.next_page();
        assert_eq!(app.page, 3);

        app.prev_page();
        assert_eq!(app.page, 2);
    }

    #[test]
    fn comments_cache_hit_and_evicts_oldest() {
        let mut app = App::new();
        for i in 0..26 {
            let id = format!("s{i}");
            app.cache_story_detail(
                Feed::Hottest,
                id,
                StoryDetail {
                    title: "t".to_string(),
                    url: "u".to_string(),
                    comments: Vec::new(),
                },
            );
        }

        assert!(app.cached_story_detail(Feed::Hottest, "s0").is_none());
        assert!(app.cached_story_detail(Feed::Hottest, "s1").is_none());
        assert!(app.cached_story_detail(Feed::Hottest, "s2").is_some());
        assert!(app.cached_story_detail(Feed::Hottest, "s25").is_some());
    }

    #[test]
    fn wrapped_comments_are_recomputed_for_width_changes() {
        let mut app = App::new();
        app.comments = vec![Comment {
            short_id: "c1".to_string(),
            comment_plain: "one two three four five six".to_string(),
            score: 1,
            depth: 0,
            commenting_user: "u".to_string(),
            is_deleted: false,
        }];

        app.ensure_wrapped_comments(20, 6);
        let narrow_len = app.wrapped_comment_lines(0).expect("wrapped").len();
        app.ensure_wrapped_comments(50, 6);
        let wide_len = app.wrapped_comment_lines(0).expect("wrapped").len();

        assert!(narrow_len >= wide_len);
    }

    #[test]
    fn search_filters_comments_and_moves_selection() {
        let mut app = App::new();
        app.comments = vec![
            Comment {
                short_id: "a".to_string(),
                comment_plain: "hello world".to_string(),
                score: 1,
                depth: 0,
                commenting_user: "x".to_string(),
                is_deleted: false,
            },
            Comment {
                short_id: "b".to_string(),
                comment_plain: "rust tui".to_string(),
                score: 10,
                depth: 0,
                commenting_user: "y".to_string(),
                is_deleted: false,
            },
        ];
        app.search_input = "rust".to_string();
        app.apply_search();

        assert_eq!(app.comment_selected, 1);
        assert_eq!(app.comment_display_data(), (vec![1], Some(0)));
    }

    #[test]
    fn mode_label_tracks_list_comments_search_help() {
        let mut app = App::new();
        assert_eq!(app.mode(), UiMode::List);
        assert_eq!(app.mode_label(), "LIST");

        app.enter_comments_view();
        assert_eq!(app.mode(), UiMode::Comments);
        assert_eq!(app.mode_label(), "COMMENTS");

        app.start_search_mode();
        assert_eq!(app.mode(), UiMode::Search);
        assert_eq!(app.mode_label(), "SEARCH");

        app.toggle_help();
        assert_eq!(app.mode(), UiMode::Help);
        assert_eq!(app.mode_label(), "HELP");
        assert_eq!(
            app.mode_banner_text(),
            " MODE HELP | PAGED | THEME DARK | CONTRAST DEFAULT "
        );
    }

    #[test]
    fn explicit_flow_transitions_follow_the_documented_rules() {
        let mut app = App::new();
        assert!(!app.is_quitting());
        assert_eq!(app.current_view(), View::List);

        app.enter_comments_view();
        assert_eq!(app.current_view(), View::Comments);

        app.start_search_mode();
        assert!(app.is_search_mode());
        assert_eq!(app.mode(), UiMode::Search);

        app.toggle_help();
        assert!(app.is_help_visible());
        assert_eq!(app.mode(), UiMode::Help);

        app.toggle_help();
        assert!(app.is_search_mode());

        app.toggle_help();
        assert!(app.is_help_visible());

        app.clear_search_mode();
        assert_eq!(app.current_view(), View::Comments);
        assert!(!app.is_search_mode());

        app.return_to_list();
        assert_eq!(app.current_view(), View::List);

        app.request_quit();
        assert!(app.is_quitting());
    }

    #[test]
    fn stories_loading_tracks_latest_request_only() {
        let mut app = App::new();
        let first = app.begin_stories_loading();
        let second = app.begin_stories_loading();

        assert!(app.stories_loading);
        assert!(!app.is_current_stories_request(first));
        assert!(app.is_current_stories_request(second));

        app.finish_stories_loading();
        assert!(!app.stories_loading);
        // Request ID still matches — used for stale-while-revalidate completions
        assert!(app.is_current_stories_request(second));
        // A new request supersedes it
        let third = app.begin_stories_loading();
        assert!(!app.is_current_stories_request(second));
        assert!(app.is_current_stories_request(third));
    }

    #[test]
    fn invalidating_feed_story_cache_removes_only_that_feed() {
        let mut app = App::new();
        app.cache_stories(Feed::Hottest, 1, &[]);
        app.cache_stories(Feed::HnTop, 1, &[]);

        app.invalidate_feed_story_cache(Feed::Hottest);

        assert!(app.cached_stories(Feed::Hottest, 1).is_none());
        assert!(app.cached_stories(Feed::HnTop, 1).is_some());
    }

    #[test]
    fn partial_comments_keep_loading_until_finalized() {
        let mut app = App::new();
        app.begin_comments_loading(Feed::Hottest, "s1".to_string(), "story".to_string());
        app.load_comments_partial(
            Feed::Hottest,
            "s1",
            StoryDetail {
                title: "story".to_string(),
                url: "https://example.com".to_string(),
                comments: vec![Comment {
                    short_id: "c1".to_string(),
                    comment_plain: "hello".to_string(),
                    score: 0,
                    depth: 0,
                    commenting_user: "u1".to_string(),
                    is_deleted: false,
                }],
            },
        );

        assert!(app.comments_loading);
        assert_eq!(app.comments.len(), 1);
        assert_eq!(app.current_view(), View::Comments);
    }

    #[test]
    fn begin_comments_loading_clears_previous_collapsed_state() {
        let mut app = App::new();
        app.comments = vec![Comment {
            short_id: "old".to_string(),
            comment_plain: "old".to_string(),
            score: 0,
            depth: 0,
            commenting_user: "u".to_string(),
            is_deleted: false,
        }];
        app.toggle_selected_comment_collapsed();

        app.begin_comments_loading(Feed::Hottest, "s2".to_string(), "story".to_string());

        assert!(!app.is_comment_collapsed(0));
    }

    #[test]
    fn partial_comments_preserve_selection_when_comments_grow() {
        let mut app = App::new();
        app.begin_comments_loading(Feed::Hottest, "s1".to_string(), "story".to_string());
        app.load_comments_partial(
            Feed::Hottest,
            "s1",
            StoryDetail {
                title: "story".to_string(),
                url: "https://example.com".to_string(),
                comments: vec![
                    Comment {
                        short_id: "c1".to_string(),
                        comment_plain: "one".to_string(),
                        score: 0,
                        depth: 0,
                        commenting_user: "u1".to_string(),
                        is_deleted: false,
                    },
                    Comment {
                        short_id: "c2".to_string(),
                        comment_plain: "two".to_string(),
                        score: 0,
                        depth: 0,
                        commenting_user: "u2".to_string(),
                        is_deleted: false,
                    },
                ],
            },
        );
        app.comment_selected = 1;

        app.load_comments_partial(
            Feed::Hottest,
            "s1",
            StoryDetail {
                title: "story".to_string(),
                url: "https://example.com".to_string(),
                comments: vec![
                    Comment {
                        short_id: "c1".to_string(),
                        comment_plain: "one".to_string(),
                        score: 0,
                        depth: 0,
                        commenting_user: "u1".to_string(),
                        is_deleted: false,
                    },
                    Comment {
                        short_id: "c2".to_string(),
                        comment_plain: "two".to_string(),
                        score: 0,
                        depth: 0,
                        commenting_user: "u2".to_string(),
                        is_deleted: false,
                    },
                    Comment {
                        short_id: "c3".to_string(),
                        comment_plain: "three".to_string(),
                        score: 0,
                        depth: 0,
                        commenting_user: "u3".to_string(),
                        is_deleted: false,
                    },
                ],
            },
        );

        assert_eq!(app.comment_selected, 1);
    }

    #[test]
    fn read_tracking_is_scoped_by_source_and_drives_the_unread_filter() {
        let mut app = App::new();
        app.stories = vec![
            story("1", Feed::Hottest, "first"),
            story("2", Feed::Hottest, "second"),
            story("3", Feed::Hottest, "third"),
        ];
        let mut newest = story("1", Feed::Newest, "first");
        newest.feed = Feed::Newest;

        app.mark_story_read(Feed::Hottest, "1");
        assert!(app.is_story_read(&app.stories[0]));
        assert!(
            app.is_story_read(&newest),
            "read state must carry across Lobsters feeds"
        );
        assert!(!app.is_story_read(&story("1", Feed::HnTop, "hn same id")));

        app.toggle_hide_read();
        assert_eq!(app.visible_story_count(), 2);
        assert_eq!(app.visible_story_indices(), vec![1, 2]);
        assert_eq!(app.selected_story().map(|s| s.short_id.as_str()), Some("2"));

        app.move_selection(1);
        assert_eq!(app.selected_story().map(|s| s.short_id.as_str()), Some("3"));
        app.move_selection(1);
        assert_eq!(app.selected_story().map(|s| s.short_id.as_str()), Some("3"));

        app.toggle_hide_read();
        assert_eq!(app.visible_story_count(), 3);
    }

    #[test]
    fn read_history_round_trips_and_keeps_order() {
        let mut app = App::new();
        app.mark_story_read(Feed::Hottest, "a");
        app.mark_story_read(Feed::HnTop, "b");
        app.mark_story_read(Feed::Hottest, "a");

        assert_eq!(app.read_history(), vec!["lobsters:a", "hn:b"]);

        let mut restored = App::new();
        restored.load_read_history(app.read_history());
        assert!(restored.read_story_keys.contains("lobsters:a"));
        assert!(restored.read_story_keys.contains("hn:b"));
    }

    #[test]
    fn unread_filter_does_not_disable_infinite_preload_forever() {
        let mut app = App::new();
        app.nav_mode = NavMode::Infinite;
        app.stories = vec![story("1", Feed::Hottest, "read")];
        app.mark_story_read(Feed::Hottest, "1");
        app.hide_read = true;
        assert!(
            !app.needs_more_stories(),
            "an empty visible list must not trigger endless loads"
        );
    }

    #[test]
    fn bookmark_toggle_and_view_restore_feed_selection() {
        let mut app = App::new();
        app.stories = vec![
            story("a", Feed::Hottest, "a"),
            story("b", Feed::Hottest, "b"),
        ];
        app.selected = 1;

        assert_eq!(app.toggle_selected_bookmark(), Some(true));
        assert!(app.is_bookmarked(&app.stories[1]));

        assert!(app.toggle_bookmarks_view());
        assert_eq!(app.active_stories().len(), 1);
        assert_eq!(app.selected_story().map(|s| s.short_id.as_str()), Some("b"));
        assert_eq!(app.visible_story_count(), 1);
        assert!(!app.should_preload_next_page(20));

        assert_eq!(app.toggle_selected_bookmark(), Some(false));
        assert!(app.bookmarks.is_empty());
        assert!(!app.toggle_bookmarks_view());
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn bookmarks_follow_story_identity_across_feeds() {
        let mut app = App::new();
        app.stories = vec![story("a", Feed::Hottest, "a")];
        assert_eq!(app.toggle_selected_bookmark(), Some(true));

        let mut newest = story("a", Feed::Newest, "a");
        newest.feed = Feed::Newest;
        assert!(
            app.is_bookmarked(&newest),
            "a bookmark saved from Hottest must match Newest"
        );
        app.stories = vec![newest];
        assert_eq!(app.toggle_selected_bookmark(), Some(false));
        assert!(app.bookmarks.is_empty());
    }

    #[test]
    fn unread_filter_does_not_hide_bookmarks() {
        let mut app = App::new();
        app.stories = vec![story("a", Feed::Hottest, "a")];
        assert_eq!(app.toggle_selected_bookmark(), Some(true));
        app.mark_story_read(Feed::Hottest, "a");
        app.hide_read = true;
        app.toggle_bookmarks_view();
        assert_eq!(app.visible_story_count(), 1);
        assert!(app.selected_story().is_some());
    }

    #[test]
    fn wrap_plain_text_hard_wraps_long_words_and_keeps_paragraphs() {
        let lines = super::wrap_plain_text("aaaa bbbb cccc", 8);
        assert_eq!(lines, vec!["aaaa", "bbbb", "cccc"]);

        let paragraphs = super::wrap_plain_text("one\n\ntwo two", 40);
        assert_eq!(paragraphs, vec!["one", "", "two two"]);
    }

    #[test]
    fn article_view_loads_wraps_and_clamps_scrolling() {
        let mut app = App::new();
        app.begin_article(Feed::Hottest, "s1".to_string(), "Story title".to_string());
        assert_eq!(app.current_view(), View::Article);
        assert_eq!(app.mode_label(), "ARTICLE");

        app.load_article_text(
            "Article title".to_string(),
            "one two three four five six seven eight nine ten".to_string(),
        );
        assert!(!app.article_loading);
        assert_eq!(app.article_title, "Article title");

        app.ensure_article_lines(10);
        let lines = app.article_lines().to_vec();
        assert!(lines.len() > 1, "article text must be wrapped");
        assert!(lines.iter().all(|line| line.chars().count() <= 10));

        app.article_viewport = 3;
        app.jump_bottom();
        assert_eq!(
            app.article_scroll,
            lines.len() - 3,
            "scroll must clamp to the last viewport"
        );
        app.move_selection(1);
        assert_eq!(app.article_scroll, lines.len() - 3);
        app.move_selection(-100);
        assert_eq!(app.article_scroll, 0);
    }

    #[test]
    fn article_search_finds_lines_and_wraps_around() {
        let mut app = App::new();
        app.begin_article(Feed::Hottest, "s1".to_string(), "title".to_string());
        app.load_article_text(
            "title".to_string(),
            "alpha alpha\n\nbeta\n\ngamma\n\nbeta again".to_string(),
        );
        app.ensure_article_lines(40);

        app.start_article_search();
        app.search_input = "beta".to_string();
        app.apply_article_search();
        assert_eq!(app.article_active_search.as_deref(), Some("beta"));
        assert_eq!(app.article_matching_lines(), vec![2, 6]);
        assert_eq!(app.article_scroll, 2, "first match becomes visible");

        assert!(app.next_article_match());
        assert_eq!(app.article_scroll, 6);
        assert!(app.next_article_match(), "wraps around to the first match");
        assert_eq!(app.article_scroll, 2);

        app.clear_article_search();
        assert!(!app.is_search_mode());
        assert_eq!(app.article_active_search.as_deref(), Some("beta"));
    }

    #[test]
    fn article_cache_stores_and_evicts() {
        let mut app = App::new();
        for i in 0..10 {
            app.cache_article(
                Feed::Hottest,
                format!("s{i}"),
                crate::api::ArticleText {
                    title: format!("t{i}"),
                    text: format!("body {i}"),
                    images: Vec::new(),
                    links: Vec::new(),
                },
            );
        }
        assert!(app.cached_article(Feed::Hottest, "s0").is_none());
        assert!(app.cached_article(Feed::Hottest, "s1").is_none());
        assert!(app.cached_article(Feed::Hottest, "s2").is_some());
        assert!(app.cached_article(Feed::Hottest, "s9").is_some());
    }

    #[test]
    fn returning_to_list_drops_pending_article_load() {
        let mut app = App::new();
        app.begin_article(Feed::Hottest, "s1".to_string(), "title".to_string());
        app.begin_article_fetch("https://example.com/a".to_string());
        assert!(app.article_loading);

        app.return_to_list();
        assert_eq!(app.current_view(), View::List);
        assert!(!app.article_loading);
        assert!(app.article_pending_url.is_none());
        assert!(app.article_story_feed.is_none());
        assert!(app.article_story_short_id.is_none());
    }

    #[test]
    fn preview_comments_cache_is_separate_from_full_comments_cache() {
        let mut app = App::new();
        app.cache_preview_detail(Feed::HnTop, "42".to_string(), detail_named("preview"));
        assert!(app.cached_story_detail(Feed::HnTop, "42").is_none());
        assert_eq!(
            app.cached_preview_detail(Feed::HnTop, "42")
                .map(|d| d.title),
            Some("preview".to_string())
        );

        app.cache_story_detail(Feed::HnTop, "42".to_string(), detail_named("full"));
        assert_eq!(
            app.cached_preview_detail(Feed::HnTop, "42")
                .map(|d| d.title),
            Some("full".to_string())
        );

        app.invalidate_story_cache(Feed::HnTop, "42");
        assert!(app.cached_preview_detail(Feed::HnTop, "42").is_none());
    }

    #[test]
    fn infinite_scroll_guards_global_search_and_rss() {
        let mut app = App::new();
        app.nav_mode = NavMode::Infinite;
        app.stories = vec![story("1", Feed::Hottest, "first")];

        app.global_search_view = true;
        app.global_search_results = vec![story("2", Feed::HnTop, "search hit")];
        assert!(!app.needs_more_stories());
        assert!(!app.should_preload_next_page(20));

        app.global_search_view = false;
        app.feed = Feed::Rss;
        assert!(!app.needs_more_stories());
        assert!(!app.should_preload_next_page(20));
    }

    #[test]
    fn wrap_comment_strips_ansi_and_bidi_and_infinite_stories_are_capped() {
        let lines = super::wrap_comment_text("\x1b[31mred\x1b[0m \u{202E}spoof", false, "  ", 40);
        assert_eq!(lines, vec!["  red spoof".to_string()]);

        let mut app = App::new();
        let batch: Vec<Story> = (0..1_600)
            .map(|i| story(&format!("s{i}"), Feed::Hottest, "title"))
            .collect();
        app.append_stories(batch);
        assert_eq!(app.stories.len(), super::MAX_INFINITE_STORIES);
    }

    fn detail_named(title: &str) -> StoryDetail {
        StoryDetail {
            title: title.to_string(),
            url: "https://example.com".to_string(),
            comments: Vec::new(),
        }
    }

    #[test]
    fn comments_cache_keeps_sources_separate() {
        let mut app = App::new();
        app.cache_story_detail(Feed::Hottest, "1".to_string(), detail_named("lobsters"));
        app.cache_story_detail(Feed::HnTop, "1".to_string(), detail_named("hn"));

        assert_eq!(
            app.cached_story_detail(Feed::Hottest, "1")
                .map(|detail| detail.title),
            Some("lobsters".to_string())
        );
        assert_eq!(
            app.cached_story_detail(Feed::HnTop, "1")
                .map(|detail| detail.title),
            Some("hn".to_string())
        );

        app.invalidate_story_cache(Feed::Hottest, "1");
        assert!(app.cached_story_detail(Feed::Hottest, "1").is_none());
        assert!(app.cached_story_detail(Feed::HnTop, "1").is_some());
    }

    #[test]
    fn article_cache_keeps_sources_separate() {
        let mut app = App::new();
        app.begin_article(Feed::HnTop, "1".to_string(), "title".to_string());
        assert_eq!(app.article_story_feed, Some(Feed::HnTop));

        app.cache_article(
            Feed::Hottest,
            "1".to_string(),
            ArticleText {
                title: "lobsters".to_string(),
                text: "lobsters body".to_string(),
                images: Vec::new(),
                links: Vec::new(),
            },
        );
        app.cache_article(
            Feed::HnTop,
            "1".to_string(),
            ArticleText {
                title: "hn".to_string(),
                text: "hn body".to_string(),
                images: Vec::new(),
                links: Vec::new(),
            },
        );

        assert_eq!(
            app.cached_article(Feed::Hottest, "1")
                .map(|article| article.title),
            Some("lobsters".to_string())
        );
        assert_eq!(
            app.cached_article(Feed::HnTop, "1")
                .map(|article| article.title),
            Some("hn".to_string())
        );
    }

    #[test]
    fn selection_identity_survives_unread_filter_and_bookmarks() {
        let mut app = App::new();
        app.stories = vec![
            story("a", Feed::Hottest, "a"),
            story("b", Feed::Hottest, "b"),
            story("c", Feed::Hottest, "c"),
        ];
        app.selected = 1;
        assert_eq!(app.feed_selected_story_key().as_deref(), Some("lobsters:b"));

        assert!(app.select_story_by_key("lobsters:c"));
        assert_eq!(app.selected, 2);

        app.mark_story_read(Feed::Hottest, "c");
        assert!(app.toggle_hide_read());
        assert!(!app.select_story_by_key("lobsters:c"));
        assert!(app.select_story_by_key("lobsters:a"));
        assert_eq!(app.selected, 0);

        app.hide_read = false;
        app.selected = 1;
        assert_eq!(app.toggle_selected_bookmark(), Some(true));
        app.toggle_bookmarks_view();
        assert_eq!(app.feed_selected_story_key().as_deref(), Some("lobsters:b"));
    }

    #[test]
    fn restore_selection_prefers_story_key_then_index() {
        let mut app = App::new();
        app.stories = vec![
            story("a", Feed::Hottest, "a"),
            story("b", Feed::Hottest, "b"),
            story("c", Feed::Hottest, "c"),
        ];

        assert!(app.restore_selection(Some("lobsters:c"), 0));
        assert_eq!(app.selected, 2);

        app.selected = 0;
        assert!(!app.restore_selection(Some("lobsters:missing"), 2));
        assert_eq!(app.selected, 2);

        app.mark_story_read(Feed::Hottest, "c");
        app.hide_read = true;
        app.selected = 0;
        assert!(!app.restore_selection(Some("lobsters:c"), 1));
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn recent_story_keys_are_source_scoped_and_bounded() {
        let mut app = App::new();
        app.record_recent_story(Feed::Hottest, "1");
        app.record_recent_story(Feed::HnTop, "1");
        assert_eq!(
            app.recent_story_keys,
            vec!["hn:1".to_string(), "lobsters:1".to_string()]
        );

        app.record_recent_story(Feed::Hottest, "1");
        assert_eq!(
            app.recent_story_keys,
            vec!["lobsters:1".to_string(), "hn:1".to_string()]
        );

        for index in 0..12 {
            app.record_recent_story(Feed::Hottest, &format!("s{index}"));
        }
        assert_eq!(app.recent_story_keys.len(), 10);
        assert_eq!(app.recent_story_keys[0], "lobsters:s11");
    }

    #[test]
    fn comment_loading_tracks_source_alongside_id() {
        let mut app = App::new();
        app.begin_comments_loading(Feed::HnTop, "1".to_string(), "story".to_string());
        assert_eq!(app.pending_comment_feed, Some(Feed::HnTop));
        assert_eq!(app.pending_comment_story_id.as_deref(), Some("1"));

        app.clear_comments_loading();
        assert!(app.pending_comment_feed.is_none());
        assert!(app.pending_comment_story_id.is_none());
    }

    #[test]
    fn load_bookmarks_sanitizes_fields_and_drops_invalid_ids() {
        let mut app = App::new();
        let mut hostile = story("valid1", Feed::Hottest, "\x1b[31mTitle\x1b[0m\u{202E}!");
        hostile.url = "https://user:pass@evil.example/phish".to_string();
        let invalid = story("../escape", Feed::Hottest, "Bad ID");
        app.load_bookmarks(vec![hostile, invalid]);
        assert_eq!(app.bookmarks.len(), 1);
        assert_eq!(app.bookmarks[0].short_id, "valid1");
        assert_eq!(app.bookmarks[0].title, "Title!");
        assert!(app.bookmarks[0].url.is_empty());
    }

    #[test]
    fn begin_feed_prefetch_allows_deep_upgrade_and_blocks_duplicates() {
        let mut app = App::new();
        // Startup shallow prefetch for page 2
        assert!(app.begin_feed_prefetch(Feed::HnTop, 2));
        // Duplicate shallow prefetch is skipped
        assert!(!app.begin_feed_prefetch(Feed::HnTop, 2));
        assert!(!app.begin_feed_prefetch(Feed::HnTop, 1));
        // Upgrading to deep prefetch on first visit is allowed
        assert!(app.begin_feed_prefetch(Feed::HnTop, 20));
        // Subsequent deep prefetch within TTL is skipped
        assert!(!app.begin_feed_prefetch(Feed::HnTop, 20));
    }

    #[test]
    fn error_status_paths_sanitize_ansi_sequences() {
        let mut app = App::new();
        app.fail_article("failed: \x1b]0;owned\x07boom\nline2".to_string());
        assert_eq!(app.article_error.as_deref(), Some("failed: boom line2"));
        assert_eq!(app.status, "failed: boom line2");

        app.global_search_query = Some("rust".to_string());
        app.fail_global_search("rust".to_string(), "\x1b[31merr\x1b[0m".to_string());
        assert_eq!(app.status, "Error searching HN: err");
    }

    #[test]
    fn image_picker_is_lazy_and_bookmarks_enforce_max_cap() {
        let mut app = App::new();
        assert!(
            app.picker.is_none(),
            "App::new must not initialize Picker eagerly"
        );
        let saved: Vec<Story> = (0..super::MAX_BOOKMARKS)
            .map(|i| story(&format!("b{i}"), Feed::Hottest, &format!("Book {i}")))
            .collect();
        app.load_bookmarks(saved);
        app.stories = vec![story("overflow", Feed::Hottest, "Overflow")];
        app.selected = 0;
        assert_eq!(app.toggle_selected_bookmark(), None);
        assert_eq!(app.bookmarks.len(), super::MAX_BOOKMARKS);
        assert!(app.status.contains("Bookmark limit"));
    }

    #[test]
    fn begin_stories_loading_and_nav_mode_clear_background_refreshing() {
        let mut app = App::new();
        app.background_refreshing = true;
        let _ = app.begin_stories_loading();
        assert!(app.stories_loading);
        assert!(!app.background_refreshing);

        app.background_refreshing = true;
        app.toggle_nav_mode();
        assert!(!app.stories_loading);
        assert!(!app.background_refreshing);
        assert!(app.needs_initial_load);
    }

    #[test]
    fn bookmarks_and_global_search_are_mutually_exclusive_and_preserve_feed_selection() {
        let mut app = App::new();
        app.stories = vec![
            story("s1", Feed::Hottest, "One"),
            story("s2", Feed::Hottest, "Two"),
            story("s3", Feed::Hottest, "Three"),
        ];
        app.selected = 2;

        // Enter global search -> saves feed_selected = 2
        app.begin_global_search_fetch("rust".to_string());
        assert!(app.global_search_view);
        assert!(!app.bookmarks_view);
        assert_eq!(app.feed_selection(), 2);

        // Toggle bookmarks while in global search -> exits global search and preserves feed_selected = 2
        assert!(app.toggle_bookmarks_view());
        assert!(app.bookmarks_view);
        assert!(!app.global_search_view);
        assert_eq!(app.feed_selection(), 2);

        // Exit bookmarks -> restores selected = 2
        assert!(!app.toggle_bookmarks_view());
        assert_eq!(app.selected, 2);
    }

    #[test]
    fn jump_top_and_jump_bottom_reset_preview_scroll() {
        let mut app = App::new();
        app.stories = vec![
            story("s1", Feed::Hottest, "One"),
            story("s2", Feed::Hottest, "Two"),
        ];
        app.preview_scroll = 15;
        app.jump_bottom();
        assert_eq!(app.selected, 1);
        assert_eq!(app.preview_scroll, 0);

        app.preview_scroll = 9;
        app.jump_top();
        assert_eq!(app.selected, 0);
        assert_eq!(app.preview_scroll, 0);
    }
}
