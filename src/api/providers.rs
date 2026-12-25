use super::{
    custom_rss_feeds, decode_article_bytes, get_json_with_retry, html_to_plain_text,
    is_valid_short_id, normalize_web_url, read_response_bytes_typed, runtime_config,
    sanitize_single_line_text, sanitize_story, sanitize_story_detail, untrusted_http_client,
    ApiError, Comment, ConcreteFeed, Feed, Source, Story, StoryDetail, ValidatedPublicUrl,
    HN_PAGE_SIZE, MAX_ARTICLE_HTML_BYTES, MAX_CUSTOM_RSS_FEEDS, MAX_HN_COMMENTS,
    MAX_HN_COMMENT_DEPTH, MAX_HN_FETCHED_ITEMS, MAX_RSS_CONCURRENCY, MAX_RSS_DESC_BYTES,
};
use serde::Deserialize;
use std::collections::HashSet;
use std::thread;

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

pub(super) fn merge_all_results(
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
pub(super) fn interleave_stories(lobsters: Vec<Story>, hacker_news: Vec<Story>) -> Vec<Story> {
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
                        scope.spawn(move || fetch_hn_stories_from_ids(feed, ids, p))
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
    let concrete = ConcreteFeed::try_from(feed)?;
    match concrete.source() {
        Source::Lobsters => fetch_lobsters_story_detail(short_id),
        Source::HackerNews => fetch_hn_story_detail_preview(short_id, max_comments),
        Source::Rss => Ok(StoryDetail {
            title: String::new(),
            url: String::new(),
            comments: Vec::new(),
        }),
    }
}

pub fn fetch_story_detail(feed: Feed, short_id: &str) -> anyhow::Result<StoryDetail> {
    let concrete = ConcreteFeed::try_from(feed)?;
    match concrete.source() {
        Source::Lobsters => fetch_lobsters_story_detail(short_id),
        Source::HackerNews => fetch_hn_story_detail(short_id),
        Source::Rss => Ok(StoryDetail {
            title: String::new(),
            url: String::new(),
            comments: Vec::new(),
        }),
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
    let concrete = ConcreteFeed::try_from(feed)?;
    match concrete.source() {
        Source::Lobsters => fetch_lobsters_story_detail(short_id),
        Source::HackerNews => fetch_hn_story_detail_progressive(
            short_id,
            first_chunk_size,
            next_chunk_size,
            &mut on_partial,
        ),
        Source::Rss => Ok(StoryDetail {
            title: String::new(),
            url: String::new(),
            comments: Vec::new(),
        }),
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
    let valid_sources: Vec<(String, ValidatedPublicUrl)> = sources
        .iter()
        .take(MAX_CUSTOM_RSS_FEEDS)
        .filter_map(|src| {
            ValidatedPublicUrl::parse(&src.url)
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
                            .get(url.as_str())
                            .header(
                                reqwest::header::ACCEPT,
                                "application/rss+xml,application/atom+xml,application/xml,text/xml,*/*;q=0.5",
                            )
                            .header(reqwest::header::ACCEPT_ENCODING, "gzip, deflate")
                            .send()?
                            .error_for_status()?;
                        let bytes = read_response_bytes_typed(
                            resp,
                            MAX_ARTICLE_HTML_BYTES,
                            true,
                            "RSS feed is too large to fetch",
                        )?;
                        let xml = decode_article_bytes(&bytes);
                        Ok(parse_rss_or_atom_xml(&xml, name, url.as_str()))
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
pub(super) fn normalize_rss_xml(xml: &str) -> String {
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

pub(super) fn rss_story_id(tag: &str, stable_key: &str) -> String {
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

pub(super) fn stories_feed_url(feed: Feed, page: u32) -> String {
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

fn fetch_hn_stories_from_ids(feed: Feed, ids: &[u64], page: u32) -> anyhow::Result<Vec<Story>> {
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

fn fetch_hn_stories(feed: Feed, page: u32) -> anyhow::Result<Vec<Story>> {
    let ids_url = format!(
        "https://hacker-news.firebaseio.com/v0/{}.json",
        feed.endpoint()
    );
    let ids = get_json_with_retry::<Vec<u64>>(&ids_url)?;
    fetch_hn_stories_from_ids(feed, &ids, page)
}

fn hn_item_to_comment(item: &HnItem, depth: usize) -> Option<Comment> {
    if item.item_type.as_deref() != Some("comment") {
        return None;
    }
    let is_deleted = item.deleted.unwrap_or(false) || item.dead.unwrap_or(false);
    let plain = item
        .text
        .as_deref()
        .map(html_to_plain_text)
        .unwrap_or_else(|| String::from("[deleted]"));
    Some(Comment {
        short_id: item.id.to_string(),
        comment_plain: if plain.is_empty() {
            String::from("[deleted]")
        } else {
            plain
        },
        score: 0,
        depth,
        commenting_user: sanitize_single_line_text(item.by.as_deref().unwrap_or("[deleted]")),
        is_deleted,
    })
}

fn fetch_hn_story_detail_preview(
    short_id: &str,
    max_comments: usize,
) -> anyhow::Result<StoryDetail> {
    let story_id = short_id.parse::<u64>()?;
    let Some(story_item) = fetch_hn_item(story_id)? else {
        return Err(ApiError::NotFound(format!("HN story not found: {short_id}")).into());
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
            if let Some(comment) = hn_item_to_comment(&item, 0) {
                comments.push(comment);
                if comments.len() >= cap {
                    break;
                }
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
        return Err(ApiError::NotFound(format!("HN story not found: {short_id}")).into());
    };

    let comments_url = format!("https://news.ycombinator.com/item?id={short_id}");
    let mut comments = Vec::new();
    let mut visited = HashSet::new();
    visited.insert(story_id);
    if let Some(kids) = story_item.kids.as_deref() {
        collect_hn_comments_inner(kids, 0, &mut comments, &mut visited, &mut None)?;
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
        return Err(ApiError::NotFound(format!("HN story not found: {short_id}")).into());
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
        let mut emitter: Option<(&mut HnProgressiveEmitState, &mut dyn FnMut(StoryDetail))> =
            Some((&mut emit_state, on_partial));
        collect_hn_comments_inner(kids, 0, &mut comments, &mut visited, &mut emitter)?;
    }

    Ok(StoryDetail {
        title,
        url,
        comments,
    })
}

fn collect_hn_comments_inner(
    kids: &[u64],
    depth: usize,
    out: &mut Vec<Comment>,
    visited: &mut HashSet<u64>,
    emitter: &mut Option<(&mut HnProgressiveEmitState, &mut dyn FnMut(StoryDetail))>,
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
                Ok(None) | Err(_) => continue,
            };
            let Some(comment) = hn_item_to_comment(&item, depth) else {
                continue;
            };
            out.push(comment);

            if let Some((emit_state, on_partial)) = emitter.as_mut() {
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
            }

            if let Some(child_kids) = item.kids.as_deref() {
                collect_hn_comments_inner(child_kids, depth + 1, out, visited, emitter)?;
            }
        }
    }
    Ok(())
}

fn fetch_hn_item(id: u64) -> anyhow::Result<Option<HnItem>> {
    let url = format!("https://hacker-news.firebaseio.com/v0/item/{id}.json");
    match get_json_with_retry::<Option<HnItem>>(&url) {
        Ok(item) => Ok(item),
        Err(err) if err.is_not_found() => Ok(None),
        Err(err) => Err(err.into()),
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
