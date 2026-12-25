use super::overlays::centered_rect;
use super::theme::{
    progress_bar_string, rounded_block, story_domain, style_code_block_line, style_rich_line,
    Palette,
};
use super::MAX_ARTICLE_READ_WIDTH;
use crate::app::{App, ArticleDisplayRow, ArticleImageState, Overlay};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
    Frame,
};
use ratatui_image::{
    sliced::{SignedPosition, SlicedImage},
    Image,
};

pub(super) fn draw_article(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let title_text = if app.article_title.is_empty() {
        " article ".to_string()
    } else {
        format!(" {} ", app.article_title)
    };
    let title_line = Line::from(Span::styled(
        title_text,
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    ));

    if app.article_loading {
        let loading = Paragraph::new(format!("{} Loading article...", app.spinner_char()))
            .style(Style::default().fg(palette.warning))
            .block(rounded_block(palette).title(title_line));
        f.render_widget(loading, area);
        return;
    }
    if app.article_text_is_empty() {
        let mut lines = vec![Line::from(Span::styled(
            "Could not load the article.",
            Style::default()
                .fg(palette.warning)
                .add_modifier(Modifier::BOLD),
        ))];
        if let Some(reason) = app.article_error.as_deref() {
            let clean = reason
                .strip_prefix("Error loading article: ")
                .unwrap_or(reason)
                .trim();
            if !clean.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    clean.to_string(),
                    Style::default().fg(palette.text),
                )));
            }
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Press r to retry, o to open in a browser,",
            Style::default().fg(palette.muted),
        )));
        lines.push(Line::from(Span::styled(
            "or Esc to go back.",
            Style::default().fg(palette.muted),
        )));
        let error = Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(rounded_block(palette).title(title_line));
        f.render_widget(error, area);
        return;
    }

    let viewport_len = area.height.saturating_sub(2).max(1) as usize;
    // Always reserve 1 column for the scrollbar gutter so `read_width` stays
    // stable across frames and never double-wraps text or double-encodes
    // inline images at widths <= 88.
    let usable_width = area.width.saturating_sub(3).max(1) as usize;
    let read_width = usable_width.clamp(1, MAX_ARTICLE_READ_WIDTH);
    app.ensure_article_lines(read_width);
    let scrollbar_visible = app.article_lines_len() > viewport_len;
    app.article_viewport = viewport_len;
    app.clamp_article_scroll();

    // Build top-right metadata pill (domain · ~X min read · N imgs)
    let mut meta_spans: Vec<Span> = Vec::new();
    let domain = app
        .current_story()
        .or_else(|| app.selected_story())
        .and_then(|s| story_domain(&s.url));
    let read_mins = app.article_estimated_read_minutes();
    let img_count = app.article_images.len();
    if domain.is_some() || read_mins.is_some() || img_count > 0 {
        meta_spans.push(Span::raw(" "));
        let mut need_sep = false;
        if let Some(ref dom) = domain {
            meta_spans.push(Span::styled(
                dom.clone(),
                Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC),
            ));
            need_sep = true;
        }
        if let Some(mins) = read_mins {
            if need_sep {
                meta_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            }
            meta_spans.push(Span::styled(
                format!("~{mins} min read"),
                Style::default().fg(palette.accent),
            ));
            need_sep = true;
        }
        if img_count > 0 {
            if need_sep {
                meta_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            }
            let img_label = if img_count == 1 {
                "1 img".to_string()
            } else {
                format!("{img_count} imgs")
            };
            meta_spans.push(Span::styled(
                img_label,
                Style::default().fg(if app.can_render_pixel_images() {
                    palette.warning
                } else {
                    palette.muted
                }),
            ));
        }
        meta_spans.push(Span::raw(" "));
    }

    // Build bottom-right reading progress pill with dynamic remaining read time
    let total_lines = app.article_lines_len();
    let max_scroll = total_lines.saturating_sub(viewport_len);
    let pct = (app.article_scroll.min(max_scroll) * 100)
        .checked_div(max_scroll)
        .map(|v| v.min(100))
        .unwrap_or(100);
    let bar = progress_bar_string(pct, 100, 8);
    let eta_suffix = if pct >= 100 {
        " · done ".to_string()
    } else if let Some(total_mins) = read_mins {
        let rem_mins = ((total_mins * (100 - pct)).div_ceil(100)).max(1);
        format!(" · ~{rem_mins}m left ")
    } else {
        " ".to_string()
    };
    let progress_line = Line::from(vec![
        Span::styled(format!(" {bar} "), Style::default().fg(palette.accent)),
        Span::styled(format!("{pct:>3}%"), Style::default().fg(palette.muted)),
        Span::styled(eta_suffix, Style::default().fg(palette.border)),
    ])
    .right_aligned();

    let mut block = rounded_block(palette)
        .title(title_line)
        .title_bottom(progress_line);
    if !meta_spans.is_empty() && area.width >= 56 {
        block = block.title(Line::from(meta_spans).right_aligned());
    }

    let inner = block.inner(area);
    f.render_widget(block, area);

    // Center the reading column horizontally when the terminal is wider than
    // the comfortable line measure.
    let content_area = if inner.width as usize > read_width + 2 {
        let extra =
            (inner.width as usize).saturating_sub(read_width + usize::from(scrollbar_visible));
        let left_pad = (extra / 2) as u16;
        Rect {
            x: inner.x.saturating_add(left_pad),
            y: inner.y,
            width: (read_width as u16).min(inner.width.saturating_sub(left_pad)),
            height: inner.height,
        }
    } else {
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width.saturating_sub(u16::from(scrollbar_visible)),
            height: inner.height,
        }
    };

    // Render a sleek 2-row hero metadata band at scroll top that naturally
    // disappears as soon as the user scrolls into the article body.
    let show_hero = app.article_scroll == 0 && content_area.height >= 12;
    let hero_rows = if show_hero { 2usize } else { 0usize };
    let body_viewport = viewport_len.saturating_sub(hero_rows).max(1);

    let start = app.article_scroll.min(total_lines);
    let end = (start + body_viewport).min(total_lines);
    let base_style = Style::default().fg(palette.text);
    let match_style = Style::default()
        .fg(palette.chip_fg)
        .bg(palette.warning)
        .add_modifier(Modifier::BOLD);

    let mut visible_lines: Vec<Line> = Vec::with_capacity(hero_rows + end.saturating_sub(start));
    if show_hero {
        let words = app.article_word_count();
        let link_count = app.article_links.len();
        let mut hero_spans: Vec<Span> = Vec::new();
        let mut need_sep = false;
        if let Some(ref dom) = domain {
            hero_spans.push(Span::styled(
                dom.clone(),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ));
            need_sep = true;
        }
        if words > 0 {
            if need_sep {
                hero_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            }
            hero_spans.push(Span::styled(
                format!("{words} words"),
                Style::default().fg(palette.muted),
            ));
            need_sep = true;
        }
        if let Some(mins) = read_mins {
            if need_sep {
                hero_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            }
            hero_spans.push(Span::styled(
                format!("~{mins} min read"),
                Style::default().fg(palette.muted),
            ));
            need_sep = true;
        }
        if img_count > 0 {
            if need_sep {
                hero_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            }
            hero_spans.push(Span::styled(
                if img_count == 1 {
                    "1 img".to_string()
                } else {
                    format!("{img_count} imgs")
                },
                Style::default().fg(palette.warning),
            ));
            need_sep = true;
        }
        if link_count > 0 {
            if need_sep {
                hero_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            }
            hero_spans.push(Span::styled(
                if link_count == 1 {
                    "1 link".to_string()
                } else {
                    format!("{link_count} links")
                },
                Style::default().fg(palette.link),
            ));
        }
        let rule_w = (content_area.width as usize).min(read_width);
        visible_lines.push(Line::from(hero_spans));
        visible_lines.push(Line::from(Span::styled(
            "─".repeat(rule_w),
            Style::default().fg(palette.border),
        )));
    }

    // Track fenced code blocks (` ``` `) across lines preceding the viewport.
    let mut in_code_fence = false;
    for row in &app.article_rows()[..start] {
        if let ArticleDisplayRow::Text(line) = row {
            if line.trim_start().starts_with("```") {
                in_code_fence = !in_code_fence;
            }
        }
    }

    let mut visible_images: Vec<(usize, i16)> = Vec::new();
    for (vis_row, row) in app.article_rows()[start..end].iter().enumerate() {
        match row {
            ArticleDisplayRow::Text(line) => {
                let trimmed = line.trim_start();
                if trimmed.starts_with("```") {
                    in_code_fence = !in_code_fence;
                    let lang = trimmed.trim_start_matches('`').trim();
                    let fence_label = if in_code_fence && !lang.is_empty() {
                        format!("─── {lang} ───")
                    } else {
                        "───────────".to_string()
                    };
                    visible_lines.push(Line::from(Span::styled(
                        fence_label,
                        Style::default().fg(palette.border),
                    )));
                    continue;
                }
                let is_indented_code = !trimmed.is_empty()
                    && (line.starts_with("    ") || line.starts_with('\t'))
                    && !trimmed.starts_with("- ")
                    && !trimmed.starts_with("* ")
                    && !trimmed.starts_with("• ");
                if in_code_fence || is_indented_code {
                    visible_lines.push(style_code_block_line(
                        line,
                        app.article_active_search.as_deref(),
                        match_style,
                        palette,
                    ));
                } else {
                    visible_lines.push(style_rich_line(
                        line,
                        base_style,
                        None,
                        app.article_active_search.as_deref(),
                        match_style,
                        palette,
                    ));
                }
            }
            ArticleDisplayRow::ImageBody {
                image_idx,
                row_in_image,
            } => {
                visible_lines.push(Line::from(""));
                if !visible_images.iter().any(|(idx, _)| idx == image_idx) {
                    let top_y = (vis_row + hero_rows) as i16 - *row_in_image as i16;
                    visible_images.push((*image_idx, top_y));
                }
            }
            ArticleDisplayRow::ImageCaption { image_idx } => {
                visible_lines.push(build_image_caption_line(app, *image_idx, palette));
            }
            ArticleDisplayRow::ImagePlaceholder { image_idx } => {
                visible_lines.push(build_image_placeholder_line(app, *image_idx, palette));
            }
        }
    }

    f.render_widget(Paragraph::new(visible_lines), content_area);

    // Render native/halfblock sliced images inline when no modal overlay is on top.
    if app.can_render_pixel_images() && app.active_overlay() == Overlay::None {
        for (image_idx, top_y) in visible_images {
            if let Some(ArticleImageState::Loaded {
                inline: Some(sliced),
                ..
            }) = app.article_image_states.get(image_idx)
            {
                let img_w = sliced.size().width;
                let x_pos = ((content_area.width.saturating_sub(img_w)) / 2) as i16;
                f.render_widget(
                    SlicedImage::new(sliced, SignedPosition::from((x_pos, top_y))),
                    content_area,
                );
            }
        }
    }

    if scrollbar_visible {
        let mut scrollbar_state = ScrollbarState::new(total_lines)
            .position(app.article_scroll)
            .viewport_content_length(viewport_len);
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

fn build_image_caption_line(app: &App, image_idx: usize, palette: &Palette) -> Line<'static> {
    let alt = app
        .article_images
        .get(image_idx)
        .map(|i| i.alt.as_str())
        .unwrap_or("");
    let num = image_idx + 1;
    let mut spans = vec![
        Span::styled("  ▸ ", Style::default().fg(palette.accent)),
        Span::styled(
            format!("Figure {num}"),
            Style::default()
                .fg(palette.muted)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if !alt.is_empty() {
        spans.push(Span::styled(
            format!(": {alt}"),
            Style::default()
                .fg(palette.muted)
                .add_modifier(Modifier::ITALIC),
        ));
    }
    spans.push(Span::styled(
        "  [i: fullscreen]",
        Style::default().fg(palette.border),
    ));
    Line::from(spans)
}

fn build_image_placeholder_line(app: &App, image_idx: usize, palette: &Palette) -> Line<'static> {
    let alt = app
        .article_images
        .get(image_idx)
        .map(|i| i.alt.as_str())
        .unwrap_or("");
    let num = image_idx + 1;
    let label = if alt.is_empty() {
        format!("Image {num}")
    } else {
        format!("Image {num}: {alt}")
    };

    match app.article_image_states.get(image_idx) {
        Some(ArticleImageState::Loading) => Line::from(vec![
            Span::styled(
                format!("  {} ", app.spinner_char()),
                Style::default()
                    .fg(palette.warning)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("Loading {label}…"),
                Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC),
            ),
        ]),
        Some(ArticleImageState::Failed(err)) => Line::from(vec![
            Span::styled("  [", Style::default().fg(palette.border)),
            Span::styled(label, Style::default().fg(palette.muted)),
            Span::styled(
                format!(" — unavailable: {err}]"),
                Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC),
            ),
        ]),
        _ => Line::from(vec![
            Span::styled("  [", Style::default().fg(palette.border)),
            Span::styled(
                label,
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("]", Style::default().fg(palette.border)),
            Span::styled(
                "  (i: lightbox · I: toggle)",
                Style::default().fg(palette.muted),
            ),
        ]),
    }
}

pub(super) fn draw_image_lightbox(f: &mut Frame, app: &mut App, palette: &Palette) {
    if app.article_images.is_empty() {
        return;
    }
    let idx = app
        .image_lightbox_index
        .min(app.article_images.len().saturating_sub(1));
    let total = app.article_images.len();
    let img_meta = app.article_images[idx].clone();

    let area = centered_rect(92, 88, f.area());
    f.render_widget(Clear, area);

    let mut title_spans = vec![Span::styled(
        format!(" Image {}/{} ", idx + 1, total),
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    )];
    if !img_meta.alt.is_empty() {
        title_spans.push(Span::styled("— ", Style::default().fg(palette.border)));
        title_spans.push(Span::styled(
            format!("{} ", img_meta.alt),
            Style::default().fg(palette.text),
        ));
    }

    let proto_badge = Line::from(Span::styled(
        format!(" {} ", app.image_protocol_label()),
        Style::default()
            .fg(palette.warning)
            .add_modifier(Modifier::BOLD),
    ))
    .right_aligned();

    let bottom_hints = Line::from(vec![
        Span::styled(
            " ←/→ ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("prev/next · ", Style::default().fg(palette.muted)),
        Span::styled(
            "o",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" browser · ", Style::default().fg(palette.muted)),
        Span::styled(
            "i/Esc",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" close ", Style::default().fg(palette.muted)),
    ])
    .right_aligned();

    let block = rounded_block(palette)
        .title(Line::from(title_spans))
        .title(proto_badge)
        .title_bottom(bottom_hints)
        .style(Style::default().bg(palette.overlay_bg).fg(palette.text));

    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.width < 4 || inner.height < 3 {
        return;
    }

    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);
    let img_slot = layout[0];
    let footer_slot = layout[1];

    let can_render = app.can_render_pixel_images();
    if can_render {
        app.ensure_lightbox_protocol(idx, img_slot.width, img_slot.height);
    }

    let mut dims_hint = String::new();
    match app.article_image_states.get(idx) {
        Some(ArticleImageState::Loaded {
            image, lightbox, ..
        }) => {
            dims_hint = format!("{}×{}px", image.width(), image.height());
            if can_render {
                if let Some(proto) = lightbox {
                    let sz = proto.size();
                    let pad_x = img_slot.width.saturating_sub(sz.width) / 2;
                    let pad_y = img_slot.height.saturating_sub(sz.height) / 2;
                    let centered = Rect {
                        x: img_slot.x + pad_x,
                        y: img_slot.y + pad_y,
                        width: sz.width.min(img_slot.width),
                        height: sz.height.min(img_slot.height),
                    };
                    f.render_widget(Image::new(proto), centered);
                }
            } else {
                let info = Paragraph::new(vec![
                    Line::from(Span::styled(
                        "Pixel images are disabled in ANSI / high-contrast / text-only mode.",
                        Style::default().fg(palette.warning),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        format!("Dimensions: {dims_hint}"),
                        Style::default().fg(palette.muted),
                    )),
                    Line::from(Span::styled(
                        format!("URL: {}", img_meta.url),
                        Style::default()
                            .fg(palette.link)
                            .add_modifier(Modifier::UNDERLINED),
                    )),
                ])
                .wrap(Wrap { trim: false })
                .style(Style::default().bg(palette.overlay_bg));
                f.render_widget(info, img_slot);
            }
        }
        Some(ArticleImageState::Loading) | Some(ArticleImageState::Pending) => {
            let msg = Paragraph::new(format!(
                "\n  {} Loading image {}/{}…",
                app.spinner_char(),
                idx + 1,
                total
            ))
            .style(Style::default().fg(palette.warning).bg(palette.overlay_bg));
            f.render_widget(msg, img_slot);
        }
        Some(ArticleImageState::Failed(err)) => {
            let msg = Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    format!("  Could not load image: {err}"),
                    Style::default().fg(palette.hot),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "  Press o to open this image in your browser.",
                    Style::default().fg(palette.muted),
                )),
            ])
            .wrap(Wrap { trim: false })
            .style(Style::default().bg(palette.overlay_bg));
            f.render_widget(msg, img_slot);
        }
        None => {}
    }

    let url_bar = Line::from(vec![
        Span::styled(" ", Style::default().bg(palette.overlay_bg)),
        if !dims_hint.is_empty() {
            Span::styled(
                format!("{dims_hint} · "),
                Style::default().fg(palette.accent).bg(palette.overlay_bg),
            )
        } else {
            Span::raw("")
        },
        Span::styled(
            img_meta.url,
            Style::default()
                .fg(palette.muted)
                .bg(palette.overlay_bg)
                .add_modifier(Modifier::ITALIC),
        ),
    ]);
    f.render_widget(
        Paragraph::new(url_bar).style(Style::default().bg(palette.overlay_bg)),
        footer_slot,
    );
}
