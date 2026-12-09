use flate2::read::{DeflateDecoder, ZlibDecoder};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

const USER_AGENT: &str =
    "pincer-cli (terminal news client; https://github.com/Dmytro-Kopylov-personal/pincer-cli)";
const HN_PAGE_SIZE: usize = 25;
/// Upper bound for article HTML downloads; anything larger is refused.
const MAX_ARTICLE_HTML_BYTES: usize = 5 * 1024 * 1024;
/// Upper bound for PDF downloads for in-terminal text extraction.
const MAX_ARTICLE_PDF_BYTES: usize = 15 * 1024 * 1024;
/// Upper bound for a single article image download.
const MAX_ARTICLE_IMAGE_BYTES: usize = 5 * 1024 * 1024;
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
static HTTP_CLIENT: Mutex<Option<reqwest::blocking::Client>> = Mutex::new(None);
static CUSTOM_RSS_FEEDS: Mutex<Vec<RssFeedSource>> = Mutex::new(Vec::new());

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RssFeedSource {
    pub name: String,
    pub url: String,
}

pub fn set_custom_rss_feeds(feeds: Vec<RssFeedSource>) {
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
    if let Ok(mut current) = API_RUNTIME_CONFIG.lock() {
        *current = config;
    }
    // Invalidate cached client so it's rebuilt with new timeouts
    if let Ok(mut client) = HTTP_CLIENT.lock() {
        *client = None;
    }
}

fn runtime_config() -> ApiRuntimeConfig {
    API_RUNTIME_CONFIG.lock().map(|c| *c).unwrap_or_default()
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Story {
    pub short_id: String,
    pub title: String,
    pub url: String,
    pub score: i32,
    pub comment_count: i32,
    pub tags: Vec<String>,
    pub submitter_user: String,
    pub comments_url: String,
    /// Plain-text story body. Lobsters includes this inline in story list
    /// payloads; Hacker News story bodies are fetched separately and this
    /// stays empty for link posts.
    #[serde(default)]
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
    pub short_id: String,
    pub comment_plain: String,
    pub score: i32,
    pub depth: usize,
    pub commenting_user: String,
    #[serde(default)]
    pub is_deleted: bool,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct StoryDetail {
    pub title: String,
    pub url: String,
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
        if is_web_url(raw) && seen.insert(raw.to_string()) {
            let label = url::Url::parse(raw)
                .ok()
                .and_then(|u| {
                    u.host_str()
                        .map(|h| h.strip_prefix("www.").unwrap_or(h).to_string())
                })
                .unwrap_or_else(|| raw.to_string());
            links.push(ArticleLink {
                url: raw.to_string(),
                label,
            });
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
/// Transport errors (timeouts, HTTP status, network hiccups) are retried per
/// the runtime config; unsupported binary types and extraction failures are not
/// retried since they fail deterministically.
pub fn fetch_article(url: &str) -> anyhow::Result<ArticleText> {
    if is_pdf_url(url) {
        return fetch_and_extract_pdf(url);
    }
    validate_article_url_extension(url)?;
    match fetch_article_payload_with_retry(url)? {
        FetchedArticlePayload::Html(html) => extract_article_text(&html, url),
        FetchedArticlePayload::PlainText(text) => extract_plain_article_text(&text),
        FetchedArticlePayload::Pdf(bytes) => extract_pdf_text(&bytes, url),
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
    if mime == "text/plain" {
        return Ok(ArticleContentKind::PlainText);
    }
    if matches!(
        mime.as_str(),
        "text/html" | "application/xhtml+xml" | "application/xml" | "text/xml"
    ) || mime.starts_with("text/")
    {
        return Ok(ArticleContentKind::Html);
    }
    anyhow::bail!("unsupported content type ({mime}) cannot be previewed in the terminal");
}

/// Rejects raw byte payloads that are PDFs or binary blobs (for misconfigured
/// servers that omit or lie about `Content-Type`).
fn validate_raw_article_bytes(bytes: &[u8]) -> anyhow::Result<()> {
    let trimmed = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &bytes[i..])
        .unwrap_or(bytes);
    if trimmed.starts_with(b"%PDF-") {
        anyhow::bail!("PDF documents cannot be previewed in the terminal");
    }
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

/// Strips ASCII/C1 terminal control characters (notably ESC `\x1b`) while
/// preserving newlines and tabs so untrusted pages cannot corrupt the TUI.
fn sanitize_terminal_text(text: &str) -> String {
    text.chars()
        .filter(|&ch| {
            ch == '\n'
                || ch == '\t'
                || (!ch.is_control() && !(('\u{0080}'..='\u{009f}').contains(&ch)))
        })
        .collect()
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
    let text = sanitize_terminal_text(raw).trim().to_string();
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

fn fetch_and_extract_pdf(url: &str) -> anyhow::Result<ArticleText> {
    let client = http_client()?;
    let resp = client.get(url).send()?.error_for_status()?;
    if let Some(len) = resp.content_length() {
        if len > MAX_ARTICLE_PDF_BYTES as u64 {
            anyhow::bail!("PDF is too large to preview in the terminal (press o for browser)");
        }
    }
    let mut bytes = Vec::new();
    resp.take((MAX_ARTICLE_PDF_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ARTICLE_PDF_BYTES {
        anyhow::bail!("PDF is too large to preview in the terminal (press o for browser)");
    }
    extract_pdf_text(&bytes, url)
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

    let raw_text = extract_pdf_via_pdftotext(bytes)
        .filter(|s| s.chars().count() >= MIN_ARTICLE_TEXT_CHARS)
        .unwrap_or_else(|| extract_pdf_pure_rust(bytes));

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
                .map(|seg| seg.to_string())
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

fn extract_pdf_via_pdftotext(bytes: &[u8]) -> Option<String> {
    let mut child = Command::new("pdftotext")
        .args(["-layout", "-nopgbrk", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(bytes);
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Lightweight pure-Rust fallback PDF text extractor: scans content streams
/// (both uncompressed and `/FlateDecode` zlib/deflate) and decodes text
/// strings inside `BT ... ET` blocks (`Tj`/`TJ`/`'`/`"`).
fn extract_pdf_pure_rust(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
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

        let decoded_buf;
        let content: &[u8] = if let Some(inflated) = try_inflate_pdf_stream(stream_slice) {
            decoded_buf = inflated;
            &decoded_buf
        } else {
            stream_slice
        };

        if find_subslice(content, b"BT").is_some() {
            extract_text_operators(content, &mut out);
        }
    }
    if out.is_empty() && find_subslice(bytes, b"BT").is_some() {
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

fn try_inflate_pdf_stream(raw: &[u8]) -> Option<Vec<u8>> {
    const MAX_STREAM_OUT: u64 = 4 * 1024 * 1024;
    let mut out = Vec::new();
    if ZlibDecoder::new(raw)
        .take(MAX_STREAM_OUT)
        .read_to_end(&mut out)
        .is_ok()
        && !out.is_empty()
    {
        return Some(out);
    }
    out.clear();
    if DeflateDecoder::new(raw)
        .take(MAX_STREAM_OUT)
        .read_to_end(&mut out)
        .is_ok()
        && !out.is_empty()
    {
        return Some(out);
    }
    None
}

fn extract_text_operators(content: &[u8], out: &mut String) {
    let mut i = 0usize;
    let mut in_text = false;
    while i < content.len() {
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
            let (s, next_i) = parse_pdf_literal_string(content, i + 1);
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

fn parse_pdf_literal_string(bytes: &[u8], mut i: usize) -> (String, usize) {
    let mut s = String::new();
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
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
    let sanitized = sanitize_terminal_text(raw);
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
    if !is_web_url(&resolved) {
        return None;
    }
    let path_lower = url::Url::parse(&resolved)
        .ok()
        .map(|u| u.path().to_ascii_lowercase())
        .unwrap_or_default();
    if path_lower.ends_with(".svg") || path_lower.ends_with(".ico") {
        return None;
    }
    Some(resolved)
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
        let Some(url) = resolved.filter(|u| is_web_url(u)) else {
            continue;
        };
        if !seen_links.insert(url.clone()) {
            continue;
        }
        let raw_label = sanitize_terminal_text(&a.text()).trim().to_string();
        let label = if raw_label.is_empty() {
            url::Url::parse(&url)
                .ok()
                .and_then(|u| {
                    u.host_str()
                        .map(|h| h.strip_prefix("www.").unwrap_or(h).to_string())
                })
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
        let raw_src = node
            .attr("src")
            .or_else(|| node.attr("data-src"))
            .or_else(|| node.attr("data-lazy-src"))
            .map(|s| s.to_string())
            .unwrap_or_default();
        let Some(resolved) = resolve_previewable_image_url(&raw_src, base_url) else {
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
            .map(|s| sanitize_terminal_text(&s).trim().to_string())
            .unwrap_or_default();
        let idx = images.len();
        images.push(ArticleImage { url: resolved, alt });
        node.replace_with_html(format!("<p>\n{ARTICLE_IMAGE_MARKER_PREFIX}{idx}]]\n</p>"));
        replaced_any = true;
    }

    let mut body = if replaced_any {
        sanitize_terminal_text(&doc.root().formatted_text())
            .trim()
            .to_string()
    } else {
        sanitize_terminal_text(fallback_text).trim().to_string()
    };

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
/// Enforces HTTP(S), raster `image/*` content type, a 5 MB byte cap, and
/// sane pixel dimensions so hostile/corrupt images cannot blow up memory.
pub fn fetch_article_image(url: &str) -> anyhow::Result<image::DynamicImage> {
    if !is_web_url(url) {
        anyhow::bail!("refusing non-HTTP(S) image URL");
    }
    let client = http_client()?;
    let resp = client.get(url).send()?.error_for_status()?;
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
    if let Some(len) = resp.content_length() {
        if len > MAX_ARTICLE_IMAGE_BYTES as u64 {
            anyhow::bail!("image is too large");
        }
    }
    let mut bytes = Vec::new();
    resp.take((MAX_ARTICLE_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ARTICLE_IMAGE_BYTES {
        anyhow::bail!("image is too large");
    }
    let decoded = image::load_from_memory(&bytes)
        .map_err(|err| anyhow::anyhow!("image decode failed: {err}"))?;
    let (w, h) = (decoded.width(), decoded.height());
    if w < 16 || h < 16 {
        anyhow::bail!("ignoring tiny icon ({w}x{h})");
    }
    if w > 8192 || h > 8192 {
        anyhow::bail!("image dimensions too large ({w}x{h})");
    }
    Ok(decoded)
}

/// Extracts the readable article body from an HTML page using the
/// dom_smoothie readability port. Kept free of I/O so it can be unit tested.
pub fn extract_article_text(html: &str, url: &str) -> anyhow::Result<ArticleText> {
    if html.trim_start().starts_with("%PDF-") {
        anyhow::bail!("PDF documents cannot be previewed in the terminal");
    }
    if looks_like_binary_text(html) {
        anyhow::bail!("binary content cannot be previewed in the terminal");
    }
    let config = dom_smoothie::Config {
        text_mode: dom_smoothie::TextMode::Formatted,
        ..Default::default()
    };
    let mut readability = dom_smoothie::Readability::new(html, Some(url), Some(config))
        .map_err(|err| anyhow::anyhow!("article extraction failed: {err}"))?;
    let article = readability
        .parse()
        .map_err(|err| anyhow::anyhow!("article extraction failed: {err}"))?;
    let title = sanitize_terminal_text(&article.title).trim().to_string();
    let (mut text, images, links) = extract_images_and_marked_text(
        &article.content,
        &article.text_content,
        article.image.as_deref(),
        url,
    );
    if looks_like_binary_text(&text) {
        anyhow::bail!("binary content cannot be previewed in the terminal");
    }
    // The extracted body usually opens with the <h1>; drop it since the
    // article view already shows the title in its header.
    let title_trimmed = title.as_str();
    if !title_trimmed.is_empty() {
        if let Some(rest) = text
            .strip_prefix(title_trimmed)
            .map(str::trim_start)
            .or_else(|| {
                text.lines().next().and_then(|first| {
                    first
                        .eq_ignore_ascii_case(title_trimmed)
                        .then(|| text[first.len()..].trim_start())
                })
            })
        {
            text = rest.to_string();
        }
    }
    let non_marker_chars: usize = text
        .lines()
        .filter(|l| parse_article_image_marker(l).is_none())
        .map(|l| l.chars().count())
        .sum();
    if non_marker_chars < MIN_ARTICLE_TEXT_CHARS {
        anyhow::bail!(
            "no readable article content found (the site may require JavaScript or a login)"
        );
    }
    Ok(ArticleText {
        title,
        text,
        images,
        links,
    })
}

enum FetchedArticlePayload {
    Html(String),
    PlainText(String),
    Pdf(Vec<u8>),
}

fn fetch_article_payload_with_retry(url: &str) -> anyhow::Result<FetchedArticlePayload> {
    let client = http_client()?;
    let cfg = runtime_config();
    let max_attempts = cfg.retry_attempts.max(1);
    let mut last_error: Option<anyhow::Error> = None;

    for attempt in 1..=max_attempts {
        match client.get(url).send() {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok) => {
                    let content_type = ok
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok());
                    let kind = validate_article_content_type(content_type)?;
                    let max_bytes = if kind == ArticleContentKind::Pdf {
                        MAX_ARTICLE_PDF_BYTES
                    } else {
                        MAX_ARTICLE_HTML_BYTES
                    };

                    if let Some(len) = ok.content_length() {
                        if len > max_bytes as u64 {
                            anyhow::bail!("article page is too large to fetch");
                        }
                    }

                    let mut bytes = Vec::new();
                    let mut limited = ok.take((max_bytes + 1) as u64);
                    match limited.read_to_end(&mut bytes) {
                        Ok(_) => {
                            if bytes.len() > max_bytes {
                                anyhow::bail!("article page is too large to fetch");
                            }
                            if kind == ArticleContentKind::Pdf || bytes.starts_with(b"%PDF-") {
                                return Ok(FetchedArticlePayload::Pdf(bytes));
                            }
                            validate_raw_article_bytes(&bytes)?;
                            let body = String::from_utf8_lossy(&bytes).into_owned();
                            return Ok(match kind {
                                ArticleContentKind::PlainText => {
                                    FetchedArticlePayload::PlainText(body)
                                }
                                _ => FetchedArticlePayload::Html(body),
                            });
                        }
                        Err(e) => last_error = Some(e.into()),
                    }
                }
                Err(e) => last_error = Some(e.into()),
            },
            Err(e) => last_error = Some(e.into()),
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
    match feed.source() {
        // Stories always carry a concrete feed; the mixed feed never reaches
        // permalink building because each merged story keeps its own source.
        Some(Source::HackerNews) | None => {
            format!("https://news.ycombinator.com/item?id={comment_short_id}")
        }
        Some(Source::Lobsters) => {
            format!("https://lobste.rs/s/{story_short_id}#c_{comment_short_id}")
        }
        Some(Source::Rss) => String::new(),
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

/// Whether a URL is safe to hand to the OS browser opener. Provider payloads
/// are untrusted; restricting to HTTP(S) avoids opening local files or custom
/// URI handlers.
#[must_use]
pub fn is_web_url(url: &str) -> bool {
    url::Url::parse(url)
        .map(|parsed| matches!(parsed.scheme(), "http" | "https"))
        .unwrap_or(false)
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
    match feed.source() {
        Some(Source::Lobsters) => {
            // Lobsters pages are independent — fetch in parallel with scoped threads
            let mut results = Vec::with_capacity(count as usize);
            thread::scope(|scope| {
                let handles: Vec<_> = (start_page..start_page + count)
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
                    return (start_page..start_page + count)
                        .map(|_| Err(anyhow::anyhow!(e.to_string())))
                        .collect();
                }
            };
            // Fetch each page's items in parallel scoped threads
            let mut results = Vec::with_capacity(count as usize);
            thread::scope(|scope| {
                let handles: Vec<_> = (start_page..start_page + count)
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
                                        stories.push(Story {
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
                                        });
                                    }
                                    Ok(_) => {}
                                    Err(e) => return Err(e),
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
        Some(Source::Rss) => (start_page..start_page + count)
            .map(fetch_rss_stories)
            .collect(),
        None => Vec::new(),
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
        let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
        let story_url = hit
            .url
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| comments_url.clone());
        let description_plain = hit
            .story_text
            .map(|t| html_to_plain_text(&t))
            .unwrap_or_default();
        stories.push(Story {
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
        });
    }
    Ok(stories)
}

fn fetch_rss_stories(page: u32) -> anyhow::Result<Vec<Story>> {
    let sources = custom_rss_feeds();
    if sources.is_empty() || page > 1 {
        return Ok(Vec::new());
    }
    let mut per_feed: Vec<Vec<Story>> = Vec::new();
    thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .filter(|src| is_web_url(&src.url))
            .map(|src| {
                scope.spawn(move || -> anyhow::Result<Vec<Story>> {
                    let client = http_client()?;
                    let resp = client.get(&src.url).send()?.error_for_status()?;
                    let mut bytes = Vec::new();
                    resp.take((MAX_ARTICLE_HTML_BYTES + 1) as u64)
                        .read_to_end(&mut bytes)?;
                    let xml = String::from_utf8_lossy(&bytes);
                    Ok(parse_rss_or_atom_xml(&xml, &src.name, &src.url))
                })
            })
            .collect();
        for handle in handles {
            if let Ok(Ok(stories)) = handle.join() {
                if !stories.is_empty() {
                    per_feed.push(stories);
                }
            }
        }
    });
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

/// Parses RSS 2.0 (`<item>`) or Atom (`<entry>`) XML feeds into `Story` items.
#[must_use]
pub fn parse_rss_or_atom_xml(xml: &str, feed_name: &str, base_url: &str) -> Vec<Story> {
    let doc = dom_smoothie::dom_query::Document::from(xml);
    let mut stories = Vec::new();
    let tag = if feed_name.trim().is_empty() {
        "rss".to_string()
    } else {
        feed_name.trim().to_string()
    };

    for (idx, item) in doc.select("item").iter().take(30).enumerate() {
        let title = sanitize_terminal_text(&item.select("title").text())
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let link = extract_rss_link(&item, base_url);
        let desc = html_to_plain_text(&item.select("description").text());
        let author = sanitize_terminal_text(&item.select("author").text())
            .trim()
            .to_string();
        let short_id = rss_story_id(&tag, &link, idx);
        stories.push(Story {
            short_id,
            title,
            url: link.clone(),
            score: 0,
            comment_count: 0,
            tags: vec![tag.clone()],
            submitter_user: if author.is_empty() {
                tag.clone()
            } else {
                author
            },
            comments_url: link,
            description_plain: desc,
            feed: Feed::Rss,
        });
    }

    if !stories.is_empty() {
        return stories;
    }

    for (idx, entry) in doc.select("entry").iter().take(30).enumerate() {
        let title = sanitize_terminal_text(&entry.select("title").text())
            .trim()
            .to_string();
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
            .or_else(|| entry.select("link").attr("href").map(|s| s.to_string()))
            .and_then(|href| resolve_rss_url(&href, base_url))
            .unwrap_or_default();
        let summary_raw = {
            let s = entry.select("summary").text();
            if s.trim().is_empty() {
                entry.select("content").text()
            } else {
                s
            }
        };
        let desc = html_to_plain_text(&summary_raw);
        let author = sanitize_terminal_text(&entry.select("author name").text())
            .trim()
            .to_string();
        let short_id = rss_story_id(&tag, &link, idx);
        stories.push(Story {
            short_id,
            title,
            url: link.clone(),
            score: 0,
            comment_count: 0,
            tags: vec![tag.clone()],
            submitter_user: if author.is_empty() {
                tag.clone()
            } else {
                author
            },
            comments_url: link,
            description_plain: desc,
            feed: Feed::Rss,
        });
    }
    stories
}

fn extract_rss_link(item: &dom_smoothie::dom_query::Selection<'_>, base_url: &str) -> String {
    let text_link = item.select("link").text();
    if let Some(resolved) = resolve_rss_url(&text_link, base_url) {
        return resolved;
    }
    if let Some(href) = item.select("link").attr("href") {
        if let Some(resolved) = resolve_rss_url(&href, base_url) {
            return resolved;
        }
    }
    let guid = item.select("guid").text();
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
    is_web_url(&resolved).then_some(resolved)
}

fn rss_story_id(tag: &str, link: &str, idx: usize) -> String {
    let mut hash: u64 = 14695981039346656037;
    for b in tag.bytes().chain(link.bytes()) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(1099511628211);
    }
    format!("{hash:016x}_{idx}")
}

fn get_json_with_retry<T: DeserializeOwned>(url: &str) -> anyhow::Result<T> {
    let client = http_client()?;
    let cfg = runtime_config();
    let max_attempts = cfg.retry_attempts.max(1);
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 1..=max_attempts {
        match client.get(url).send() {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok) => return Ok(ok.json::<T>()?),
                Err(e) => last_error = Some(e.into()),
            },
            Err(e) => last_error = Some(e.into()),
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

fn http_client() -> anyhow::Result<reqwest::blocking::Client> {
    {
        let guard = HTTP_CLIENT.lock().expect("HTTP_CLIENT lock poisoned");
        if let Some(ref client) = *guard {
            return Ok(client.clone());
        }
    }

    let client = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_millis(runtime_config().connect_timeout_ms))
        .timeout(Duration::from_millis(runtime_config().request_timeout_ms))
        .build()?;

    if let Ok(mut guard) = HTTP_CLIENT.lock() {
        *guard = Some(client.clone());
    }
    Ok(client)
}

fn fetch_lobsters_stories(feed: Feed, page: u32) -> anyhow::Result<Vec<Story>> {
    let url = stories_feed_url(feed, page);
    let mut stories = get_json_with_retry::<Vec<Story>>(&url)?;
    // Lobsters payloads do not carry the feed; tag every story with the feed
    // it was requested from so bookmarks/mixed feeds keep a concrete source.
    for story in &mut stories {
        story.feed = feed;
    }
    Ok(stories)
}

fn fetch_lobsters_story_detail(short_id: &str) -> anyhow::Result<StoryDetail> {
    let url = format!("https://lobste.rs/s/{short_id}.json");
    get_json_with_retry::<StoryDetail>(&url)
}

fn stories_feed_url(feed: Feed, page: u32) -> String {
    if page <= 1 {
        format!("https://lobste.rs/{}.json", feed.endpoint())
    } else {
        match feed {
            // The mixed feed has no single Lobsters endpoint; fetching it
            // never reaches this helper (see `fetch_stories`).
            Feed::All | Feed::Rss => String::new(),
            Feed::Hottest => format!("https://lobste.rs/page/{}.json", page),
            Feed::Newest => format!("https://lobste.rs/newest/page/{}.json", page),
            Feed::HnTop | Feed::HnNew | Feed::HnAsk | Feed::HnShow => {
                format!(
                    "https://hacker-news.firebaseio.com/v0/{}.json",
                    feed.endpoint()
                )
            }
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
    for result in fetch_hn_items_parallel(id_slice) {
        match result {
            Ok(Some(item)) if item.item_type.as_deref() == Some("story") => {
                let short_id = item.id.to_string();
                let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
                let url = item.url.clone().unwrap_or_else(|| comments_url.clone());
                stories.push(Story {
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
                });
            }
            Ok(_) => {} // not a story or deleted
            Err(e) => return Err(e),
        }
    }
    Ok(stories)
}

fn fetch_hn_story_detail(short_id: &str) -> anyhow::Result<StoryDetail> {
    let story_id = short_id.parse::<u64>()?;
    let Some(story_item) = fetch_hn_item(story_id)? else {
        return Err(anyhow::anyhow!("HN story not found: {short_id}"));
    };

    let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
    let mut comments = Vec::new();
    if let Some(kids) = story_item.kids {
        collect_hn_comments(&kids, 0, &mut comments)?;
    }

    Ok(StoryDetail {
        title: story_item
            .title
            .unwrap_or_else(|| String::from("[no title]")),
        url: story_item.url.unwrap_or(comments_url),
        comments,
    })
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
    let title = story_item
        .title
        .unwrap_or_else(|| String::from("[no title]"));
    let url = story_item.url.unwrap_or(comments_url);
    let mut comments = Vec::new();
    let mut emit_state = HnProgressiveEmitState {
        story_title: title.clone(),
        story_url: url.clone(),
        next_emit_count: first_chunk_size.max(1),
        emit_step: next_chunk_size.max(1),
    };
    if let Some(kids) = story_item.kids.as_deref() {
        collect_hn_comments_progressive(kids, 0, &mut comments, &mut emit_state, on_partial)?;
    }

    Ok(StoryDetail {
        title,
        url,
        comments,
    })
}

fn collect_hn_comments(kids: &[u64], depth: usize, out: &mut Vec<Comment>) -> anyhow::Result<()> {
    for chunk in kids.chunks(runtime_config().hn_comments_fetch_concurrency.max(1)) {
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
                commenting_user: item.by.unwrap_or_else(|| String::from("[deleted]")),
                is_deleted,
            });

            if let Some(child_kids) = item.kids {
                collect_hn_comments(&child_kids, depth + 1, out)?;
            }
        }
    }
    Ok(())
}

fn collect_hn_comments_progressive<F>(
    kids: &[u64],
    depth: usize,
    out: &mut Vec<Comment>,
    emit_state: &mut HnProgressiveEmitState,
    on_partial: &mut F,
) -> anyhow::Result<()>
where
    F: FnMut(StoryDetail),
{
    for chunk in kids.chunks(runtime_config().hn_comments_fetch_concurrency.max(1)) {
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
                commenting_user: item.by.unwrap_or_else(|| String::from("[deleted]")),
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
    match get_json_with_retry::<HnItem>(&url) {
        Ok(item) => Ok(Some(item)),
        Err(err) => {
            let msg = err.to_string().to_ascii_lowercase();
            if msg.contains("404") || msg.contains("not found") {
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

fn html_to_plain_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    let mut in_pre = false;
    let mut prev_was_space = true;
    let mut tag_buf = String::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let tag_lower = tag_buf.to_ascii_lowercase();
                if tag_lower == "p" || tag_lower == "/p" {
                    if !prev_was_space {
                        out.push('\n');
                        prev_was_space = true;
                    }
                    if !prev_was_space || out.ends_with('\n') {
                        out.push('\n');
                    }
                } else if tag_lower == "br" || tag_lower == "br/" {
                    out.push('\n');
                    prev_was_space = true;
                } else if tag_lower == "pre" {
                    in_pre = true;
                    if !prev_was_space {
                        out.push('\n');
                    }
                    out.push('\n');
                    prev_was_space = true;
                } else if tag_lower == "/pre" {
                    in_pre = false;
                    if !prev_was_space {
                        out.push('\n');
                    }
                    out.push('\n');
                    prev_was_space = true;
                }
            }
            '&' if !in_tag => {
                let mut entity = String::new();
                for next in chars.by_ref() {
                    entity.push(next);
                    if next == ';' || entity.len() > 10 {
                        break;
                    }
                }
                let resolved = match entity.as_str() {
                    "amp;" => "&",
                    "lt;" => "<",
                    "gt;" => ">",
                    "quot;" => "\"",
                    "#x27;" | "#39;" => "'",
                    _ => " ",
                };
                if resolved == " " {
                    if !prev_was_space {
                        out.push(' ');
                        prev_was_space = true;
                    }
                } else {
                    out.push_str(resolved);
                    prev_was_space = false;
                }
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
            _ if in_tag => {
                tag_buf.push(ch);
            }
            _ => {}
        }
    }
    // Trim trailing whitespace
    while out.ends_with(' ') || out.ends_with('\n') {
        out.pop();
    }
    out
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
        assert_eq!(items[0].feed, Feed::Rss);
        assert_eq!(items[0].tags, vec!["rust-blog"]);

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
        assert_eq!(links[1].url, "https://lobste.rs");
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
}
