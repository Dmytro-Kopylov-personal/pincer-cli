use super::{
    extract_web_urls, neutralize_image_markers, sanitize_single_line_text, sanitize_terminal_text,
    ArticleText, MAX_PDF_STREAMS, MAX_PDF_TEXT_BYTES, MAX_PDF_TOTAL_INFLATED_BYTES,
    MIN_ARTICLE_TEXT_CHARS, PDFTOTEXT_TIMEOUT, PDF_FALLBACK_TIMEOUT,
};
use flate2::read::{DeflateDecoder, ZlibDecoder};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub(super) fn is_pdf_url(raw_url: &str) -> bool {
    url::Url::parse(raw_url)
        .map(|u| u.path().to_ascii_lowercase().ends_with(".pdf"))
        .unwrap_or(false)
}

pub(super) fn is_pdf_magic(bytes: &[u8]) -> bool {
    let trimmed = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &bytes[i..])
        .unwrap_or(bytes);
    trimmed.starts_with(b"%PDF-")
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
pub(super) fn extract_pdf_pure_rust(bytes: &[u8]) -> String {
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

pub(super) fn extract_text_operators(content: &[u8], out: &mut String) {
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

pub(super) fn parse_pdf_literal_string(
    bytes: &[u8],
    mut i: usize,
    max_bytes: usize,
) -> (String, usize) {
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

pub(super) fn normalize_pdf_text(raw: &str) -> String {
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
