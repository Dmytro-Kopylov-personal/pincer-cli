use crate::api::Source;
use crate::app::{App, NavMode, View};
use crate::config::Theme;
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
        ScrollbarOrientation, ScrollbarState,
    },
    Frame,
};
use unicode_width::UnicodeWidthStr;

const MAX_THREAD_INDENT_LEVEL: usize = 6;

const DEPTH_INDENTS: [&str; 7] = [
    "",
    "  ",
    "    ",
    "      ",
    "        ",
    "          ",
    "            ",
];

struct Palette {
    text: Color,
    muted: Color,
    accent: Color,
    warning: Color,
    tag: Color,
    selected_bg: Color,
    selected_user_fg: Color,
    selected_user_bg: Color,
    banner_bg: Color,
    banner_fg: Color,
    overlay_bg: Color,
}

impl Palette {
    fn from_app(app: &App) -> Self {
        if app.high_contrast {
            return Self {
                text: Color::White,
                muted: Color::Gray,
                accent: Color::Cyan,
                warning: Color::Yellow,
                tag: Color::LightCyan,
                selected_bg: Color::Blue,
                selected_user_fg: Color::Black,
                selected_user_bg: Color::White,
                banner_bg: Color::White,
                banner_fg: Color::Black,
                overlay_bg: Color::Black,
            };
        }
        match app.theme {
            Theme::Dark => Self {
                text: Color::White,
                muted: Color::Gray,
                accent: Color::Cyan,
                warning: Color::Yellow,
                tag: Color::Cyan,
                selected_bg: Color::Rgb(40, 40, 40),
                selected_user_fg: Color::Black,
                selected_user_bg: Color::Yellow,
                banner_bg: Color::DarkGray,
                banner_fg: Color::White,
                overlay_bg: Color::Rgb(17, 21, 28),
            },
            Theme::Light => Self {
                text: Color::Black,
                muted: Color::DarkGray,
                accent: Color::Blue,
                warning: Color::Magenta,
                tag: Color::Blue,
                selected_bg: Color::Rgb(214, 214, 214),
                selected_user_fg: Color::Black,
                selected_user_bg: Color::Yellow,
                banner_bg: Color::Rgb(222, 222, 222),
                banner_fg: Color::Black,
                overlay_bg: Color::Rgb(245, 245, 245),
            },
            // Strictly the 16 ANSI colors: no truecolor RGB values, so the
            // scheme follows the terminal's own palette.
            Theme::Ansi => Self {
                text: Color::Reset,
                muted: Color::DarkGray,
                accent: Color::Cyan,
                warning: Color::Yellow,
                tag: Color::Cyan,
                selected_bg: Color::DarkGray,
                selected_user_fg: Color::Black,
                selected_user_bg: Color::Yellow,
                banner_bg: Color::DarkGray,
                banner_fg: Color::White,
                overlay_bg: Color::Reset,
            },
        }
    }
}

/// Chip styling that stays legible on the banner background in every theme.
fn chip_style(app: &App, background: Color) -> Style {
    if app.high_contrast {
        Style::default().fg(Color::White).bg(Color::Black)
    } else {
        Style::default().fg(Color::Black).bg(background)
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let palette = Palette::from_app(app);
    let size = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(size);

    draw_mode_banner(f, app, chunks[0], &palette);
    match app.current_view() {
        View::List => draw_list(f, app, chunks[1], &palette),
        View::Comments => draw_comments(f, app, chunks[1], &palette),
        View::Article => draw_article(f, app, chunks[1], &palette),
    }

    draw_status(f, app, chunks[2], &palette);
    if app.is_help_visible() {
        draw_help_overlay(f, &palette);
    }
}

fn draw_mode_banner(f: &mut Frame, app: &App, area: Rect, palette: &Palette) {
    let base_style = Style::default()
        .fg(palette.banner_fg)
        .bg(palette.banner_bg)
        .add_modifier(Modifier::BOLD);
    let (chip_label, chip_background, chip_prefix) = if app.bookmarks_view {
        (" [S] SAVED ", Color::Magenta, " VIEW ")
    } else {
        match app.feed.source() {
            Some(Source::Lobsters) => (" [L] LOBSTERS ", Color::Cyan, " SOURCE "),
            Some(Source::HackerNews) => (" [H] HN ", Color::Yellow, " SOURCE "),
            None => (" [A] ALL ", Color::Green, " SOURCE "),
        }
    };
    let source_chip = Span::styled(chip_label, chip_style(app, chip_background));
    let banner_line = Line::from(vec![
        Span::styled(app.mode_banner_text(), base_style),
        Span::styled(chip_prefix, base_style),
        source_chip,
    ]);
    let banner = Paragraph::new(banner_line).style(base_style);
    f.render_widget(banner, area);
}

fn draw_list(f: &mut Frame, app: &App, area: Rect, palette: &Palette) {
    let visible = app.visible_story_indices();
    let unread_filter = if app.hide_read && !app.bookmarks_view {
        " [unread]"
    } else {
        ""
    };
    let title = if app.bookmarks_view {
        format!(" pincer — Bookmarks ({}) ", app.bookmarks.len())
    } else if app.nav_mode == NavMode::Infinite {
        format!(
            " pincer — {} ({} stories){} ",
            app.feed.label(),
            app.visible_story_count(),
            unread_filter
        )
    } else {
        format!(
            " pincer — {} (page {}){} ",
            app.feed.label(),
            app.page,
            unread_filter
        )
    };
    if visible.is_empty() {
        let msg = if app.bookmarks_view {
            if app.bookmarks.is_empty() {
                "No bookmarks yet. Press s on a story to save it.".to_string()
            } else {
                "No bookmarks available in this view.".to_string()
            }
        } else if app.stories_loading {
            format!("{} Loading stories...", app.spinner_char())
        } else if !app.stories.is_empty() && app.hide_read {
            "All stories are read. Press u to show read stories again.".to_string()
        } else {
            "No stories available. Press r to refresh.".to_string()
        };
        let empty = Paragraph::new(msg)
            .style(Style::default().fg(palette.muted))
            .block(Block::default().borders(Borders::ALL).title(title));
        f.render_widget(empty, area);
        return;
    }

    let inner_width = area.width.saturating_sub(2) as usize;
    let mut items = Vec::with_capacity(visible.len());
    for &index in &visible {
        let s = &app.active_stories()[index];
        let read = app.is_story_read(s);
        let mut spans = Vec::new();
        let mut prefix_width = 0;

        if app.feed.is_mixed() || app.bookmarks_view {
            let (token, color) = match s.feed.source() {
                Some(Source::Lobsters) => ("[L] ", palette.accent),
                Some(Source::HackerNews) => ("[H] ", palette.warning),
                None => ("[?] ", palette.muted),
            };
            spans.push(Span::styled(token, Style::default().fg(color)));
            prefix_width += token.width();
        }
        // Non-color state cues, rendered only when they apply. Reserving blank
        // columns for the common unread/unbookmarked case pushed every
        // headline rightwards for no information.
        let mut state_marker = String::new();
        if read {
            state_marker.push('✓');
        }
        if !app.bookmarks_view && app.is_bookmarked(s) {
            state_marker.push('★');
        }
        if !state_marker.is_empty() {
            state_marker.push(' ');
            prefix_width += state_marker.width();
            spans.push(Span::styled(
                state_marker,
                Style::default().fg(palette.muted),
            ));
        }
        spans.push(Span::styled(
            s.title.as_str(),
            Style::default().fg(if read { palette.muted } else { palette.text }),
        ));

        let mut remaining = inner_width.saturating_sub(prefix_width + s.title.width());

        // Try adding comment count
        let cc_text = format!("  ({}c)", s.comment_count);
        if cc_text.width() <= remaining {
            remaining = remaining.saturating_sub(cc_text.width());
            spans.push(Span::styled(cc_text, Style::default().fg(palette.muted)));
        }

        // Try adding tags
        if !s.tags.is_empty() {
            let tags_str = format!("  [{}]", s.tags.join(","));
            if tags_str.width() <= remaining {
                remaining = remaining.saturating_sub(tags_str.width());
                spans.push(Span::styled(tags_str, Style::default().fg(palette.tag)));
            }
        }

        // Try adding submitter
        let user_text = format!("  by {}", s.submitter_user);
        if user_text.width() <= remaining {
            spans.push(Span::styled(user_text, Style::default().fg(palette.muted)));
        }

        items.push(ListItem::new(Line::from(spans)));
    }

    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title))
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("");

    let mut state = ListState::default();
    state.select(Some(app.selected.min(visible.len() - 1)));
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_article(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let title = if app.article_title.is_empty() {
        " article ".to_string()
    } else {
        format!(" {} ", app.article_title)
    };

    if app.article_loading {
        let loading = Paragraph::new("Loading article...")
            .style(Style::default().fg(palette.muted))
            .block(Block::default().borders(Borders::ALL).title(title));
        f.render_widget(loading, area);
        return;
    }
    if app.article_text_is_empty() {
        let message = "Could not load the article.\n\nPress r to retry, o to open in a browser,\nor Esc to go back.";
        let error = Paragraph::new(message)
            .style(Style::default().fg(palette.warning))
            .block(Block::default().borders(Borders::ALL).title(title));
        f.render_widget(error, area);
        return;
    }

    let viewport_len = area.height.saturating_sub(2).max(1) as usize;
    let scrollbar_visible = app.article_lines_len() > viewport_len;
    let inner_width = area
        .width
        .saturating_sub(2 + if scrollbar_visible { 1 } else { 0 })
        .max(1) as usize;
    app.ensure_article_lines(inner_width);
    app.article_viewport = viewport_len;
    app.clamp_article_scroll();

    let base_style = Style::default().fg(palette.text);
    let match_style = Style::default()
        .fg(palette.text)
        .bg(palette.warning)
        .add_modifier(Modifier::BOLD);
    let lines: Vec<Line> = app
        .article_lines()
        .iter()
        .map(|line| match app.article_active_search.as_deref() {
            Some(query) => highlight_matches(line, query, base_style, match_style),
            None => Line::from(Span::styled(line.clone(), base_style)),
        })
        .collect();

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(title))
        .scroll((app.article_scroll.min(u16::MAX as usize) as u16, 0));
    f.render_widget(paragraph, area);

    if scrollbar_visible {
        let mut scrollbar_state = ScrollbarState::new(app.article_lines_len())
            .position(app.article_scroll)
            .viewport_content_length(viewport_len);
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight),
            area.inner(Margin {
                vertical: 1,
                horizontal: 0,
            }),
            &mut scrollbar_state,
        );
    }
}

/// Builds a line with case-insensitive occurrences of `query` highlighted.
/// Works at character granularity so byte offsets never drift on Unicode
/// case folding.
fn highlight_matches(line: &str, query: &str, base: Style, match_style: Style) -> Line<'static> {
    let query_chars: Vec<char> = query.to_lowercase().chars().collect();
    if query_chars.is_empty() || line.is_empty() {
        return Line::from(Span::styled(line.to_string(), base));
    }
    let indexed: Vec<(usize, char)> = line.char_indices().collect();
    let lower: Vec<char> = indexed
        .iter()
        .map(|(_, ch)| ch.to_lowercase().next().unwrap_or(*ch))
        .collect();

    let mut spans: Vec<Span> = Vec::new();
    let mut index = 0;
    while index < indexed.len() {
        let is_match = index + query_chars.len() <= lower.len()
            && lower[index..index + query_chars.len()] == query_chars[..];
        if is_match {
            let start = indexed[index].0;
            let end = indexed
                .get(index + query_chars.len())
                .map(|(byte, _)| *byte)
                .unwrap_or(line.len());
            spans.push(Span::styled(line[start..end].to_string(), match_style));
            index += query_chars.len();
        } else {
            let start = indexed[index].0;
            let end = indexed
                .get(index + 1)
                .map(|(byte, _)| *byte)
                .unwrap_or(line.len());
            spans.push(Span::styled(line[start..end].to_string(), base));
            index += 1;
        }
    }
    Line::from(spans)
}

fn draw_comments(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let title = if !app.story_detail_title.is_empty() {
        format!(" {} ", app.story_detail_title)
    } else {
        app.current_story()
            .or_else(|| app.selected_story())
            .map(|s| format!(" {} ", s.title))
            .unwrap_or_else(|| " comments ".to_string())
    };

    if app.comments_loading && app.comments.is_empty() {
        let msg = format!("{} Loading comments...", app.spinner_char());
        let loading =
            Paragraph::new(msg).block(Block::default().borders(Borders::ALL).title(title));
        f.render_widget(loading, area);
        return;
    }

    // Inner width available for text once borders are subtracted; used to
    // hard-wrap comment bodies so long lines can't overflow past the right
    // border and corrupt the box-drawing frame.
    let has_scrollbar = !app.comments.is_empty();
    let inner_width = area
        .width
        .saturating_sub(2 + if has_scrollbar { 1 } else { 0 })
        .max(1) as usize;
    app.ensure_wrapped_comments(inner_width, MAX_THREAD_INDENT_LEVEL);

    let content_height = area.height.saturating_sub(2) as usize;
    app.sync_comments_viewport(content_height);

    let Some(layout) = app.comment_layout() else {
        return;
    };
    if layout.spans.is_empty() {
        let msg = if app.active_search.is_some() {
            "No matching comments for current search."
        } else {
            "No comments available for this story."
        };
        let empty = Paragraph::new(msg)
            .style(Style::default().fg(palette.muted))
            .block(Block::default().borders(Borders::ALL).title(title));
        f.render_widget(empty, area);
        return;
    }

    let mut lines: Vec<Line> = Vec::with_capacity(layout.total_lines);
    for span in &layout.spans {
        let actual_index = span.index;
        let c = &app.comments[actual_index];
        let depth_indent = DEPTH_INDENTS[c.depth.min(MAX_THREAD_INDENT_LEVEL)];
        let depth_prefix = if c.depth == 0 { "" } else { "\u{21B3} " };
        let selected = actual_index == app.comment_selected;
        let marker = if selected { "▶ " } else { "  " };
        let row_bg = if selected {
            Some(palette.selected_bg)
        } else {
            None
        };
        let with_row_bg = |mut s: Style| -> Style {
            if let Some(bg) = row_bg {
                s = s.bg(bg);
            }
            s
        };
        let user_style = if selected {
            Style::default()
                .fg(palette.selected_user_fg)
                .bg(palette.selected_user_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            with_row_bg(
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let header = Line::from(vec![
            Span::styled(
                marker,
                with_row_bg(
                    Style::default()
                        .fg(palette.warning)
                        .add_modifier(Modifier::BOLD),
                ),
            ),
            Span::styled(depth_indent, with_row_bg(Style::default())),
            Span::styled(
                depth_prefix,
                with_row_bg(Style::default().fg(palette.muted)),
            ),
            Span::styled(format!(" {} ", c.commenting_user), user_style),
            Span::styled(" ", with_row_bg(Style::default())),
            Span::styled(
                format!("({})", c.score),
                with_row_bg(Style::default().fg(palette.warning)),
            ),
        ]);
        let body_style = if selected {
            with_row_bg(
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Style::default().fg(palette.muted)
        };
        let body_lines: Vec<Line> = app
            .wrapped_comment_lines(actual_index)
            .map(|lines| {
                lines
                    .iter()
                    .map(|line| Line::from(Span::styled(line.as_str(), body_style)))
                    .collect()
            })
            .unwrap_or_default();
        let body_lines = if app.is_comment_collapsed(actual_index) {
            vec![Line::from(Span::styled(
                format!("{depth_indent}  [collapsed]"),
                body_style.fg(palette.muted),
            ))]
        } else {
            body_lines
        };

        let mut block = vec![header];
        block.extend(body_lines);
        block.push(Line::from(""));
        if selected {
            for line in block.iter_mut() {
                line.style = line.style.bg(palette.selected_bg);
            }
        }
        lines.append(&mut block);
    }

    let total = lines.len();
    let start = app
        .comments_scroll()
        .min(total.saturating_sub(content_height.max(1)));
    let end = (start + content_height).min(total);
    let window: Vec<Line> = lines.drain(start..end).collect();

    let block = Block::default().borders(Borders::ALL).title(title);
    if content_height > 0 {
        // Ratatui never clears the buffer; stale rows would linger when
        // scrolling back up from the end of the content.
        f.render_widget(
            Clear,
            area.inner(Margin {
                vertical: 1,
                horizontal: 1,
            }),
        );
    }
    f.render_widget(Paragraph::new(window).block(block), area);

    if has_scrollbar && total > 0 {
        let mut scrollbar_state = ScrollbarState::new(total)
            .position(start)
            .viewport_content_length(content_height.max(1));
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight),
            area.inner(Margin {
                vertical: 1,
                horizontal: 0,
            }),
            &mut scrollbar_state,
        );
    }
}

fn draw_status(f: &mut Frame, app: &App, area: Rect, palette: &Palette) {
    let mut help = match app.current_view() {
        View::List => {
            "j/k move • enter=comments • s=save • u=unread • B=saved • 1-5/tab=feed • [ ] pgup/pgdn=page • r F5=refresh • m=mode • ? F1=help"
        }
        View::Comments => {
            "j/k move • [ ] pgup/pgdn=page • /=search • n=next match • H=high-score • z=collapse • c=comment link • b=open thread • esc=back"
        }
        View::Article => {
            "j/k scroll • / search • n next match • g/G top/bottom • pgup/pgdn=page • o=open in browser • r=reload • esc=back"
        }
    }
    .to_string();
    let mut hint = String::new();
    if app.is_search_mode() {
        help = format!("SEARCH: {} (Enter apply, Esc cancel)", app.search_input);
        hint = "Recovery: Esc cancels search.".to_string();
    } else if app.is_help_visible() {
        hint = "Recovery: Press ? or Esc to close help.".to_string();
    } else if app.comments_loading {
        hint = "Loading comments… wait or press Esc to return.".to_string();
    } else if app.stories_loading {
        hint = "Loading stories… please wait.".to_string();
    } else if app.status.to_ascii_lowercase().contains("error") {
        hint = "Recovery: press r to retry. Esc returns to list.".to_string();
    }
    let status_lower = app.status.to_ascii_lowercase();
    let status = &app.status;
    // Fixed-width score indicator so status line doesn't jump
    let score_str;
    let score_part = if let Some(s) = app.selected_story() {
        if matches!(app.current_view(), View::List) {
            score_str = format!("score:{:>4}  ", s.score);
            &score_str[..]
        } else {
            "              "
        }
    } else {
        "              "
    };
    let mut status_text = format!("{}{}", score_part, status.trim());
    if app.profiling_enabled {
        let last_load = app
            .last_comments_load_ms
            .map(|v| format!("{v}ms"))
            .unwrap_or_else(|| "n/a".to_string());
        status_text = format!(
            "{status_text} | frames={} last_load={last_load}",
            app.frame_count
        );
    }
    let state_prefix = if status_lower.contains("error") {
        "[ERROR]"
    } else if app.comments_loading || app.stories_loading || app.status.starts_with("Loading") {
        "[LOADING]"
    } else {
        "[INFO]"
    };
    let spinner = if app.comments_loading || app.stories_loading || app.background_refreshing {
        format!(" {} ", app.spinner_char())
    } else {
        String::new()
    };
    let view_badges = if app.bookmarks_view {
        " [SAVED]"
    } else if app.hide_read {
        " [UNREAD]"
    } else {
        ""
    };
    let source_token = if app.bookmarks_view {
        "SRC:*"
    } else {
        match app.feed.source() {
            Some(Source::Lobsters) => "SRC:L",
            Some(Source::HackerNews) => "SRC:H",
            None => "SRC:A",
        }
    };
    let status_line =
        format!("{state_prefix} [{source_token}]{view_badges}{spinner} {status_text}");
    let help_line = if hint.is_empty() {
        help
    } else {
        format!("{help} | {hint}")
    };
    let text = format!("{status_line}\n{help_line}");
    let p = Paragraph::new(text).style(Style::default().fg(palette.muted));
    f.render_widget(p, area);
}

fn draw_help_overlay(f: &mut Frame, palette: &Palette) {
    f.render_widget(Clear, f.area());

    let area = centered_rect(80, 70, f.area());
    let help = "Help\n\nList: j/k/arrows, g/G/Home/End, 1-5 feeds, Tab, r/F5, [/] PageUp/PageDown, Enter\n      a article, s bookmark, u unread only, B saved stories, o link, b thread\nComments: j/k/arrows, g/G/Home/End, [/] PageUp/PageDown=page, / F3=search, n F4=next, H high-score, z collapse, c permalink\nArticle: j/k scroll, g/G/Home/End, PageUp/PageDown/space=page, / search, n next, r reload, o browser\nGlobal: m toggle mode, p profiling, ? F1=help, q quit, Esc back\nTheme: config ui.theme = dark | light | ansi";
    let panel = Paragraph::new(help).block(
        Block::default()
            .title(" Keybindings ")
            .borders(Borders::ALL)
            .style(Style::default().bg(palette.overlay_bg).fg(palette.text)),
    );
    f.render_widget(panel, area);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}
