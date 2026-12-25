use super::{
    extract_pdf_text, extract_web_urls, is_pdf_magic, is_pdf_url, neutralize_image_markers,
    normalize_web_url, parse_article_image_marker, read_response_bytes_typed,
    sanitize_single_line_text, sanitize_terminal_text, send_with_retry, untrusted_http_client,
    ApiError, ArticleImage, ArticleLink, ArticleText, ValidatedPublicUrl,
    ARTICLE_IMAGE_MARKER_PREFIX, IMG_MARKER_SEQ, MAX_ARTICLE_HTML_BYTES, MAX_ARTICLE_IMAGES,
    MAX_ARTICLE_IMAGE_BYTES, MAX_ARTICLE_PDF_BYTES, MAX_IMAGE_DECODE_ALLOC, MAX_IMAGE_DIMENSION,
    MAX_IMAGE_RGBA_BYTES, MAX_PICKER_LINKS, MAX_READABILITY_ELEMENTS, MAX_RETAINED_IMAGE_DIM,
    MIN_ARTICLE_TEXT_CHARS,
};
use image::ImageDecoder;
use std::io::Cursor;
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

/// Fetches a linked story URL and extracts the readable article body (HTML,
/// plain text, or PDF text extraction).
///
/// Transport errors (timeouts, 5xx HTTP status, network hiccups) are retried
/// per the runtime config; 4xx responses, bot challenges, unsupported binary
/// types, and extraction failures fail fast.
pub fn fetch_article(url: &str) -> anyhow::Result<ArticleText> {
    let canonical = ValidatedPublicUrl::parse(url)?;
    let pdf_hint = is_pdf_url(canonical.as_str());
    if !pdf_hint {
        validate_article_url_extension(canonical.as_str())?;
    }
    match fetch_article_payload_with_retry(&canonical, pdf_hint)? {
        FetchedArticlePayload::Html(html) => extract_article_text(&html, canonical.as_str()),
        FetchedArticlePayload::PlainText(text) => extract_plain_article_text(&text),
        FetchedArticlePayload::Pdf(bytes) => extract_pdf_text(&bytes, canonical.as_str()),
    }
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

pub(super) fn extract_plain_article_text(raw: &str) -> anyhow::Result<ArticleText> {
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

pub(super) fn resolve_previewable_image_url(raw_src: &str, base_url: &str) -> Option<String> {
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
    let canonical = ValidatedPublicUrl::parse(url)?;
    let client = untrusted_http_client()?;
    let resp = client
        .get(canonical.as_str())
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
            return Err(
                ApiError::UnsupportedContent(format!("unsupported image type ({mime})")).into(),
            );
        }
    }
    let bytes =
        read_response_bytes_typed(resp, MAX_ARTICLE_IMAGE_BYTES, false, "image is too large")?;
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

pub(super) fn strip_duplicate_leading_title(title: &str, text: String) -> String {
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
pub(super) fn extract_fallback_html_text(html: &str, url: &str) -> Option<ArticleText> {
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

fn detect_challenge_or_client_error(resp: &reqwest::blocking::Response) -> Option<ApiError> {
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
        return Some(ApiError::ChallengeRequired(
            "site requires a browser verification check (press o to open in browser)".to_string(),
        ));
    }
    if status == reqwest::StatusCode::ACCEPTED && resp.content_length() == Some(0) {
        return Some(ApiError::ChallengeRequired(
            "site requires a browser verification check (press o to open in browser)".to_string(),
        ));
    }
    if status.is_client_error() {
        let code = status.as_u16();
        let message = match code {
            401 | 403 => {
                format!("site blocked automated access (HTTP {code} — press o to open in browser)")
            }
            404 | 410 => format!("page not found (HTTP {code})"),
            429 => {
                format!("rate limited by site (HTTP {code} — retry later or press o for browser)")
            }
            _ => format!("HTTP {code} error (press o to open in browser)"),
        };
        return Some(ApiError::HttpStatus { status, message });
    }
    None
}

fn fetch_article_payload_with_retry(
    url: &ValidatedPublicUrl,
    pdf_hint: bool,
) -> Result<FetchedArticlePayload, ApiError> {
    let client = untrusted_http_client()?;
    send_with_retry(
        || {
            Ok(client
                .get(url.as_str())
                .header(
                    reqwest::header::ACCEPT,
                    "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.5",
                )
                .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
                .header(reqwest::header::ACCEPT_ENCODING, "gzip, deflate"))
        },
        |resp| {
            if let Some(err) = detect_challenge_or_client_error(&resp) {
                return Err(err);
            }
            let ok = resp.error_for_status()?;
            let content_type = ok
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let kind = validate_article_content_type(content_type.as_deref())
                .map_err(|err| ApiError::UnsupportedContent(err.to_string()))?;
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

            let bytes = read_response_bytes_typed(ok, max_bytes, true, too_large)?;
            let allow_pdf = kind == ArticleContentKind::Pdf || pdf_hint || content_type.is_none();
            if allow_pdf && is_pdf_magic(&bytes) {
                return Ok(FetchedArticlePayload::Pdf(bytes));
            }
            if bytes.len() > MAX_ARTICLE_HTML_BYTES {
                return Err(ApiError::PayloadTooLarge(
                    "article page is too large to fetch".to_string(),
                ));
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
                    validate_raw_article_bytes(&bytes)
                        .map_err(|err| ApiError::UnsupportedContent(err.to_string()))?;
                    return Ok(FetchedArticlePayload::Html(decode_article_bytes(&bytes)));
                }
                return Err(ApiError::UnsupportedContent(
                    "not a valid PDF document".to_string(),
                ));
            }
            validate_raw_article_bytes(&bytes)
                .map_err(|err| ApiError::UnsupportedContent(err.to_string()))?;
            let body = decode_article_bytes(&bytes);
            Ok(match kind {
                ArticleContentKind::PlainText => FetchedArticlePayload::PlainText(body),
                _ => FetchedArticlePayload::Html(body),
            })
        },
    )
}
