use super::theme::{progress_bar_string, rounded_block, style_rich_line, Palette};
use super::{BODY_INDENTS, MAX_THREAD_INDENT_LEVEL};
use crate::app::App;
use ratatui::{
    layout::{Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
    Frame,
};

fn push_body_rails<'a>(
    spans: &mut Vec<Span<'a>>,
    depth: usize,
    selected: bool,
    row_bg: Option<Color>,
    palette: &Palette,
) {
    let with_bg = |mut s: Style| -> Style {
        if let Some(bg) = row_bg {
            s = s.bg(bg);
        }
        s
    };
    let lead = if selected { "▎ " } else { "  " };
    let lead_style = if selected {
        with_bg(Style::default().fg(palette.selected_bar))
    } else {
        with_bg(Style::default())
    };
    spans.push(Span::styled(lead, lead_style));
    for level in 0..depth {
        spans.push(Span::styled(
            "│ ",
            with_bg(Style::default().fg(palette.rail_color(level))),
        ));
    }
}

pub(super) fn draw_comments(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let story_title = if !app.story_detail_title.is_empty() {
        format!(" {} ", app.story_detail_title)
    } else {
        app.current_story()
            .or_else(|| app.selected_story())
            .map(|s| format!(" {} ", s.title))
            .unwrap_or_else(|| " comments ".to_string())
    };
    let source_accent = palette.source_color(app.feed.source(), app.is_bookmarks_view());
    let title_line = Line::from(Span::styled(
        story_title,
        Style::default()
            .fg(source_accent)
            .add_modifier(Modifier::BOLD),
    ));

    if app.comments_loading && app.comments.is_empty() {
        let msg = format!("{} Loading comments...", app.spinner_char());
        let loading = Paragraph::new(msg)
            .style(Style::default().fg(palette.warning))
            .block(rounded_block(palette).title(title_line));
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
            .wrap(Wrap { trim: false })
            .style(Style::default().fg(palette.muted))
            .block(rounded_block(palette).title(title_line));
        f.render_widget(empty, area);
        return;
    }

    let op_username = app
        .current_story()
        .or_else(|| app.selected_story())
        .map(|s| s.submitter_user.clone())
        .filter(|u| !u.is_empty());

    let match_style = Style::default()
        .fg(palette.chip_fg)
        .bg(palette.warning)
        .add_modifier(Modifier::BOLD);

    let total = layout.total_lines;
    let start = app
        .comments_scroll()
        .min(total.saturating_sub(content_height.max(1)));
    let end = (start + content_height).min(total);

    let mut window: Vec<Line> = Vec::with_capacity(end.saturating_sub(start));
    for (span_pos, span) in layout.spans.iter().enumerate() {
        let block_start = span.start;
        let block_end = span.start + span.block_lines();
        if block_end <= start {
            continue;
        }
        if block_start >= end {
            break;
        }
        let actual_index = span.index;
        let c = &app.comments[actual_index];
        let depth = c.depth.min(MAX_THREAD_INDENT_LEVEL);
        let next_depth = layout
            .spans
            .get(span_pos + 1)
            .and_then(|next| app.comments.get(next.index))
            .map(|nc| nc.depth.min(MAX_THREAD_INDENT_LEVEL));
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

        let mut header_spans: Vec<Span> = Vec::new();
        header_spans.push(Span::styled(
            marker,
            with_row_bg(
                Style::default()
                    .fg(palette.warning)
                    .add_modifier(Modifier::BOLD),
            ),
        ));
        if depth > 0 {
            for level in 0..(depth - 1) {
                header_spans.push(Span::styled(
                    "│ ",
                    with_row_bg(Style::default().fg(palette.rail_color(level))),
                ));
            }
            let connector = if next_depth.is_none_or(|nd| nd < depth) {
                "└─"
            } else {
                "├─"
            };
            header_spans.push(Span::styled(
                connector,
                with_row_bg(Style::default().fg(palette.rail_color(depth - 1))),
            ));
        }
        header_spans.push(Span::styled(format!(" {} ", c.commenting_user), user_style));
        if op_username.as_deref() == Some(c.commenting_user.as_str()) {
            header_spans.push(Span::styled(" ", with_row_bg(Style::default())));
            header_spans.push(Span::styled(
                " OP ",
                Style::default()
                    .fg(palette.op_fg)
                    .bg(palette.op_bg)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        header_spans.push(Span::styled(" ", with_row_bg(Style::default())));
        header_spans.push(Span::styled(
            format!("({})", c.score),
            with_row_bg(palette.score_style(c.score)),
        ));
        let header = Line::from(header_spans);

        let body_style = if selected {
            with_row_bg(Style::default().fg(palette.text))
        } else if c.is_deleted {
            Style::default()
                .fg(palette.muted)
                .add_modifier(Modifier::ITALIC)
        } else {
            Style::default().fg(palette.muted)
        };

        let body_indent = BODY_INDENTS[depth];
        let is_collapsed = app.is_comment_collapsed(actual_index);
        let body_count = if is_collapsed {
            1
        } else {
            app.wrapped_comment_lines(actual_index)
                .map(|w| w.len())
                .unwrap_or(0)
        };
        let total_rows = 1 + body_count + 1;
        let slice_start = start.saturating_sub(block_start);
        let slice_end = end.saturating_sub(block_start).min(total_rows);
        if slice_start >= slice_end {
            continue;
        }
        let apply_sel = |mut line: Line<'static>| -> Line<'static> {
            if selected {
                line.style = line.style.bg(palette.selected_bg);
            }
            line
        };
        if slice_start == 0 {
            window.push(apply_sel(header));
        }
        let body_start = slice_start.saturating_sub(1);
        let body_end = slice_end.saturating_sub(1).min(body_count);
        if body_start < body_end {
            if is_collapsed {
                let reply_count = app.comment_reply_count(actual_index);
                let suffix = match reply_count {
                    0 => String::new(),
                    1 => " (+1 reply)".to_string(),
                    n => format!(" (+{n} replies)"),
                };
                let mut collapsed_spans: Vec<Span> = Vec::new();
                push_body_rails(&mut collapsed_spans, depth, selected, row_bg, palette);
                collapsed_spans.push(Span::styled(
                    format!(" ▸ [collapsed]{suffix} "),
                    Style::default()
                        .fg(palette.warning)
                        .bg(palette.ribbon_bg)
                        .add_modifier(Modifier::BOLD),
                ));
                window.push(apply_sel(Line::from(collapsed_spans)));
            } else if let Some(wrapped) = app.wrapped_comment_lines(actual_index) {
                for raw_line in &wrapped[body_start..body_end] {
                    let content = raw_line.strip_prefix(body_indent).unwrap_or(raw_line);
                    let mut row_spans: Vec<Span> = Vec::new();
                    push_body_rails(&mut row_spans, depth, selected, row_bg, palette);
                    let rich = style_rich_line(
                        content,
                        body_style,
                        row_bg,
                        app.active_search.as_deref(),
                        match_style,
                        palette,
                    );
                    row_spans.extend(rich.spans);
                    window.push(apply_sel(Line::from(row_spans)));
                }
            }
        }
        if slice_end == total_rows {
            if next_depth == Some(0) {
                let divider_len = inner_width.saturating_sub(4).clamp(8, 72);
                window.push(Line::from(Span::styled(
                    format!("  {}", "╌".repeat(divider_len)),
                    Style::default().fg(palette.border),
                )));
            } else {
                window.push(apply_sel(Line::from("")));
            }
        }
    }

    let mut block = rounded_block(palette).title(title_line);

    // Top-right progressive loading gauge while streaming HN comments
    if app.comments_loading {
        let loaded = app.comments.len();
        let progress_badge = if let Some(expected) = app.comments_expected_total {
            let expected = expected.max(loaded);
            let bar = progress_bar_string(loaded, expected, 8);
            Line::from(vec![
                Span::styled(
                    format!(" {} {loaded}/{expected} ", app.spinner_char()),
                    Style::default()
                        .fg(palette.warning)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{bar} "), Style::default().fg(palette.accent)),
            ])
            .right_aligned()
        } else {
            Line::from(Span::styled(
                format!(" {} {loaded} loaded… ", app.spinner_char()),
                Style::default()
                    .fg(palette.warning)
                    .add_modifier(Modifier::BOLD),
            ))
            .right_aligned()
        };
        block = block.title(progress_badge);
    }

    // Bottom-right comment position counter
    let pos_label = layout
        .selected
        .map(|pos| format!(" {}/{} comments ", pos + 1, layout.spans.len()))
        .unwrap_or_else(|| format!(" {} comments ", layout.spans.len()));
    block = block.title_bottom(
        Line::from(Span::styled(pos_label, Style::default().fg(palette.muted))).right_aligned(),
    );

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
