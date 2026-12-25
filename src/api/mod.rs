mod article;
mod net;
mod pdf;
mod providers;
mod sanitize;

pub use article::{
    decode_article_bytes, decode_bounded_image, extract_article_text, fetch_article,
    fetch_article_image, validate_article_content_type, validate_article_url_extension,
    ArticleContentKind,
};
#[cfg(test)]
use article::{
    extract_fallback_html_text, extract_plain_article_text, strip_duplicate_leading_title,
};
pub use net::{
    decompress_http_bytes, is_public_ip, is_web_url, normalize_web_url, validate_public_web_url,
    ValidatedPublicUrl,
};
use net::{
    get_json_with_retry, is_non_retryable_request_error, read_response_bytes_typed,
    send_with_retry, untrusted_http_client,
};
pub use pdf::extract_pdf_text;
#[cfg(test)]
use pdf::parse_pdf_literal_string;
use pdf::{is_pdf_magic, is_pdf_url};
pub use providers::{
    fetch_stories, fetch_stories_batch, fetch_story_detail, fetch_story_detail_preview,
    fetch_story_detail_progressive, parse_rss_or_atom_xml, search_hn_algolia,
};
#[cfg(test)]
use providers::{interleave_stories, normalize_rss_xml, stories_feed_url};
pub use sanitize::{
    extract_web_urls, is_valid_short_id, parse_article_image_marker, sanitize_single_line_text,
    sanitize_terminal_text,
};
use sanitize::{html_to_plain_text, is_unsafe_format_char, neutralize_image_markers};
pub(crate) use sanitize::{sanitize_story, sanitize_story_detail};

use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

const USER_AGENT: &str =
    "pincer-cli (terminal news client; https://github.com/Dmytro-Kopylov-personal/pincer-cli)";
const HN_PAGE_SIZE: usize = 25;
/// Upper bound for article HTML downloads; anything larger is refused.
const MAX_ARTICLE_HTML_BYTES: usize = 5 * 1024 * 1024;
/// Upper bound for PDF downloads for in-terminal text extraction.
const MAX_ARTICLE_PDF_BYTES: usize = 15 * 1024 * 1024;
/// Upper bound for extracted PDF text (both pdftotext stdout and pure-Rust fallback).
const MAX_PDF_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of PDF content streams inspected by the pure-Rust fallback.
const MAX_PDF_STREAMS: usize = 2_048;
/// Cumulative inflated-byte budget across all streams in the pure-Rust PDF fallback.
const MAX_PDF_TOTAL_INFLATED_BYTES: usize = 32 * 1024 * 1024;
/// Wall-clock deadline for the pure-Rust PDF fallback extractor.
const PDF_FALLBACK_TIMEOUT: Duration = Duration::from_secs(5);
/// Timeout for the external `pdftotext` helper subprocess.
const PDFTOTEXT_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum number of custom RSS feeds accepted from user config.
pub const MAX_CUSTOM_RSS_FEEDS: usize = 40;
/// Maximum concurrent RSS feed fetches.
const MAX_RSS_CONCURRENCY: usize = 6;
/// Maximum per-item RSS/Atom description length before plain-text conversion.
const MAX_RSS_DESC_BYTES: usize = 64 * 1024;
/// Maximum consecutive zero-width combining marks kept per base glyph.
const MAX_COMBINING_MARKS_PER_GLYPH: usize = 4;
/// Maximum total HN items fetched per comment thread (caps dead/deleted walks).
const MAX_HN_FETCHED_ITEMS: usize = 8_000;
/// Fixed-size worker pool for offloaded blocking DNS lookups.
const DNS_POOL_WORKERS: usize = 8;
/// Maximum queued DNS lookup jobs before failing fast.
const DNS_POOL_QUEUE_CAPACITY: usize = 64;
/// Upper bound for a single article image download.
const MAX_ARTICLE_IMAGE_BYTES: usize = 5 * 1024 * 1024;
/// Maximum decoded image dimensions accepted before decoding pixel buffers.
const MAX_IMAGE_DIMENSION: u32 = 3072;
/// Maximum uncompressed RGBA pixel footprint (36 MiB) accepted before decode.
const MAX_IMAGE_RGBA_BYTES: u64 = 36 * 1024 * 1024;
/// Maximum pixel allocation allowed by `image` decoder (80 MiB).
const MAX_IMAGE_DECODE_ALLOC: u64 = 80 * 1024 * 1024;
/// Maximum image dimension retained in memory for terminal inline/lightbox display.
const MAX_RETAINED_IMAGE_DIM: u32 = 1600;
/// Maximum URL length accepted for web opening, fetching, and clipboard copy.
pub const MAX_WEB_URL_LEN: usize = 32_768;
/// Maximum HN comment tree recursion depth.
const MAX_HN_COMMENT_DEPTH: usize = 64;
/// Maximum total HN comments collected for a single thread.
pub(crate) const MAX_HN_COMMENTS: usize = 4_000;
/// Maximum DOM elements parsed by readability.
const MAX_READABILITY_ELEMENTS: usize = 100_000;
/// Maximum number of images extracted per article.
pub const MAX_ARTICLE_IMAGES: usize = 8;
/// Maximum number of links surfaced in the inline link picker.
pub const MAX_PICKER_LINKS: usize = 40;
/// Sentinel prefix placed on its own line in extracted article text to mark
/// where an inline image belongs.
pub const ARTICLE_IMAGE_MARKER_PREFIX: &str = "[[PINCER_IMG:";
/// Minimum extracted article length; below this the page is considered
/// unreadable (paywall, JavaScript-only site, or a non-article page).
const MIN_ARTICLE_TEXT_CHARS: usize = 40;
static HTTP_CLIENT: Mutex<Option<(u64, reqwest::blocking::Client)>> = Mutex::new(None);
static UNTRUSTED_HTTP_CLIENT: Mutex<Option<(u64, reqwest::blocking::Client)>> = Mutex::new(None);
static CONFIG_GENERATION: AtomicU64 = AtomicU64::new(1);
static IMG_MARKER_SEQ: AtomicU64 = AtomicU64::new(1);
static CUSTOM_RSS_FEEDS: Mutex<Vec<RssFeedSource>> = Mutex::new(Vec::new());

/// Structured error type for network, validation, decompression, and content
/// extraction failures so callers can classify retryability and HTTP status
/// codes without inspecting formatted error strings.
#[derive(Debug)]
pub enum ApiError {
    InvalidUrl(String),
    HttpStatus {
        status: reqwest::StatusCode,
        message: String,
    },
    ChallengeRequired(String),
    UnsupportedContent(String),
    PayloadTooLarge(String),
    Decompression(String),
    Transport(reqwest::Error),
    Io(std::io::Error),
    Decode(String),
    NotFound(String),
    Other(String),
}

impl ApiError {
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(err) => !is_non_retryable_request_error(err),
            Self::HttpStatus { status, .. } => {
                status.is_server_error() || *status == reqwest::StatusCode::REQUEST_TIMEOUT
            }
            Self::Io(_) => true,
            Self::InvalidUrl(_)
            | Self::ChallengeRequired(_)
            | Self::UnsupportedContent(_)
            | Self::PayloadTooLarge(_)
            | Self::Decompression(_)
            | Self::Decode(_)
            | Self::NotFound(_)
            | Self::Other(_) => false,
        }
    }

    #[must_use]
    pub fn is_not_found(&self) -> bool {
        match self {
            Self::HttpStatus { status, .. } => *status == reqwest::StatusCode::NOT_FOUND,
            Self::NotFound(_) => true,
            Self::Transport(err) => err.status() == Some(reqwest::StatusCode::NOT_FOUND),
            _ => false,
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(msg)
            | Self::HttpStatus { message: msg, .. }
            | Self::ChallengeRequired(msg)
            | Self::UnsupportedContent(msg)
            | Self::PayloadTooLarge(msg)
            | Self::Decompression(msg)
            | Self::Decode(msg)
            | Self::NotFound(msg)
            | Self::Other(msg) => f.write_str(msg),
            Self::Transport(err) => fmt::Display::fmt(err, f),
            Self::Io(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl std::error::Error for ApiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<reqwest::Error> for ApiError {
    fn from(err: reqwest::Error) -> Self {
        Self::Transport(err)
    }
}

impl From<std::io::Error> for ApiError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Returns `true` when an `anyhow::Error` wraps an HTTP 404 or typed
/// `ApiError::NotFound`.
#[must_use]
pub fn is_not_found_error(err: &anyhow::Error) -> bool {
    if err
        .downcast_ref::<ApiError>()
        .is_some_and(ApiError::is_not_found)
    {
        return true;
    }
    err.downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        == Some(reqwest::StatusCode::NOT_FOUND)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RssFeedSource {
    pub name: String,
    pub url: String,
}

pub fn set_custom_rss_feeds(mut feeds: Vec<RssFeedSource>) {
    feeds.truncate(MAX_CUSTOM_RSS_FEEDS);
    if let Ok(mut guard) = CUSTOM_RSS_FEEDS.lock() {
        *guard = feeds;
    }
}

#[must_use]
pub fn custom_rss_feeds() -> Vec<RssFeedSource> {
    CUSTOM_RSS_FEEDS
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}
static API_RUNTIME_CONFIG: Mutex<ApiRuntimeConfig> = Mutex::new(ApiRuntimeConfig {
    connect_timeout_ms: 5_000,
    request_timeout_ms: 12_000,
    retry_attempts: 2,
    retry_backoff_ms: 200,
    hn_comments_fetch_concurrency: 12,
});

#[derive(Clone, Copy, Debug)]
pub struct ApiRuntimeConfig {
    pub connect_timeout_ms: u64,
    pub request_timeout_ms: u64,
    pub retry_attempts: usize,
    pub retry_backoff_ms: u64,
    pub hn_comments_fetch_concurrency: usize,
}

impl Default for ApiRuntimeConfig {
    fn default() -> Self {
        Self {
            connect_timeout_ms: 5_000,
            request_timeout_ms: 12_000,
            retry_attempts: 2,
            retry_backoff_ms: 200,
            hn_comments_fetch_concurrency: 12,
        }
    }
}

pub fn set_runtime_config(config: ApiRuntimeConfig) {
    {
        let mut current = API_RUNTIME_CONFIG
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = config;
        CONFIG_GENERATION.fetch_add(1, Ordering::SeqCst);
    }
    // Invalidate cached clients so they are rebuilt with new timeouts.
    {
        let mut client = HTTP_CLIENT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *client = None;
    }
    {
        let mut client = UNTRUSTED_HTTP_CLIENT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *client = None;
    }
}

fn runtime_config() -> ApiRuntimeConfig {
    *API_RUNTIME_CONFIG
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Story {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub short_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub title: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub url: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub score: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comment_count: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub tags: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub submitter_user: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comments_url: String,
    /// Plain-text story body. Lobsters includes this inline in story list
    /// payloads; Hacker News story bodies are fetched separately and this
    /// stays empty for link posts.
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub description_plain: String,
    /// The concrete feed this story came from. Provider payloads do not carry
    /// it, so fetchers fill it in after deserializing. Mixed feeds (`All`)
    /// still yield stories with a concrete feed, which keeps permalinks and
    /// comment fetching unambiguous.
    #[serde(default)]
    pub feed: Feed,
}

impl Story {
    /// Stable identity for caches, read history, and bookmarks.
    #[must_use]
    pub fn key(&self) -> String {
        story_key(self.feed, &self.short_id)
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Comment {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub short_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comment_plain: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub score: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub depth: usize,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub commenting_user: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub is_deleted: bool,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct StoryDetail {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub title: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub url: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comments: Vec<Comment>,
}

/// Metadata for an image referenced inside a readable article.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleImage {
    pub url: String,
    pub alt: String,
}

/// A link extracted from an article or comment for the inline link picker (`L`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleLink {
    pub url: String,
    pub label: String,
}

/// The readable body of a linked news article, extracted from its HTML page or PDF.
#[derive(Debug, Clone)]
pub struct ArticleText {
    pub title: String,
    pub text: String,
    pub images: Vec<ArticleImage>,
    pub links: Vec<ArticleLink>,
}

pub fn comment_permalink_url(feed: Feed, story_short_id: &str, comment_short_id: &str) -> String {
    if !is_valid_short_id(comment_short_id) {
        return String::new();
    }
    let Some(concrete) = feed.concrete() else {
        return String::new();
    };
    match concrete.source() {
        Source::HackerNews => {
            format!("https://news.ycombinator.com/item?id={comment_short_id}")
        }
        Source::Lobsters => {
            if !is_valid_short_id(story_short_id) {
                return String::new();
            }
            format!("https://lobste.rs/s/{story_short_id}#c_{comment_short_id}")
        }
        Source::Rss => String::new(),
    }
}

/// Stable story identity across feeds and sessions: the provider plus its
/// native id. The same Lobsters story can appear in Hottest and Newest, and a
/// Lobsters id may collide with an unrelated HN id, so the feed alone is not
/// an identity.
#[must_use]
pub fn story_key(feed: Feed, short_id: &str) -> String {
    let source = feed.concrete().map_or("all", ConcreteFeed::source_key);
    format!("{source}:{short_id}")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Feed {
    /// Mixed feed: Lobsters Hottest and HN Top, interleaved by rank.
    All,
    #[default]
    Hottest,
    Newest,
    HnTop,
    HnNew,
    HnAsk,
    HnShow,
    /// Custom user-configured RSS / Atom feeds (`config.json` `feeds`).
    Rss,
}

/// Feed order used by the numbered list-view tabs (`1`-`8`).
pub const TAB_FEEDS: [Feed; 8] = [
    Feed::All,
    Feed::Hottest,
    Feed::Newest,
    Feed::HnTop,
    Feed::HnNew,
    Feed::HnAsk,
    Feed::HnShow,
    Feed::Rss,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Lobsters,
    HackerNews,
    Rss,
}

/// Non-mixed provider feed. Eliminates runtime `Feed::All` checks in
/// single-provider fetchers, permalinks, and cache paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConcreteFeed {
    Hottest,
    Newest,
    HnTop,
    HnNew,
    HnAsk,
    HnShow,
    Rss,
}

impl ConcreteFeed {
    #[must_use]
    pub fn source(self) -> Source {
        match self {
            Self::Hottest | Self::Newest => Source::Lobsters,
            Self::HnTop | Self::HnNew | Self::HnAsk | Self::HnShow => Source::HackerNews,
            Self::Rss => Source::Rss,
        }
    }

    #[must_use]
    pub fn source_key(self) -> &'static str {
        match self.source() {
            Source::Lobsters => "lobsters",
            Source::HackerNews => "hn",
            Source::Rss => "rss",
        }
    }

    #[must_use]
    pub fn as_feed(self) -> Feed {
        match self {
            Self::Hottest => Feed::Hottest,
            Self::Newest => Feed::Newest,
            Self::HnTop => Feed::HnTop,
            Self::HnNew => Feed::HnNew,
            Self::HnAsk => Feed::HnAsk,
            Self::HnShow => Feed::HnShow,
            Self::Rss => Feed::Rss,
        }
    }

    #[must_use]
    pub fn endpoint(self) -> &'static str {
        self.as_feed().endpoint()
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.as_feed().as_str()
    }
}

impl From<ConcreteFeed> for Feed {
    fn from(value: ConcreteFeed) -> Self {
        value.as_feed()
    }
}

impl TryFrom<Feed> for ConcreteFeed {
    type Error = ApiError;

    fn try_from(value: Feed) -> Result<Self, Self::Error> {
        value.concrete().ok_or_else(|| {
            ApiError::Other("operation requires a concrete story source, not a mixed feed".into())
        })
    }
}

impl Feed {
    /// Converts a non-mixed feed into `ConcreteFeed`; returns `None` for `Feed::All`.
    #[must_use]
    pub fn concrete(self) -> Option<ConcreteFeed> {
        match self {
            Feed::All => None,
            Feed::Hottest => Some(ConcreteFeed::Hottest),
            Feed::Newest => Some(ConcreteFeed::Newest),
            Feed::HnTop => Some(ConcreteFeed::HnTop),
            Feed::HnNew => Some(ConcreteFeed::HnNew),
            Feed::HnAsk => Some(ConcreteFeed::HnAsk),
            Feed::HnShow => Some(ConcreteFeed::HnShow),
            Feed::Rss => Some(ConcreteFeed::Rss),
        }
    }

    /// Provider for a concrete feed. `None` means the feed mixes providers.
    pub fn source(&self) -> Option<Source> {
        self.concrete().map(ConcreteFeed::source)
    }

    pub fn is_mixed(&self) -> bool {
        matches!(self, Feed::All)
    }

    pub fn endpoint(&self) -> &'static str {
        match self {
            Feed::All | Feed::Rss => "",
            Feed::Hottest => "hottest",
            Feed::Newest => "newest",
            Feed::HnTop => "topstories",
            Feed::HnNew => "newstories",
            Feed::HnAsk => "askstories",
            Feed::HnShow => "showstories",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Feed::All => "All: Lobsters + HN",
            Feed::Hottest => "Lobsters: Hottest",
            Feed::Newest => "Lobsters: Newest",
            Feed::HnTop => "HN: Top",
            Feed::HnNew => "HN: New",
            Feed::HnAsk => "HN: Ask",
            Feed::HnShow => "HN: Show",
            Feed::Rss => "Custom RSS",
        }
    }

    pub fn cycle(&self) -> Feed {
        match self {
            Feed::All => Feed::Hottest,
            Feed::Hottest => Feed::Newest,
            Feed::Newest => Feed::HnTop,
            Feed::HnTop => Feed::HnNew,
            Feed::HnNew => Feed::HnAsk,
            Feed::HnAsk => Feed::HnShow,
            Feed::HnShow => Feed::Rss,
            Feed::Rss => Feed::All,
        }
    }

    /// Zero-based numbered-tab index (`1` on the keyboard) for this feed.
    pub fn tab_index(self) -> Option<usize> {
        TAB_FEEDS.iter().position(|feed| *feed == self)
    }

    pub fn from_tab_index(index: usize) -> Option<Feed> {
        TAB_FEEDS.get(index).copied()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Feed::All => "all",
            Feed::Hottest => "hottest",
            Feed::Newest => "newest",
            Feed::HnTop => "hn-top",
            Feed::HnNew => "hn-new",
            Feed::HnAsk => "hn-ask",
            Feed::HnShow => "hn-show",
            Feed::Rss => "rss",
        }
    }
}

impl FromStr for Feed {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "all" | "mixed" | "combined" => Ok(Self::All),
            "hottest" | "lobsters-hottest" | "lobsters:hottest" => Ok(Self::Hottest),
            "newest" | "lobsters-newest" | "lobsters:newest" => Ok(Self::Newest),
            "hn-top" | "hntop" | "top" | "topstories" | "hn:top" => Ok(Self::HnTop),
            "hn-new" | "hnnew" | "new" | "newstories" | "hn:new" => Ok(Self::HnNew),
            "hn-ask" | "hnask" | "ask" | "askstories" | "hn:ask" => Ok(Self::HnAsk),
            "hn-show" | "hnshow" | "show" | "showstories" | "hn:show" => Ok(Self::HnShow),
            "rss" | "custom" | "feeds" => Ok(Self::Rss),
            _ => Err(format!(
                "unknown feed '{s}' (expected all, hottest, newest, hn-top, hn-new, hn-ask, hn-show, or rss)"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::{
        comment_permalink_url, extract_article_text, interleave_stories, is_web_url,
        stories_feed_url, story_key, Feed, Story, TAB_FEEDS,
    };

    fn story(id: &str, feed: Feed) -> Story {
        Story {
            short_id: id.to_string(),
            title: format!("story {id}"),
            url: format!("https://example.com/{id}"),
            score: 1,
            comment_count: 1,
            tags: Vec::new(),
            submitter_user: "u".to_string(),
            comments_url: format!("https://example.com/{id}/c"),
            description_plain: String::new(),
            feed,
        }
    }

    #[test]
    fn comment_permalink_uses_story_and_comment_short_ids() {
        assert_eq!(
            comment_permalink_url(Feed::Hottest, "story123", "comment456"),
            "https://lobste.rs/s/story123#c_comment456"
        );
        assert_eq!(
            comment_permalink_url(Feed::HnTop, "story123", "comment456"),
            "https://news.ycombinator.com/item?id=comment456"
        );
    }

    #[test]
    fn stories_feed_url_uses_base_json_for_first_page() {
        assert_eq!(
            stories_feed_url(Feed::Newest, 1),
            "https://lobste.rs/newest.json"
        );
    }

    #[test]
    fn stories_feed_url_uses_page_path_for_later_pages() {
        assert_eq!(
            stories_feed_url(Feed::Hottest, 2),
            "https://lobste.rs/page/2.json"
        );
        assert_eq!(
            stories_feed_url(Feed::Newest, 3),
            "https://lobste.rs/newest/page/3.json"
        );
    }

    #[test]
    fn feed_cycle_includes_all_and_hacker_news_variants() {
        assert_eq!(Feed::All.cycle(), Feed::Hottest);
        assert_eq!(Feed::Hottest.cycle(), Feed::Newest);
        assert_eq!(Feed::Newest.cycle(), Feed::HnTop);
        assert_eq!(Feed::HnTop.cycle(), Feed::HnNew);
        assert_eq!(Feed::HnNew.cycle(), Feed::HnAsk);
        assert_eq!(Feed::HnAsk.cycle(), Feed::HnShow);
        assert_eq!(Feed::HnShow.cycle(), Feed::Rss);
        assert_eq!(Feed::Rss.cycle(), Feed::All);
    }

    #[test]
    fn numbered_tabs_cover_all_eight_feeds() {
        assert_eq!(
            TAB_FEEDS,
            [
                Feed::All,
                Feed::Hottest,
                Feed::Newest,
                Feed::HnTop,
                Feed::HnNew,
                Feed::HnAsk,
                Feed::HnShow,
                Feed::Rss,
            ]
        );
        assert_eq!(Feed::from_tab_index(0), Some(Feed::All));
        assert_eq!(Feed::from_tab_index(4), Some(Feed::HnNew));
        assert_eq!(Feed::from_tab_index(5), Some(Feed::HnAsk));
        assert_eq!(Feed::from_tab_index(6), Some(Feed::HnShow));
        assert_eq!(Feed::from_tab_index(7), Some(Feed::Rss));
        assert_eq!(Feed::from_tab_index(8), None);
        assert_eq!(Feed::Rss.tab_index(), Some(7));
    }

    #[test]
    fn mixed_feed_interleaves_stories_by_rank() {
        let lobsters = vec![story("l1", Feed::Hottest), story("l2", Feed::Hottest)];
        let hacker_news = vec![story("h1", Feed::HnTop), story("h2", Feed::HnTop)];
        let merged = interleave_stories(lobsters, hacker_news);
        let ids: Vec<&str> = merged.iter().map(|s| s.short_id.as_str()).collect();
        assert_eq!(ids, ["l1", "h1", "l2", "h2"]);
        assert_eq!(merged[0].feed, Feed::Hottest);
        assert_eq!(merged[1].feed, Feed::HnTop);
    }

    #[test]
    fn mixed_feed_interleave_tolerates_uneven_lists() {
        let merged = interleave_stories(
            vec![story("l1", Feed::Hottest)],
            vec![story("h1", Feed::HnTop), story("h2", Feed::HnTop)],
        );
        let ids: Vec<&str> = merged.iter().map(|s| s.short_id.as_str()).collect();
        assert_eq!(ids, ["l1", "h1", "h2"]);
    }

    #[test]
    fn feed_from_str_supports_common_aliases() {
        assert_eq!(Feed::from_str("hottest").ok(), Some(Feed::Hottest));
        assert_eq!(Feed::from_str("hn-top").ok(), Some(Feed::HnTop));
        assert_eq!(Feed::from_str("all").ok(), Some(Feed::All));
        assert_eq!(Feed::from_str("combined").ok(), Some(Feed::All));
        assert!(Feed::from_str("invalid-feed").is_err());
    }

    #[test]
    fn story_feed_defaults_when_payload_omits_it() {
        let json = r#"{
            "short_id": "abc",
            "title": "t",
            "url": "u",
            "score": 1,
            "comment_count": 2,
            "tags": [],
            "submitter_user": "u",
            "comments_url": "c"
        }"#;
        let story: Story = serde_json::from_str(json).unwrap();
        assert_eq!(story.feed, Feed::Hottest);
        assert!(story.description_plain.is_empty());
    }

    #[test]
    fn story_identity_is_source_scoped_not_feed_scoped() {
        assert_eq!(story_key(Feed::Hottest, "123"), "lobsters:123");
        assert_eq!(story_key(Feed::Newest, "123"), "lobsters:123");
        assert_eq!(story_key(Feed::HnTop, "123"), "hn:123");
        assert_ne!(
            story_key(Feed::Hottest, "123"),
            story_key(Feed::HnTop, "123")
        );
        assert_eq!(story("l1", Feed::Hottest).key(), "lobsters:l1");
    }

    #[test]
    fn only_http_urls_are_considered_openable() {
        assert!(is_web_url("https://example.com/story"));
        assert!(is_web_url("HTTP://example.com/story"));
        assert!(!is_web_url("file:///etc/passwd"));
        assert!(!is_web_url("javascript:alert(1)"));
        assert!(!is_web_url("mailto:alice@example.com"));
        assert!(!is_web_url("not a url"));
    }

    #[test]
    fn article_extraction_keeps_body_and_drops_noise() {
        let html = r#"<!doctype html>
        <html><head><title>Example Article</title>
        <script>var noise = "javascript noise that must not appear in the body";</script>
        <style>.ad { display: none }</style></head>
        <body>
        <nav>Home About Contact</nav>
        <div class="ad">Buy stuff now! Buy stuff now!</div>
        <article>
          <h1>Example Article</h1>
          <p>First paragraph of the article body with enough words to be picked as content.</p>
          <p>Second paragraph continues the article and adds more readable sentences here.</p>
        </article>
        <footer>Copyright 2026 Example Corp</footer>
        </body></html>"#;

        let article = extract_article_text(html, "https://example.com/story").unwrap();
        assert_eq!(article.title, "Example Article");
        assert!(
            !article.text.starts_with("Example Article"),
            "the extracted body must not repeat the title that the UI already shows"
        );
        assert!(article.text.contains("First paragraph of the article body"));
        assert!(article.text.contains("Second paragraph"));
        assert!(
            !article.text.contains("javascript noise"),
            "script contents must not leak into the extracted text"
        );
    }

    #[test]
    fn article_extraction_rejects_unreadable_pages() {
        let html =
            "<html><body><div class=\"paywall\">Please subscribe to continue.</div></body></html>";
        let result = extract_article_text(html, "https://example.com/story");
        assert!(result.is_err(), "short/noise pages should fail extraction");
    }

    #[test]
    fn content_type_validation_classifies_pdf_text_and_rejects_binary_media() {
        assert_eq!(
            super::validate_article_content_type(Some("application/pdf")).unwrap(),
            super::ArticleContentKind::Pdf
        );
        assert_eq!(
            super::validate_article_content_type(Some("application/pdf; charset=binary")).unwrap(),
            super::ArticleContentKind::Pdf
        );
        assert!(super::validate_article_content_type(Some("image/png")).is_err());
        assert!(super::validate_article_content_type(Some("application/octet-stream")).is_err());
        assert_eq!(
            super::validate_article_content_type(Some("text/html; charset=utf-8")).unwrap(),
            super::ArticleContentKind::Html
        );
        assert_eq!(
            super::validate_article_content_type(Some("text/plain; charset=utf-8")).unwrap(),
            super::ArticleContentKind::PlainText
        );
        assert_eq!(
            super::validate_article_content_type(None).unwrap(),
            super::ArticleContentKind::Html
        );
    }

    #[test]
    fn article_extraction_handles_pdf_and_strips_escape_sequences() {
        let fake_pdf = "%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\nstream\n\x00\x1b[2Jbinarygarbage\nendstream";
        let err = extract_article_text(
            fake_pdf,
            "https://www.cs.cmu.edu/~cdm/resources/GoedelvonNeumann.pdf",
        )
        .unwrap_err();
        assert!(err.to_string().contains("PDF"));

        let simple_pdf = b"%PDF-1.4\n1 0 obj << /Length 96 >>\nstream\nBT /F1 12 Tf 72 720 Td (Kurt Goedel wrote a famous letter to John von Neumann in 1956 about P vs NP.) Tj ET\nendstream\nendobj\n%%EOF";
        let pdf_article = super::extract_pdf_text(
            simple_pdf,
            "https://www.cs.cmu.edu/~cdm/resources/GoedelvonNeumann.pdf",
        )
        .unwrap();
        assert_eq!(pdf_article.title, "GoedelvonNeumann.pdf");
        assert!(pdf_article.text.contains("Kurt Goedel"));
        assert!(pdf_article.text.contains("John von Neumann"));

        let html_with_esc = "<html><body><article><p>Safe text \x1b[31mwith enough words to pass readability extraction cleanly and safely.\x1b[0m</p></article></body></html>";
        let extracted = extract_article_text(html_with_esc, "https://example.com/esc").unwrap();
        assert!(
            !extracted.text.contains('\x1b'),
            "terminal escape bytes must be stripped from article text"
        );

        assert!(super::validate_article_url_extension("https://example.com/file.zip").is_err());
        assert!(super::validate_article_url_extension("https://example.com/post.html").is_ok());
    }

    #[test]
    fn rss_and_atom_parser_and_link_extractor_work() {
        let rss = r#"<rss version="2.0"><channel><title>Rust Blog</title>
            <item><title>Announcing Rust 1.96</title>
            <link>https://blog.rust-lang.org/2026/rust-1-96.html</link>
            <description>&lt;p&gt;Great release notes.&lt;/p&gt;</description></item>
        </channel></rss>"#;
        let items =
            super::parse_rss_or_atom_xml(rss, "rust-blog", "https://blog.rust-lang.org/feed.xml");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Announcing Rust 1.96");
        assert_eq!(
            items[0].url, "https://blog.rust-lang.org/2026/rust-1-96.html",
            "RSS 2.0 <link> URL must be preserved despite html5ever void element rules"
        );
        assert!(
            items[0].comments_url.is_empty(),
            "RSS stories must not copy url into comments_url so article reader fetches them"
        );
        assert_eq!(items[0].feed, Feed::Rss);
        assert_eq!(items[0].tags, vec!["rust-blog"]);

        let cdata_rss = r#"<rss version="2.0"><channel><title>Blog</title>
            <item><title><![CDATA[Rust & Systems <2026>]]></title>
            <link><![CDATA[https://example.com/posts/cdata]]></link>
            <description><![CDATA[<p>Hello &amp; welcome.</p>]]></description></item>
        </channel></rss>"#;
        let cdata_items =
            super::parse_rss_or_atom_xml(cdata_rss, "blog", "https://example.com/rss.xml");
        assert_eq!(cdata_items.len(), 1);
        assert_eq!(cdata_items[0].title, "Rust & Systems <2026>");
        assert_eq!(cdata_items[0].url, "https://example.com/posts/cdata");
        assert!(cdata_items[0]
            .description_plain
            .contains("Hello & welcome."));

        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry><title>Atom Entry</title>
            <link rel="alternate" href="/posts/atom"/>
            <summary>Summary text here</summary></entry>
        </feed>"#;
        let entries = super::parse_rss_or_atom_xml(atom, "atom", "https://example.com/atom.xml");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].url, "https://example.com/posts/atom");

        let links = super::extract_web_urls("See https://rust-lang.org/ and https://lobste.rs.");
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].url, "https://rust-lang.org/");
        assert_eq!(links[1].url, "https://lobste.rs/");
    }

    #[test]
    fn article_extraction_extracts_images_and_inserts_inline_markers() {
        let html = r#"<!doctype html>
        <html><head><title>Image Post</title></head>
        <body><article>
          <h1>Image Post</h1>
          <p>Opening paragraph with plenty of readable content so readability keeps this section.</p>
          <figure><img src="/img/diagram.png" alt="Architecture diagram" width="600" height="400"></figure>
          <img src="/pixel.png" width="1" height="1" alt="tracker">
          <img src="/logo.svg" alt="vector logo">
          <p>Closing paragraph explaining the architecture diagram shown directly above in the post.</p>
        </article></body></html>"#;

        let article = extract_article_text(html, "https://example.com/blog/post").unwrap();
        assert_eq!(article.images.len(), 1);
        assert_eq!(article.images[0].url, "https://example.com/img/diagram.png");
        assert_eq!(article.images[0].alt, "Architecture diagram");
        assert!(
            article
                .text
                .lines()
                .any(|l| super::parse_article_image_marker(l) == Some(0)),
            "extracted text should contain inline marker for image 0: {}",
            article.text
        );
    }

    #[test]
    fn gzip_and_deflate_decompression_and_limit_checks_work() {
        use flate2::write::{GzEncoder, ZlibEncoder};
        use flate2::Compression;
        use std::io::Write;

        let html = b"<html><body><article><p>Compressed article content served from S3 CloudFront.</p></article></body></html>";
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(html).unwrap();
        let gz_bytes = gz.finish().unwrap();

        let decoded_header =
            super::decompress_http_bytes(gz_bytes.clone(), Some("gzip"), true, 1024).unwrap();
        assert_eq!(decoded_header, html);

        // Auto-detect raw gzip even when Content-Encoding is omitted.
        let decoded_magic =
            super::decompress_http_bytes(gz_bytes.clone(), None, true, 1024).unwrap();
        assert_eq!(decoded_magic, html);

        // Enforce decompressed byte cap against gzip bombs.
        assert!(super::decompress_http_bytes(gz_bytes, Some("gzip"), true, 16).is_err());

        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
        zlib.write_all(html).unwrap();
        let zlib_bytes = zlib.finish().unwrap();
        let decoded_deflate =
            super::decompress_http_bytes(zlib_bytes, Some("deflate"), false, 1024).unwrap();
        assert_eq!(decoded_deflate, html);
    }

    #[test]
    fn content_types_encoding_fallback_html_and_lazy_images_work() {
        assert_eq!(
            super::validate_article_content_type(Some("text/markdown; charset=utf-8")).unwrap(),
            super::ArticleContentKind::PlainText
        );
        assert_eq!(
            super::validate_article_content_type(Some("application/json")).unwrap(),
            super::ArticleContentKind::PlainText
        );

        // Windows-1252 smart quotes and em-dash decode cleanly without U+FFFD.
        let win1252 = b"<html><body><article><p>\x93Quoted text\x94 \x97 Caf\xe9 notes with enough readable words for extraction.</p></article></body></html>";
        let decoded = super::decode_article_bytes(win1252);
        assert!(decoded.contains("“Quoted text” — Café"));
        let extracted = extract_article_text(&decoded, "https://example.com/win1252").unwrap();
        assert!(extracted.text.contains("Café"));

        // Minimalist <pre>-only page falls back cleanly when Readability cannot grab it.
        let pre_html = "<html><head><title>RFC Note</title></head><body><pre>This minimalist RFC document uses only a pre block with enough readable text to extract cleanly.</pre></body></html>";
        let pre_art = extract_article_text(pre_html, "https://example.com/rfc").unwrap();
        assert!(pre_art.text.contains("minimalist RFC document"));

        // Lazy-loaded image with data: placeholder falls through to data-src.
        let lazy_html = r#"<html><body><article>
            <p>Opening paragraph with plenty of readable content so readability keeps this section.</p>
            <img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" data-src="/real/chart.png" alt="Real chart" width="600" height="400">
            <p>Closing paragraph describing the chart above in sufficient detail.</p>
        </article></body></html>"#;
        let lazy_art = extract_article_text(lazy_html, "https://example.com/post").unwrap();
        assert_eq!(lazy_art.images.len(), 1);
        assert_eq!(lazy_art.images[0].url, "https://example.com/real/chart.png");
    }

    #[test]
    fn story_and_comment_deserialization_tolerate_null_fields() {
        let story_json = r#"{
            "short_id": "abc",
            "title": "Nullable Story",
            "url": null,
            "score": 5,
            "comment_count": 0,
            "tags": null,
            "submitter_user": null,
            "comments_url": null,
            "description_plain": null
        }"#;
        let story: Story = serde_json::from_str(story_json).unwrap();
        assert_eq!(story.title, "Nullable Story");
        assert!(story.url.is_empty());
        assert!(story.tags.is_empty());
        assert!(story.description_plain.is_empty());

        let comment_json = r#"{
            "short_id": "c1",
            "comment_plain": null,
            "score": 1,
            "depth": 0,
            "commenting_user": null,
            "is_deleted": null
        }"#;
        let comment: super::Comment = serde_json::from_str(comment_json).unwrap();
        assert_eq!(comment.short_id, "c1");
        assert!(comment.comment_plain.is_empty());
        assert!(!comment.is_deleted);
    }

    #[test]
    fn short_id_validation_and_permalink_safety() {
        assert!(super::is_valid_short_id("abc123_XYZ-9"));
        assert!(!super::is_valid_short_id(""));
        assert!(!super::is_valid_short_id("../etc"));
        assert!(!super::is_valid_short_id("a/b"));
        assert!(!super::is_valid_short_id("a\\b"));
        assert!(!super::is_valid_short_id("id?x=1"));
        assert!(!super::is_valid_short_id("id#frag"));
        assert!(!super::is_valid_short_id(&"a".repeat(65)));

        assert!(comment_permalink_url(Feed::Hottest, "a/../b", "c1").is_empty());
        assert!(comment_permalink_url(Feed::Hottest, "s1", "c1#evil").is_empty());
        assert!(comment_permalink_url(Feed::HnTop, "s1", "123&x=1").is_empty());
    }

    #[test]
    fn ssrf_and_url_normalization_block_private_and_malformed_urls() {
        assert!(super::normalize_web_url(" https://example.com").is_none());
        assert!(super::normalize_web_url("https://example.com\n").is_none());
        assert!(super::normalize_web_url("https://ex\tample.com").is_none());
        assert!(super::normalize_web_url("javascript:alert(1)").is_none());
        assert!(super::normalize_web_url("file:///etc/passwd").is_none());
        // Reject userinfo credential/domain spoofing.
        assert!(super::normalize_web_url("https://trusted.com@evil.example/").is_none());
        assert!(super::normalize_web_url("https://user:pass@example.com/").is_none());
        // Canonicalize Unicode IDN hostnames to ASCII Punycode.
        assert_eq!(
            super::normalize_web_url("https://bücher.example/post").as_deref(),
            Some("https://xn--bcher-kva.example/post")
        );
        assert_eq!(
            super::normalize_web_url("https://example.com/a").as_deref(),
            Some("https://example.com/a")
        );

        for blocked in [
            "http://127.0.0.1/admin",
            "http://localhost:8080/",
            "http://sub.localhost/",
            "http://printer.local/",
            "http://10.0.0.1/",
            "http://172.16.0.1/",
            "http://192.168.1.1/",
            "http://192.0.0.1/",
            "http://192.88.99.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[::127.0.0.1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:0:127.0.0.1]/",
            "http://[64:ff9b::169.254.169.254]/",
            "http://[64:ff9b:1::1]/",
            "http://[100::1]/",
            "http://[2001::1]/",
            "http://[2001:2::1]/",
            "http://[2001:10::1]/",
            "http://[2001:20::1]/",
            "http://[2001:db8::1]/",
            "http://[2002:7f00:1::]/",
            "http://[3fff::1]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://metadata.google.internal/",
        ] {
            assert!(
                super::validate_public_web_url(blocked).is_err(),
                "must reject non-public URL: {blocked}"
            );
        }
        assert!(super::validate_public_web_url("https://example.com/post").is_ok());
        assert!(super::validate_public_web_url("https://1.1.1.1/").is_ok());
        assert!(super::validate_public_web_url("https://[2606:4700:4700::1111]/").is_ok());
        assert!(super::validate_public_web_url("https://[2001:4860:4860::8888]/").is_ok());
    }

    #[test]
    fn rss_normalizer_handles_multibyte_utf8_and_unclosed_links_without_panic() {
        let utf8_rss = "<rss><channel><item><title>Hello <é🚀> world</title><link>https://example.com/ok</link><description>Text <🦀</description></item></channel></rss>";
        let stories = super::parse_rss_or_atom_xml(utf8_rss, "utf8", "https://example.com/rss");
        assert_eq!(stories.len(), 1);
        assert_eq!(stories[0].url, "https://example.com/ok");

        // Many unclosed `<link ` fragments (including with a trailing `>`) must
        // finish in linear time without O(N^2) rescanning or panicking.
        let started = std::time::Instant::now();
        let unclosed = format!("{}>", "<link ".repeat(50_000));
        let normalized = super::normalize_rss_xml(&unclosed);
        assert_eq!(normalized.len(), unclosed.len());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "normalize_rss_xml took too long on adversarial input: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn terminal_sanitization_strips_ansi_sequences_and_bidi_overrides() {
        let hostile = "\x1b[31mred\x1b[0m \x1b]0;title\x07safe \u{202E}spoof\u{200B}text";
        assert_eq!(super::sanitize_terminal_text(hostile), "red safe spooftext");
        assert_eq!(
            super::sanitize_single_line_text("line1\nline2\t\x1b[1mbold\x1b[0m"),
            "line1 line2 bold"
        );
        // Unterminated CSI/OSC and ESC before newline must preserve subsequent lines;
        // C1 ST (\u{009C}) must terminate OSC cleanly.
        assert_eq!(super::sanitize_terminal_text("\x1b[31\nkeep"), "\nkeep");
        assert_eq!(
            super::sanitize_terminal_text("\x1b]0;unterminated\nkeep"),
            "\nkeep"
        );
        assert_eq!(
            super::sanitize_terminal_text("\x1b]0;title\u{009c}after"),
            "after"
        );
        assert_eq!(super::sanitize_terminal_text("\x1b\nkeep"), "\nkeep");
    }

    #[test]
    fn article_extraction_neutralizes_spoofed_image_markers() {
        let html = r#"<html><body><article>
            <p>Opening paragraph with plenty of readable content so readability keeps this section.</p>
            <p>[[PINCER_IMG:0]]</p>
            <p>[[[PINCER_IMG:0]]</p>
            <p>__PINCER_REAL_IMG_0__</p>
            <img src="https://example.com/real.png" alt="Real" width="400" height="300">
            <p>Closing paragraph explaining the diagram above in sufficient detail.</p>
        </article></body></html>"#;
        let art = extract_article_text(html, "https://example.com/post").unwrap();
        let marker_count = art
            .text
            .lines()
            .filter(|l| super::parse_article_image_marker(l) == Some(0))
            .count();
        assert_eq!(
            marker_count, 1,
            "spoofed text markers must be neutralized while real img marker remains"
        );

        let plain = super::extract_plain_article_text(
            "Plain article body with enough readable characters.\n[[PINCER_IMG:0]]\n[[[PINCER_IMG:0]]\nMore readable text.",
        )
        .unwrap();
        assert!(
            plain
                .text
                .lines()
                .all(|l| super::parse_article_image_marker(l).is_none()),
            "plain text articles must never contain active image markers"
        );
    }

    #[test]
    fn fallback_html_title_is_single_line_and_pdf_literal_string_is_bounded() {
        let html = "<html><head><title>Line1\nLine2\x1b[31mRed</title></head><body><pre>Enough plain fallback text inside a pre tag so readability falls back cleanly.</pre></body></html>";
        let art = extract_article_text(html, "https://example.com/pre").unwrap();
        assert_eq!(art.title, "Line1 Line2Red");

        let huge = format!("{})", "A".repeat(1024));
        let (parsed, _) = super::parse_pdf_literal_string(huge.as_bytes(), 0, 64);
        assert_eq!(parsed.len(), 64);
    }

    #[test]
    fn bounded_image_decoder_rejects_oversized_dimensions_before_alloc() {
        // Minimal PNG signature + IHDR chunk declaring 5000x5000 RGBA (exceeds 4096 cap).
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&5000u32.to_be_bytes());
        png.extend_from_slice(&5000u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&0x5d98_87cbu32.to_be_bytes());
        // Empty IDAT chunk header so PNG info parsing finishes reading headers.
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IDAT");
        png.extend_from_slice(&0x35af_061eu32.to_be_bytes());
        let err = super::decode_bounded_image(&png).unwrap_err();
        assert!(
            err.to_string().contains("dimensions too large"),
            "expected pre-decode dimension rejection, got: {err}"
        );
    }

    #[test]
    fn sanitization_caps_combining_marks_and_strips_extended_invisible_chars() {
        let zalgo = format!("a{}b", "\u{0301}".repeat(50));
        let cleaned = super::sanitize_terminal_text(&zalgo);
        assert_eq!(cleaned.chars().count(), 6); // 'a' + 4 combining marks + 'b'

        let invisible = "hi\u{00AD}\u{E0041}\u{2062}there";
        assert_eq!(super::sanitize_terminal_text(invisible), "hithere");
        assert_eq!(
            super::sanitize_single_line_text("line1\u{2028}line2\u{2029}line3"),
            "line1 line2 line3"
        );
    }

    #[test]
    fn fallback_html_and_rss_avoid_nested_quadratic_concatenation_and_cap_feeds() {
        let nested_html = format!(
            "<html><body>{}Enough readable text inside deeply nested containers for extraction.{}</body></html>",
            "<div class=\"content\">".repeat(60),
            "</div>".repeat(60)
        );
        let art = super::extract_fallback_html_text(&nested_html, "https://example.com/n").unwrap();
        assert_eq!(
            art.text
                .matches("Enough readable text inside deeply nested containers")
                .count(),
            1
        );

        let huge_desc = "x".repeat(super::MAX_RSS_DESC_BYTES * 2);
        let rss = format!(
            "<rss><channel><item><title>Big</title><link>https://example.com/1</link><description>{huge_desc}</description></item></channel></rss>"
        );
        let items = super::parse_rss_or_atom_xml(&rss, "big", "https://example.com/rss");
        assert_eq!(items.len(), 1);
        assert!(items[0].description_plain.len() <= super::MAX_RSS_DESC_BYTES);

        let many: Vec<super::RssFeedSource> = (0..100)
            .map(|i| super::RssFeedSource {
                name: format!("feed{i}"),
                url: format!("https://example.com/feed{i}.xml"),
            })
            .collect();
        super::set_custom_rss_feeds(many);
        assert_eq!(super::custom_rss_feeds().len(), super::MAX_CUSTOM_RSS_FEEDS);
        super::set_custom_rss_feeds(Vec::new());
    }

    #[test]
    fn html_to_plain_text_decodes_hn_urls_and_preserves_bare_ampersands() {
        let hn_html =
            "Check https:&#x2F;&#x2F;example.com&#x2F;foo&#x2F;bar and R&D &amp; QA &mdash; &#x27;ok&#x27;";
        let plain = super::html_to_plain_text(hn_html);
        assert_eq!(
            plain,
            "Check https://example.com/foo/bar and R&D & QA — 'ok'"
        );
        let links = super::extract_web_urls(&plain);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, "https://example.com/foo/bar");

        assert_eq!(super::html_to_plain_text("a & b"), "a & b");
        assert_eq!(
            super::html_to_plain_text("<p>first</p><p>second</p>"),
            "first\n\nsecond"
        );
    }

    #[test]
    fn rss_story_id_stays_stable_when_new_items_are_prepended() {
        let feed_v1 = r#"<rss><channel>
            <item><title>Older Post</title><link>https://example.com/older</link></item>
        </channel></rss>"#;
        let feed_v2 = r#"<rss><channel>
            <item><title>Newer Post</title><link>https://example.com/newer</link></item>
            <item><title>Older Post</title><link>https://example.com/older</link></item>
        </channel></rss>"#;
        let v1 = super::parse_rss_or_atom_xml(feed_v1, "blog", "https://example.com/rss");
        let v2 = super::parse_rss_or_atom_xml(feed_v2, "blog", "https://example.com/rss");
        assert_eq!(v1[0].short_id, v2[1].short_id);
        assert_ne!(v2[0].short_id, v2[1].short_id);
    }

    #[test]
    fn strip_title_boundaries_hero_markers_and_misc_api_invariants() {
        // Must not strip a word prefix.
        assert_eq!(
            super::strip_duplicate_leading_title("Foo", "FooBar is great".to_string()),
            "FooBar is great"
        );
        // Must strip duplicate title directly below a prepended hero marker.
        assert_eq!(
            super::strip_duplicate_leading_title(
                "My Title",
                "[[PINCER_IMG:0]]\n\nMy Title\n\nBody text".to_string()
            ),
            "[[PINCER_IMG:0]]\n\nBody text"
        );
        // Carriage returns collapse to spaces instead of gluing words together.
        assert_eq!(
            super::sanitize_single_line_text("line1\rline2"),
            "line1 line2"
        );
        // Mixed feed has no single permalink origin; virtual feeds have no single URL.
        assert!(comment_permalink_url(Feed::All, "1", "2").is_empty());
        assert!(stories_feed_url(Feed::All, 1).is_empty());
        assert!(stories_feed_url(Feed::Rss, 1).is_empty());
        assert!(stories_feed_url(Feed::HnTop, 1).starts_with("https://hacker-news.firebaseio.com/"));
    }

    #[test]
    fn api_error_validated_url_and_concrete_feed_invariants() {
        assert!(super::ValidatedPublicUrl::parse("https://example.com/news").is_ok());
        assert!(super::ValidatedPublicUrl::parse("http://127.0.0.1/admin").is_err());
        assert!(super::ValidatedPublicUrl::parse("http://service.internal/x").is_err());

        let not_found = super::ApiError::HttpStatus {
            status: reqwest::StatusCode::NOT_FOUND,
            message: "page not found (HTTP 404)".to_string(),
        };
        assert!(not_found.is_not_found());
        assert!(!not_found.is_retryable());
        assert!(super::is_not_found_error(&anyhow::Error::from(not_found)));

        let server_err = super::ApiError::HttpStatus {
            status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
            message: "503".to_string(),
        };
        assert!(server_err.is_retryable());
        assert!(!server_err.is_not_found());

        let too_large = super::ApiError::PayloadTooLarge("too big".to_string());
        assert!(!too_large.is_retryable());

        assert!(super::ConcreteFeed::try_from(Feed::All).is_err());
        let concrete = super::ConcreteFeed::try_from(Feed::HnAsk).unwrap();
        assert_eq!(concrete.source(), super::Source::HackerNews);
        assert_eq!(concrete.source_key(), "hn");
        assert_eq!(Feed::from(concrete), Feed::HnAsk);
    }
}
