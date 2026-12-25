mod article;
mod comments;
mod list;
mod overlays;
mod theme;

use article::{draw_article, draw_image_lightbox};
use comments::draw_comments;
use list::draw_list;
use overlays::{draw_help_overlay, draw_link_picker, draw_theme_picker, draw_toast};
#[cfg(test)]
use theme::highlight_matches_spans;
use theme::{brand_badge_spans, build_keycap_spans, chip_style, Palette};

use crate::api::{Feed, Source, TAB_FEEDS};
use crate::app::{App, ListSource, NavMode, Overlay, StatusLevel, View};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

const MAX_THREAD_INDENT_LEVEL: usize = 6;
const MAX_ARTICLE_READ_WIDTH: usize = 86;

const BODY_INDENTS: [&str; 7] = [
    "  ",
    "    ",
    "      ",
    "        ",
    "          ",
    "            ",
    "              ",
];

pub fn draw(f: &mut Frame, app: &mut App) {
    let palette = Palette::from_app(app);
    let size = f.area();
    let header_height = if matches!(app.current_view(), View::List) && size.height >= 12 {
        2
    } else {
        1
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_height),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(size);

    app.hit_regions = crate::app::UiHitRegions::default();
    draw_header(f, app, chunks[0], &palette);
    match app.current_view() {
        View::List => draw_list(f, app, chunks[1], &palette),
        View::Comments => draw_comments(f, app, chunks[1], &palette),
        View::Article => draw_article(f, app, chunks[1], &palette),
    }

    draw_status(f, app, chunks[2], &palette);
    match app.active_overlay() {
        Overlay::ImageLightbox => draw_image_lightbox(f, app, &palette),
        Overlay::LinkPicker => draw_link_picker(f, app, &palette),
        Overlay::ThemePicker => draw_theme_picker(f, app, &palette),
        Overlay::Help => draw_help_overlay(f, app, &palette),
        Overlay::None => draw_toast(f, app, &palette),
    }
}

fn draw_header(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    if area.height >= 2 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(1)])
            .split(area);
        draw_tab_bar(f, app, rows[0], palette);
        draw_mode_ribbon(f, app, rows[1], palette);
    } else {
        draw_compact_banner(f, app, area, palette);
    }
}

fn source_chip_parts(app: &App, palette: &Palette) -> (&'static str, Color) {
    match app.list_source {
        ListSource::Bookmarks => (" [S] SAVED ", palette.saved),
        ListSource::GlobalSearch => (" [H] SEARCH ", palette.warning),
        ListSource::Feed => match app.feed.source() {
            Some(Source::Lobsters) => (" [L] LOBSTERS ", palette.hot),
            Some(Source::HackerNews) => (" [H] HN ", palette.warning),
            Some(Source::Rss) => (" [R] RSS ", palette.accent),
            None => (" [A] ALL ", palette.success),
        },
    }
}

fn short_tab_label(feed: Feed, wide: bool) -> &'static str {
    if wide {
        match feed {
            Feed::All => "All",
            Feed::Hottest => "Lobsters Hot",
            Feed::Newest => "Lobsters New",
            Feed::HnTop => "HN Top",
            Feed::HnNew => "HN New",
            Feed::HnAsk => "Ask",
            Feed::HnShow => "Show",
            Feed::Rss => "RSS",
        }
    } else {
        match feed {
            Feed::All => "All",
            Feed::Hottest => "Hot",
            Feed::Newest => "New",
            Feed::HnTop => "HN",
            Feed::HnNew => "HN+",
            Feed::HnAsk => "Ask",
            Feed::HnShow => "Show",
            Feed::Rss => "RSS",
        }
    }
}

fn draw_tab_bar(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let base_style = Style::default().fg(palette.banner_fg).bg(palette.banner_bg);
    let (chip_label, chip_bg) = source_chip_parts(app, palette);
    let chip_width = chip_label.width();
    let total_width = area.width as usize;
    let wide_tabs = total_width >= 106;

    let mut left_spans: Vec<Span> = Vec::new();
    let mut left_width = 0usize;

    let brand = " >< pincer ";
    if total_width >= 60 {
        left_spans.extend(brand_badge_spans(app, palette));
        left_spans.push(Span::styled(" ", base_style));
        left_width += brand.width() + 1;
    }

    let tab_budget = total_width.saturating_sub(chip_width + 1);
    for (i, feed) in TAB_FEEDS.iter().enumerate() {
        let active = app.is_feed_view() && app.feed == *feed;
        let num = format!("{}", i + 1);
        let name = short_tab_label(*feed, wide_tabs);
        let item_width = 1 + num.width() + 1 + name.width() + 2;
        if left_width + item_width > tab_budget {
            break;
        }
        let tab_x0 = area.x.saturating_add(left_width as u16);
        let tab_x1 = tab_x0.saturating_add((item_width - 1) as u16);
        app.hit_regions.tab_rects[i] = Some((tab_x0, tab_x1, area.y));

        if active {
            let tab_bg = palette.source_color(feed.source(), false);
            let active_style = chip_style(app, palette, tab_bg);
            left_spans.push(Span::styled(format!(" {num} {name} "), active_style));
        } else {
            left_spans.push(Span::styled(
                format!(" {num}"),
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.banner_bg)
                    .add_modifier(Modifier::BOLD),
            ));
            left_spans.push(Span::styled(
                format!(" {name} "),
                Style::default().fg(palette.muted).bg(palette.banner_bg),
            ));
        }
        left_spans.push(Span::styled(" ", base_style));
        left_width += item_width;
    }

    let saved_label = if app.bookmarks.is_empty() {
        " Saved ".to_string()
    } else {
        format!(" Saved({}) ", app.bookmarks.len())
    };
    let saved_tab_width = 2 + saved_label.width();
    if left_width + saved_tab_width <= tab_budget {
        let tab_x0 = area.x.saturating_add(left_width as u16);
        let tab_x1 = tab_x0.saturating_add(saved_tab_width as u16);
        app.hit_regions.tab_rects[8] = Some((tab_x0, tab_x1, area.y));

        if app.is_bookmarks_view() {
            let style = chip_style(app, palette, palette.saved);
            left_spans.push(Span::styled(format!(" B{saved_label}"), style));
        } else {
            left_spans.push(Span::styled(
                " B",
                Style::default()
                    .fg(palette.saved)
                    .bg(palette.banner_bg)
                    .add_modifier(Modifier::BOLD),
            ));
            left_spans.push(Span::styled(
                saved_label,
                Style::default().fg(palette.muted).bg(palette.banner_bg),
            ));
        }
        left_width += saved_tab_width;
    }

    let pad = total_width.saturating_sub(left_width + chip_width);
    if pad > 0 {
        left_spans.push(Span::styled(" ".repeat(pad), base_style));
    }
    left_spans.push(Span::styled(chip_label, chip_style(app, palette, chip_bg)));

    let bar = Paragraph::new(Line::from(left_spans)).style(base_style);
    f.render_widget(bar, area);
}

fn draw_mode_ribbon(f: &mut Frame, app: &App, area: Rect, palette: &Palette) {
    let base = Style::default().fg(palette.ribbon_fg).bg(palette.ribbon_bg);
    let sep = Span::styled(
        " · ",
        Style::default().fg(palette.border).bg(palette.ribbon_bg),
    );
    let mut spans = vec![
        Span::styled(
            format!(" MODE {}", app.mode_label()),
            Style::default()
                .fg(palette.accent)
                .bg(palette.ribbon_bg)
                .add_modifier(Modifier::BOLD),
        ),
        sep.clone(),
        Span::styled(
            app.nav_mode.as_str().to_uppercase(),
            Style::default()
                .fg(if app.nav_mode == NavMode::Infinite {
                    palette.success
                } else {
                    palette.ribbon_fg
                })
                .bg(palette.ribbon_bg)
                .add_modifier(Modifier::BOLD),
        ),
        sep.clone(),
        Span::styled(
            app.list_density.as_str().to_uppercase(),
            Style::default().fg(palette.ribbon_fg).bg(palette.ribbon_bg),
        ),
        sep.clone(),
        Span::styled(
            format!("THEME {}", app.theme.as_str().to_uppercase()),
            Style::default().fg(palette.warning).bg(palette.ribbon_bg),
        ),
    ];

    if app.hide_read {
        spans.push(sep.clone());
        spans.push(Span::styled(
            "UNREAD",
            Style::default()
                .fg(palette.success)
                .bg(palette.ribbon_bg)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if app.split_pane {
        spans.push(sep.clone());
        spans.push(Span::styled(
            "SPLIT",
            Style::default()
                .fg(palette.accent)
                .bg(palette.ribbon_bg)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(ref query) = app.list_search_query {
        spans.push(sep.clone());
        spans.push(Span::styled(
            format!("FILTER: {query}"),
            Style::default()
                .fg(palette.warning)
                .bg(palette.ribbon_bg)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if app.high_contrast {
        spans.push(sep);
        spans.push(Span::styled(
            "CONTRAST HIGH",
            Style::default()
                .fg(palette.warning)
                .bg(palette.ribbon_bg)
                .add_modifier(Modifier::BOLD),
        ));
    }

    let ribbon = Paragraph::new(Line::from(spans)).style(base);
    f.render_widget(ribbon, area);
}

fn draw_compact_banner(f: &mut Frame, app: &App, area: Rect, palette: &Palette) {
    let base_style = Style::default()
        .fg(palette.banner_fg)
        .bg(palette.banner_bg)
        .add_modifier(Modifier::BOLD);
    let (chip_label, chip_bg) = source_chip_parts(app, palette);
    let total_width = area.width as usize;

    let mut spans: Vec<Span> = Vec::new();
    let mut used = 0usize;

    if total_width >= 76 {
        let brand = " >< pincer ";
        spans.extend(brand_badge_spans(app, palette));
        used += brand.width();
    }

    let mode_text = format!(" MODE {} ", app.mode_label());
    spans.push(Span::styled(mode_text.clone(), base_style));
    used += mode_text.width();

    let chip_width = chip_label.width();
    let mut push_segment = |text: String, style: Style| {
        if used + text.width() + chip_width <= total_width {
            used += text.width();
            spans.push(Span::styled(text, style));
        }
    };

    push_segment(
        format!("· {} ", app.nav_mode.as_str().to_uppercase()),
        Style::default().fg(palette.muted).bg(palette.banner_bg),
    );
    push_segment(
        format!("· THEME {} ", app.theme.as_str().to_uppercase()),
        Style::default().fg(palette.warning).bg(palette.banner_bg),
    );
    if app.hide_read {
        push_segment(
            "· UNREAD ".to_string(),
            Style::default()
                .fg(palette.success)
                .bg(palette.banner_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
    if app.high_contrast {
        push_segment(
            "· CONTRAST HIGH ".to_string(),
            Style::default()
                .fg(palette.warning)
                .bg(palette.banner_bg)
                .add_modifier(Modifier::BOLD),
        );
    }

    let pad = total_width.saturating_sub(used + chip_width);
    if pad > 0 {
        spans.push(Span::styled(" ".repeat(pad), base_style));
    }
    spans.push(Span::styled(chip_label, chip_style(app, palette, chip_bg)));

    let banner = Paragraph::new(Line::from(spans)).style(base_style);
    f.render_widget(banner, area);
}

fn draw_status(f: &mut Frame, app: &App, area: Rect, palette: &Palette) {
    let is_error = matches!(app.status_level, StatusLevel::Error);
    let is_warning = matches!(app.status_level, StatusLevel::Warning);
    let is_loading = matches!(app.status_level, StatusLevel::Loading)
        || app.comments_loading
        || app.stories_loading
        || app.article_loading
        || app.global_search_loading;
    let is_positive = matches!(app.status_level, StatusLevel::Success);

    let (state_prefix, state_color) = if is_error {
        ("[ERROR]", palette.hot)
    } else if is_warning {
        ("[WARN]", palette.warning)
    } else if is_loading {
        ("[LOADING]", palette.warning)
    } else {
        ("[INFO]", palette.accent)
    };

    let (source_token, source_color) = match app.list_source {
        ListSource::Bookmarks => ("SRC:*", palette.saved),
        ListSource::GlobalSearch => ("SRC:H", palette.warning),
        ListSource::Feed => match app.feed.source() {
            Some(Source::Lobsters) => ("SRC:L", palette.hot),
            Some(Source::HackerNews) => ("SRC:H", palette.warning),
            Some(Source::Rss) => ("SRC:R", palette.accent),
            None => ("SRC:A", palette.success),
        },
    };

    let mut line1_spans: Vec<Span> = vec![
        Span::styled(
            state_prefix,
            Style::default()
                .fg(state_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("[{source_token}]"),
            Style::default().fg(source_color),
        ),
    ];

    if app.is_bookmarks_view() {
        line1_spans.push(Span::styled(
            " [SAVED]",
            Style::default()
                .fg(palette.saved)
                .add_modifier(Modifier::BOLD),
        ));
    } else if app.hide_read {
        line1_spans.push(Span::styled(
            " [UNREAD]",
            Style::default()
                .fg(palette.success)
                .add_modifier(Modifier::BOLD),
        ));
    }

    if app.comments_loading
        || app.stories_loading
        || app.background_refreshing
        || app.article_loading
        || app.global_search_loading
    {
        line1_spans.push(Span::styled(
            format!(" {} ", app.spinner_char()),
            Style::default()
                .fg(palette.warning)
                .add_modifier(Modifier::BOLD),
        ));
    }
    line1_spans.push(Span::raw(" "));

    // Fixed-width score indicator so status line doesn't jump
    if let Some(s) = app.selected_story() {
        if matches!(app.current_view(), View::List) {
            line1_spans.push(Span::styled(
                format!("score:{:>4}  ", s.score),
                palette.score_style(s.score),
            ));
        } else {
            line1_spans.push(Span::raw("            "));
        }
    } else {
        line1_spans.push(Span::raw("            "));
    }

    let mut status_msg = app.status.trim().to_string();
    if app.profiling_enabled {
        let last_load = app
            .last_comments_load_ms
            .map(|v| format!("{v}ms"))
            .unwrap_or_else(|| "n/a".to_string());
        status_msg = format!(
            "{status_msg} | frames={} last_load={last_load}",
            app.frame_count
        );
    }
    let msg_color = if is_error {
        palette.hot
    } else if is_warning || is_loading {
        palette.warning
    } else if is_positive {
        palette.success
    } else {
        palette.muted
    };
    line1_spans.push(Span::styled(status_msg, Style::default().fg(msg_color)));

    // Line 2: Keycap help strip or Search prompt
    let mut hint = String::new();
    let mut line2_spans: Vec<Span> = if app.is_search_mode() {
        hint = "Recovery: Esc cancels search.".to_string();
        let prompt_badge = if app.is_global_search_input() {
            "HN SEARCH:"
        } else {
            "SEARCH:"
        };
        let action_hint = if app.is_global_search_input() {
            "(Enter search HN, Esc cancel)"
        } else {
            "(Enter apply, Esc cancel)"
        };
        vec![
            Span::styled(
                prompt_badge,
                Style::default()
                    .fg(palette.chip_fg)
                    .bg(palette.warning)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {} ", app.search_input),
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(action_hint, Style::default().fg(palette.muted)),
        ]
    } else if app.active_overlay() == Overlay::Help {
        hint = "Recovery: Press ? or Esc to close help.".to_string();
        build_keycap_spans(&[("? / esc", "=close help"), ("q", "=quit")], palette)
    } else if app.active_overlay() == Overlay::ThemePicker {
        build_keycap_spans(
            &[
                ("j/k / T", " preview"),
                ("enter", "=apply theme"),
                ("esc", "=cancel"),
                ("q", "=quit"),
            ],
            palette,
        )
    } else if app.active_overlay() == Overlay::LinkPicker {
        build_keycap_spans(
            &[
                ("j/k", " move"),
                ("enter / o", "=browser"),
                ("a", "=read in-app"),
                ("y", "=copy URL"),
                ("L / esc", "=close"),
            ],
            palette,
        )
    } else {
        if app.comments_loading {
            hint = "Loading comments… wait or press Esc to return.".to_string();
        } else if app.stories_loading {
            hint = "Loading stories… please wait.".to_string();
        } else if is_error {
            hint = "Recovery: press r to retry. Esc returns to list.".to_string();
        }
        match app.current_view() {
            View::List => build_keycap_spans(
                &[
                    ("j/k", " move"),
                    ("enter", "=open"),
                    ("a", "=article"),
                    ("/", "=filter"),
                    ("S", "=HN search"),
                    ("w", "=split"),
                    ("y", "=copy"),
                    ("[ ] pgup/pgdn", "=page"),
                    ("r F5", "=refresh"),
                    ("? F1", "=help"),
                ],
                palette,
            ),
            View::Comments => build_keycap_spans(
                &[
                    ("j/k", " move"),
                    ("J/K", "=root"),
                    ("P", "=parent"),
                    ("z", "=fold"),
                    ("L", "=links"),
                    ("/", "=search"),
                    ("n", "=next"),
                    ("H", "=top"),
                    ("y", "=copy"),
                    ("esc", "=back"),
                ],
                palette,
            ),
            View::Article => {
                if app.image_lightbox_open {
                    build_keycap_spans(
                        &[
                            ("←/→ h/l", " prev/next"),
                            ("o", "=open image in browser"),
                            ("i / esc", "=close lightbox"),
                            ("q", "=quit"),
                        ],
                        palette,
                    )
                } else {
                    build_keycap_spans(
                        &[
                            ("j/k", " scroll"),
                            ("/", " search"),
                            ("n", " next"),
                            ("i", "=images"),
                            ("I", "=toggle imgs"),
                            ("L", "=links"),
                            ("pgup/pgdn", "=page"),
                            ("o", "=browser"),
                            ("T", "=theme"),
                            ("esc", "=back"),
                        ],
                        palette,
                    )
                }
            }
        }
    };

    if !hint.is_empty() {
        line2_spans.push(Span::styled(" | ", Style::default().fg(palette.border)));
        line2_spans.push(Span::styled(hint, Style::default().fg(palette.warning)));
    }

    let p = Paragraph::new(vec![Line::from(line1_spans), Line::from(line2_spans)]);
    f.render_widget(p, area);
}

#[cfg(test)]
mod tests {
    use super::{draw, highlight_matches_spans, Palette};
    use crate::api::{Feed, Story};
    use crate::app::{App, StatusLevel};
    use crate::config::Theme;
    use ratatui::{
        backend::TestBackend,
        style::{Color, Style},
        Terminal,
    };

    #[test]
    fn highlight_matches_spans_handles_multichar_unicode_case_folding() {
        let base = Style::default().fg(Color::White);
        let hit = Style::default().fg(Color::Black).bg(Color::Yellow);

        // Turkish dotted capital I ('İ') lowercases to 2 chars ("i\u{307}").
        let spans = highlight_matches_spans("Hello İstanbul!", "İ", base, hit);
        let matched: Vec<&str> = spans
            .iter()
            .filter(|s| s.style == hit)
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(matched, vec!["İ"]);

        let reconstructed: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(reconstructed, "Hello İstanbul!");
    }

    #[test]
    fn all_themes_and_high_contrast_keep_distinct_foreground_and_background() {
        for high_contrast in [false, true] {
            for theme in Theme::ALL {
                let mut app = App::new();
                app.theme = theme;
                app.high_contrast = high_contrast;
                let p = Palette::from_app(&app);
                assert_ne!(
                    p.chip_fg, p.warning,
                    "chip_fg must contrast with warning ({theme:?}, hc={high_contrast})"
                );
                assert_ne!(
                    p.chip_fg, p.accent,
                    "chip_fg must contrast with accent ({theme:?}, hc={high_contrast})"
                );
                assert_ne!(
                    p.muted, p.selected_bg,
                    "muted must contrast with selected_bg ({theme:?}, hc={high_contrast})"
                );
                assert_ne!(
                    p.quote, p.selected_bg,
                    "quote must contrast with selected_bg ({theme:?}, hc={high_contrast})"
                );
            }
        }
    }

    #[test]
    fn status_level_does_not_misclassify_error_query_as_error_state() {
        let mut app = App::new();
        app.stories = vec![Story {
            short_id: "1".to_string(),
            title: "Handling error cases".to_string(),
            url: "https://example.com/1".to_string(),
            score: 10,
            comment_count: 2,
            tags: vec!["rust".to_string()],
            submitter_user: "alice".to_string(),
            comments_url: "https://lobste.rs/s/1".to_string(),
            description_plain: String::new(),
            feed: Feed::Hottest,
        }];
        app.set_status(StatusLevel::Loading, "Searching HN for \"error\"...");

        let backend = TestBackend::new(120, 24);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer();
        let mut text = String::new();
        for y in 0..buf.area().height {
            for x in 0..buf.area().width {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("[LOADING]"));
        assert!(!text.contains("[ERROR]"));
    }
}
