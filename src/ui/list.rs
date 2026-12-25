use super::theme::{highlight_matches_spans, rounded_block, story_domain, Palette};
use crate::api::{Feed, Source, Story};
use crate::app::{App, ListSource, NavMode};
use crate::config::ListDensity;
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        List, ListItem, ListState, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap,
    },
    Frame,
};
use unicode_width::UnicodeWidthStr;

/// Content-type pill shown on PDFs, video links, and self-posts so users know
/// what `a` will open before pressing it.
fn story_content_badge(story: &Story, palette: &Palette) -> Option<(&'static str, Color)> {
    if let Ok(parsed) = url::Url::parse(&story.url) {
        if parsed.path().to_ascii_lowercase().ends_with(".pdf") {
            return Some(("[PDF]", palette.hot));
        }
        if let Some(host) = parsed.host_str() {
            let clean = host.strip_prefix("www.").unwrap_or(host);
            if matches!(
                clean,
                "youtube.com"
                    | "youtu.be"
                    | "m.youtube.com"
                    | "vimeo.com"
                    | "twitch.tv"
                    | "nebula.tv"
            ) {
                return Some(("[VID]", palette.saved));
            }
        }
    }
    let is_self_post = !story.description_plain.trim().is_empty()
        && (story.url.is_empty()
            || story.url == story.comments_url
            || story.url.contains("news.ycombinator.com/item"));
    if is_self_post {
        return Some(("[TEXT]", palette.success));
    }
    None
}

/// Compact 3-cell vertical bar heat meter aligned underneath the Cozy score column.
fn score_heat_meter(score: i32) -> &'static str {
    if score >= 200 {
        "▂▅█"
    } else if score >= 100 {
        "▁▄▇"
    } else if score >= 30 {
        "▁▃ "
    } else if score > 0 {
        "▁  "
    } else {
        "   "
    }
}

/// Returns the first non-`#tag` search term from `app.list_search_query` for
/// inline match highlighting in story titles and domains.
fn active_list_highlight_term(app: &App) -> Option<&str> {
    app.list_search_query
        .as_deref()?
        .split_whitespace()
        .find(|term| !term.starts_with('#') && !term.is_empty())
}

fn push_highlighted_text(
    spans: &mut Vec<Span<'static>>,
    text: &str,
    base: Style,
    query: Option<&str>,
    palette: &Palette,
) {
    if let Some(q) = query {
        let match_style = Style::default()
            .fg(palette.chip_fg)
            .bg(palette.warning)
            .add_modifier(Modifier::BOLD);
        spans.extend(highlight_matches_spans(text, q, base, match_style));
    } else {
        spans.push(Span::styled(text.to_string(), base));
    }
}

/// Animated skeleton shimmer lines rendered while waiting for a feed or search
/// response on an empty pane.
fn build_skeleton_lines(
    header_msg: String,
    frame_count: u64,
    inner_width: usize,
    inner_height: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(Span::styled(
            format!(" {header_msg}"),
            Style::default()
                .fg(palette.warning)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    const TITLE_RATIOS: [usize; 7] = [62, 78, 54, 70, 84, 58, 66];
    let rows_available = inner_height.saturating_sub(2) / 2;
    let bar_max = inner_width.saturating_sub(10).clamp(12, 72);
    let wave_row = (frame_count as usize / 2) % TITLE_RATIOS.len();
    for (i, &ratio) in TITLE_RATIOS.iter().take(rows_available.min(7)).enumerate() {
        let bar_len = (bar_max * ratio / 100).max(8);
        let meta_len = (bar_len / 2).max(6);
        let pulse = i == wave_row;
        let title_color = if pulse { palette.muted } else { palette.border };
        let meta_color = palette.border;
        lines.push(Line::from(vec![
            Span::styled("  ▲··  ", Style::default().fg(title_color)),
            Span::styled("━".repeat(bar_len), Style::default().fg(title_color)),
        ]));
        lines.push(Line::from(vec![
            Span::raw("       "),
            Span::styled("╌".repeat(meta_len), Style::default().fg(meta_color)),
        ]));
    }
    lines
}

pub(super) fn draw_list(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    if app.split_pane && area.width >= 100 {
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
            .split(area);
        draw_list_pane(f, app, panes[0], palette);
        draw_story_preview(f, app, panes[1], palette);
    } else {
        draw_list_pane(f, app, area, palette);
    }
}

fn draw_list_pane(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let visible = app.visible_story_indices();
    let unread_filter = if app.hide_read && !app.is_bookmarks_view() {
        " [unread]"
    } else {
        ""
    };
    let source_accent = match app.list_source {
        ListSource::GlobalSearch => palette.warning,
        ListSource::Bookmarks => palette.source_color(app.feed.source(), true),
        ListSource::Feed => palette.source_color(app.feed.source(), false),
    };
    let title_line = match app.list_source {
        ListSource::Bookmarks => Line::from(vec![
            Span::styled(" pincer ", Style::default().fg(palette.muted)),
            Span::styled("— ", Style::default().fg(palette.border)),
            Span::styled(
                format!("Bookmarks ({}) ", app.bookmarks.len()),
                Style::default()
                    .fg(source_accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        ListSource::GlobalSearch => {
            let q = app.global_search_query.as_deref().unwrap_or("");
            Line::from(vec![
                Span::styled(" pincer ", Style::default().fg(palette.muted)),
                Span::styled("— ", Style::default().fg(palette.border)),
                Span::styled(
                    format!("HN Search: \"{q}\""),
                    Style::default()
                        .fg(source_accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(" ({} results) ", app.visible_story_count()),
                    Style::default().fg(palette.muted),
                ),
            ])
        }
        ListSource::Feed if app.nav_mode == NavMode::Infinite => Line::from(vec![
            Span::styled(" pincer ", Style::default().fg(palette.muted)),
            Span::styled("— ", Style::default().fg(palette.border)),
            Span::styled(
                app.feed.label(),
                Style::default()
                    .fg(source_accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" ({} stories){} ", app.visible_story_count(), unread_filter),
                Style::default().fg(palette.muted),
            ),
        ]),
        ListSource::Feed => Line::from(vec![
            Span::styled(" pincer ", Style::default().fg(palette.muted)),
            Span::styled("— ", Style::default().fg(palette.border)),
            Span::styled(
                app.feed.label(),
                Style::default()
                    .fg(source_accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" (page {}){} ", app.page, unread_filter),
                Style::default().fg(palette.muted),
            ),
        ]),
    };

    if visible.is_empty() {
        let is_loading = (app.is_global_search_view() && app.global_search_loading)
            || (!app.is_global_search_view() && !app.is_bookmarks_view() && app.stories_loading);
        if is_loading {
            let header_msg = if app.is_global_search_view() {
                format!(
                    "{} Searching Hacker News for \"{}\"...",
                    app.spinner_char(),
                    app.global_search_query.as_deref().unwrap_or("")
                )
            } else {
                format!("{} Loading stories...", app.spinner_char())
            };
            let skeleton = build_skeleton_lines(
                header_msg,
                app.frame_count,
                area.width.saturating_sub(2) as usize,
                area.height.saturating_sub(2) as usize,
                palette,
            );
            let loading_widget =
                Paragraph::new(skeleton).block(rounded_block(palette).title(title_line));
            f.render_widget(loading_widget, area);
            return;
        }
        let msg = if app.is_global_search_view() {
            "No Hacker News stories matched your query. Press S to search again or Esc to return."
                .to_string()
        } else if let Some(ref query) = app.list_search_query {
            format!("No stories match filter \"{query}\". Press Esc to clear filter.")
        } else if app.is_bookmarks_view() {
            if app.bookmarks.is_empty() {
                "No bookmarks yet. Press s on a story to save it.".to_string()
            } else {
                "No bookmarks available in this view.".to_string()
            }
        } else if app.feed == Feed::Rss && crate::api::custom_rss_feeds().is_empty() {
            "No custom RSS feeds configured.\n\nAdd a \"feeds\" array to ~/.config/pincer-cli/config.json:\n  \"feeds\": [{ \"name\": \"Rust Blog\", \"url\": \"https://blog.rust-lang.org/feed.xml\" }]"
                .to_string()
        } else if !app.stories.is_empty() && app.hide_read {
            "All stories are read. Press u to show read stories again.".to_string()
        } else {
            "No stories available. Press r to refresh.".to_string()
        };
        let empty = Paragraph::new(msg)
            .wrap(Wrap { trim: false })
            .style(Style::default().fg(palette.muted))
            .block(rounded_block(palette).title(title_line));
        f.render_widget(empty, area);
        return;
    }

    let selected_idx = app.selected.min(visible.len() - 1);
    let inner_width = area.width.saturating_sub(2) as usize;
    let items: Vec<ListItem> = match app.list_density {
        ListDensity::Compact => {
            build_compact_story_items(app, &visible, selected_idx, inner_width, palette)
        }
        ListDensity::Cozy => {
            build_cozy_story_items(app, &visible, selected_idx, inner_width, palette)
        }
    };

    let mode_tag = if app.nav_mode == NavMode::Infinite {
        "∞"
    } else {
        "pg"
    };
    let counter_badge = Line::from(vec![
        Span::styled(
            format!(" {}/{} ", selected_idx + 1, visible.len()),
            Style::default().fg(palette.muted),
        ),
        Span::styled(
            format!("· {} · {} ", app.list_density.as_str(), mode_tag),
            Style::default().fg(palette.border),
        ),
    ])
    .right_aligned();

    let block = rounded_block(palette)
        .title(title_line)
        .title_bottom(counter_badge);
    let inner_rect = block.inner(area);

    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().bg(palette.selected_bg))
        .highlight_symbol("");

    let mut state = ListState::default();
    state.select(Some(selected_idx));
    f.render_stateful_widget(list, area, &mut state);
    app.hit_regions.list_inner = Some((
        inner_rect.x,
        inner_rect.y,
        inner_rect.width,
        inner_rect.height,
    ));
    app.hit_regions.list_offset = state.offset();

    let rows_per_item = match app.list_density {
        ListDensity::Compact => 1,
        ListDensity::Cozy => 2,
    };
    let viewport_rows = area.height.saturating_sub(2) as usize;
    let total_rows = visible.len() * rows_per_item;
    if total_rows > viewport_rows && viewport_rows > 0 {
        let mut scrollbar_state = ScrollbarState::new(visible.len())
            .position(selected_idx)
            .viewport_content_length((viewport_rows / rows_per_item).max(1));
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_symbol(Some("│"))
                .thumb_symbol("┃")
                .thumb_style(Style::default().fg(source_accent))
                .track_style(Style::default().fg(palette.border)),
            area.inner(Margin {
                vertical: 1,
                horizontal: 0,
            }),
            &mut scrollbar_state,
        );
    }
}

fn draw_story_preview(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let block = rounded_block(palette)
        .title(Line::from(Span::styled(
            " Preview ",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        )))
        .title_bottom(
            Line::from(Span::styled(
                " {/} scroll · Enter comments · a article · y copy · w close ",
                Style::default().fg(palette.muted),
            ))
            .right_aligned(),
        );
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.hit_regions.preview_inner = Some((inner.x, inner.y, inner.width, inner.height));

    let Some(story) = app.selected_story() else {
        let empty =
            Paragraph::new("Select a story to preview.").style(Style::default().fg(palette.muted));
        f.render_widget(empty, inner);
        return;
    };

    let width = inner.width.saturating_sub(2).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();

    // Wrapped headline
    let title_style = Style::default()
        .fg(palette.text)
        .add_modifier(Modifier::BOLD);
    for wrapped in crate::app::wrap_plain_text(&story.title, width) {
        lines.push(Line::from(Span::styled(format!(" {wrapped}"), title_style)));
    }

    // Domain / URL
    if !story.url.is_empty() {
        let url_display = if story.url.width() > width {
            story_domain(&story.url).unwrap_or_else(|| story.url.clone())
        } else {
            story.url.clone()
        };
        lines.push(Line::from(Span::styled(
            format!(" {url_display}"),
            Style::default()
                .fg(palette.link)
                .add_modifier(Modifier::UNDERLINED),
        )));
    }
    lines.push(Line::from(""));

    // Metadata strip: score · comments · submitter · state
    let mut meta: Vec<Span> = vec![
        Span::raw(" "),
        Span::styled(
            format!("▲ {}", story.score),
            palette.score_style(story.score),
        ),
        Span::styled(" · ", Style::default().fg(palette.border)),
        Span::styled(
            format!("{} comments", story.comment_count),
            Style::default().fg(if story.comment_count >= 25 {
                palette.accent
            } else {
                palette.muted
            }),
        ),
    ];
    if !story.submitter_user.is_empty() {
        meta.push(Span::styled(" · ", Style::default().fg(palette.border)));
        meta.push(Span::styled(
            format!("by {}", story.submitter_user),
            Style::default().fg(palette.muted),
        ));
    }
    if app.is_story_read(story) {
        meta.push(Span::styled(" · ", Style::default().fg(palette.border)));
        meta.push(Span::styled("✓ read", Style::default().fg(palette.success)));
    }
    if app.is_bookmarked(story) {
        meta.push(Span::styled(" · ", Style::default().fg(palette.border)));
        meta.push(Span::styled(
            "★ saved",
            Style::default().fg(palette.warning),
        ));
    }
    lines.push(Line::from(meta));

    if !story.tags.is_empty() {
        let mut tag_spans = vec![Span::raw(" ")];
        for tag in &story.tags {
            tag_spans.push(Span::styled(
                format!("[{tag}] "),
                Style::default().fg(palette.tag_color(tag)),
            ));
        }
        lines.push(Line::from(tag_spans));
    }

    lines.push(Line::from(Span::styled(
        format!(" {}", "─".repeat(width)),
        Style::default().fg(palette.border),
    )));

    // Body preview: self-post description -> cached article excerpt -> cached top comments -> quick actions.
    // Cap input bytes before wrapping so huge cached articles/descriptions never
    // trigger multi-megabyte per-frame re-wrapping.
    const MAX_PREVIEW_BODY_LINES: usize = 200;
    const MAX_PREVIEW_SOURCE_BYTES: usize = 32 * 1024;
    const MAX_PREVIEW_COMMENT_BYTES: usize = 4 * 1024;
    fn preview_prefix(text: &str, max_bytes: usize) -> &str {
        if text.len() <= max_bytes {
            return text;
        }
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    }
    if !story.description_plain.trim().is_empty() {
        let excerpt = preview_prefix(story.description_plain.trim(), MAX_PREVIEW_SOURCE_BYTES);
        for wrapped in crate::app::wrap_plain_text(excerpt, width)
            .into_iter()
            .take(MAX_PREVIEW_BODY_LINES)
        {
            lines.push(Line::from(Span::styled(
                format!(" {wrapped}"),
                Style::default().fg(palette.text),
            )));
        }
    } else if let Some(article) = app.cached_article(story.feed, &story.short_id) {
        lines.push(Line::from(Span::styled(
            " Cached article preview:",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        )));
        let excerpt = preview_prefix(&article.text, MAX_PREVIEW_SOURCE_BYTES);
        for wrapped in crate::app::wrap_plain_text(excerpt, width)
            .into_iter()
            .filter(|l| crate::api::parse_article_image_marker(l).is_none())
            .take(MAX_PREVIEW_BODY_LINES)
        {
            lines.push(Line::from(Span::styled(
                format!(" {wrapped}"),
                Style::default().fg(palette.text),
            )));
        }
    } else if let Some(detail) = app
        .cached_preview_detail(story.feed, &story.short_id)
        .filter(|d| d.comments.iter().any(|c| !c.is_deleted))
    {
        let total_hint = story.comment_count.max(detail.comments.len() as i32);
        lines.push(Line::from(Span::styled(
            format!(" Top comments ({total_hint} total):"),
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        )));
        let mut used = 1usize;
        for c in detail.comments.iter().filter(|c| !c.is_deleted).take(8) {
            if used >= MAX_PREVIEW_BODY_LINES {
                break;
            }
            let mut header_spans = vec![
                Span::raw(" "),
                Span::styled(
                    c.commenting_user.clone(),
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            if c.score != 0 {
                header_spans.push(Span::styled(
                    format!(" ({})", c.score),
                    palette.score_style(c.score),
                ));
            }
            lines.push(Line::from(header_spans));
            used += 1;
            let excerpt = preview_prefix(&c.comment_plain, MAX_PREVIEW_COMMENT_BYTES);
            for wrapped in crate::app::wrap_plain_text(excerpt, width)
                .into_iter()
                .take(12)
            {
                if used >= MAX_PREVIEW_BODY_LINES {
                    break;
                }
                lines.push(Line::from(Span::styled(
                    format!(" {wrapped}"),
                    Style::default().fg(palette.muted),
                )));
                used += 1;
            }
            if used < MAX_PREVIEW_BODY_LINES {
                lines.push(Line::from(""));
                used += 1;
            }
        }
    } else {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(
                " Enter ",
                Style::default()
                    .fg(palette.keycap_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Open threaded comments", Style::default().fg(palette.muted)),
        ]));
        lines.push(Line::from(vec![
            Span::styled(
                " a     ",
                Style::default()
                    .fg(palette.keycap_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Read article with inline images",
                Style::default().fg(palette.muted),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled(
                " o / b ",
                Style::default()
                    .fg(palette.keycap_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Open link / thread in browser",
                Style::default().fg(palette.muted),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled(
                " y / s ",
                Style::default()
                    .fg(palette.keycap_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Copy URL (OSC 52) / Save bookmark",
                Style::default().fg(palette.muted),
            ),
        ]));
    }

    let total_lines = lines.len();
    let viewport = inner.height as usize;
    let max_scroll = total_lines.saturating_sub(viewport);
    let scroll = app.preview_scroll.min(max_scroll);
    app.preview_scroll = scroll;
    f.render_widget(
        Paragraph::new(lines).scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
    if total_lines > viewport && viewport > 0 {
        let mut scrollbar_state = ScrollbarState::new(total_lines)
            .position(scroll)
            .viewport_content_length(viewport);
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_symbol(Some("│"))
                .thumb_symbol("┃")
                .thumb_style(Style::default().fg(palette.accent))
                .track_style(Style::default().fg(palette.border)),
            area.inner(Margin {
                vertical: 1,
                horizontal: 0,
            }),
            &mut scrollbar_state,
        );
    }
}

fn build_compact_story_items(
    app: &App,
    visible: &[usize],
    selected_idx: usize,
    inner_width: usize,
    palette: &Palette,
) -> Vec<ListItem<'static>> {
    let highlight_term = active_list_highlight_term(app);
    let mut items = Vec::with_capacity(visible.len());
    for (row_pos, &index) in visible.iter().enumerate() {
        let s = &app.active_stories()[index];
        let read = app.is_story_read(s);
        let is_selected = row_pos == selected_idx;
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut prefix_width = 0usize;

        if app.feed.is_mixed() || app.is_bookmarks_view() {
            let (token, color) = match s.feed.source() {
                Some(Source::Lobsters) => ("[L] ", palette.hot),
                Some(Source::HackerNews) => ("[H] ", palette.warning),
                Some(Source::Rss) => ("[R] ", palette.accent),
                None => ("[?] ", palette.muted),
            };
            spans.push(Span::styled(
                token,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
            prefix_width += token.width();
        }

        // Non-color state cues, rendered only when they apply so unread and
        // unbookmarked rows keep a flush-left headline with zero wasted gutter.
        let bookmarked = !app.is_bookmarks_view() && app.is_bookmarked(s);
        if read {
            spans.push(Span::styled("✓", Style::default().fg(palette.success)));
            prefix_width += "✓".width();
        }
        if bookmarked {
            spans.push(Span::styled("★", Style::default().fg(palette.warning)));
            prefix_width += "★".width();
        }
        if read || bookmarked {
            spans.push(Span::raw(" "));
            prefix_width += 1;
        }

        let mut title_style = Style::default().fg(if read { palette.muted } else { palette.text });
        if is_selected && !read {
            title_style = title_style.add_modifier(Modifier::BOLD);
        }
        push_highlighted_text(&mut spans, &s.title, title_style, highlight_term, palette);

        let mut remaining = inner_width.saturating_sub(prefix_width + s.title.width());

        // Comment count first so narrow terminals still surface discussion activity.
        let cc_text = format!("  ({}c)", s.comment_count);
        if cc_text.width() <= remaining {
            remaining = remaining.saturating_sub(cc_text.width());
            let cc_color = if s.comment_count >= 25 {
                palette.accent
            } else {
                palette.muted
            };
            spans.push(Span::styled(cc_text, Style::default().fg(cc_color)));
        }

        // Heat-colored score badge
        let score_text = format!("  ▲{}", s.score);
        if score_text.width() <= remaining {
            remaining = remaining.saturating_sub(score_text.width());
            spans.push(Span::styled(score_text, palette.score_style(s.score)));
        }

        // Content-type badge ([PDF], [VID], [TEXT])
        if let Some((badge, badge_color)) = story_content_badge(s, palette) {
            let badge_text = format!("  {badge}");
            if badge_text.width() <= remaining {
                remaining = remaining.saturating_sub(badge_text.width());
                spans.push(Span::styled(
                    badge_text,
                    Style::default()
                        .fg(badge_color)
                        .add_modifier(Modifier::BOLD),
                ));
            }
        }

        // Source domain cue
        if let Some(domain) = story_domain(&s.url) {
            let dom_text = format!("  ({domain})");
            if dom_text.width() <= remaining {
                remaining = remaining.saturating_sub(dom_text.width());
                let dom_style = Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC);
                push_highlighted_text(&mut spans, &dom_text, dom_style, highlight_term, palette);
            }
        }

        // Tags (deterministic subtle tag hues)
        if !s.tags.is_empty() {
            let tags_str = format!("  [{}]", s.tags.join(","));
            if tags_str.width() <= remaining {
                remaining = remaining.saturating_sub(tags_str.width());
                let primary_tag = s.tags[0].as_str();
                spans.push(Span::styled(
                    tags_str,
                    Style::default().fg(palette.tag_color(primary_tag)),
                ));
            }
        }

        // Submitter
        if !s.submitter_user.is_empty() {
            let user_text = format!("  by {}", s.submitter_user);
            if user_text.width() <= remaining {
                spans.push(Span::styled(user_text, Style::default().fg(palette.muted)));
            }
        }

        items.push(ListItem::new(Line::from(spans)));
    }
    items
}

fn build_cozy_story_items(
    app: &App,
    visible: &[usize],
    selected_idx: usize,
    inner_width: usize,
    palette: &Palette,
) -> Vec<ListItem<'static>> {
    let highlight_term = active_list_highlight_term(app);
    let mut items = Vec::with_capacity(visible.len());
    for (row_pos, &index) in visible.iter().enumerate() {
        let s = &app.active_stories()[index];
        let read = app.is_story_read(s);
        let is_selected = row_pos == selected_idx;
        let bar_span = if is_selected {
            Span::styled("▎", Style::default().fg(palette.selected_bar))
        } else {
            Span::raw(" ")
        };

        // Line 1: [bar] ▲ 142  [L] ✓★ Title  [PDF]  (domain.com)
        let mut line1: Vec<Span<'static>> = Vec::new();
        line1.push(bar_span.clone());
        let score_col = format!(" ▲{:>3}  ", s.score);
        let mut used1 = 1 + score_col.width();
        line1.push(Span::styled(score_col, palette.score_style(s.score)));

        if app.feed.is_mixed() || app.is_bookmarks_view() {
            let (token, color) = match s.feed.source() {
                Some(Source::Lobsters) => ("[L] ", palette.hot),
                Some(Source::HackerNews) => ("[H] ", palette.warning),
                Some(Source::Rss) => ("[R] ", palette.accent),
                None => ("[?] ", palette.muted),
            };
            line1.push(Span::styled(
                token,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
            used1 += token.width();
        }

        let bookmarked = !app.is_bookmarks_view() && app.is_bookmarked(s);
        if read {
            line1.push(Span::styled("✓", Style::default().fg(palette.success)));
            used1 += "✓".width();
        }
        if bookmarked {
            line1.push(Span::styled("★", Style::default().fg(palette.warning)));
            used1 += "★".width();
        }
        if read || bookmarked {
            line1.push(Span::raw(" "));
            used1 += 1;
        }

        let mut title_style = Style::default().fg(if read { palette.muted } else { palette.text });
        if is_selected && !read {
            title_style = title_style.add_modifier(Modifier::BOLD);
        }
        push_highlighted_text(&mut line1, &s.title, title_style, highlight_term, palette);
        used1 += s.title.width();

        let mut remaining1 = inner_width.saturating_sub(used1);
        if let Some((badge, badge_color)) = story_content_badge(s, palette) {
            let badge_text = format!("  {badge}");
            if badge_text.width() <= remaining1 {
                remaining1 = remaining1.saturating_sub(badge_text.width());
                line1.push(Span::styled(
                    badge_text,
                    Style::default()
                        .fg(badge_color)
                        .add_modifier(Modifier::BOLD),
                ));
            }
        }
        if let Some(domain) = story_domain(&s.url) {
            let dom_text = format!("  ({domain})");
            if dom_text.width() <= remaining1 {
                let dom_style = Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC);
                push_highlighted_text(&mut line1, &dom_text, dom_style, highlight_term, palette);
            }
        }

        // Line 2: [bar]  ▁▄▇   [tag1] [tag2] · 12 comments · by alice
        let mut line2: Vec<Span<'static>> = Vec::new();
        line2.push(bar_span);
        line2.push(Span::styled(
            format!("  {}  ", score_heat_meter(s.score)),
            palette.score_style(s.score),
        ));
        let mut used2 = 8usize;
        let mut need_sep = false;

        for tag in &s.tags {
            let chip = format!("[{tag}] ");
            if used2 + chip.width() > inner_width {
                break;
            }
            used2 += chip.width();
            line2.push(Span::styled(
                chip,
                Style::default().fg(palette.tag_color(tag)),
            ));
            need_sep = true;
        }

        let comments_label = if s.comment_count == 1 {
            format!("{} comment", s.comment_count)
        } else {
            format!("{} comments", s.comment_count)
        };
        let sep_text = if need_sep { "· " } else { "" };
        if used2 + sep_text.width() + comments_label.width() <= inner_width {
            if need_sep {
                line2.push(Span::styled("· ", Style::default().fg(palette.border)));
                used2 += 2;
            }
            let cc_color = if s.comment_count >= 25 {
                palette.accent
            } else {
                palette.muted
            };
            line2.push(Span::styled(
                comments_label.clone(),
                Style::default().fg(cc_color),
            ));
            used2 += comments_label.width();
            need_sep = true;
        }

        if !s.submitter_user.is_empty() {
            let prefix = if need_sep { " · by " } else { "by " };
            let author_chunk = format!("{prefix}{}", s.submitter_user);
            if used2 + author_chunk.width() <= inner_width {
                if need_sep {
                    line2.push(Span::styled(" · ", Style::default().fg(palette.border)));
                }
                line2.push(Span::styled(
                    format!("by {}", s.submitter_user),
                    Style::default().fg(palette.muted),
                ));
            }
        }

        items.push(ListItem::new(vec![Line::from(line1), Line::from(line2)]));
    }
    items
}
