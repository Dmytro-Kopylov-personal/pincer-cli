use crate::api::Source;
use crate::app::{App, NavMode, View};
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
}

impl Palette {
    fn from_app(app: &App) -> Self {
        if app.high_contrast {
            Self {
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
            }
        } else {
            Self {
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
            }
        }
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
    let source_chip = match app.feed.source() {
        Source::Lobsters => Span::styled(
            " [L] LOBSTERS ",
            if app.high_contrast {
                Style::default().fg(Color::Black).bg(Color::White)
            } else {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            },
        ),
        Source::HackerNews => Span::styled(
            " [H] HN ",
            if app.high_contrast {
                Style::default().fg(Color::Black).bg(Color::White)
            } else {
                Style::default().fg(Color::Black).bg(Color::Yellow)
            },
        ),
    };
    let banner_line = Line::from(vec![
        Span::styled(app.mode_banner_text(), base_style),
        Span::styled(" SOURCE ", base_style),
        source_chip,
    ]);
    let banner = Paragraph::new(banner_line).style(base_style);
    f.render_widget(banner, area);
}

fn draw_list(f: &mut Frame, app: &App, area: Rect, palette: &Palette) {
    let title = if app.nav_mode == NavMode::Infinite {
        format!(
            " pincer — {} ({} stories) ",
            app.feed.label(),
            app.stories.len()
        )
    } else {
        format!(" pincer — {} (page {}) ", app.feed.label(), app.page)
    };
    if app.stories.is_empty() {
        let msg = if app.stories_loading {
            format!("{} Loading stories...", app.spinner_char())
        } else {
            "No stories available. Press r to refresh.".to_string()
        };
        let empty = Paragraph::new(msg)
            .style(Style::default().fg(palette.muted))
            .block(Block::default().borders(Borders::ALL).title(title));
        f.render_widget(empty, area);
        return;
    }

    let len = app.stories.len();
    let inner_width = area.width.saturating_sub(2) as usize;
    let mut items = Vec::with_capacity(len);
    for s in &app.stories {
        let mut spans = vec![Span::styled(
            s.title.as_str(),
            Style::default().fg(palette.text),
        )];

        let mut remaining = inner_width.saturating_sub(s.title.len());

        // Try adding comment count
        let cc_text = format!("  ({}c)", s.comment_count);
        if cc_text.len() <= remaining {
            remaining = remaining.saturating_sub(cc_text.len());
            spans.push(Span::styled(cc_text, Style::default().fg(palette.muted)));
        }

        // Try adding tags
        if !s.tags.is_empty() {
            let tags_str = format!("  [{}]", s.tags.join(","));
            if tags_str.len() <= remaining {
                remaining = remaining.saturating_sub(tags_str.len());
                spans.push(Span::styled(tags_str, Style::default().fg(palette.tag)));
            }
        }

        // Try adding submitter
        let user_text = format!("  by {}", s.submitter_user);
        if user_text.len() <= remaining {
            spans.push(Span::styled(user_text, Style::default().fg(palette.muted)));
        }

        items.push(ListItem::new(Line::from(spans)));
    }

    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title))
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("");

    let mut state = ListState::default();
    state.select(Some(app.selected));
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_comments(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let title = if !app.story_detail_title.is_empty() {
        format!(" {} ", app.story_detail_title)
    } else {
        app.selected_story()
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
            "j/k move \u{2022} enter=comments \u{2022} o=open link \u{2022} tab=switch feed \u{2022} [ ] pgup/pgdn=page \u{2022} r F5=refresh \u{2022} m=mode \u{2022} ? F1=help \u{2022} q=quit"
        }
        View::Comments => {
            "j/k move • [ ] pgup/pgdn=page • /=search • n=next match • H=high-score • z=collapse • c=comment link • b=open thread • esc=back"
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
    let source_token = match app.feed.source() {
        Source::Lobsters => "SRC:L",
        Source::HackerNews => "SRC:H",
    };
    let status_line = format!("{state_prefix} [{source_token}]{spinner} {status_text}");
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
    let help = "Help\n\nList: j/k/arrows, g/G/Home/End, Tab, r/F5, [/] PageUp/PageDown, Enter\nComments: j/k/arrows, g/G/Home/End, [/] PageUp/PageDown=page, / F3=search, n F4=next, H high-score, z collapse, c permalink\nGlobal: o open story, b open thread, m toggle mode, p profiling, ? F1=help, q quit, Esc back";
    let panel = Paragraph::new(help).block(
        Block::default()
            .title(" Keybindings ")
            .borders(Borders::ALL)
            .style(Style::default().bg(Color::Rgb(17, 21, 28)).fg(palette.text)),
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
