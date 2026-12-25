use super::{
    normalize_web_url, ArticleLink, Story, StoryDetail, ARTICLE_IMAGE_MARKER_PREFIX,
    MAX_COMBINING_MARKS_PER_GLYPH, MAX_HN_COMMENTS, MAX_PICKER_LINKS,
};
use unicode_width::UnicodeWidthChar;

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

pub(super) fn is_unsafe_format_char(ch: char) -> bool {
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

pub(super) fn neutralize_image_markers(text: &str) -> String {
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

pub(super) fn decode_html_entity(entity: &str) -> Option<char> {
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

pub(super) fn html_to_plain_text(input: &str) -> String {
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
