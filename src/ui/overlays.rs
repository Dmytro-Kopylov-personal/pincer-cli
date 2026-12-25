use super::theme::{rounded_block, Palette};
use crate::app::{App, StatusLevel};
use crate::config::Theme;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, List, ListItem, ListState, Paragraph},
    Frame,
};
use unicode_width::UnicodeWidthStr;

pub(super) fn draw_link_picker(f: &mut Frame, app: &App, palette: &Palette) {
    if app.link_picker_links.is_empty() {
        return;
    }
    let area = centered_rect(82, 70, f.area());
    f.render_widget(Clear, area);

    let total = app.link_picker_links.len();
    let selected = app.link_picker_selected.min(total.saturating_sub(1));

    let title_line = Line::from(vec![
        Span::styled(
            format!(" {} ", app.link_picker_title),
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({}/{total}) ", selected + 1),
            Style::default().fg(palette.muted),
        ),
    ]);

    let bottom_line = Line::from(vec![
        Span::styled(
            " Enter/o ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("browser · ", Style::default().fg(palette.muted)),
        Span::styled(
            "a ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("read in-app · ", Style::default().fg(palette.muted)),
        Span::styled(
            "y ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("copy · ", Style::default().fg(palette.muted)),
        Span::styled(
            "L/Esc ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("close ", Style::default().fg(palette.muted)),
    ])
    .right_aligned();

    let block = rounded_block(palette)
        .title(title_line)
        .title_bottom(bottom_line)
        .style(Style::default().bg(palette.overlay_bg).fg(palette.text));

    let inner_width = area.width.saturating_sub(2) as usize;
    let items: Vec<ListItem> = app
        .link_picker_links
        .iter()
        .enumerate()
        .map(|(i, link)| {
            let is_sel = i == selected;
            let num = format!(" {:>2}. ", i + 1);
            let bar = if is_sel {
                Span::styled("▎", Style::default().fg(palette.selected_bar))
            } else {
                Span::raw(" ")
            };
            let label_style = if is_sel {
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.text)
            };
            let max_url = inner_width.saturating_sub(6);
            let url_display: String = if link.url.chars().count() > max_url {
                let trunc: String = link.url.chars().take(max_url.saturating_sub(1)).collect();
                format!("{trunc}…")
            } else {
                link.url.clone()
            };
            let line1 = Line::from(vec![
                bar.clone(),
                Span::styled(
                    num,
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(link.label.as_str(), label_style),
            ]);
            let line2 = Line::from(vec![
                bar,
                Span::raw("     "),
                Span::styled(
                    url_display,
                    Style::default()
                        .fg(palette.link)
                        .add_modifier(Modifier::UNDERLINED),
                ),
            ]);
            ListItem::new(vec![line1, line2])
        })
        .collect();

    let list = List::new(items)
        .block(block)
        .style(Style::default().bg(palette.overlay_bg))
        .highlight_style(Style::default().bg(palette.selected_bg))
        .highlight_symbol("");

    let mut state = ListState::default();
    state.select(Some(selected));
    f.render_stateful_widget(list, area, &mut state);
}

fn help_row<'a>(key: &'a str, desc: &'a str, palette: &Palette) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!(" {key:<15}"),
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(desc, Style::default().fg(palette.text)),
    ])
}

fn help_section<'a>(title: &'a str, palette: &Palette) -> Line<'a> {
    Line::from(Span::styled(
        format!(" {title}"),
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    ))
}

pub(super) fn draw_help_overlay(f: &mut Frame, app: &App, palette: &Palette) {
    let area = centered_rect(84, 78, f.area());
    f.render_widget(Clear, area);

    let outer = rounded_block(palette)
        .title(Line::from(vec![
            Span::styled(
                " Help ",
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("— ", Style::default().fg(palette.border)),
            Span::styled(
                "Keybindings ",
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .title_bottom(
            Line::from(Span::styled(
                " Press ? or Esc to close ",
                Style::default().fg(palette.muted),
            ))
            .right_aligned(),
        )
        .style(Style::default().bg(palette.overlay_bg).fg(palette.text));

    let inner = outer.inner(area);
    f.render_widget(outer, area);

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(2)])
        .split(inner);

    let left_lines = vec![
        help_section("Story List", palette),
        help_row("j/k, ↑/↓, wheel", "Move selection / scroll", palette),
        help_row("1-8, Tab, click", "All/Lobsters/HN/Ask/Show/RSS", palette),
        help_row("/ (F3) / S", "Filter list / Global HN search", palette),
        help_row("[ / ], PgUp/Dn", "Previous / next page", palette),
        help_row("Enter / click", "Open comments (or RSS article)", palette),
        help_row("a", "Open article (HTML/PDF/images)", palette),
        help_row("s / B", "Save bookmark / Saved view", palette),
        help_row("u / v / w", "Unread / cozy / split-pane", palette),
        help_row("{ / } / wheel", "Scroll split-pane preview", palette),
        help_row("o / b / y", "Open link / thread / copy URL", palette),
        help_row("r / F5", "Refresh current view", palette),
    ];

    let right_lines = vec![
        help_section("Comments & Article", palette),
        help_row("/ (F3) / n (F4)", "Search / next match", palette),
        help_row("z", "Fold / unfold reply subtree", palette),
        help_row("J / K / P", "Next root / prev root / parent", palette),
        help_row("H", "Jump to high-score comment", palette),
        help_row("L", "Open inline link picker", palette),
        help_row("c / y", "Open / copy comment permalink", palette),
        help_row("i / I", "Image lightbox / toggle imgs", palette),
        help_row("Esc / Backspace", "Clear filter / return to list", palette),
        Line::from(""),
        help_section("Appearance & Global", palette),
        help_row("T", "Open visual theme picker", palette),
        help_row("m / p / ? / q", "Mode / profile / help / quit", palette),
    ];

    let panel_style = Style::default().bg(palette.overlay_bg);
    if sections[0].width >= 88 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(sections[0]);
        f.render_widget(Paragraph::new(left_lines).style(panel_style), cols[0]);
        f.render_widget(Paragraph::new(right_lines).style(panel_style), cols[1]);
    } else {
        let mut combined = left_lines;
        combined.push(Line::from(""));
        combined.extend(right_lines);
        f.render_widget(Paragraph::new(combined).style(panel_style), sections[0]);
    }

    let footer_lines = vec![
        Line::from(Span::styled(
            "─".repeat(sections[1].width as usize),
            Style::default().fg(palette.border),
        )),
        Line::from(vec![
            Span::styled(" Theme: ", Style::default().fg(palette.muted)),
            Span::styled(
                app.theme.as_str(),
                Style::default()
                    .fg(palette.warning)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  (10 palettes — press T to pick)  •  Density: ",
                Style::default().fg(palette.muted),
            ),
            Span::styled(
                app.list_density.as_str(),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
    ];
    f.render_widget(Paragraph::new(footer_lines).style(panel_style), sections[1]);
}

pub(super) fn draw_theme_picker(f: &mut Frame, app: &App, palette: &Palette) {
    let area = centered_rect(64, 68, f.area());
    f.render_widget(Clear, area);

    let selected = Theme::ALL.iter().position(|&t| t == app.theme).unwrap_or(0);
    let total = Theme::ALL.len();

    let title_line = Line::from(vec![
        Span::styled(
            " Theme Picker ",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({}/{total}) ", selected + 1),
            Style::default().fg(palette.muted),
        ),
    ]);
    let bottom_line = Line::from(vec![
        Span::styled(
            " j/k / T ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("preview · ", Style::default().fg(palette.muted)),
        Span::styled(
            "Enter ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("apply · ", Style::default().fg(palette.muted)),
        Span::styled(
            "Esc ",
            Style::default()
                .fg(palette.keycap_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("cancel ", Style::default().fg(palette.muted)),
    ])
    .right_aligned();

    let block = rounded_block(palette)
        .title(title_line)
        .title_bottom(bottom_line)
        .style(Style::default().bg(palette.overlay_bg).fg(palette.text));

    // Stay strictly 16-color when the active theme is ANSI or high contrast.
    let no_rgb_swatches = app.high_contrast || app.theme == Theme::Ansi;
    let inner_width = area.width.saturating_sub(2) as usize;
    let items: Vec<ListItem> = Theme::ALL
        .iter()
        .enumerate()
        .map(|(i, &theme)| {
            let is_sel = i == selected;
            let bar = if is_sel {
                Span::styled("▎", Style::default().fg(palette.selected_bar))
            } else {
                Span::raw(" ")
            };
            let marker = if is_sel { "● " } else { "  " };
            let swatch_pal = if no_rgb_swatches {
                Palette::for_theme(Theme::Ansi, app.high_contrast)
            } else {
                Palette::for_theme(theme, false)
            };
            let mut spans = vec![
                bar,
                Span::styled(
                    marker,
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<12}", theme.as_str()),
                    Style::default()
                        .fg(if is_sel { palette.accent } else { palette.text })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled("██", Style::default().fg(swatch_pal.accent)),
                Span::styled("██", Style::default().fg(swatch_pal.hot)),
                Span::styled("██", Style::default().fg(swatch_pal.warning)),
                Span::styled("██", Style::default().fg(swatch_pal.success)),
                Span::styled("██", Style::default().fg(swatch_pal.saved)),
            ];
            if inner_width >= 48 {
                spans.push(Span::styled(
                    format!("  {}", theme.description()),
                    Style::default().fg(palette.muted),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(selected));
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().bg(palette.selected_bg));
    f.render_stateful_widget(list, area, &mut state);
}

pub(super) fn draw_toast(f: &mut Frame, app: &App, palette: &Palette) {
    let Some((msg, level)) = app.active_toast() else {
        return;
    };
    let size = f.area();
    if size.width < 28 || size.height < 8 {
        return;
    }
    let (icon, accent) = match level {
        StatusLevel::Success => ("✓", palette.success),
        StatusLevel::Warning => ("!", palette.warning),
        StatusLevel::Error => ("✕", palette.hot),
        StatusLevel::Loading => ("…", palette.warning),
        StatusLevel::Info => ("●", palette.accent),
    };
    let text = format!(" {icon} {msg} ");
    let max_inner = size.width.saturating_sub(6) as usize;
    let display: String = if text.width() > max_inner {
        text.chars()
            .take(max_inner.saturating_sub(1))
            .collect::<String>()
            + "…"
    } else {
        text
    };
    let box_w = (display.width() as u16)
        .saturating_add(2)
        .min(size.width.saturating_sub(2));
    let box_h = 3u16;
    let x = size.x + size.width.saturating_sub(box_w + 2);
    // Anchor inside the content pane, 1 row above its bottom border so
    // bottom-right progress pills and list counters stay unobstructed.
    let y = size.y + size.height.saturating_sub(box_h + 3);
    let rect = Rect::new(x, y, box_w, box_h);
    f.render_widget(Clear, rect);
    let block = rounded_block(palette)
        .border_style(Style::default().fg(accent))
        .style(Style::default().bg(palette.overlay_bg));
    let p = Paragraph::new(Line::from(Span::styled(
        display,
        Style::default().fg(accent).add_modifier(Modifier::BOLD),
    )))
    .block(block);
    f.render_widget(p, rect);
}

pub(super) fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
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
