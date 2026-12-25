use crate::api::{Feed, Source, TAB_FEEDS};
use crate::app::{App, ArticleDisplayRow, ArticleImageState, NavMode, StatusLevel, View};
use crate::config::{ListDensity, Theme};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
        ScrollbarOrientation, ScrollbarState, Wrap,
    },
    Frame,
};
use ratatui_image::{
    sliced::{SignedPosition, SlicedImage},
    Image,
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

struct Palette {
    text: Color,
    muted: Color,
    border: Color,
    accent: Color,
    warning: Color,
    hot: Color,
    success: Color,
    saved: Color,
    link: Color,
    quote: Color,
    code_fg: Color,
    code_bg: Color,
    selected_bg: Color,
    selected_bar: Color,
    selected_user_fg: Color,
    selected_user_bg: Color,
    op_fg: Color,
    op_bg: Color,
    banner_bg: Color,
    banner_fg: Color,
    ribbon_bg: Color,
    ribbon_fg: Color,
    chip_fg: Color,
    overlay_bg: Color,
    keycap_fg: Color,
    rails: [Color; 5],
    tag_colors: [Color; 5],
}

impl Palette {
    fn from_app(app: &App) -> Self {
        if app.high_contrast {
            return Self {
                text: Color::White,
                muted: Color::Gray,
                border: Color::White,
                accent: Color::Cyan,
                warning: Color::Yellow,
                hot: Color::LightRed,
                success: Color::LightGreen,
                saved: Color::LightMagenta,
                link: Color::LightCyan,
                quote: Color::LightYellow,
                code_fg: Color::Black,
                code_bg: Color::White,
                selected_bg: Color::Blue,
                selected_bar: Color::Yellow,
                selected_user_fg: Color::Black,
                selected_user_bg: Color::White,
                op_fg: Color::Black,
                op_bg: Color::LightCyan,
                banner_bg: Color::White,
                banner_fg: Color::Black,
                ribbon_bg: Color::Black,
                ribbon_fg: Color::White,
                chip_fg: Color::Black,
                overlay_bg: Color::Black,
                keycap_fg: Color::Yellow,
                rails: [
                    Color::LightCyan,
                    Color::Yellow,
                    Color::LightMagenta,
                    Color::LightGreen,
                    Color::White,
                ],
                tag_colors: [
                    Color::LightCyan,
                    Color::Yellow,
                    Color::LightGreen,
                    Color::LightMagenta,
                    Color::White,
                ],
            };
        }
        match app.theme {
            Theme::Dark => Self {
                text: Color::Rgb(236, 240, 248),
                muted: Color::Rgb(138, 150, 170),
                border: Color::Rgb(74, 84, 104),
                accent: Color::Rgb(94, 214, 236),
                warning: Color::Rgb(245, 194, 107),
                hot: Color::Rgb(244, 114, 100),
                success: Color::Rgb(110, 212, 154),
                saved: Color::Rgb(203, 152, 247),
                link: Color::Rgb(126, 188, 255),
                quote: Color::Rgb(154, 178, 206),
                code_fg: Color::Rgb(245, 194, 107),
                code_bg: Color::Rgb(34, 40, 54),
                selected_bg: Color::Rgb(42, 49, 64),
                selected_bar: Color::Rgb(94, 214, 236),
                selected_user_fg: Color::Rgb(18, 22, 31),
                selected_user_bg: Color::Rgb(245, 194, 107),
                op_fg: Color::Rgb(18, 22, 31),
                op_bg: Color::Rgb(244, 114, 100),
                banner_bg: Color::Rgb(26, 31, 43),
                banner_fg: Color::Rgb(236, 240, 248),
                ribbon_bg: Color::Rgb(33, 39, 53),
                ribbon_fg: Color::Rgb(184, 196, 216),
                chip_fg: Color::Rgb(18, 22, 31),
                overlay_bg: Color::Rgb(19, 23, 33),
                keycap_fg: Color::Rgb(236, 240, 248),
                rails: [
                    Color::Rgb(94, 214, 236),
                    Color::Rgb(245, 194, 107),
                    Color::Rgb(203, 152, 247),
                    Color::Rgb(110, 212, 154),
                    Color::Rgb(244, 114, 100),
                ],
                tag_colors: [
                    Color::Rgb(94, 214, 236),
                    Color::Rgb(166, 218, 149),
                    Color::Rgb(203, 152, 247),
                    Color::Rgb(245, 194, 107),
                    Color::Rgb(138, 180, 248),
                ],
            },
            Theme::Pincer => Self {
                text: Color::Rgb(248, 239, 230),
                muted: Color::Rgb(158, 144, 138),
                border: Color::Rgb(96, 74, 72),
                accent: Color::Rgb(240, 104, 82),
                warning: Color::Rgb(247, 184, 92),
                hot: Color::Rgb(255, 96, 74),
                success: Color::Rgb(106, 206, 168),
                saved: Color::Rgb(226, 148, 212),
                link: Color::Rgb(138, 206, 235),
                quote: Color::Rgb(210, 176, 156),
                code_fg: Color::Rgb(255, 196, 128),
                code_bg: Color::Rgb(48, 34, 34),
                selected_bg: Color::Rgb(58, 39, 39),
                selected_bar: Color::Rgb(240, 104, 82),
                selected_user_fg: Color::Rgb(24, 16, 16),
                selected_user_bg: Color::Rgb(247, 184, 92),
                op_fg: Color::Rgb(24, 16, 16),
                op_bg: Color::Rgb(240, 104, 82),
                banner_bg: Color::Rgb(36, 24, 25),
                banner_fg: Color::Rgb(248, 239, 230),
                ribbon_bg: Color::Rgb(46, 31, 32),
                ribbon_fg: Color::Rgb(214, 194, 184),
                chip_fg: Color::Rgb(24, 16, 16),
                overlay_bg: Color::Rgb(28, 19, 20),
                keycap_fg: Color::Rgb(247, 184, 92),
                rails: [
                    Color::Rgb(240, 104, 82),
                    Color::Rgb(247, 184, 92),
                    Color::Rgb(106, 206, 168),
                    Color::Rgb(138, 206, 235),
                    Color::Rgb(226, 148, 212),
                ],
                tag_colors: [
                    Color::Rgb(247, 184, 92),
                    Color::Rgb(106, 206, 168),
                    Color::Rgb(240, 134, 114),
                    Color::Rgb(138, 206, 235),
                    Color::Rgb(226, 148, 212),
                ],
            },
            Theme::Catppuccin => Self {
                text: Color::Rgb(205, 214, 244),
                muted: Color::Rgb(147, 153, 178),
                border: Color::Rgb(88, 91, 112),
                accent: Color::Rgb(137, 220, 235),
                warning: Color::Rgb(249, 226, 175),
                hot: Color::Rgb(243, 139, 168),
                success: Color::Rgb(166, 227, 161),
                saved: Color::Rgb(203, 166, 247),
                link: Color::Rgb(137, 180, 250),
                quote: Color::Rgb(180, 190, 254),
                code_fg: Color::Rgb(250, 179, 135),
                code_bg: Color::Rgb(49, 50, 68),
                selected_bg: Color::Rgb(49, 50, 68),
                selected_bar: Color::Rgb(203, 166, 247),
                selected_user_fg: Color::Rgb(24, 24, 37),
                selected_user_bg: Color::Rgb(249, 226, 175),
                op_fg: Color::Rgb(24, 24, 37),
                op_bg: Color::Rgb(243, 139, 168),
                banner_bg: Color::Rgb(24, 24, 37),
                banner_fg: Color::Rgb(205, 214, 244),
                ribbon_bg: Color::Rgb(30, 30, 46),
                ribbon_fg: Color::Rgb(186, 194, 222),
                chip_fg: Color::Rgb(24, 24, 37),
                overlay_bg: Color::Rgb(24, 24, 37),
                keycap_fg: Color::Rgb(203, 166, 247),
                rails: [
                    Color::Rgb(137, 220, 235),
                    Color::Rgb(249, 226, 175),
                    Color::Rgb(203, 166, 247),
                    Color::Rgb(166, 227, 161),
                    Color::Rgb(243, 139, 168),
                ],
                tag_colors: [
                    Color::Rgb(148, 226, 213),
                    Color::Rgb(203, 166, 247),
                    Color::Rgb(250, 179, 135),
                    Color::Rgb(137, 180, 250),
                    Color::Rgb(166, 227, 161),
                ],
            },
            Theme::TokyoNight => Self {
                text: Color::Rgb(192, 202, 245),
                muted: Color::Rgb(115, 122, 162),
                border: Color::Rgb(65, 72, 104),
                accent: Color::Rgb(125, 207, 255),
                warning: Color::Rgb(224, 175, 104),
                hot: Color::Rgb(247, 118, 142),
                success: Color::Rgb(158, 206, 106),
                saved: Color::Rgb(187, 154, 247),
                link: Color::Rgb(122, 162, 247),
                quote: Color::Rgb(154, 165, 206),
                code_fg: Color::Rgb(255, 158, 100),
                code_bg: Color::Rgb(36, 40, 59),
                selected_bg: Color::Rgb(40, 52, 87),
                selected_bar: Color::Rgb(125, 207, 255),
                selected_user_fg: Color::Rgb(26, 27, 38),
                selected_user_bg: Color::Rgb(224, 175, 104),
                op_fg: Color::Rgb(26, 27, 38),
                op_bg: Color::Rgb(247, 118, 142),
                banner_bg: Color::Rgb(26, 27, 38),
                banner_fg: Color::Rgb(192, 202, 245),
                ribbon_bg: Color::Rgb(31, 35, 53),
                ribbon_fg: Color::Rgb(169, 177, 214),
                chip_fg: Color::Rgb(26, 27, 38),
                overlay_bg: Color::Rgb(22, 22, 30),
                keycap_fg: Color::Rgb(125, 207, 255),
                rails: [
                    Color::Rgb(125, 207, 255),
                    Color::Rgb(224, 175, 104),
                    Color::Rgb(187, 154, 247),
                    Color::Rgb(158, 206, 106),
                    Color::Rgb(247, 118, 142),
                ],
                tag_colors: [
                    Color::Rgb(115, 218, 202),
                    Color::Rgb(187, 154, 247),
                    Color::Rgb(255, 158, 100),
                    Color::Rgb(122, 162, 247),
                    Color::Rgb(158, 206, 106),
                ],
            },
            Theme::Gruvbox => Self {
                text: Color::Rgb(235, 219, 178),
                muted: Color::Rgb(168, 153, 132),
                border: Color::Rgb(102, 92, 84),
                accent: Color::Rgb(142, 192, 124),
                warning: Color::Rgb(250, 189, 47),
                hot: Color::Rgb(254, 128, 25),
                success: Color::Rgb(184, 187, 38),
                saved: Color::Rgb(211, 134, 155),
                link: Color::Rgb(131, 165, 152),
                quote: Color::Rgb(189, 174, 147),
                code_fg: Color::Rgb(254, 128, 25),
                code_bg: Color::Rgb(60, 56, 54),
                selected_bg: Color::Rgb(60, 56, 54),
                selected_bar: Color::Rgb(250, 189, 47),
                selected_user_fg: Color::Rgb(40, 40, 40),
                selected_user_bg: Color::Rgb(250, 189, 47),
                op_fg: Color::Rgb(40, 40, 40),
                op_bg: Color::Rgb(254, 128, 25),
                banner_bg: Color::Rgb(40, 40, 40),
                banner_fg: Color::Rgb(235, 219, 178),
                ribbon_bg: Color::Rgb(50, 48, 47),
                ribbon_fg: Color::Rgb(213, 196, 161),
                chip_fg: Color::Rgb(40, 40, 40),
                overlay_bg: Color::Rgb(29, 32, 33),
                keycap_fg: Color::Rgb(250, 189, 47),
                rails: [
                    Color::Rgb(131, 165, 152),
                    Color::Rgb(250, 189, 47),
                    Color::Rgb(211, 134, 155),
                    Color::Rgb(184, 187, 38),
                    Color::Rgb(254, 128, 25),
                ],
                tag_colors: [
                    Color::Rgb(131, 165, 152),
                    Color::Rgb(250, 189, 47),
                    Color::Rgb(184, 187, 38),
                    Color::Rgb(211, 134, 155),
                    Color::Rgb(254, 128, 25),
                ],
            },
            Theme::Light => Self {
                text: Color::Black,
                muted: Color::Rgb(96, 104, 120),
                border: Color::Rgb(166, 176, 192),
                accent: Color::Rgb(24, 100, 192),
                warning: Color::Rgb(176, 102, 10),
                hot: Color::Rgb(196, 48, 56),
                success: Color::Rgb(24, 132, 72),
                saved: Color::Rgb(136, 57, 200),
                link: Color::Rgb(18, 92, 186),
                quote: Color::Rgb(78, 92, 114),
                code_fg: Color::Rgb(168, 44, 52),
                code_bg: Color::Rgb(234, 238, 245),
                selected_bg: Color::Rgb(218, 228, 244),
                selected_bar: Color::Rgb(24, 100, 192),
                selected_user_fg: Color::Black,
                selected_user_bg: Color::Rgb(248, 208, 96),
                op_fg: Color::White,
                op_bg: Color::Rgb(196, 48, 56),
                banner_bg: Color::Rgb(226, 232, 240),
                banner_fg: Color::Black,
                ribbon_bg: Color::Rgb(236, 240, 246),
                ribbon_fg: Color::Rgb(54, 62, 78),
                chip_fg: Color::White,
                overlay_bg: Color::Rgb(246, 248, 251),
                keycap_fg: Color::Rgb(24, 100, 192),
                rails: [
                    Color::Rgb(24, 100, 192),
                    Color::Rgb(176, 102, 10),
                    Color::Rgb(136, 57, 200),
                    Color::Rgb(24, 132, 72),
                    Color::Rgb(196, 48, 56),
                ],
                tag_colors: [
                    Color::Rgb(24, 100, 192),
                    Color::Rgb(24, 132, 72),
                    Color::Rgb(136, 57, 200),
                    Color::Rgb(176, 102, 10),
                    Color::Rgb(196, 48, 56),
                ],
            },
            // Strictly the 16 ANSI colors: no truecolor RGB values, so the
            // scheme follows the terminal's own palette.
            Theme::Ansi => Self {
                text: Color::Reset,
                muted: Color::Gray,
                border: Color::DarkGray,
                accent: Color::Cyan,
                warning: Color::Yellow,
                hot: Color::Red,
                success: Color::Green,
                saved: Color::Magenta,
                link: Color::Blue,
                quote: Color::Gray,
                code_fg: Color::Yellow,
                code_bg: Color::Black,
                selected_bg: Color::DarkGray,
                selected_bar: Color::Cyan,
                selected_user_fg: Color::Black,
                selected_user_bg: Color::Yellow,
                op_fg: Color::Black,
                op_bg: Color::Red,
                banner_bg: Color::DarkGray,
                banner_fg: Color::White,
                ribbon_bg: Color::Reset,
                ribbon_fg: Color::Gray,
                chip_fg: Color::Black,
                overlay_bg: Color::Reset,
                keycap_fg: Color::Cyan,
                rails: [
                    Color::Cyan,
                    Color::Yellow,
                    Color::Magenta,
                    Color::Green,
                    Color::Blue,
                ],
                tag_colors: [
                    Color::Cyan,
                    Color::Green,
                    Color::Magenta,
                    Color::Yellow,
                    Color::Blue,
                ],
            },
        }
    }

    fn rail_color(&self, depth_index: usize) -> Color {
        self.rails[depth_index % self.rails.len()]
    }

    fn tag_color(&self, tag: &str) -> Color {
        let hash = tag.bytes().fold(0usize, |acc, b| {
            acc.wrapping_mul(31).wrapping_add(b as usize)
        });
        self.tag_colors[hash % self.tag_colors.len()]
    }

    fn source_color(&self, source: Option<Source>, bookmarks_view: bool) -> Color {
        if bookmarks_view {
            self.saved
        } else {
            match source {
                Some(Source::Lobsters) => self.hot,
                Some(Source::HackerNews) => self.warning,
                Some(Source::Rss) => self.accent,
                None => self.success,
            }
        }
    }

    fn score_style(&self, score: i32) -> Style {
        if score >= 100 {
            Style::default().fg(self.hot).add_modifier(Modifier::BOLD)
        } else if score >= 30 {
            Style::default()
                .fg(self.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.muted)
        }
    }
}

/// Chip styling that stays legible on the banner background in every theme.
fn chip_style(app: &App, palette: &Palette, background: Color) -> Style {
    if app.high_contrast {
        Style::default()
            .fg(Color::White)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette.chip_fg)
            .bg(background)
            .add_modifier(Modifier::BOLD)
    }
}

fn rounded_block<'a>(palette: &Palette) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(palette.border))
}

fn story_domain(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    let clean = host.strip_prefix("www.").unwrap_or(host);
    (!clean.is_empty()).then(|| clean.to_string())
}

fn progress_bar_string(current: usize, total: usize, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let filled = (current.min(total) * width).checked_div(total).unwrap_or(0);
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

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
    if matches!(app.current_view(), View::Article)
        && app.image_lightbox_open
        && !app.link_picker_open
        && !app.is_help_visible()
    {
        draw_image_lightbox(f, app, &palette);
    }
    if app.link_picker_open && !app.is_help_visible() {
        draw_link_picker(f, app, &palette);
    }
    if app.is_help_visible() {
        draw_help_overlay(f, app, &palette);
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
    if app.bookmarks_view {
        (" [S] SAVED ", palette.saved)
    } else if app.global_search_view {
        (" [H] SEARCH ", palette.warning)
    } else {
        match app.feed.source() {
            Some(Source::Lobsters) => (" [L] LOBSTERS ", palette.hot),
            Some(Source::HackerNews) => (" [H] HN ", palette.warning),
            Some(Source::Rss) => (" [R] RSS ", palette.accent),
            None => (" [A] ALL ", palette.success),
        }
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
        left_spans.push(Span::styled(
            brand,
            Style::default()
                .fg(palette.chip_fg)
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
        left_spans.push(Span::styled(" ", base_style));
        left_width += brand.width() + 1;
    }

    let tab_budget = total_width.saturating_sub(chip_width + 1);
    for (i, feed) in TAB_FEEDS.iter().enumerate() {
        let active = !app.bookmarks_view && !app.global_search_view && app.feed == *feed;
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

        if app.bookmarks_view {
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
        spans.push(Span::styled(
            brand,
            Style::default()
                .fg(palette.chip_fg)
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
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

fn draw_list(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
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
    let unread_filter = if app.hide_read && !app.bookmarks_view {
        " [unread]"
    } else {
        ""
    };
    let source_accent = if app.global_search_view {
        palette.warning
    } else {
        palette.source_color(app.feed.source(), app.bookmarks_view)
    };
    let title_line = if app.bookmarks_view {
        Line::from(vec![
            Span::styled(" pincer ", Style::default().fg(palette.muted)),
            Span::styled("— ", Style::default().fg(palette.border)),
            Span::styled(
                format!("Bookmarks ({}) ", app.bookmarks.len()),
                Style::default()
                    .fg(source_accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else if app.global_search_view {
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
    } else if app.nav_mode == NavMode::Infinite {
        Line::from(vec![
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
        ])
    } else {
        Line::from(vec![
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
        ])
    };

    if visible.is_empty() {
        let msg = if app.global_search_view {
            if app.global_search_loading {
                format!(
                    "{} Searching Hacker News for \"{}\"...",
                    app.spinner_char(),
                    app.global_search_query.as_deref().unwrap_or("")
                )
            } else {
                "No Hacker News stories matched your query. Press S to search again or Esc to return."
                    .to_string()
            }
        } else if let Some(ref query) = app.list_search_query {
            format!("No stories match filter \"{query}\". Press Esc to clear filter.")
        } else if app.bookmarks_view {
            if app.bookmarks.is_empty() {
                "No bookmarks yet. Press s on a story to save it.".to_string()
            } else {
                "No bookmarks available in this view.".to_string()
            }
        } else if app.stories_loading {
            format!("{} Loading stories...", app.spinner_char())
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

fn build_compact_story_items<'a>(
    app: &'a App,
    visible: &[usize],
    selected_idx: usize,
    inner_width: usize,
    palette: &Palette,
) -> Vec<ListItem<'a>> {
    let mut items = Vec::with_capacity(visible.len());
    for (row_pos, &index) in visible.iter().enumerate() {
        let s = &app.active_stories()[index];
        let read = app.is_story_read(s);
        let is_selected = row_pos == selected_idx;
        let mut spans = Vec::new();
        let mut prefix_width = 0usize;

        if app.feed.is_mixed() || app.bookmarks_view {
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
        let bookmarked = !app.bookmarks_view && app.is_bookmarked(s);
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
        spans.push(Span::styled(s.title.as_str(), title_style));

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

        // Source domain cue
        if let Some(domain) = story_domain(&s.url) {
            let dom_text = format!("  ({domain})");
            if dom_text.width() <= remaining {
                remaining = remaining.saturating_sub(dom_text.width());
                spans.push(Span::styled(
                    dom_text,
                    Style::default()
                        .fg(palette.muted)
                        .add_modifier(Modifier::ITALIC),
                ));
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

fn build_cozy_story_items<'a>(
    app: &'a App,
    visible: &[usize],
    selected_idx: usize,
    inner_width: usize,
    palette: &Palette,
) -> Vec<ListItem<'a>> {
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

        // Line 1: [bar] ▲ 142  [L] ✓★ Title  (domain.com)
        let mut line1: Vec<Span> = Vec::new();
        line1.push(bar_span.clone());
        let score_col = format!(" ▲{:>3}  ", s.score);
        let mut used1 = 1 + score_col.width();
        line1.push(Span::styled(score_col, palette.score_style(s.score)));

        if app.feed.is_mixed() || app.bookmarks_view {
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

        let bookmarked = !app.bookmarks_view && app.is_bookmarked(s);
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
        line1.push(Span::styled(s.title.as_str(), title_style));
        used1 += s.title.width();

        let remaining1 = inner_width.saturating_sub(used1);
        if let Some(domain) = story_domain(&s.url) {
            let dom_text = format!("  ({domain})");
            if dom_text.width() <= remaining1 {
                line1.push(Span::styled(
                    dom_text,
                    Style::default()
                        .fg(palette.muted)
                        .add_modifier(Modifier::ITALIC),
                ));
            }
        }

        // Line 2: [bar]        [tag1] [tag2]  ·  12 comments  ·  by alice
        let mut line2: Vec<Span> = Vec::new();
        line2.push(bar_span);
        line2.push(Span::raw("       "));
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

fn draw_article(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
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

    // Build bottom-right reading progress pill
    let total_lines = app.article_lines_len();
    let max_scroll = total_lines.saturating_sub(viewport_len);
    let pct = (app.article_scroll.min(max_scroll) * 100)
        .checked_div(max_scroll)
        .map(|v| v.min(100))
        .unwrap_or(100);
    let bar = progress_bar_string(pct, 100, 8);
    let progress_line = Line::from(vec![
        Span::styled(format!(" {bar} "), Style::default().fg(palette.accent)),
        Span::styled(format!("{pct:>3}% "), Style::default().fg(palette.muted)),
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

    let start = app.article_scroll.min(total_lines);
    let end = (start + viewport_len).min(total_lines);
    let base_style = Style::default().fg(palette.text);
    let match_style = Style::default()
        .fg(palette.chip_fg)
        .bg(palette.warning)
        .add_modifier(Modifier::BOLD);

    let mut visible_lines: Vec<Line> = Vec::with_capacity(end.saturating_sub(start));
    let mut visible_images: Vec<(usize, i16)> = Vec::new();

    for (vis_row, row) in app.article_rows()[start..end].iter().enumerate() {
        match row {
            ArticleDisplayRow::Text(line) => {
                visible_lines.push(style_rich_line(
                    line,
                    base_style,
                    None,
                    app.article_active_search.as_deref(),
                    match_style,
                    palette,
                ));
            }
            ArticleDisplayRow::ImageBody {
                image_idx,
                row_in_image,
            } => {
                visible_lines.push(Line::from(""));
                if !visible_images.iter().any(|(idx, _)| idx == image_idx) {
                    let top_y = vis_row as i16 - *row_in_image as i16;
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
    if app.can_render_pixel_images()
        && !app.image_lightbox_open
        && !app.link_picker_open
        && !app.is_help_visible()
    {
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

fn draw_image_lightbox(f: &mut Frame, app: &mut App, palette: &Palette) {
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

fn draw_link_picker(f: &mut Frame, app: &App, palette: &Palette) {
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

/// Renders a single line of comment/article text with lightweight rich styling:
/// - `> blockquote` lines get a colored left bar and italic quote tint
/// - `` `inline code` `` spans get a distinct fg/bg tint
/// - `http://` / `https://` URLs get link color + underline
/// - active search queries are highlighted with highest priority
fn style_rich_line(
    text: &str,
    base: Style,
    row_bg: Option<Color>,
    search_query: Option<&str>,
    match_style: Style,
    palette: &Palette,
) -> Line<'static> {
    let apply_bg = |mut s: Style| -> Style {
        if let Some(bg) = row_bg {
            s = s.bg(bg);
        }
        s
    };

    let trimmed_start = text.trim_start();
    if let Some(heading) = trimmed_start
        .strip_prefix("### ")
        .or_else(|| trimmed_start.strip_prefix("## "))
        .or_else(|| trimmed_start.strip_prefix("# "))
    {
        let heading_style = apply_bg(
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        );
        if let Some(query) = search_query {
            if !query.is_empty() {
                return Line::from(highlight_matches_spans(
                    heading,
                    query,
                    heading_style,
                    match_style,
                ));
            }
        }
        return Line::from(Span::styled(heading.to_string(), heading_style));
    }

    if let Some(quoted) = trimmed_start.strip_prefix('>') {
        let quote_body = quoted.strip_prefix(' ').unwrap_or(quoted);
        let quote_style = apply_bg(
            Style::default()
                .fg(palette.quote)
                .add_modifier(Modifier::ITALIC),
        );
        let mut spans = vec![Span::styled(
            "▎ ",
            apply_bg(Style::default().fg(palette.accent)),
        )];
        if let Some(query) = search_query {
            spans.extend(highlight_matches_spans(
                quote_body,
                query,
                quote_style,
                match_style,
            ));
        } else {
            spans.push(Span::styled(quote_body.to_string(), quote_style));
        }
        return Line::from(spans);
    }

    if let Some(query) = search_query {
        if !query.is_empty() {
            return Line::from(highlight_matches_spans(text, query, base, match_style));
        }
    }

    let code_style = Style::default().fg(palette.code_fg).bg(palette.code_bg);
    let link_style = apply_bg(
        Style::default()
            .fg(palette.link)
            .add_modifier(Modifier::UNDERLINED),
    );

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let next_tick = rest.find('`');
        let next_http = rest.find("http://");
        let next_https = rest.find("https://");
        let next_url = match (next_http, next_https) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };

        let next_special = match (next_tick, next_url) {
            (Some(t), Some(u)) => {
                if t < u {
                    Some((t, true))
                } else {
                    Some((u, false))
                }
            }
            (Some(t), None) => Some((t, true)),
            (None, Some(u)) => Some((u, false)),
            (None, None) => None,
        };

        match next_special {
            None => {
                spans.push(Span::styled(rest.to_string(), base));
                break;
            }
            Some((pos, true)) => {
                if pos > 0 {
                    spans.push(Span::styled(rest[..pos].to_string(), base));
                }
                let after_open = &rest[pos + 1..];
                if let Some(close) = after_open.find('`') {
                    if close > 0 {
                        spans.push(Span::styled(after_open[..close].to_string(), code_style));
                        rest = &after_open[close + 1..];
                        continue;
                    }
                }
                spans.push(Span::styled("`".to_string(), base));
                rest = after_open;
            }
            Some((pos, false)) => {
                if pos > 0 {
                    spans.push(Span::styled(rest[..pos].to_string(), base));
                }
                let from_url = &rest[pos..];
                let url_end = from_url
                    .find(|ch: char| {
                        ch.is_whitespace() || matches!(ch, ')' | ']' | '>' | '"' | '\'')
                    })
                    .unwrap_or(from_url.len());
                let (url_part, trailing) = from_url.split_at(url_end);
                let trimmed_url = url_part.trim_end_matches(['.', ',', ';', ':', '!', '?']);
                if trimmed_url.is_empty() {
                    spans.push(Span::styled(url_part.to_string(), base));
                } else {
                    spans.push(Span::styled(trimmed_url.to_string(), link_style));
                    let punct = &url_part[trimmed_url.len()..];
                    if !punct.is_empty() {
                        spans.push(Span::styled(punct.to_string(), base));
                    }
                }
                rest = trailing;
            }
        }
    }

    if spans.is_empty() {
        Line::from(Span::styled(String::new(), base))
    } else {
        Line::from(spans)
    }
}

/// Builds styled spans with case-insensitive occurrences of `query` highlighted.
/// Preserves multi-char Unicode lowercase expansions (e.g. `'İ'` → `"i\u{307}"`)
/// while mapping matched slices back to original byte boundaries.
fn highlight_matches_spans(
    line: &str,
    query: &str,
    base: Style,
    match_style: Style,
) -> Vec<Span<'static>> {
    let query_chars: Vec<char> = query.to_lowercase().chars().collect();
    if query_chars.is_empty() || line.is_empty() {
        return vec![Span::styled(line.to_string(), base)];
    }
    let mut lower: Vec<(char, usize, usize)> = Vec::with_capacity(line.len());
    for (byte_start, ch) in line.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lch in ch.to_lowercase() {
            lower.push((lch, byte_start, byte_end));
        }
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cursor_byte = 0usize;
    let mut index = 0usize;
    let qlen = query_chars.len();
    while index + qlen <= lower.len() {
        let on_start_boundary = index == 0 || lower[index].1 != lower[index - 1].1;
        let is_match = on_start_boundary
            && lower[index..index + qlen]
                .iter()
                .zip(query_chars.iter())
                .all(|((ch, _, _), q)| ch == q);
        if is_match {
            let start = lower[index].1;
            let end = lower[index + qlen - 1].2;
            if start > cursor_byte {
                spans.push(Span::styled(line[cursor_byte..start].to_string(), base));
            }
            spans.push(Span::styled(line[start..end].to_string(), match_style));
            cursor_byte = end;
            index += qlen;
            while index < lower.len() && lower[index].1 < cursor_byte {
                index += 1;
            }
        } else {
            index += 1;
        }
    }
    if cursor_byte < line.len() {
        spans.push(Span::styled(line[cursor_byte..].to_string(), base));
    }
    if spans.is_empty() {
        spans.push(Span::styled(line.to_string(), base));
    }
    spans
}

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

fn draw_comments(f: &mut Frame, app: &mut App, area: Rect, palette: &Palette) {
    let story_title = if !app.story_detail_title.is_empty() {
        format!(" {} ", app.story_detail_title)
    } else {
        app.current_story()
            .or_else(|| app.selected_story())
            .map(|s| format!(" {} ", s.title))
            .unwrap_or_else(|| " comments ".to_string())
    };
    let source_accent = palette.source_color(app.feed.source(), app.bookmarks_view);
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
    for span in &layout.spans {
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
            header_spans.push(Span::styled(
                "↳ ",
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
                    format!("▸ [collapsed]{suffix}"),
                    with_row_bg(
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::ITALIC),
                    ),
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
            window.push(apply_sel(Line::from("")));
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

fn build_keycap_spans<'a>(pairs: &[(&'a str, &'a str)], palette: &Palette) -> Vec<Span<'a>> {
    let key_style = Style::default()
        .fg(palette.keycap_fg)
        .add_modifier(Modifier::BOLD);
    let desc_style = Style::default().fg(palette.muted);
    let sep_style = Style::default().fg(palette.border);

    let mut spans = Vec::with_capacity(pairs.len() * 3);
    for (idx, &(key, desc)) in pairs.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" • ", sep_style));
        }
        spans.push(Span::styled(key, key_style));
        spans.push(Span::styled(desc, desc_style));
    }
    spans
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

    let (source_token, source_color) = if app.bookmarks_view {
        ("SRC:*", palette.saved)
    } else if app.global_search_view {
        ("SRC:H", palette.warning)
    } else {
        match app.feed.source() {
            Some(Source::Lobsters) => ("SRC:L", palette.hot),
            Some(Source::HackerNews) => ("SRC:H", palette.warning),
            Some(Source::Rss) => ("SRC:R", palette.accent),
            None => ("SRC:A", palette.success),
        }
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

    if app.bookmarks_view {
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
    } else if app.is_help_visible() {
        hint = "Recovery: Press ? or Esc to close help.".to_string();
        build_keycap_spans(&[("? / esc", "=close help"), ("q", "=quit")], palette)
    } else if app.link_picker_open {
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

fn draw_help_overlay(f: &mut Frame, app: &App, palette: &Palette) {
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
        help_row("T", "Cycle color theme live", palette),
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
                "  (dark | pincer | catppuccin | tokyo-night | gruvbox | light | ansi)  •  Density: ",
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
