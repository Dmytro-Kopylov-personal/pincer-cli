use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use image::ImageDecoder;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::future::Future;
use std::io::{Cursor, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use unicode_width::UnicodeWidthChar;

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

/// Extracts deduplicated HTTP(S) URLs from plain text (comments or articles).
#[must_use]
pub fn extract_web_urls(text: &str) -> Vec<ArticleLink> {
    let mut links = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut rest = text;
    while !rest.is_empty() && links.len() < MAX_PICKER_LINKS {
        let next_http = rest.find("http://");
        let next_https = rest.find("https://");
        let Some(pos) = (match (next_http, next_https) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }) else {
            break;
        };
        let from_url = &rest[pos..];
        let end = from_url
            .find(|ch: char| ch.is_whitespace() || matches!(ch, ')' | ']' | '>' | '"' | '\''))
            .unwrap_or(from_url.len());
        let raw = from_url[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if let Some(canonical) = normalize_web_url(raw) {
            if seen.insert(canonical.clone()) {
                let label = url::Url::parse(&canonical)
                    .ok()
                    .and_then(|u| {
                        u.host_str()
                            .map(|h| h.strip_prefix("www.").unwrap_or(h).to_string())
                    })
                    .unwrap_or_else(|| canonical.clone());
                links.push(ArticleLink {
                    url: canonical,
                    label,
                });
            }
        }
        rest = &from_url[end.max(1)..];
    }
    links
}

/// Parses an inline image marker line (`[[PINCER_IMG:N]]`) produced during
/// article extraction.
#[must_use]
pub fn parse_article_image_marker(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix(ARTICLE_IMAGE_MARKER_PREFIX)?;
    let digits = rest.strip_suffix("]]")?;
    digits.parse::<usize>().ok()
}

/// Fetches a linked story URL and extracts the readable article body (HTML,
/// plain text, or PDF text extraction).
///
/// Transport errors (timeouts, 5xx HTTP status, network hiccups) are retried
/// per the runtime config; 4xx responses, bot challenges, unsupported binary
/// types, and extraction failures fail fast.
pub fn fetch_article(url: &str) -> anyhow::Result<ArticleText> {
    let canonical = validate_public_web_url(url)?;
    let pdf_hint = is_pdf_url(&canonical);
    if !pdf_hint {
        validate_article_url_extension(&canonical)?;
    }
    match fetch_article_payload_with_retry(&canonical, pdf_hint)? {
        FetchedArticlePayload::Html(html) => extract_article_text(&html, &canonical),
        FetchedArticlePayload::PlainText(text) => extract_plain_article_text(&text),
        FetchedArticlePayload::Pdf(bytes) => extract_pdf_text(&bytes, &canonical),
    }
}

fn is_pdf_url(raw_url: &str) -> bool {
    url::Url::parse(raw_url)
        .map(|u| u.path().to_ascii_lowercase().ends_with(".pdf"))
        .unwrap_or(false)
}

/// Fast-fails on URLs whose path obviously points to a non-previewable binary
/// asset (images, archives, audio/video) so we never waste bandwidth fetching them.
/// PDFs are handled separately by `fetch_and_extract_pdf`.
pub fn validate_article_url_extension(raw_url: &str) -> anyhow::Result<()> {
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return Ok(());
    };
    let path = parsed.path().to_ascii_lowercase();
    const BINARY_EXTS: &[&str] = &[
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico", ".bmp", ".mp4", ".webm", ".mov",
        ".mp3", ".wav", ".ogg", ".flac", ".zip", ".tar", ".gz", ".tgz", ".bz2", ".xz", ".7z",
        ".dmg", ".exe", ".bin", ".wasm",
    ];
    if let Some(ext) = BINARY_EXTS.iter().find(|&&ext| path.ends_with(ext)) {
        anyhow::bail!("binary file ({ext}) cannot be previewed in the terminal");
    }
    Ok(())
}

/// Classification of an HTTP `Content-Type` header for the article reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArticleContentKind {
    Html,
    PlainText,
    Pdf,
}

/// Validates an HTTP `Content-Type` header for the in-terminal article reader.
pub fn validate_article_content_type(
    content_type: Option<&str>,
) -> anyhow::Result<ArticleContentKind> {
    let Some(raw) = content_type else {
        return Ok(ArticleContentKind::Html);
    };
    let mime = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime.is_empty() {
        return Ok(ArticleContentKind::Html);
    }
    if mime == "application/pdf" || mime == "application/x-pdf" {
        return Ok(ArticleContentKind::Pdf);
    }
    if matches!(
        mime.as_str(),
        "text/html" | "application/xhtml+xml" | "application/xml" | "text/xml"
    ) {
        return Ok(ArticleContentKind::Html);
    }
    if mime == "text/plain" || mime == "application/json" || mime.starts_with("text/") {
        return Ok(ArticleContentKind::PlainText);
    }
    anyhow::bail!("unsupported content type ({mime}) cannot be previewed in the terminal");
}

/// Decodes raw article bytes into UTF-8 text. Valid UTF-8 is preserved as-is;
/// legacy ISO-8859-1 / Windows-1252 pages are decoded without emitting U+FFFD
/// replacement characters so they are never misclassified as binary content.
pub fn decode_article_bytes(bytes: &[u8]) -> String {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    // Windows-1252 C1 printable extensions (0x80..=0x9F); all other bytes map
    // 1:1 to Unicode code points (ISO-8859-1).
    const WIN1252: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}',
        '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if (0x80..=0x9f).contains(&b) {
            out.push(WIN1252[(b - 0x80) as usize]);
        } else {
            out.push(char::from(b));
        }
    }
    out
}

/// Decompresses `gzip` / `deflate` HTTP payloads with a strict decompressed
/// byte limit to defend against compression bombs. Also handles servers
/// (e.g. pre-compressed S3/CloudFront objects) that serve raw gzip streams.
pub fn decompress_http_bytes(
    bytes: Vec<u8>,
    content_encoding: Option<&str>,
    auto_detect_gzip: bool,
    max_bytes: usize,
) -> anyhow::Result<Vec<u8>> {
    let enc = content_encoding.unwrap_or("").to_ascii_lowercase();
    let is_gzip = enc.contains("gzip")
        || (auto_detect_gzip && bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b);
    if is_gzip {
        let mut out = Vec::new();
        let read_res = GzDecoder::new(bytes.as_slice())
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut out);
        match read_res {
            Ok(_) => {
                if out.len() > max_bytes {
                    anyhow::bail!("response is too large after decompression");
                }
                return Ok(out);
            }
            Err(err) if enc.contains("gzip") => {
                anyhow::bail!("failed to decompress gzip response: {err}");
            }
            Err(_) => {
                // Magic bytes matched by coincidence without Content-Encoding; keep raw bytes.
                return Ok(bytes);
            }
        }
    }
    if enc.contains("deflate") {
        let mut out = Vec::new();
        let zlib_res = ZlibDecoder::new(bytes.as_slice())
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut out);
        match zlib_res {
            Ok(_) => {
                if out.len() > max_bytes {
                    anyhow::bail!("response is too large after decompression");
                }
                return Ok(out);
            }
            Err(err) if !out.is_empty() => {
                // Already decompressed partial zlib output before erroring;
                // don't double-inflate via raw DeflateDecoder.
                anyhow::bail!("failed to decompress deflate response: {err}");
            }
            Err(_) => {}
        }
        out.clear();
        DeflateDecoder::new(bytes.as_slice())
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut out)
            .map_err(|err| anyhow::anyhow!("failed to decompress deflate response: {err}"))?;
        if out.len() > max_bytes {
            anyhow::bail!("response is too large after decompression");
        }
        return Ok(out);
    }
    Ok(bytes)
}

fn read_response_bytes(
    resp: reqwest::blocking::Response,
    max_bytes: usize,
    auto_detect_gzip: bool,
    too_large_msg: &str,
) -> anyhow::Result<Vec<u8>> {
    let content_encoding = resp
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            anyhow::bail!("{too_large_msg}");
        }
    }
    let mut bytes = Vec::new();
    resp.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        anyhow::bail!("{too_large_msg}");
    }
    decompress_http_bytes(
        bytes,
        content_encoding.as_deref(),
        auto_detect_gzip,
        max_bytes,
    )
}

fn is_pdf_magic(bytes: &[u8]) -> bool {
    let trimmed = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &bytes[i..])
        .unwrap_or(bytes);
    trimmed.starts_with(b"%PDF-")
}

/// Rejects raw byte payloads that are binary blobs (for misconfigured
/// servers that omit or lie about `Content-Type`).
fn validate_raw_article_bytes(bytes: &[u8]) -> anyhow::Result<()> {
    let sample = &bytes[..bytes.len().min(4096)];
    if sample.contains(&0) {
        anyhow::bail!("binary content cannot be previewed in the terminal");
    }
    let bad_ctrl = sample
        .iter()
        .filter(|&&b| (b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t')) || b == 0x7f)
        .count();
    if !sample.is_empty() && bad_ctrl * 20 > sample.len() {
        anyhow::bail!("binary content cannot be previewed in the terminal");
    }
    Ok(())
}

fn is_unsafe_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// Strips full ANSI CSI/OSC/ESC sequences, ASCII/C1 control characters, and
/// Unicode Bidi override / zero-width spoofing characters while preserving
/// newlines and tabs in multiline mode and capping combining-mark runs.
#[must_use]
pub fn sanitize_terminal_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut combining_run = 0usize;
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            combining_run = 0;
            match chars.peek().copied() {
                // CSI sequence: ESC [ ... <final byte 0x40..=0x7E>
                Some('[') => {
                    chars.next();
                    while let Some(&next) = chars.peek() {
                        if matches!(next, '\n' | '\r') {
                            break;
                        }
                        chars.next();
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC / DCS / APC / PM / SOS: terminated by BEL, C1 ST, or ESC \
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    chars.next();
                    while let Some(&next) = chars.peek() {
                        if matches!(next, '\n' | '\r') {
                            break;
                        }
                        chars.next();
                        if next == '\x07' || next == '\u{009c}' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // 2-byte ESC sequence (never consume a newline)
                Some(next) if !matches!(next, '\n' | '\r') => {
                    chars.next();
                }
                Some(_) | None => {}
            }
            continue;
        }
        if ch == '\n' || ch == '\t' {
            combining_run = 0;
            out.push(ch);
            continue;
        }
        if ch.is_control() || ('\u{0080}'..='\u{009f}').contains(&ch) || is_unsafe_format_char(ch) {
            continue;
        }
        if ch.width() == Some(0) {
            combining_run += 1;
            if combining_run > MAX_COMBINING_MARKS_PER_GLYPH {
                continue;
            }
        } else {
            combining_run = 0;
        }
        out.push(ch);
    }
    out
}

/// Sanitizes untrusted text intended for single-line UI fields (titles,
/// usernames, tags, status/error bars) by stripping ANSI/CSI/OSC sequences,
/// controls, Bidi overrides, and collapsing newlines/tabs/separators into spaces.
#[must_use]
pub fn sanitize_single_line_text(text: &str) -> String {
    let normalized = text.replace(['\r', '\u{2028}', '\u{2029}'], " ");
    sanitize_terminal_text(&normalized)
        .chars()
        .map(|ch| if matches!(ch, '\n' | '\t') { ' ' } else { ch })
        .collect::<String>()
        .trim()
        .to_string()
}

pub(crate) fn sanitize_story(story: &mut Story) {
    story.title = sanitize_single_line_text(&story.title);
    story.submitter_user = sanitize_single_line_text(&story.submitter_user);
    story.tags = story
        .tags
        .iter()
        .map(|t| sanitize_single_line_text(t))
        .filter(|t| !t.is_empty())
        .collect();
    story.description_plain = sanitize_terminal_text(&story.description_plain);
    story.url = {
        let cleaned = sanitize_single_line_text(&story.url);
        if cleaned.is_empty() {
            String::new()
        } else {
            normalize_web_url(&cleaned).unwrap_or_default()
        }
    };
    story.comments_url = {
        let cleaned = sanitize_single_line_text(&story.comments_url);
        if cleaned.is_empty() {
            String::new()
        } else {
            normalize_web_url(&cleaned).unwrap_or_default()
        }
    };
}

pub(crate) fn sanitize_story_detail(detail: &mut StoryDetail) {
    detail.title = sanitize_single_line_text(&detail.title);
    detail.url = {
        let cleaned = sanitize_single_line_text(&detail.url);
        if cleaned.is_empty() {
            String::new()
        } else {
            normalize_web_url(&cleaned).unwrap_or_default()
        }
    };
    detail
        .comments
        .retain(|c| c.short_id.is_empty() || is_valid_short_id(&c.short_id));
    detail.comments.truncate(MAX_HN_COMMENTS);
    for c in &mut detail.comments {
        c.commenting_user = sanitize_single_line_text(&c.commenting_user);
        c.comment_plain = sanitize_terminal_text(&c.comment_plain);
    }
}

fn neutralize_image_markers(text: &str) -> String {
    // Replace with a non-overlapping prefix so inputs like `[[[PINCER_IMG:0]]`
    // cannot collapse into a valid `[[PINCER_IMG:...]]` marker.
    text.replace(ARTICLE_IMAGE_MARKER_PREFIX, "[PINCER-IMG:")
}

/// Validates a provider story/comment identifier against a strict ASCII
/// allowlist so untrusted IDs cannot traverse cache paths or inject URL
/// path/query/fragment segments.
#[must_use]
pub fn is_valid_short_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn looks_like_binary_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    if trimmed.starts_with("%PDF-") {
        return true;
    }
    let mut total = 0usize;
    let mut suspicious = 0usize;
    for ch in text.chars().take(4096) {
        total += 1;
        if ch == '\0' || ch == '\u{FFFD}' || (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        {
            suspicious += 1;
        }
    }
    total > 0 && suspicious * 20 > total
}

fn extract_plain_article_text(raw: &str) -> anyhow::Result<ArticleText> {
    if raw.trim_start().starts_with("%PDF-") {
        anyhow::bail!("PDF documents cannot be previewed in the terminal");
    }
    if looks_like_binary_text(raw) {
        anyhow::bail!("binary content cannot be previewed in the terminal");
    }
    let text = neutralize_image_markers(&sanitize_terminal_text(raw))
        .trim()
        .to_string();
    if text.chars().count() < MIN_ARTICLE_TEXT_CHARS {
        anyhow::bail!("no readable article content found");
    }
    let links = extract_web_urls(&text);
    Ok(ArticleText {
        title: String::new(),
        text,
        images: Vec::new(),
        links,
    })
}

/// Extracts readable text from raw PDF bytes. Prefers `pdftotext` (poppler) if
/// available on `$PATH`, and falls back to a built-in pure-Rust FlateDecode +
/// PDF text-operator extractor so papers still render without external tools.
pub fn extract_pdf_text(bytes: &[u8], url: &str) -> anyhow::Result<ArticleText> {
    let trimmed = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &bytes[i..])
        .unwrap_or(bytes);
    if !trimmed.starts_with(b"%PDF-") {
        anyhow::bail!("not a valid PDF document");
    }

    let raw_text = match extract_pdf_via_pdftotext(bytes) {
        PdftotextOutcome::Extracted(s) if s.chars().count() >= MIN_ARTICLE_TEXT_CHARS => s,
        PdftotextOutcome::TimedOut => {
            anyhow::bail!("PDF text extraction timed out (press o for browser)");
        }
        PdftotextOutcome::Extracted(_) | PdftotextOutcome::UnavailableOrFailed => {
            extract_pdf_pure_rust(bytes)
        }
    };

    let cleaned = normalize_pdf_text(&raw_text);
    if cleaned.chars().count() < MIN_ARTICLE_TEXT_CHARS {
        anyhow::bail!(
            "PDF contains no extractable text (scanned or custom-encoded PDF — press o for browser)"
        );
    }
    let title = url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back())
                .filter(|seg| !seg.is_empty())
                .map(sanitize_single_line_text)
                .filter(|seg| !seg.is_empty())
        })
        .unwrap_or_else(|| "PDF Document".to_string());
    let links = extract_web_urls(&cleaned);
    Ok(ArticleText {
        title,
        text: cleaned,
        images: Vec::new(),
        links,
    })
}

enum PdftotextOutcome {
    Extracted(String),
    TimedOut,
    UnavailableOrFailed,
}

/// Resolves `pdftotext` only from trusted, non-world-writable absolute system
/// directories rather than searching an untrusted `$PATH`.
fn resolve_trusted_pdftotext() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        const TRUSTED_PATHS: &[&str] = &[
            "/usr/bin/pdftotext",
            "/usr/local/bin/pdftotext",
            "/opt/homebrew/bin/pdftotext",
            "/opt/local/bin/pdftotext",
            "/run/current-system/sw/bin/pdftotext",
        ];
        for candidate in TRUSTED_PATHS {
            let path = PathBuf::from(candidate);
            if let Ok(meta) = std::fs::metadata(&path) {
                let mode = meta.permissions().mode();
                if meta.is_file() && (mode & 0o111) != 0 && (mode & 0o002) == 0 {
                    return Some(path);
                }
            }
        }
        None
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn terminate_child_process(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            // Child runs in its own process group (`process_group(0)`), so
            // killing `-pid` reaps any grandchild processes as well.
            // SAFETY: `libc::kill` with a negative process group ID and
            // `SIGKILL` is a standard POSIX syscall on an owned child group.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn extract_pdf_via_pdftotext(bytes: &[u8]) -> PdftotextOutcome {
    let Some(bin) = resolve_trusted_pdftotext() else {
        return PdftotextOutcome::UnavailableOrFailed;
    };
    let mut cmd = Command::new(bin);
    cmd.args(["-layout", "-nopgbrk", "-", "-"])
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let Ok(mut child) = cmd.spawn() else {
        return PdftotextOutcome::UnavailableOrFailed;
    };
    let stdin = child.stdin.take();
    let Some(stdout) = child.stdout.take() else {
        terminate_child_process(&mut child);
        return PdftotextOutcome::UnavailableOrFailed;
    };

    let mut out_bytes = Vec::new();
    let mut timed_out = false;
    let failed = thread::scope(|scope| {
        let writer = scope.spawn(move || {
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(bytes);
            }
        });
        let reader = scope.spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout
                .take(MAX_PDF_TEXT_BYTES.saturating_add(1) as u64)
                .read_to_end(&mut buf);
            buf
        });

        let deadline = Instant::now() + PDFTOTEXT_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let _ = writer.join();
                    out_bytes = reader.join().unwrap_or_default();
                    let hit_cap = out_bytes.len() > MAX_PDF_TEXT_BYTES;
                    return !status.success() && !hit_cap;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        terminate_child_process(&mut child);
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    terminate_child_process(&mut child);
                    break;
                }
            }
        }
        let _ = writer.join();
        let _ = reader.join();
        true
    });

    if timed_out {
        return PdftotextOutcome::TimedOut;
    }
    if failed || out_bytes.is_empty() {
        return PdftotextOutcome::UnavailableOrFailed;
    }
    if out_bytes.len() > MAX_PDF_TEXT_BYTES {
        let mut cut = MAX_PDF_TEXT_BYTES;
        let floor = cut.saturating_sub(3);
        while cut > floor && (out_bytes[cut] & 0b1100_0000) == 0b1000_0000 {
            cut -= 1;
        }
        out_bytes.truncate(cut);
    }
    PdftotextOutcome::Extracted(String::from_utf8_lossy(&out_bytes).into_owned())
}

/// Lightweight pure-Rust fallback PDF text extractor: scans content streams
/// (both uncompressed and `/FlateDecode` zlib/deflate) and decodes text
/// strings inside `BT ... ET` blocks (`Tj`/`TJ`/`'`/`"`).
fn extract_pdf_pure_rust(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    let mut streams_seen = 0usize;
    let mut total_inflated = 0usize;
    let deadline = Instant::now() + PDF_FALLBACK_TIMEOUT;
    while pos < bytes.len()
        && out.len() < MAX_PDF_TEXT_BYTES
        && streams_seen < MAX_PDF_STREAMS
        && total_inflated < MAX_PDF_TOTAL_INFLATED_BYTES
        && Instant::now() < deadline
    {
        let Some(rel_start) = find_subslice(&bytes[pos..], b"stream") else {
            break;
        };
        let mut data_start = pos + rel_start + 6;
        if bytes.get(data_start) == Some(&b'\r') {
            data_start += 1;
        }
        if bytes.get(data_start) == Some(&b'\n') {
            data_start += 1;
        } else {
            pos = data_start;
            continue;
        }
        let Some(rel_end) = find_subslice(&bytes[data_start..], b"endstream") else {
            break;
        };
        let stream_slice = &bytes[data_start..data_start + rel_end];
        pos = data_start + rel_end + 9;
        streams_seen += 1;

        let remaining_budget = MAX_PDF_TOTAL_INFLATED_BYTES.saturating_sub(total_inflated);
        let decoded_buf;
        let (inflated_opt, inflated_bytes) = try_inflate_pdf_stream(stream_slice, remaining_budget);
        total_inflated = total_inflated.saturating_add(inflated_bytes);
        let content: &[u8] = if let Some(inflated) = inflated_opt {
            decoded_buf = inflated;
            &decoded_buf
        } else {
            stream_slice
        };

        if find_subslice(content, b"BT").is_some() {
            extract_text_operators(content, &mut out);
        }
    }
    if out.is_empty() && Instant::now() < deadline && find_subslice(bytes, b"BT").is_some() {
        extract_text_operators(bytes, &mut out);
    }
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn try_inflate_pdf_stream(raw: &[u8], remaining_budget: usize) -> (Option<Vec<u8>>, usize) {
    const MAX_STREAM_OUT: usize = 4 * 1024 * 1024;
    let cap = MAX_STREAM_OUT.min(remaining_budget) as u64;
    if cap == 0 {
        return (None, 0);
    }
    let mut out = Vec::new();
    let zlib_ok = ZlibDecoder::new(raw)
        .take(cap)
        .read_to_end(&mut out)
        .is_ok();
    let zlib_bytes = out.len();
    if zlib_ok && !out.is_empty() {
        return (Some(out), zlib_bytes);
    }
    // Avoid double-decompression work when ZlibDecoder already produced output
    // before failing on a corrupted/truncated stream.
    if zlib_bytes > 0 {
        return (None, zlib_bytes);
    }
    out.clear();
    let deflate_ok = DeflateDecoder::new(raw)
        .take(cap)
        .read_to_end(&mut out)
        .is_ok();
    let deflate_bytes = out.len();
    if deflate_ok && !out.is_empty() {
        return (Some(out), deflate_bytes);
    }
    (None, deflate_bytes)
}

fn extract_text_operators(content: &[u8], out: &mut String) {
    let mut i = 0usize;
    let mut in_text = false;
    while i < content.len() && out.len() < MAX_PDF_TEXT_BYTES {
        if !in_text {
            if content[i..].starts_with(b"BT")
                && (i == 0 || content[i - 1].is_ascii_whitespace())
                && content.get(i + 2).is_none_or(u8::is_ascii_whitespace)
            {
                in_text = true;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if content[i..].starts_with(b"ET")
            && (i == 0 || content[i - 1].is_ascii_whitespace())
            && content.get(i + 2).is_none_or(u8::is_ascii_whitespace)
        {
            in_text = false;
            if !out.ends_with('\n') {
                out.push('\n');
            }
            i += 2;
            continue;
        }
        if content[i] == b'(' {
            let remaining = MAX_PDF_TEXT_BYTES.saturating_sub(out.len());
            let (s, next_i) = parse_pdf_literal_string(content, i + 1, remaining);
            out.push_str(&s);
            i = next_i;
            continue;
        }
        if content[i..].starts_with(b"Td")
            || content[i..].starts_with(b"TD")
            || content[i..].starts_with(b"T*")
        {
            if !out.ends_with('\n') && !out.ends_with(' ') {
                out.push(' ');
            }
            i += 2;
            continue;
        }
        i += 1;
    }
}

fn parse_pdf_literal_string(bytes: &[u8], mut i: usize, max_bytes: usize) -> (String, usize) {
    let mut s = String::new();
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 && s.len() < max_bytes {
        let b = bytes[i];
        i += 1;
        if b == b'\\' && i < bytes.len() {
            let esc = bytes[i];
            i += 1;
            match esc {
                b'n' | b'r' => s.push('\n'),
                b't' => s.push(' '),
                b'(' | b')' | b'\\' => s.push(esc as char),
                b'0'..=b'7' => {
                    let mut val = (esc - b'0') as u32;
                    for _ in 0..2 {
                        if let Some(&d @ b'0'..=b'7') = bytes.get(i) {
                            val = val * 8 + (d - b'0') as u32;
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    if let Some(ch) = char::from_u32(val) {
                        if !ch.is_control() || ch == '\n' {
                            s.push(ch);
                        }
                    }
                }
                _ => {}
            }
        } else if b == b'(' {
            depth += 1;
            s.push('(');
        } else if b == b')' {
            depth -= 1;
            if depth > 0 {
                s.push(')');
            }
        } else if (0x20..0x7f).contains(&b) || b >= 0xa0 {
            s.push(b as char);
        }
    }
    (s, i)
}

fn normalize_pdf_text(raw: &str) -> String {
    let sanitized = neutralize_image_markers(&sanitize_terminal_text(raw));
    let mut lines: Vec<String> = Vec::new();
    let mut blank_run = 0usize;
    for line in sanitized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines.is_empty() {
                lines.push(String::new());
            }
        } else {
            blank_run = 0;
            lines.push(trimmed.to_string());
        }
    }
    lines.join("\n").trim().to_string()
}

fn resolve_previewable_image_url(raw_src: &str, base_url: &str) -> Option<String> {
    let candidate = raw_src.trim();
    if candidate.is_empty() || candidate.starts_with("data:") {
        return None;
    }
    let resolved = if let Ok(base) = url::Url::parse(base_url) {
        base.join(candidate).ok()?.to_string()
    } else {
        candidate.to_string()
    };
    let canonical = normalize_web_url(&resolved)?;
    let path_lower = url::Url::parse(&canonical)
        .ok()
        .map(|u| u.path().to_ascii_lowercase())
        .unwrap_or_default();
    if path_lower.ends_with(".svg") || path_lower.ends_with(".ico") {
        return None;
    }
    Some(canonical)
}

fn is_tiny_pixel_attr(val: Option<String>) -> bool {
    let Some(v) = val else {
        return false;
    };
    let digits = v.trim().trim_end_matches("px");
    digits.parse::<u32>().is_ok_and(|n| n < 24)
}

/// Extracts raster images AND inline hyperlinks from `dom_smoothie`'s cleaned
/// HTML, replacing each kept `<img>` with a sentinel marker.
fn extract_images_and_marked_text(
    content_html: &str,
    fallback_text: &str,
    lead_image: Option<&str>,
    base_url: &str,
) -> (String, Vec<ArticleImage>, Vec<ArticleLink>) {
    let doc = dom_smoothie::dom_query::Document::from(content_html);
    let mut links: Vec<ArticleLink> = Vec::new();
    let mut seen_links: std::collections::HashSet<String> = std::collections::HashSet::new();
    for a in doc.select("a[href]").iter() {
        if links.len() >= MAX_PICKER_LINKS {
            break;
        }
        let Some(href) = a.attr("href") else {
            continue;
        };
        let resolved = if let Ok(base) = url::Url::parse(base_url) {
            base.join(href.trim()).ok().map(|u| u.to_string())
        } else {
            Some(href.trim().to_string())
        };
        let Some(url) = resolved.and_then(|u| normalize_web_url(&u)) else {
            continue;
        };
        if !seen_links.insert(url.clone()) {
            continue;
        }
        let raw_label = sanitize_single_line_text(&a.text());
        let label = if raw_label.is_empty() {
            url::Url::parse(&url)
                .ok()
                .and_then(|u| {
                    u.host_str()
                        .map(|h| sanitize_single_line_text(h.strip_prefix("www.").unwrap_or(h)))
                })
                .filter(|h| !h.is_empty())
                .unwrap_or_else(|| url.clone())
        } else {
            raw_label.chars().take(72).collect()
        };
        links.push(ArticleLink { url, label });
    }

    let mut images: Vec<ArticleImage> = Vec::new();
    let mut seen_urls: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Reserve slot 0 if a distinct og:image / lead image exists and isn't
    // already referenced in the body.
    let mut lead_candidate: Option<String> =
        lead_image.and_then(|src| resolve_previewable_image_url(src, base_url));

    // Generate a fresh per-call placeholder prefix that does not appear
    // anywhere in the untrusted input, so page text cannot forge inline image
    // markers.
    let tmp_prefix = loop {
        let seq = IMG_MARKER_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = format!("__PINCER_TMP_{seq:x}_{nanos:x}_");
        if !content_html.contains(&candidate) && !fallback_text.contains(&candidate) {
            break candidate;
        }
    };

    let img_nodes = doc.select("img");
    let mut replaced_any = false;
    for node in img_nodes.iter() {
        if images.len() >= MAX_ARTICLE_IMAGES {
            break;
        }
        if is_tiny_pixel_attr(node.attr("width").map(|s| s.to_string()))
            || is_tiny_pixel_attr(node.attr("height").map(|s| s.to_string()))
        {
            continue;
        }
        let resolved = ["src", "data-src", "data-lazy-src", "data-original"]
            .into_iter()
            .filter_map(|attr| node.attr(attr))
            .find_map(|raw| resolve_previewable_image_url(&raw, base_url));
        let Some(resolved) = resolved else {
            continue;
        };
        if !seen_urls.insert(resolved.clone()) {
            continue;
        }
        if lead_candidate.as_deref() == Some(resolved.as_str()) {
            lead_candidate = None;
        }
        let alt = node
            .attr("alt")
            .map(|s| sanitize_single_line_text(&s))
            .unwrap_or_default();
        let idx = images.len();
        images.push(ArticleImage { url: resolved, alt });
        node.replace_with_html(format!("<p>\n{tmp_prefix}{idx}__\n</p>"));
        replaced_any = true;
    }

    let mut body = if replaced_any {
        sanitize_terminal_text(&doc.root().formatted_text())
            .trim()
            .to_string()
    } else {
        sanitize_terminal_text(fallback_text).trim().to_string()
    };
    // Neutralize any spoofed sentinel markers that came from untrusted page text,
    // then restore only the markers we legitimately inserted above.
    body = neutralize_image_markers(&body);
    if replaced_any {
        for idx in 0..images.len() {
            let tmp = format!("{tmp_prefix}{idx}__");
            let real = format!("{ARTICLE_IMAGE_MARKER_PREFIX}{idx}]]");
            body = body.replace(&tmp, &real);
        }
    }

    if let Some(hero_url) = lead_candidate {
        if images.len() < MAX_ARTICLE_IMAGES && seen_urls.insert(hero_url.clone()) {
            let hero_idx = images.len();
            images.push(ArticleImage {
                url: hero_url,
                alt: String::new(),
            });
            body = format!("{ARTICLE_IMAGE_MARKER_PREFIX}{hero_idx}]]\n\n{body}");
        }
    }

    if links.is_empty() {
        links = extract_web_urls(&body);
    }

    (body, images, links)
}

/// Downloads and decodes a single raster image for the article reader.
/// Enforces public HTTP(S), raster `image/*` content type, a 5 MB byte cap,
/// pre-decode dimension & allocation limits (defending against decompression
/// bombs), and downscales huge bitmaps before retaining them in memory.
pub fn fetch_article_image(url: &str) -> anyhow::Result<image::DynamicImage> {
    let canonical = validate_public_web_url(url)?;
    let client = untrusted_http_client()?;
    let resp = client
        .get(&canonical)
        .header(
            reqwest::header::ACCEPT,
            "image/webp,image/png,image/jpeg,image/gif,*/*;q=0.5",
        )
        .header(reqwest::header::ACCEPT_ENCODING, "gzip, deflate")
        .send()?
        .error_for_status()?;
    if let Some(ct) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        let mime = ct
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !mime.is_empty() && (!mime.starts_with("image/") || mime.contains("svg")) {
            anyhow::bail!("unsupported image type ({mime})");
        }
    }
    let bytes = read_response_bytes(resp, MAX_ARTICLE_IMAGE_BYTES, false, "image is too large")?;
    decode_bounded_image(&bytes)
}

/// Decodes raster image bytes with strict pre-decode dimension and memory
/// allocation limits, rejecting tiny icons and decompression bombs.
pub fn decode_bounded_image(bytes: &[u8]) -> anyhow::Result<image::DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_DECODE_ALLOC);

    // Apply strict dimension & allocation limits BEFORE reading headers so
    // PNG ancillary chunks (e.g. iCCP) cannot decompress up to the 512 MiB default.
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| anyhow::anyhow!("image format detection failed: {err}"))?;
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|err| match err {
        image::ImageError::Limits(_) => {
            anyhow::anyhow!("image dimensions too large or exceed memory limits: {err}")
        }
        other => anyhow::anyhow!("image header decode failed: {other}"),
    })?;
    let (w, h) = decoder.dimensions();
    if w < 16 || h < 16 {
        anyhow::bail!("ignoring tiny icon ({w}x{h})");
    }
    if w > MAX_IMAGE_DIMENSION
        || h > MAX_IMAGE_DIMENSION
        || u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4) > MAX_IMAGE_RGBA_BYTES
        || decoder.total_bytes() > MAX_IMAGE_DECODE_ALLOC
    {
        anyhow::bail!("image dimensions too large ({w}x{h})");
    }

    let decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|err| anyhow::anyhow!("image decode failed: {err}"))?;
    let resized =
        if decoded.width() > MAX_RETAINED_IMAGE_DIM || decoded.height() > MAX_RETAINED_IMAGE_DIM {
            decoded.thumbnail(MAX_RETAINED_IMAGE_DIM, MAX_RETAINED_IMAGE_DIM)
        } else {
            decoded
        };
    // Normalize 16-bit / float pixel buffers to 8-bit so high-bit-depth PNGs
    // cannot double retained RAM usage.
    let normalized = match resized {
        image::DynamicImage::ImageRgb16(_) | image::DynamicImage::ImageRgb32F(_) => {
            image::DynamicImage::ImageRgb8(resized.to_rgb8())
        }
        image::DynamicImage::ImageRgba16(_)
        | image::DynamicImage::ImageRgba32F(_)
        | image::DynamicImage::ImageLuma16(_)
        | image::DynamicImage::ImageLumaA16(_) => {
            image::DynamicImage::ImageRgba8(resized.to_rgba8())
        }
        other => other,
    };
    Ok(normalized)
}

fn strip_duplicate_leading_title(title: &str, text: String) -> String {
    let title_trimmed = title.trim();
    if title_trimmed.is_empty() {
        return text;
    }
    // Preserve a prepended hero image marker line while checking the first text
    // paragraph directly beneath it for a duplicated title.
    let (leading_marker, body) = match text.split_once('\n') {
        Some((first_line, after)) if parse_article_image_marker(first_line).is_some() => {
            (Some(first_line), after.trim_start_matches('\n'))
        }
        _ => (None, text.as_str()),
    };
    let stripped =
        body.strip_prefix(title_trimmed)
            .filter(|rest| {
                rest.is_empty()
                    || rest.chars().next().is_some_and(|ch| {
                        ch.is_whitespace() || matches!(ch, '\n' | ':' | '-' | '—')
                    })
            })
            .map(str::trim_start)
            .or_else(|| {
                body.lines().next().and_then(|first| {
                    first
                        .trim()
                        .eq_ignore_ascii_case(title_trimmed)
                        .then(|| body[first.len()..].trim_start())
                })
            });
    match (leading_marker, stripped) {
        (Some(marker), Some(rest)) => format!("{marker}\n\n{rest}"),
        (None, Some(rest)) => rest.to_string(),
        _ => text,
    }
}

fn count_non_marker_chars(text: &str) -> usize {
    text.lines()
        .filter(|l| parse_article_image_marker(l).is_none())
        .map(|l| l.chars().count())
        .sum()
}

/// Fallback HTML body extractor used when `dom_smoothie::Readability` fails
/// (e.g. minimalist blogs, `<pre>` posts, RFCs, or non-standard layouts).
fn extract_fallback_html_text(html: &str, url: &str) -> Option<ArticleText> {
    let doc = dom_smoothie::dom_query::Document::from(html);
    let title = sanitize_single_line_text(&doc.select("title").first().text());
    doc.select("script, style, noscript, template, svg, iframe, nav, footer, aside, form")
        .remove();
    let container_html = [
        "article",
        "main",
        "[role=\"main\"]",
        "#content",
        ".content",
        "body",
    ]
    .into_iter()
    .find_map(|sel| {
        // Use `.first()` so nested matching containers never trigger O(k*N)
        // overlapping subtree concatenation in `formatted_text()`.
        let found = doc.select(sel).first();
        if found.length() > 0 {
            let text = found.formatted_text();
            if text.trim().chars().count() >= MIN_ARTICLE_TEXT_CHARS {
                return Some((found.html().to_string(), text.to_string()));
            }
        }
        None
    })?;
    let (raw_text, images, links) =
        extract_images_and_marked_text(&container_html.0, &container_html.1, None, url);
    if looks_like_binary_text(&raw_text) {
        return None;
    }
    let text = strip_duplicate_leading_title(&title, raw_text);
    if count_non_marker_chars(&text) < MIN_ARTICLE_TEXT_CHARS {
        return None;
    }
    Some(ArticleText {
        title,
        text,
        images,
        links,
    })
}

/// Extracts the readable article body from an HTML page using the
/// dom_smoothie readability port, with a stripped-DOM fallback when
/// readability cannot identify an `<article>` container.
pub fn extract_article_text(html: &str, url: &str) -> anyhow::Result<ArticleText> {
    if html.trim_start().starts_with("%PDF-") {
        anyhow::bail!("PDF documents cannot be previewed via HTML extraction");
    }
    if looks_like_binary_text(html) {
        anyhow::bail!("binary content cannot be previewed in the terminal");
    }
    let config = dom_smoothie::Config {
        text_mode: dom_smoothie::TextMode::Formatted,
        max_elements_to_parse: MAX_READABILITY_ELEMENTS,
        ..Default::default()
    };
    if let Ok(mut readability) = dom_smoothie::Readability::new(html, Some(url), Some(config)) {
        match readability.parse() {
            Ok(article) => {
                let title = sanitize_single_line_text(&article.title);
                let (raw_text, images, links) = extract_images_and_marked_text(
                    &article.content,
                    &article.text_content,
                    article.image.as_deref(),
                    url,
                );
                if looks_like_binary_text(&raw_text) {
                    anyhow::bail!("binary content cannot be previewed in the terminal");
                }
                let text = strip_duplicate_leading_title(&title, raw_text);
                if count_non_marker_chars(&text) >= MIN_ARTICLE_TEXT_CHARS {
                    return Ok(ArticleText {
                        title,
                        text,
                        images,
                        links,
                    });
                }
            }
            Err(err)
                if err
                    .to_string()
                    .to_ascii_lowercase()
                    .contains("too many elements") =>
            {
                anyhow::bail!(
                    "article page is too complex to preview in the terminal (press o for browser)"
                );
            }
            Err(_) => {}
        }
    }
    if let Some(fallback) = extract_fallback_html_text(html, url) {
        return Ok(fallback);
    }
    anyhow::bail!(
        "no readable article content found (the site may require JavaScript or a login — press o for browser)"
    )
}

enum FetchedArticlePayload {
    Html(String),
    PlainText(String),
    Pdf(Vec<u8>),
}

fn detect_challenge_or_client_error(resp: &reqwest::blocking::Response) -> Option<anyhow::Error> {
    let status = resp.status();
    let headers = resp.headers();
    let has_cf_challenge = headers
        .get("cf-mitigated")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("challenge"));
    let has_aws_waf = headers
        .get("x-amzn-waf-action")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("challenge"));
    if has_cf_challenge || has_aws_waf {
        return Some(anyhow::anyhow!(
            "site requires a browser verification check (press o to open in browser)"
        ));
    }
    if status == reqwest::StatusCode::ACCEPTED && resp.content_length() == Some(0) {
        return Some(anyhow::anyhow!(
            "site requires a browser verification check (press o to open in browser)"
        ));
    }
    if status.is_client_error() {
        let code = status.as_u16();
        let msg = match code {
            401 | 403 => {
                format!("site blocked automated access (HTTP {code} — press o to open in browser)")
            }
            404 | 410 => format!("page not found (HTTP {code})"),
            429 => {
                format!("rate limited by site (HTTP {code} — retry later or press o for browser)")
            }
            _ => format!("HTTP {code} error (press o to open in browser)"),
        };
        return Some(anyhow::anyhow!(msg));
    }
    None
}

fn fetch_article_payload_with_retry(
    url: &str,
    pdf_hint: bool,
) -> anyhow::Result<FetchedArticlePayload> {
    let client = untrusted_http_client()?;
    let cfg = runtime_config();
    let max_attempts = cfg.retry_attempts.max(1);
    let mut last_error: Option<anyhow::Error> = None;

    for attempt in 1..=max_attempts {
        let req = client
            .get(url)
            .header(
                reqwest::header::ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.5",
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .header(reqwest::header::ACCEPT_ENCODING, "gzip, deflate");
        match req.send() {
            Ok(resp) => {
                if let Some(err) = detect_challenge_or_client_error(&resp) {
                    return Err(err);
                }
                match resp.error_for_status() {
                    Ok(ok) => {
                        let content_type = ok
                            .headers()
                            .get(reqwest::header::CONTENT_TYPE)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let kind = validate_article_content_type(content_type.as_deref())?;
                        let is_pdf_expected = kind == ArticleContentKind::Pdf || pdf_hint;
                        let max_bytes = if is_pdf_expected {
                            MAX_ARTICLE_PDF_BYTES
                        } else {
                            MAX_ARTICLE_HTML_BYTES
                        };
                        let too_large = if is_pdf_expected {
                            "PDF is too large to preview in the terminal (press o for browser)"
                        } else {
                            "article page is too large to fetch"
                        };

                        match read_response_bytes(ok, max_bytes, true, too_large) {
                            Ok(bytes) => {
                                let allow_pdf = kind == ArticleContentKind::Pdf
                                    || pdf_hint
                                    || content_type.is_none();
                                if allow_pdf && is_pdf_magic(&bytes) {
                                    return Ok(FetchedArticlePayload::Pdf(bytes));
                                }
                                if bytes.len() > MAX_ARTICLE_HTML_BYTES {
                                    anyhow::bail!("article page is too large to fetch");
                                }
                                if kind == ArticleContentKind::Pdf {
                                    // Server claimed application/pdf, but bytes aren't a PDF.
                                    // Fall back to HTML if it looks like an HTML viewer/landing page.
                                    let trimmed = bytes
                                        .iter()
                                        .position(|b| !b.is_ascii_whitespace())
                                        .map(|i| &bytes[i..])
                                        .unwrap_or(&bytes);
                                    if trimmed.starts_with(b"<") {
                                        validate_raw_article_bytes(&bytes)?;
                                        return Ok(FetchedArticlePayload::Html(
                                            decode_article_bytes(&bytes),
                                        ));
                                    }
                                    anyhow::bail!("not a valid PDF document");
                                }
                                validate_raw_article_bytes(&bytes)?;
                                let body = decode_article_bytes(&bytes);
                                return Ok(match kind {
                                    ArticleContentKind::PlainText => {
                                        FetchedArticlePayload::PlainText(body)
                                    }
                                    _ => FetchedArticlePayload::Html(body),
                                });
                            }
                            Err(e) => {
                                let msg = e.to_string();
                                if msg.contains("too large") || msg.contains("decompress") {
                                    return Err(e);
                                }
                                last_error = Some(e);
                            }
                        }
                    }
                    Err(e) => last_error = Some(e.into()),
                }
            }
            Err(e) => {
                if is_non_retryable_request_error(&e) {
                    return Err(e.into());
                }
                last_error = Some(e.into());
            }
        }
        if attempt < max_attempts {
            let delay = cfg
                .retry_backoff_ms
                .saturating_mul(2u64.saturating_pow(attempt as u32 - 1))
                .min(5000);
            std::thread::sleep(Duration::from_millis(delay));
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("request failed without error details")))
}

pub fn comment_permalink_url(feed: Feed, story_short_id: &str, comment_short_id: &str) -> String {
    if !is_valid_short_id(comment_short_id) {
        return String::new();
    }
    match feed.source() {
        // Stories always carry a concrete feed; mixed feeds have no single
        // permalink origin.
        Some(Source::HackerNews) => {
            format!("https://news.ycombinator.com/item?id={comment_short_id}")
        }
        Some(Source::Lobsters) => {
            if !is_valid_short_id(story_short_id) {
                return String::new();
            }
            format!("https://lobste.rs/s/{story_short_id}#c_{comment_short_id}")
        }
        Some(Source::Rss) | None => String::new(),
    }
}

/// Stable story identity across feeds and sessions: the provider plus its
/// native id. The same Lobsters story can appear in Hottest and Newest, and a
/// Lobsters id may collide with an unrelated HN id, so the feed alone is not
/// an identity.
#[must_use]
pub fn story_key(feed: Feed, short_id: &str) -> String {
    let source = match feed.source() {
        Some(Source::Lobsters) => "lobsters",
        Some(Source::HackerNews) => "hn",
        Some(Source::Rss) => "rss",
        None => "all",
    };
    format!("{source}:{short_id}")
}

/// Validates and canonicalizes a web URL (`http` / `https` with a host),
/// rejecting control characters, raw whitespace (which WHATWG `Url::parse`
/// silently strips), and oversized strings before handing it to OS launchers,
/// HTTP clients, or OSC 52 clipboard output.
#[must_use]
pub fn normalize_web_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_WEB_URL_LEN {
        return None;
    }
    if raw.chars().any(|ch| {
        ch.is_control()
            || ch.is_whitespace()
            || ('\u{0080}'..='\u{009f}').contains(&ch)
            || is_unsafe_format_char(ch)
    }) {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    Some(parsed.into())
}

/// Whether a URL is safe to hand to the OS browser opener. Provider payloads
/// are untrusted; restricting to canonical HTTP(S) avoids opening local files
/// or custom URI handlers.
#[must_use]
pub fn is_web_url(url: &str) -> bool {
    normalize_web_url(url).is_some()
}

/// Returns true only for globally routable public IP addresses (rejecting
/// loopback, RFC1918 private, link-local/metadata, CGNAT, multicast,
/// unspecified, documentation, benchmarking, NAT64, 6to4, Teredo, ORCHID,
/// IPv4-compatible/translated, and reserved ranges).
#[must_use]
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ipv4(mapped);
            }
            let [seg0, seg1, seg2, ..] = v6.segments();
            // Strictly require IANA Global Unicast (2000::/3). This rejects
            // unspecified (::/128), loopback (::1/128), IPv4-compatible (::/96),
            // IPv4-translated (::ffff:0:0:0/96), NAT64 (64:ff9b::/96,
            // 64:ff9b:1::/48), Discard (100::/64), ULA (fc00::/7), link-local
            // (fe80::/10), site-local (fec0::/10), and multicast (ff00::/8).
            if (seg0 & 0xe000) != 0x2000 {
                return false;
            }
            let is_teredo = seg0 == 0x2001 && seg1 == 0x0000;
            let is_benchmarking = seg0 == 0x2001 && seg1 == 0x0002 && seg2 == 0x0000;
            let is_orchid =
                seg0 == 0x2001 && ((seg1 & 0xfff0) == 0x0010 || (seg1 & 0xfff0) == 0x0020);
            let is_documentation =
                (seg0 == 0x2001 && seg1 == 0x0db8) || (seg0 == 0x3fff && (seg1 & 0xf000) == 0x0000);
            let is_6to4 = seg0 == 0x2002;
            !(is_teredo || is_benchmarking || is_orchid || is_documentation || is_6to4)
        }
    }
}

fn is_public_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    let is_cgnat = a == 100 && (64..=127).contains(&b);
    let is_ietf_protocol = a == 192 && b == 0 && c == 0;
    let is_6to4_relay = a == 192 && b == 88 && c == 99;
    let is_benchmarking = a == 198 && (b == 18 || b == 19);
    let is_this_network = a == 0;
    let is_reserved = a >= 240;
    !(v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_multicast()
        || v4.is_unspecified()
        || is_cgnat
        || is_ietf_protocol
        || is_6to4_relay
        || is_benchmarking
        || is_this_network
        || is_reserved)
}

fn is_forbidden_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
        || lower == "ip6-localhost"
        || lower == "ip6-loopback"
}

/// Validates that a URL is a canonical HTTP(S) URL targeting a public host
/// (rejecting loopback, RFC1918 private, link-local, metadata, and `.local`
/// hosts to prevent SSRF).
pub fn validate_public_web_url(raw: &str) -> anyhow::Result<String> {
    let Some(canonical) = normalize_web_url(raw) else {
        anyhow::bail!("refusing non-HTTP(S) or malformed URL");
    };
    let parsed = url::Url::parse(&canonical)?;
    match parsed.host() {
        Some(url::Host::Ipv4(ip)) => {
            if !is_public_ip(IpAddr::V4(ip)) {
                anyhow::bail!("refusing request to non-public IP address");
            }
        }
        Some(url::Host::Ipv6(ip)) => {
            if !is_public_ip(IpAddr::V6(ip)) {
                anyhow::bail!("refusing request to non-public IP address");
            }
        }
        Some(url::Host::Domain(domain)) => {
            if is_forbidden_hostname(domain) {
                anyhow::bail!("refusing request to local/internal host");
            }
            if let Ok(ip) = domain.parse::<Ipv6Addr>() {
                if !is_public_ip(IpAddr::V6(ip)) {
                    anyhow::bail!("refusing request to non-public IP address");
                }
            }
        }
        None => anyhow::bail!("URL has no host"),
    }
    Ok(canonical)
}

struct PublicOnlyResolver;

struct OffloadDnsState {
    result: Option<Result<Vec<SocketAddr>, std::io::Error>>,
    waker: Option<Waker>,
}

struct DnsJob {
    host: String,
    state: Arc<Mutex<OffloadDnsState>>,
}

/// Fixed-size worker pool for offloaded blocking OS DNS lookups so slow
/// `getaddrinfo` calls neither stall `reqwest`'s Tokio runtime nor spawn
/// unbounded detached OS threads.
fn dns_worker_pool() -> &'static mpsc::SyncSender<DnsJob> {
    static POOL: OnceLock<mpsc::SyncSender<DnsJob>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<DnsJob>(DNS_POOL_QUEUE_CAPACITY);
        let shared_rx = Arc::new(Mutex::new(rx));
        for worker_idx in 0..DNS_POOL_WORKERS {
            let rx_clone = Arc::clone(&shared_rx);
            let _ = thread::Builder::new()
                .name(format!("pincer-dns-{worker_idx}"))
                .spawn(move || loop {
                    let job = {
                        let guard = rx_clone
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.recv()
                    };
                    let Ok(job) = job else {
                        break;
                    };
                    // Skip zombie lookups whose `OffloadDnsFuture` was already
                    // dropped on timeout so hung requests don't clog workers.
                    if Arc::strong_count(&job.state) <= 1 {
                        continue;
                    }
                    let res = (job.host.as_str(), 0).to_socket_addrs().and_then(|iter| {
                        let addrs: Vec<SocketAddr> =
                            iter.filter(|sa| is_public_ip(sa.ip())).collect();
                        if addrs.is_empty() {
                            Err(std::io::Error::new(
                                std::io::ErrorKind::PermissionDenied,
                                "refusing connection to non-public IP address",
                            ))
                        } else {
                            Ok(addrs)
                        }
                    });
                    let waker = {
                        let mut guard = job
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.result = Some(res);
                        guard.waker.take()
                    };
                    if let Some(w) = waker {
                        w.wake();
                    }
                });
        }
        tx
    })
}

/// Runs blocking OS DNS resolution on the bounded DNS worker pool so
/// `reqwest::blocking::Client`'s single-threaded Tokio runtime and timeout
/// timers are never stalled by slow `getaddrinfo` calls.
struct OffloadDnsFuture {
    state: Arc<Mutex<OffloadDnsState>>,
}

impl Future for OffloadDnsFuture {
    type Output = Result<reqwest::dns::Addrs, Box<dyn std::error::Error + Send + Sync>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(res) = guard.result.take() {
            return Poll::Ready(match res {
                Ok(addrs) => {
                    let iter: reqwest::dns::Addrs = Box::new(addrs.into_iter());
                    Ok(iter)
                }
                Err(err) => Err(Box::new(err) as Box<dyn std::error::Error + Send + Sync>),
            });
        }
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        if is_forbidden_hostname(&host) {
            return Box::pin(async {
                Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "refusing resolution of local/internal hostname",
                ))
                    as Box<dyn std::error::Error + Send + Sync>)
            });
        }
        let state = Arc::new(Mutex::new(OffloadDnsState {
            result: None,
            waker: None,
        }));
        let job = DnsJob {
            host,
            state: Arc::clone(&state),
        };
        if let Err(err) = dns_worker_pool().try_send(job) {
            let io_err = std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                format!("DNS resolver pool saturated: {err}"),
            );
            let mut guard = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.result = Some(Err(io_err));
        }
        Box::pin(OffloadDnsFuture { state })
    }
}

fn is_non_retryable_request_error(err: &reqwest::Error) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(source) = cur {
        let msg = source.to_string().to_ascii_lowercase();
        if msg.contains("refusing ")
            || msg.contains("too many redirects")
            || msg.contains("dns resolver pool saturated")
            || msg.contains("certificate")
            || msg.contains("invalid peer")
            || msg.contains("unknown issuer")
        {
            return true;
        }
        cur = source.source();
    }
    false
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

impl Feed {
    /// Provider for a concrete feed. `None` means the feed mixes providers.
    pub fn source(&self) -> Option<Source> {
        match self {
            Feed::All => None,
            Feed::Hottest | Feed::Newest => Some(Source::Lobsters),
            Feed::HnTop | Feed::HnNew | Feed::HnAsk | Feed::HnShow => Some(Source::HackerNews),
            Feed::Rss => Some(Source::Rss),
        }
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

pub fn fetch_stories(feed: Feed, page: u32) -> anyhow::Result<Vec<Story>> {
    match feed {
        Feed::All => fetch_all_stories(page),
        Feed::Hottest | Feed::Newest => fetch_lobsters_stories(feed, page),
        Feed::HnTop | Feed::HnNew | Feed::HnAsk | Feed::HnShow => fetch_hn_stories(feed, page),
        Feed::Rss => fetch_rss_stories(page),
    }
}

/// Fetches Lobsters Hottest and HN Top for one page and interleaves them by
/// rank, so the mixed feed alternates sources instead of letting one site's
/// score scale dominate. A single provider failing still yields the other.
fn fetch_all_stories(page: u32) -> anyhow::Result<Vec<Story>> {
    let (lobsters, hacker_news) = thread::scope(|scope| {
        let lobsters = scope.spawn(|| fetch_lobsters_stories(Feed::Hottest, page));
        let hacker_news = scope.spawn(|| fetch_hn_stories(Feed::HnTop, page));
        (lobsters.join(), hacker_news.join())
    });
    let lobsters = lobsters.map_err(|_| anyhow::anyhow!("Lobsters fetch worker panicked"))?;
    let hacker_news = hacker_news.map_err(|_| anyhow::anyhow!("HN fetch worker panicked"))?;
    merge_all_results(lobsters, hacker_news)
}

fn merge_all_results(
    lobsters: anyhow::Result<Vec<Story>>,
    hacker_news: anyhow::Result<Vec<Story>>,
) -> anyhow::Result<Vec<Story>> {
    match (lobsters, hacker_news) {
        (Ok(lobsters), Ok(hacker_news)) => Ok(interleave_stories(lobsters, hacker_news)),
        (Ok(lobsters), Err(_)) => Ok(lobsters),
        (Err(_), Ok(hacker_news)) => Ok(hacker_news),
        (Err(error), Err(_)) => Err(error),
    }
}

/// Alternates elements from two rank-ordered lists, favouring neither source.
fn interleave_stories(lobsters: Vec<Story>, hacker_news: Vec<Story>) -> Vec<Story> {
    let mut lobsters = lobsters.into_iter();
    let mut hacker_news = hacker_news.into_iter();
    let mut merged = Vec::with_capacity(lobsters.len() + hacker_news.len());
    loop {
        let mut pushed = false;
        if let Some(story) = lobsters.next() {
            merged.push(story);
            pushed = true;
        }
        if let Some(story) = hacker_news.next() {
            merged.push(story);
            pushed = true;
        }
        if !pushed {
            return merged;
        }
    }
}

/// Batch fetch multiple pages — for HN this fetches the ID list once instead of N times.
pub fn fetch_stories_batch(
    feed: Feed,
    start_page: u32,
    count: u32,
) -> Vec<anyhow::Result<Vec<Story>>> {
    if feed.is_mixed() {
        // Fetch both providers' batches, then interleave matching pages.
        let lobsters = fetch_stories_batch(Feed::Hottest, start_page, count);
        let hacker_news = fetch_stories_batch(Feed::HnTop, start_page, count);
        return lobsters
            .into_iter()
            .zip(hacker_news)
            .map(|(lobsters, hacker_news)| merge_all_results(lobsters, hacker_news))
            .collect();
    }
    let end_page = start_page.saturating_add(count);
    match feed.source() {
        Some(Source::Lobsters) => {
            // Lobsters pages are independent — fetch in parallel with scoped threads
            let mut results = Vec::with_capacity(count as usize);
            thread::scope(|scope| {
                let handles: Vec<_> = (start_page..end_page)
                    .map(|p| scope.spawn(move || fetch_lobsters_stories(feed, p)))
                    .collect();
                for handle in handles {
                    results.push(
                        handle
                            .join()
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("thread panicked"))),
                    );
                }
            });
            results
        }
        Some(Source::HackerNews) => {
            // HN returns all IDs in one call — fetch once
            let ids_url = format!(
                "https://hacker-news.firebaseio.com/v0/{}.json",
                feed.endpoint()
            );
            let ids = match get_json_with_retry::<Vec<u64>>(&ids_url) {
                Ok(ids) => ids,
                Err(e) => {
                    return (start_page..end_page)
                        .map(|_| Err(anyhow::anyhow!(e.to_string())))
                        .collect();
                }
            };
            // Fetch each page's items in parallel scoped threads
            let mut results = Vec::with_capacity(count as usize);
            thread::scope(|scope| {
                let handles: Vec<_> = (start_page..end_page)
                    .map(|p| {
                        let ids = &ids;
                        scope.spawn(move || {
                            let page_index = p.saturating_sub(1) as usize;
                            let start = page_index.saturating_mul(HN_PAGE_SIZE);
                            if start >= ids.len() {
                                return Ok(Vec::new());
                            }
                            let end = (start + HN_PAGE_SIZE).min(ids.len());
                            let id_slice = &ids[start..end];
                            let mut stories = Vec::with_capacity(id_slice.len());
                            let mut first_error: Option<anyhow::Error> = None;
                            for result in fetch_hn_items_parallel(id_slice) {
                                match result {
                                    Ok(Some(item))
                                        if item.item_type.as_deref() == Some("story") =>
                                    {
                                        let short_id = item.id.to_string();
                                        let comments_url = format!(
                                            "https://news.ycombinator.com/item?id={short_id}"
                                        );
                                        let url = item
                                            .url
                                            .clone()
                                            .unwrap_or_else(|| comments_url.clone());
                                        let mut story = Story {
                                            short_id,
                                            title: item
                                                .title
                                                .unwrap_or_else(|| String::from("[no title]")),
                                            url,
                                            score: item.score.unwrap_or(0),
                                            comment_count: item.descendants.unwrap_or(0),
                                            tags: vec![String::from("hn")],
                                            submitter_user: item
                                                .by
                                                .unwrap_or_else(|| String::from("unknown")),
                                            comments_url,
                                            // Ask/Show/Launch HN posts carry their
                                            // body as item text.
                                            description_plain: item
                                                .text
                                                .as_deref()
                                                .map(html_to_plain_text)
                                                .unwrap_or_default(),
                                            feed,
                                        };
                                        sanitize_story(&mut story);
                                        stories.push(story);
                                    }
                                    Ok(_) => {}
                                    Err(e) => {
                                        if first_error.is_none() {
                                            first_error = Some(e);
                                        }
                                    }
                                }
                            }
                            if stories.is_empty() {
                                if let Some(err) = first_error {
                                    return Err(err);
                                }
                            }
                            Ok(stories)
                        })
                    })
                    .collect();
                for handle in handles {
                    results.push(
                        handle
                            .join()
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("thread panicked"))),
                    );
                }
            });
            results
        }
        Some(Source::Rss) => (start_page..end_page).map(fetch_rss_stories).collect(),
        None => Vec::new(),
    }
}

/// Fetches a lightweight preview of a story's comments for split-pane hover.
/// For Lobsters (single HTTP request) this returns the full thread; for HN it
/// fetches at most `max_comments` top-level comments so hovering never triggers
/// hundreds of Firebase item requests.
pub fn fetch_story_detail_preview(
    feed: Feed,
    short_id: &str,
    max_comments: usize,
) -> anyhow::Result<StoryDetail> {
    match feed.source() {
        Some(Source::Lobsters) => fetch_lobsters_story_detail(short_id),
        Some(Source::HackerNews) => fetch_hn_story_detail_preview(short_id, max_comments),
        Some(Source::Rss) => Ok(StoryDetail {
            title: String::new(),
            url: String::new(),
            comments: Vec::new(),
        }),
        None => anyhow::bail!("comments require a concrete story source, not a mixed feed"),
    }
}

pub fn fetch_story_detail(feed: Feed, short_id: &str) -> anyhow::Result<StoryDetail> {
    match feed.source() {
        Some(Source::Lobsters) => fetch_lobsters_story_detail(short_id),
        Some(Source::HackerNews) => fetch_hn_story_detail(short_id),
        Some(Source::Rss) => Ok(StoryDetail {
            title: String::new(),
            url: String::new(),
            comments: Vec::new(),
        }),
        None => anyhow::bail!("comments require a concrete story source, not a mixed feed"),
    }
}

pub fn fetch_story_detail_progressive<F>(
    feed: Feed,
    short_id: &str,
    first_chunk_size: usize,
    next_chunk_size: usize,
    mut on_partial: F,
) -> anyhow::Result<StoryDetail>
where
    F: FnMut(StoryDetail),
{
    match feed.source() {
        Some(Source::Lobsters) => fetch_lobsters_story_detail(short_id),
        Some(Source::HackerNews) => fetch_hn_story_detail_progressive(
            short_id,
            first_chunk_size,
            next_chunk_size,
            &mut on_partial,
        ),
        Some(Source::Rss) => Ok(StoryDetail {
            title: String::new(),
            url: String::new(),
            comments: Vec::new(),
        }),
        None => anyhow::bail!("comments require a concrete story source, not a mixed feed"),
    }
}

#[derive(Debug, Deserialize)]
struct AlgoliaResponse {
    #[serde(default)]
    hits: Vec<AlgoliaHit>,
}

#[derive(Debug, Deserialize)]
struct AlgoliaHit {
    #[serde(rename = "objectID")]
    object_id: String,
    title: Option<String>,
    url: Option<String>,
    points: Option<i32>,
    num_comments: Option<i32>,
    author: Option<String>,
    story_text: Option<String>,
}

/// Searches all of Hacker News via the public Algolia HN Search API.
pub fn search_hn_algolia(query: &str) -> anyhow::Result<Vec<Story>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let url = url::Url::parse_with_params(
        "https://hn.algolia.com/api/v1/search",
        &[("tags", "story"), ("hitsPerPage", "25"), ("query", trimmed)],
    )?;
    let resp = get_json_with_retry::<AlgoliaResponse>(url.as_str())?;
    let mut stories = Vec::with_capacity(resp.hits.len());
    for hit in resp.hits {
        let short_id = hit.object_id;
        if !is_valid_short_id(&short_id) {
            continue;
        }
        let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
        let story_url = hit
            .url
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| comments_url.clone());
        let description_plain = hit
            .story_text
            .map(|t| html_to_plain_text(&t))
            .unwrap_or_default();
        let mut story = Story {
            short_id,
            title: hit
                .title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| String::from("[no title]")),
            url: story_url,
            score: hit.points.unwrap_or(0),
            comment_count: hit.num_comments.unwrap_or(0),
            tags: vec![String::from("hn")],
            submitter_user: hit.author.unwrap_or_else(|| String::from("unknown")),
            comments_url,
            description_plain,
            feed: Feed::HnTop,
        };
        sanitize_story(&mut story);
        stories.push(story);
    }
    Ok(stories)
}

fn fetch_rss_stories(page: u32) -> anyhow::Result<Vec<Story>> {
    let sources = custom_rss_feeds();
    if sources.is_empty() || page > 1 {
        return Ok(Vec::new());
    }
    let mut per_feed: Vec<Vec<Story>> = Vec::new();
    let mut last_error: Option<anyhow::Error> = None;
    let valid_sources: Vec<(String, String)> = sources
        .iter()
        .take(MAX_CUSTOM_RSS_FEEDS)
        .filter_map(|src| {
            validate_public_web_url(&src.url)
                .ok()
                .map(|url| (src.name.clone(), url))
        })
        .collect();
    for chunk in valid_sources.chunks(MAX_RSS_CONCURRENCY) {
        thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(name, url)| {
                    scope.spawn(move || -> anyhow::Result<Vec<Story>> {
                        let client = untrusted_http_client()?;
                        let resp = client
                            .get(url)
                            .header(
                                reqwest::header::ACCEPT,
                                "application/rss+xml,application/atom+xml,application/xml,text/xml,*/*;q=0.5",
                            )
                            .header(reqwest::header::ACCEPT_ENCODING, "gzip, deflate")
                            .send()?
                            .error_for_status()?;
                        let bytes = read_response_bytes(
                            resp,
                            MAX_ARTICLE_HTML_BYTES,
                            true,
                            "RSS feed is too large to fetch",
                        )?;
                        let xml = decode_article_bytes(&bytes);
                        Ok(parse_rss_or_atom_xml(&xml, name, url))
                    })
                })
                .collect();
            for handle in handles {
                match handle.join() {
                    Ok(Ok(stories)) => {
                        if !stories.is_empty() {
                            per_feed.push(stories);
                        }
                    }
                    Ok(Err(err)) => last_error = Some(err),
                    Err(_) => last_error = Some(anyhow::anyhow!("RSS feed worker panicked")),
                }
            }
        });
    }
    if per_feed.is_empty() {
        if let Some(err) = last_error {
            return Err(err);
        }
    }
    let mut merged = Vec::new();
    let max_len = per_feed.iter().map(Vec::len).max().unwrap_or(0);
    for i in 0..max_len {
        for feed_list in &per_feed {
            if let Some(story) = feed_list.get(i) {
                merged.push(story.clone());
            }
        }
    }
    Ok(merged)
}

/// Normalizes RSS/Atom XML before feeding it into `dom_query`'s HTML5 parser:
/// 1. Unwraps `<![CDATA[...]]>` blocks (escaping HTML metacharacters) so
///    html5ever doesn't discard them as bogus comments.
/// 2. Renames non-empty `<link>...</link>` elements to `<pincer-link>...</pincer-link>`
///    because `<link>` is a void element in HTML5 and drops its text children.
fn normalize_rss_xml(xml: &str) -> String {
    let mut unwrapped = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<![CDATA[") {
        unwrapped.push_str(&rest[..start]);
        let after_open = &rest[start + 9..];
        let Some(end) = after_open.find("]]>") else {
            unwrapped.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let cdata = &after_open[..end];
        for ch in cdata.chars() {
            match ch {
                '&' => unwrapped.push_str("&amp;"),
                '<' => unwrapped.push_str("&lt;"),
                '>' => unwrapped.push_str("&gt;"),
                _ => unwrapped.push(ch),
            }
        }
        rest = &after_open[end + 3..];
    }
    unwrapped.push_str(rest);

    let mut out = String::with_capacity(unwrapped.len() + 64);
    let mut cursor = unwrapped.as_str();
    while !cursor.is_empty() {
        let Some(lt) = cursor.find('<') else {
            out.push_str(cursor);
            break;
        };
        out.push_str(&cursor[..lt]);
        let tag_start = &cursor[lt..];
        let tag_bytes = tag_start.as_bytes();
        let is_link_open = tag_bytes
            .get(1..5)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"link"))
            && matches!(tag_bytes.get(5), Some(b'>' | b' ' | b'\t' | b'\r' | b'\n'));
        if is_link_open {
            let Some(rel) = tag_start[5..].find(['<', '>']) else {
                // No closing '>' left in the document; append remainder in O(1)
                // to avoid O(N^2) rescanning on malformed input.
                out.push_str(tag_start);
                break;
            };
            let delim = 5 + rel;
            if tag_bytes[delim] == b'<' {
                // Unclosed `<link ...` followed by another `<`; jump straight
                // to the next `<` in O(1) so repeated `<link ` cannot go O(N^2).
                out.push_str(&tag_start[..delim]);
                cursor = &tag_start[delim..];
                continue;
            }
            let gt = delim;
            let open_tag = &tag_start[..=gt];
            let self_closing = open_tag.trim_end_matches('>').trim_end().ends_with('/');
            if !self_closing {
                let after_open = &tag_start[gt + 1..];
                if let Some(next_lt) = after_open.find('<') {
                    let body = &after_open[..next_lt];
                    let close_candidate = &after_open[next_lt..];
                    let is_link_close = close_candidate
                        .as_bytes()
                        .get(..7)
                        .is_some_and(|s| s.eq_ignore_ascii_case(b"</link>"));
                    if is_link_close && !body.trim().is_empty() {
                        out.push_str("<pincer-link>");
                        out.push_str(body);
                        out.push_str("</pincer-link>");
                        cursor = &close_candidate[7..];
                        continue;
                    }
                }
            }
        }
        out.push('<');
        cursor = &tag_start[1..];
    }
    out
}

/// Parses RSS 2.0 (`<item>`) or Atom (`<entry>`) XML feeds into `Story` items.
#[must_use]
pub fn parse_rss_or_atom_xml(xml: &str, feed_name: &str, base_url: &str) -> Vec<Story> {
    let normalized = normalize_rss_xml(xml);
    let doc = dom_smoothie::dom_query::Document::from(normalized.as_str());
    let mut stories = Vec::new();
    let clean_name = sanitize_single_line_text(feed_name);
    let tag = if clean_name.is_empty() {
        "rss".to_string()
    } else {
        clean_name
    };

    for item in doc.select("item").iter().take(30) {
        let title = sanitize_single_line_text(&item.select("title").first().text());
        if title.is_empty() {
            continue;
        }
        let link = extract_rss_link(&item, base_url);
        let guid = sanitize_single_line_text(&item.select("guid").first().text());
        let desc_raw = item.select("description").first().text();
        let desc = html_to_plain_text(truncate_utf8_prefix(&desc_raw, MAX_RSS_DESC_BYTES));
        let author = sanitize_single_line_text(&item.select("author").first().text());
        let stable_key = if !guid.is_empty() {
            guid.as_str()
        } else if !link.is_empty() {
            link.as_str()
        } else {
            title.as_str()
        };
        let short_id = rss_story_id(&tag, stable_key);
        stories.push(Story {
            short_id,
            title,
            url: link,
            score: 0,
            comment_count: 0,
            tags: vec![tag.clone()],
            submitter_user: if author.is_empty() {
                tag.clone()
            } else {
                author
            },
            comments_url: String::new(),
            description_plain: desc,
            feed: Feed::Rss,
        });
    }

    if !stories.is_empty() {
        return stories;
    }

    for entry in doc.select("entry").iter().take(30) {
        let title = sanitize_single_line_text(&entry.select("title").first().text());
        if title.is_empty() {
            continue;
        }
        let link = entry
            .select("link[href]")
            .iter()
            .find_map(|n| {
                let rel = n.attr("rel").map(|s| s.to_string()).unwrap_or_default();
                if rel.is_empty() || rel == "alternate" {
                    n.attr("href").map(|s| s.to_string())
                } else {
                    None
                }
            })
            .or_else(|| {
                entry
                    .select("link")
                    .first()
                    .attr("href")
                    .map(|s| s.to_string())
            })
            .and_then(|href| resolve_rss_url(&href, base_url))
            .or_else(|| {
                let text = entry.select("pincer-link").first().text();
                resolve_rss_url(&text, base_url)
            })
            .unwrap_or_default();
        let atom_id = sanitize_single_line_text(&entry.select("id").first().text());
        let summary_raw = {
            let s = entry.select("summary").first().text();
            if s.trim().is_empty() {
                entry.select("content").first().text()
            } else {
                s
            }
        };
        let desc = html_to_plain_text(truncate_utf8_prefix(&summary_raw, MAX_RSS_DESC_BYTES));
        let author = sanitize_single_line_text(&entry.select("author name").first().text());
        let stable_key = if !atom_id.is_empty() {
            atom_id.as_str()
        } else if !link.is_empty() {
            link.as_str()
        } else {
            title.as_str()
        };
        let short_id = rss_story_id(&tag, stable_key);
        stories.push(Story {
            short_id,
            title,
            url: link,
            score: 0,
            comment_count: 0,
            tags: vec![tag.clone()],
            submitter_user: if author.is_empty() {
                tag.clone()
            } else {
                author
            },
            comments_url: String::new(),
            description_plain: desc,
            feed: Feed::Rss,
        });
    }
    stories
}

fn truncate_utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn extract_rss_link(item: &dom_smoothie::dom_query::Selection<'_>, base_url: &str) -> String {
    let normalized_link = item.select("pincer-link").first().text();
    if let Some(resolved) = resolve_rss_url(&normalized_link, base_url) {
        return resolved;
    }
    let text_link = item.select("link").first().text();
    if let Some(resolved) = resolve_rss_url(&text_link, base_url) {
        return resolved;
    }
    if let Some(href) = item.select("link").first().attr("href") {
        if let Some(resolved) = resolve_rss_url(&href, base_url) {
            return resolved;
        }
    }
    let guid = item.select("guid").first().text();
    resolve_rss_url(&guid, base_url).unwrap_or_default()
}

fn resolve_rss_url(raw: &str, base_url: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let resolved = if let Ok(base) = url::Url::parse(base_url) {
        base.join(trimmed).ok()?.to_string()
    } else {
        trimmed.to_string()
    };
    normalize_web_url(&resolved)
}

fn rss_story_id(tag: &str, stable_key: &str) -> String {
    let mut hash: u64 = 14695981039346656037;
    for b in tag
        .bytes()
        .chain(std::iter::once(0u8))
        .chain(stable_key.bytes())
    {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(1099511628211);
    }
    format!("rss_{hash:016x}")
}

fn get_json_with_retry<T: DeserializeOwned>(url: &str) -> anyhow::Result<T> {
    let client = http_client()?;
    let cfg = runtime_config();
    let max_attempts = cfg.retry_attempts.max(1);
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 1..=max_attempts {
        match client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::ACCEPT_ENCODING, "gzip, deflate")
            .send()
        {
            Ok(resp) => {
                if resp.status().is_client_error() {
                    return Err(resp.error_for_status().unwrap_err().into());
                }
                match resp.error_for_status() {
                    Ok(ok) => {
                        let bytes = read_response_bytes(
                            ok,
                            MAX_ARTICLE_HTML_BYTES,
                            true,
                            "JSON response is too large",
                        )?;
                        return Ok(serde_json::from_slice::<T>(&bytes)?);
                    }
                    Err(e) => last_error = Some(e.into()),
                }
            }
            Err(e) => {
                if is_non_retryable_request_error(&e) {
                    return Err(e.into());
                }
                last_error = Some(e.into());
            }
        }
        if attempt < max_attempts {
            let delay = cfg
                .retry_backoff_ms
                .saturating_mul(2u64.saturating_pow(attempt as u32 - 1))
                .min(5000);
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("request failed without error details")))
}

fn build_http_client(no_proxy: bool) -> anyhow::Result<reqwest::blocking::Client> {
    let trusted_api_only = !no_proxy;
    let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        let target = attempt.url();
        if let Some(prev) = attempt.previous().last() {
            if prev.scheme() == "https" && target.scheme() == "http" {
                return attempt.error("refusing HTTPS-to-HTTP redirect downgrade");
            }
            if trusted_api_only && prev.host_str() != target.host_str() {
                return attempt.error("refusing cross-host redirect on API client");
            }
        }
        if let Err(err) = validate_public_web_url(target.as_str()) {
            return attempt.error(err);
        }
        attempt.follow()
    });

    let cfg = runtime_config();
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .referer(false)
        .redirect(redirect_policy)
        .dns_resolver(Arc::new(PublicOnlyResolver))
        .connect_timeout(Duration::from_millis(cfg.connect_timeout_ms))
        .timeout(Duration::from_millis(cfg.request_timeout_ms));
    if no_proxy {
        // Untrusted article/image/RSS fetches must bypass system proxy env vars
        // so HTTP_PROXY/HTTPS_PROXY cannot tunnel around `PublicOnlyResolver`.
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}

fn http_client() -> anyhow::Result<reqwest::blocking::Client> {
    let mut guard = HTTP_CLIENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let gen = CONFIG_GENERATION.load(Ordering::SeqCst);
    if let Some((cached_gen, ref client)) = *guard {
        if cached_gen == gen {
            return Ok(client.clone());
        }
    }
    let client = build_http_client(false)?;
    if CONFIG_GENERATION.load(Ordering::SeqCst) == gen {
        *guard = Some((gen, client.clone()));
    }
    Ok(client)
}

fn untrusted_http_client() -> anyhow::Result<reqwest::blocking::Client> {
    let mut guard = UNTRUSTED_HTTP_CLIENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let gen = CONFIG_GENERATION.load(Ordering::SeqCst);
    if let Some((cached_gen, ref client)) = *guard {
        if cached_gen == gen {
            return Ok(client.clone());
        }
    }
    let client = build_http_client(true)?;
    if CONFIG_GENERATION.load(Ordering::SeqCst) == gen {
        *guard = Some((gen, client.clone()));
    }
    Ok(client)
}

fn fetch_lobsters_stories(feed: Feed, page: u32) -> anyhow::Result<Vec<Story>> {
    let url = stories_feed_url(feed, page);
    let mut stories = get_json_with_retry::<Vec<Story>>(&url)?;
    // Lobsters payloads do not carry the feed; tag every story with the feed
    // it was requested from so bookmarks/mixed feeds keep a concrete source.
    stories.retain(|s| is_valid_short_id(&s.short_id));
    for story in &mut stories {
        story.feed = feed;
        sanitize_story(story);
    }
    Ok(stories)
}

fn fetch_lobsters_story_detail(short_id: &str) -> anyhow::Result<StoryDetail> {
    if !is_valid_short_id(short_id) {
        anyhow::bail!("invalid Lobsters story id");
    }
    let url = format!("https://lobste.rs/s/{short_id}.json");
    let mut detail = get_json_with_retry::<StoryDetail>(&url)?;
    sanitize_story_detail(&mut detail);
    Ok(detail)
}

fn stories_feed_url(feed: Feed, page: u32) -> String {
    match feed {
        Feed::All | Feed::Rss => String::new(),
        Feed::Hottest => {
            if page <= 1 {
                String::from("https://lobste.rs/hottest.json")
            } else {
                format!("https://lobste.rs/page/{}.json", page)
            }
        }
        Feed::Newest => {
            if page <= 1 {
                String::from("https://lobste.rs/newest.json")
            } else {
                format!("https://lobste.rs/newest/page/{}.json", page)
            }
        }
        Feed::HnTop | Feed::HnNew | Feed::HnAsk | Feed::HnShow => {
            format!(
                "https://hacker-news.firebaseio.com/v0/{}.json",
                feed.endpoint()
            )
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
struct HnItem {
    id: u64,
    #[serde(rename = "type")]
    item_type: Option<String>,
    by: Option<String>,
    text: Option<String>,
    kids: Option<Vec<u64>>,
    url: Option<String>,
    score: Option<i32>,
    title: Option<String>,
    descendants: Option<i32>,
    deleted: Option<bool>,
    dead: Option<bool>,
}

struct HnProgressiveEmitState {
    story_title: String,
    story_url: String,
    next_emit_count: usize,
    emit_step: usize,
}

fn fetch_hn_stories(feed: Feed, page: u32) -> anyhow::Result<Vec<Story>> {
    let ids_url = format!(
        "https://hacker-news.firebaseio.com/v0/{}.json",
        feed.endpoint()
    );
    let ids = get_json_with_retry::<Vec<u64>>(&ids_url)?;
    let page_index = page.saturating_sub(1) as usize;
    let start = page_index.saturating_mul(HN_PAGE_SIZE);
    if start >= ids.len() {
        return Ok(Vec::new());
    }
    let end = (start + HN_PAGE_SIZE).min(ids.len());
    let id_slice = &ids[start..end];

    let mut stories = Vec::with_capacity(id_slice.len());
    let mut first_error: Option<anyhow::Error> = None;
    for result in fetch_hn_items_parallel(id_slice) {
        match result {
            Ok(Some(item)) if item.item_type.as_deref() == Some("story") => {
                let short_id = item.id.to_string();
                let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
                let url = item.url.clone().unwrap_or_else(|| comments_url.clone());
                let mut story = Story {
                    short_id,
                    title: item.title.unwrap_or_else(|| String::from("[no title]")),
                    url,
                    score: item.score.unwrap_or(0),
                    comment_count: item.descendants.unwrap_or(0),
                    tags: vec![String::from("hn")],
                    submitter_user: item.by.unwrap_or_else(|| String::from("unknown")),
                    comments_url,
                    // Ask/Show/Launch HN posts carry their body as item text.
                    description_plain: item
                        .text
                        .as_deref()
                        .map(html_to_plain_text)
                        .unwrap_or_default(),
                    feed,
                };
                sanitize_story(&mut story);
                stories.push(story);
            }
            Ok(_) => {} // not a story or deleted
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
        }
    }
    if stories.is_empty() {
        if let Some(err) = first_error {
            return Err(err);
        }
    }
    Ok(stories)
}

fn fetch_hn_story_detail_preview(
    short_id: &str,
    max_comments: usize,
) -> anyhow::Result<StoryDetail> {
    let story_id = short_id.parse::<u64>()?;
    let Some(story_item) = fetch_hn_item(story_id)? else {
        return Err(anyhow::anyhow!("HN story not found: {short_id}"));
    };
    let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
    let title = story_item
        .title
        .unwrap_or_else(|| String::from("[no title]"));
    let url = story_item.url.unwrap_or(comments_url);
    let mut comments = Vec::new();
    if let Some(kids) = story_item.kids.as_deref() {
        let cap = max_comments.max(1);
        let slice = &kids[..kids.len().min(cap)];
        for item_result in fetch_hn_items_parallel(slice) {
            let Ok(Some(item)) = item_result else {
                continue;
            };
            if item.item_type.as_deref() != Some("comment") {
                continue;
            }
            let is_deleted = item.deleted.unwrap_or(false) || item.dead.unwrap_or(false);
            let plain = item
                .text
                .as_deref()
                .map(html_to_plain_text)
                .unwrap_or_else(|| String::from("[deleted]"));
            comments.push(Comment {
                short_id: item.id.to_string(),
                comment_plain: if plain.is_empty() {
                    String::from("[deleted]")
                } else {
                    plain
                },
                score: 0,
                depth: 0,
                commenting_user: item.by.unwrap_or_else(|| String::from("[deleted]")),
                is_deleted,
            });
            if comments.len() >= cap {
                break;
            }
        }
    }
    let mut detail = StoryDetail {
        title,
        url,
        comments,
    };
    sanitize_story_detail(&mut detail);
    Ok(detail)
}

fn fetch_hn_story_detail(short_id: &str) -> anyhow::Result<StoryDetail> {
    let story_id = short_id.parse::<u64>()?;
    let Some(story_item) = fetch_hn_item(story_id)? else {
        return Err(anyhow::anyhow!("HN story not found: {short_id}"));
    };

    let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
    let mut comments = Vec::new();
    let mut visited = HashSet::new();
    visited.insert(story_id);
    if let Some(kids) = story_item.kids {
        collect_hn_comments(&kids, 0, &mut comments, &mut visited)?;
    }

    let mut detail = StoryDetail {
        title: story_item
            .title
            .unwrap_or_else(|| String::from("[no title]")),
        url: story_item.url.unwrap_or(comments_url),
        comments,
    };
    sanitize_story_detail(&mut detail);
    Ok(detail)
}

fn fetch_hn_story_detail_progressive<F>(
    short_id: &str,
    first_chunk_size: usize,
    next_chunk_size: usize,
    on_partial: &mut F,
) -> anyhow::Result<StoryDetail>
where
    F: FnMut(StoryDetail),
{
    let story_id = short_id.parse::<u64>()?;
    let Some(story_item) = fetch_hn_item(story_id)? else {
        return Err(anyhow::anyhow!("HN story not found: {short_id}"));
    };

    let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
    let title = sanitize_single_line_text(story_item.title.as_deref().unwrap_or("[no title]"));
    let url = {
        let raw =
            sanitize_single_line_text(story_item.url.as_deref().unwrap_or(comments_url.as_str()));
        normalize_web_url(&raw).unwrap_or_else(|| comments_url.clone())
    };
    let mut comments = Vec::new();
    let mut visited = HashSet::new();
    visited.insert(story_id);
    let mut emit_state = HnProgressiveEmitState {
        story_title: title.clone(),
        story_url: url.clone(),
        next_emit_count: first_chunk_size.max(1),
        emit_step: next_chunk_size.max(1),
    };
    if let Some(kids) = story_item.kids.as_deref() {
        collect_hn_comments_progressive(
            kids,
            0,
            &mut comments,
            &mut visited,
            &mut emit_state,
            on_partial,
        )?;
    }

    Ok(StoryDetail {
        title,
        url,
        comments,
    })
}

fn collect_hn_comments(
    kids: &[u64],
    depth: usize,
    out: &mut Vec<Comment>,
    visited: &mut HashSet<u64>,
) -> anyhow::Result<()> {
    if depth >= MAX_HN_COMMENT_DEPTH
        || out.len() >= MAX_HN_COMMENTS
        || visited.len() >= MAX_HN_FETCHED_ITEMS
    {
        return Ok(());
    }
    let remaining_items = MAX_HN_FETCHED_ITEMS.saturating_sub(visited.len());
    let pending: Vec<u64> = kids
        .iter()
        .copied()
        .filter(|id| visited.insert(*id))
        .take(remaining_items)
        .collect();
    for chunk in pending.chunks(runtime_config().hn_comments_fetch_concurrency.max(1)) {
        if out.len() >= MAX_HN_COMMENTS {
            break;
        }
        let mut fetched = Vec::with_capacity(chunk.len());
        thread::scope(|scope| {
            let mut handles = Vec::with_capacity(chunk.len());
            for id in chunk {
                handles.push(scope.spawn(move || fetch_hn_item(*id)));
            }
            for handle in handles {
                fetched.push(
                    handle.join().unwrap_or_else(|_| {
                        Err(anyhow::anyhow!("HN comment worker thread panicked"))
                    }),
                );
            }
        });

        for item_result in fetched {
            if out.len() >= MAX_HN_COMMENTS {
                break;
            }
            let item = match item_result {
                Ok(Some(item)) => item,
                Ok(None) => continue,
                Err(_) => continue,
            };
            if item.item_type.as_deref() != Some("comment") {
                continue;
            }
            let is_deleted = item.deleted.unwrap_or(false) || item.dead.unwrap_or(false);
            let plain = item
                .text
                .as_deref()
                .map(html_to_plain_text)
                .unwrap_or_else(|| String::from("[deleted]"));
            out.push(Comment {
                short_id: item.id.to_string(),
                comment_plain: if plain.is_empty() {
                    String::from("[deleted]")
                } else {
                    plain
                },
                score: 0,
                depth,
                commenting_user: sanitize_single_line_text(
                    item.by.as_deref().unwrap_or("[deleted]"),
                ),
                is_deleted,
            });

            if let Some(child_kids) = item.kids {
                collect_hn_comments(&child_kids, depth + 1, out, visited)?;
            }
        }
    }
    Ok(())
}

fn collect_hn_comments_progressive<F>(
    kids: &[u64],
    depth: usize,
    out: &mut Vec<Comment>,
    visited: &mut HashSet<u64>,
    emit_state: &mut HnProgressiveEmitState,
    on_partial: &mut F,
) -> anyhow::Result<()>
where
    F: FnMut(StoryDetail),
{
    if depth >= MAX_HN_COMMENT_DEPTH
        || out.len() >= MAX_HN_COMMENTS
        || visited.len() >= MAX_HN_FETCHED_ITEMS
    {
        return Ok(());
    }
    let remaining_items = MAX_HN_FETCHED_ITEMS.saturating_sub(visited.len());
    let pending: Vec<u64> = kids
        .iter()
        .copied()
        .filter(|id| visited.insert(*id))
        .take(remaining_items)
        .collect();
    for chunk in pending.chunks(runtime_config().hn_comments_fetch_concurrency.max(1)) {
        if out.len() >= MAX_HN_COMMENTS {
            break;
        }
        let mut fetched = Vec::with_capacity(chunk.len());
        thread::scope(|scope| {
            let mut handles = Vec::with_capacity(chunk.len());
            for id in chunk {
                handles.push(scope.spawn(move || fetch_hn_item(*id)));
            }
            for handle in handles {
                fetched.push(
                    handle.join().unwrap_or_else(|_| {
                        Err(anyhow::anyhow!("HN comment worker thread panicked"))
                    }),
                );
            }
        });

        for item_result in fetched {
            if out.len() >= MAX_HN_COMMENTS {
                break;
            }
            let item = match item_result {
                Ok(Some(item)) => item,
                Ok(None) => continue,
                Err(_) => continue,
            };
            if item.item_type.as_deref() != Some("comment") {
                continue;
            }
            let is_deleted = item.deleted.unwrap_or(false) || item.dead.unwrap_or(false);
            let plain = item
                .text
                .as_deref()
                .map(html_to_plain_text)
                .unwrap_or_else(|| String::from("[deleted]"));
            out.push(Comment {
                short_id: item.id.to_string(),
                comment_plain: if plain.is_empty() {
                    String::from("[deleted]")
                } else {
                    plain
                },
                score: 0,
                depth,
                commenting_user: sanitize_single_line_text(
                    item.by.as_deref().unwrap_or("[deleted]"),
                ),
                is_deleted,
            });

            if out.len() >= emit_state.next_emit_count {
                on_partial(StoryDetail {
                    title: emit_state.story_title.clone(),
                    url: emit_state.story_url.clone(),
                    comments: out.clone(),
                });
                emit_state.next_emit_count = emit_state
                    .next_emit_count
                    .saturating_add(emit_state.emit_step);
            }

            if let Some(child_kids) = item.kids {
                collect_hn_comments_progressive(
                    &child_kids,
                    depth + 1,
                    out,
                    visited,
                    emit_state,
                    on_partial,
                )?;
            }
        }
    }

    Ok(())
}

fn fetch_hn_item(id: u64) -> anyhow::Result<Option<HnItem>> {
    let url = format!("https://hacker-news.firebaseio.com/v0/item/{id}.json");
    match get_json_with_retry::<Option<HnItem>>(&url) {
        Ok(item) => Ok(item),
        Err(err) => {
            let is_not_found = err
                .downcast_ref::<reqwest::Error>()
                .and_then(reqwest::Error::status)
                == Some(reqwest::StatusCode::NOT_FOUND);
            if is_not_found {
                Ok(None)
            } else {
                Err(err)
            }
        }
    }
}

/// Fetch multiple HN item IDs in parallel — up to 8 concurrent scoped threads.
fn fetch_hn_items_parallel(ids: &[u64]) -> Vec<anyhow::Result<Option<HnItem>>> {
    const MAX_CONCURRENT: usize = 8;
    let mut results = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(MAX_CONCURRENT) {
        thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|id| scope.spawn(move || fetch_hn_item(*id)))
                .collect();
            for handle in handles {
                results.push(
                    handle.join().unwrap_or_else(|_| {
                        Err(anyhow::anyhow!("thread panicked fetching HN item"))
                    }),
                );
            }
        });
    }
    results
}

fn decode_html_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        "ndash" => Some('–'),
        "mdash" => Some('—'),
        "hellip" => Some('…'),
        "lsquo" => Some('‘'),
        "rsquo" => Some('’'),
        "ldquo" => Some('“'),
        "rdquo" => Some('”'),
        "copy" => Some('©'),
        "reg" => Some('®'),
        "trade" => Some('™'),
        "bull" => Some('•'),
        "middot" => Some('·'),
        "times" => Some('×'),
        "rarr" => Some('→'),
        "larr" => Some('←'),
        s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
            .ok()
            .and_then(char::from_u32),
        s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
        _ => None,
    }
}

fn html_to_plain_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    let mut in_pre = false;
    let mut prev_was_space = true;
    let mut tag_buf = String::new();
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let tag_token = tag_buf
                    .split_ascii_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches('/')
                    .to_ascii_lowercase();
                match tag_token.as_str() {
                    "p" | "/p" | "blockquote" | "/blockquote" => {
                        if !out.is_empty() && !out.ends_with("\n\n") {
                            if !out.ends_with('\n') {
                                out.push('\n');
                            }
                            out.push('\n');
                        }
                        prev_was_space = true;
                    }
                    "br" | "div" | "/div" => {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        prev_was_space = true;
                    }
                    "li" => {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str("• ");
                        prev_was_space = true;
                    }
                    "pre" => {
                        in_pre = true;
                        if !out.is_empty() && !out.ends_with("\n\n") {
                            if !out.ends_with('\n') {
                                out.push('\n');
                            }
                            out.push('\n');
                        }
                        prev_was_space = true;
                    }
                    "/pre" => {
                        in_pre = false;
                        if !out.is_empty() && !out.ends_with("\n\n") {
                            if !out.ends_with('\n') {
                                out.push('\n');
                            }
                            out.push('\n');
                        }
                        prev_was_space = true;
                    }
                    _ => {}
                }
            }
            '&' if !in_tag => {
                let mut lookahead = chars.clone();
                let mut entity = String::new();
                let mut terminated = false;
                for next in lookahead.by_ref() {
                    if next == ';' {
                        terminated = true;
                        break;
                    }
                    if next.is_whitespace() || matches!(next, '<' | '&') || entity.len() >= 12 {
                        break;
                    }
                    entity.push(next);
                }
                if terminated {
                    if let Some(decoded) = decode_html_entity(&entity) {
                        chars = lookahead;
                        if decoded == ' ' && !in_pre {
                            if !prev_was_space {
                                out.push(' ');
                                prev_was_space = true;
                            }
                        } else {
                            out.push(decoded);
                            prev_was_space = decoded == '\n';
                        }
                        continue;
                    }
                }
                // Bare '&' or unknown entity: preserve literally without swallowing text.
                out.push('&');
                prev_was_space = false;
            }
            _ if !in_tag => {
                if in_pre {
                    out.push(ch);
                    prev_was_space = ch == '\n';
                } else if ch.is_whitespace() {
                    if !prev_was_space {
                        out.push(' ');
                        prev_was_space = true;
                    }
                } else {
                    out.push(ch);
                    prev_was_space = false;
                }
            }
            _ if in_tag && tag_buf.len() < 16 => {
                tag_buf.push(ch);
            }
            _ => {}
        }
    }
    // Trim leading/trailing whitespace and strip any terminal control / Bidi spoofing characters.
    sanitize_terminal_text(&out).trim().to_string()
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
}
