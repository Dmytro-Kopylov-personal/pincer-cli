use crate::api::Source;
use crate::app::App;
use crate::config::Theme;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders},
};

pub(super) struct Palette {
    pub(super) text: Color,
    pub(super) muted: Color,
    pub(super) border: Color,
    pub(super) accent: Color,
    pub(super) warning: Color,
    pub(super) hot: Color,
    pub(super) success: Color,
    pub(super) saved: Color,
    pub(super) link: Color,
    pub(super) quote: Color,
    pub(super) code_fg: Color,
    pub(super) code_bg: Color,
    pub(super) selected_bg: Color,
    pub(super) selected_bar: Color,
    pub(super) selected_user_fg: Color,
    pub(super) selected_user_bg: Color,
    pub(super) op_fg: Color,
    pub(super) op_bg: Color,
    pub(super) banner_bg: Color,
    pub(super) banner_fg: Color,
    pub(super) ribbon_bg: Color,
    pub(super) ribbon_fg: Color,
    pub(super) chip_fg: Color,
    pub(super) overlay_bg: Color,
    pub(super) keycap_fg: Color,
    pub(super) rails: [Color; 5],
    pub(super) tag_colors: [Color; 5],
}

impl Palette {
    pub(super) fn from_app(app: &App) -> Self {
        Self::for_theme(app.theme, app.high_contrast)
    }

    pub(super) fn for_theme(theme: Theme, high_contrast: bool) -> Self {
        if high_contrast {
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
        match theme {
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
            Theme::RosePine => Self {
                text: Color::Rgb(224, 222, 244),
                muted: Color::Rgb(144, 140, 170),
                border: Color::Rgb(82, 79, 103),
                accent: Color::Rgb(156, 207, 216),
                warning: Color::Rgb(246, 193, 119),
                hot: Color::Rgb(235, 111, 146),
                success: Color::Rgb(49, 116, 143),
                saved: Color::Rgb(196, 167, 231),
                link: Color::Rgb(156, 207, 216),
                quote: Color::Rgb(235, 188, 186),
                code_fg: Color::Rgb(246, 193, 119),
                code_bg: Color::Rgb(31, 29, 46),
                selected_bg: Color::Rgb(38, 35, 58),
                selected_bar: Color::Rgb(235, 111, 146),
                selected_user_fg: Color::Rgb(25, 23, 36),
                selected_user_bg: Color::Rgb(246, 193, 119),
                op_fg: Color::Rgb(25, 23, 36),
                op_bg: Color::Rgb(235, 111, 146),
                banner_bg: Color::Rgb(25, 23, 36),
                banner_fg: Color::Rgb(224, 222, 244),
                ribbon_bg: Color::Rgb(31, 29, 46),
                ribbon_fg: Color::Rgb(144, 140, 170),
                chip_fg: Color::Rgb(25, 23, 36),
                overlay_bg: Color::Rgb(25, 23, 36),
                keycap_fg: Color::Rgb(235, 188, 186),
                rails: [
                    Color::Rgb(156, 207, 216),
                    Color::Rgb(246, 193, 119),
                    Color::Rgb(196, 167, 231),
                    Color::Rgb(235, 188, 186),
                    Color::Rgb(235, 111, 146),
                ],
                tag_colors: [
                    Color::Rgb(156, 207, 216),
                    Color::Rgb(246, 193, 119),
                    Color::Rgb(196, 167, 231),
                    Color::Rgb(235, 188, 186),
                    Color::Rgb(235, 111, 146),
                ],
            },
            Theme::Nord => Self {
                text: Color::Rgb(236, 239, 244),
                muted: Color::Rgb(147, 161, 182),
                border: Color::Rgb(76, 86, 106),
                accent: Color::Rgb(136, 192, 208),
                warning: Color::Rgb(235, 203, 139),
                hot: Color::Rgb(191, 97, 106),
                success: Color::Rgb(163, 190, 140),
                saved: Color::Rgb(180, 142, 173),
                link: Color::Rgb(129, 161, 193),
                quote: Color::Rgb(143, 188, 187),
                code_fg: Color::Rgb(235, 203, 139),
                code_bg: Color::Rgb(59, 66, 82),
                selected_bg: Color::Rgb(67, 76, 94),
                selected_bar: Color::Rgb(136, 192, 208),
                selected_user_fg: Color::Rgb(46, 52, 64),
                selected_user_bg: Color::Rgb(235, 203, 139),
                op_fg: Color::Rgb(46, 52, 64),
                op_bg: Color::Rgb(191, 97, 106),
                banner_bg: Color::Rgb(46, 52, 64),
                banner_fg: Color::Rgb(236, 239, 244),
                ribbon_bg: Color::Rgb(59, 66, 82),
                ribbon_fg: Color::Rgb(216, 222, 233),
                chip_fg: Color::Rgb(46, 52, 64),
                overlay_bg: Color::Rgb(46, 52, 64),
                keycap_fg: Color::Rgb(136, 192, 208),
                rails: [
                    Color::Rgb(136, 192, 208),
                    Color::Rgb(235, 203, 139),
                    Color::Rgb(180, 142, 173),
                    Color::Rgb(163, 190, 140),
                    Color::Rgb(208, 135, 112),
                ],
                tag_colors: [
                    Color::Rgb(136, 192, 208),
                    Color::Rgb(163, 190, 140),
                    Color::Rgb(180, 142, 173),
                    Color::Rgb(235, 203, 139),
                    Color::Rgb(208, 135, 112),
                ],
            },
            Theme::Dracula => Self {
                text: Color::Rgb(248, 248, 242),
                muted: Color::Rgb(148, 163, 199),
                border: Color::Rgb(98, 114, 164),
                accent: Color::Rgb(139, 233, 253),
                warning: Color::Rgb(241, 250, 140),
                hot: Color::Rgb(255, 121, 198),
                success: Color::Rgb(80, 250, 123),
                saved: Color::Rgb(189, 147, 249),
                link: Color::Rgb(139, 233, 253),
                quote: Color::Rgb(189, 147, 249),
                code_fg: Color::Rgb(255, 184, 108),
                code_bg: Color::Rgb(52, 55, 70),
                selected_bg: Color::Rgb(68, 71, 90),
                selected_bar: Color::Rgb(255, 121, 198),
                selected_user_fg: Color::Rgb(40, 42, 54),
                selected_user_bg: Color::Rgb(241, 250, 140),
                op_fg: Color::Rgb(40, 42, 54),
                op_bg: Color::Rgb(255, 121, 198),
                banner_bg: Color::Rgb(33, 34, 44),
                banner_fg: Color::Rgb(248, 248, 242),
                ribbon_bg: Color::Rgb(40, 42, 54),
                ribbon_fg: Color::Rgb(205, 214, 244),
                chip_fg: Color::Rgb(40, 42, 54),
                overlay_bg: Color::Rgb(33, 34, 44),
                keycap_fg: Color::Rgb(139, 233, 253),
                rails: [
                    Color::Rgb(139, 233, 253),
                    Color::Rgb(255, 121, 198),
                    Color::Rgb(189, 147, 249),
                    Color::Rgb(80, 250, 123),
                    Color::Rgb(255, 184, 108),
                ],
                tag_colors: [
                    Color::Rgb(139, 233, 253),
                    Color::Rgb(80, 250, 123),
                    Color::Rgb(189, 147, 249),
                    Color::Rgb(255, 184, 108),
                    Color::Rgb(255, 121, 198),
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

    pub(super) fn rail_color(&self, depth_index: usize) -> Color {
        self.rails[depth_index % self.rails.len()]
    }

    pub(super) fn tag_color(&self, tag: &str) -> Color {
        let hash = tag.bytes().fold(0usize, |acc, b| {
            acc.wrapping_mul(31).wrapping_add(b as usize)
        });
        self.tag_colors[hash % self.tag_colors.len()]
    }

    pub(super) fn source_color(&self, source: Option<Source>, bookmarks_view: bool) -> Color {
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

    pub(super) fn score_style(&self, score: i32) -> Style {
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

/// Brand emblem (` >< pincer `) with a subtle 2-stop gradient in truecolor
/// themes and crisp accessible contrast in `Theme::Ansi` / `high_contrast`.
pub(super) fn brand_badge_spans(app: &App, palette: &Palette) -> Vec<Span<'static>> {
    let text = " >< pincer ";
    if app.high_contrast || app.theme == Theme::Ansi {
        return vec![Span::styled(
            text,
            Style::default()
                .fg(palette.chip_fg)
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD),
        )];
    }
    if let (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) = (palette.hot, palette.accent) {
        let chars: Vec<char> = text.chars().collect();
        let denom = chars.len().saturating_sub(1).max(1) as f32;
        return chars
            .into_iter()
            .enumerate()
            .map(|(i, ch)| {
                let t = i as f32 / denom;
                let r = (f32::from(r1) + (f32::from(r2) - f32::from(r1)) * t).round() as u8;
                let g = (f32::from(g1) + (f32::from(g2) - f32::from(g1)) * t).round() as u8;
                let b = (f32::from(b1) + (f32::from(b2) - f32::from(b1)) * t).round() as u8;
                Span::styled(
                    ch.to_string(),
                    Style::default()
                        .fg(palette.chip_fg)
                        .bg(Color::Rgb(r, g, b))
                        .add_modifier(Modifier::BOLD),
                )
            })
            .collect();
    }
    vec![Span::styled(
        text,
        Style::default()
            .fg(palette.chip_fg)
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD),
    )]
}

/// Chip styling that stays legible on the banner background in every theme.
pub(super) fn chip_style(app: &App, palette: &Palette, background: Color) -> Style {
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

pub(super) fn rounded_block<'a>(palette: &Palette) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(palette.border))
}

pub(super) fn story_domain(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    let clean = host.strip_prefix("www.").unwrap_or(host);
    (!clean.is_empty()).then(|| clean.to_string())
}

pub(super) fn progress_bar_string(current: usize, total: usize, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let filled = (current.min(total) * width).checked_div(total).unwrap_or(0);
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

/// Renders a single line inside a fenced or indented code block with a left
/// accent rail and subtle tinted code surface.
pub(super) fn style_code_block_line(
    text: &str,
    search_query: Option<&str>,
    match_style: Style,
    palette: &Palette,
) -> Line<'static> {
    let code_style = Style::default().fg(palette.code_fg).bg(palette.code_bg);
    let mut spans = vec![Span::styled(
        "▎ ",
        Style::default().fg(palette.warning).bg(palette.code_bg),
    )];
    if let Some(query) = search_query {
        if !query.is_empty() {
            spans.extend(highlight_matches_spans(
                text,
                query,
                code_style,
                match_style,
            ));
            return Line::from(spans);
        }
    }
    spans.push(Span::styled(text.to_string(), code_style));
    Line::from(spans)
}

/// Renders a single line of comment/article text with lightweight rich styling:
/// - `#` / `##` / `###` markdown headings with distinct visual hierarchy
/// - `- ` / `* ` / `• ` bullet list items with accented bullet glyph
/// - `> blockquote` lines get a colored left bar and italic quote tint
/// - `` `inline code` `` spans get a distinct fg/bg tint
/// - `http://` / `https://` URLs get link color + underline
/// - active search queries are highlighted with highest priority
pub(super) fn style_rich_line(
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
    if let Some((heading, heading_style)) = trimmed_start
        .strip_prefix("### ")
        .map(|h| {
            (
                h,
                apply_bg(
                    Style::default()
                        .fg(palette.warning)
                        .add_modifier(Modifier::BOLD),
                ),
            )
        })
        .or_else(|| {
            trimmed_start.strip_prefix("## ").map(|h| {
                (
                    h,
                    apply_bg(
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                )
            })
        })
        .or_else(|| {
            trimmed_start.strip_prefix("# ").map(|h| {
                (
                    h,
                    apply_bg(
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                    ),
                )
            })
        })
    {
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

    if let Some(bullet_body) = trimmed_start
        .strip_prefix("- ")
        .or_else(|| trimmed_start.strip_prefix("* "))
        .or_else(|| trimmed_start.strip_prefix("• "))
    {
        let leading_spaces = text.len() - trimmed_start.len();
        let indent = &text[..leading_spaces];
        let mut spans = Vec::new();
        if !indent.is_empty() {
            spans.push(Span::styled(indent.to_string(), base));
        }
        spans.push(Span::styled(
            "• ",
            apply_bg(
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ));
        if let Some(query) = search_query {
            if !query.is_empty() {
                spans.extend(highlight_matches_spans(
                    bullet_body,
                    query,
                    base,
                    match_style,
                ));
                return Line::from(spans);
            }
        }
        let body_line = style_rich_line(bullet_body, base, row_bg, None, match_style, palette);
        spans.extend(body_line.spans);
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
pub(super) fn highlight_matches_spans(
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

pub(super) fn build_keycap_spans<'a>(
    pairs: &[(&'a str, &'a str)],
    palette: &Palette,
) -> Vec<Span<'a>> {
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
