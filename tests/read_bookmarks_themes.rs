use pincer_cli::api::{Feed, Story};
use pincer_cli::app::App;
use pincer_cli::config::Theme;
use ratatui::{backend::TestBackend, buffer::Buffer, style::Color, Terminal};

fn story(short_id: &str, feed: Feed, title: &str) -> Story {
    Story {
        short_id: short_id.to_string(),
        title: title.to_string(),
        url: format!("https://example.com/{short_id}"),
        score: 10,
        comment_count: 4,
        tags: Vec::new(),
        submitter_user: "alice".to_string(),
        comments_url: format!("https://example.com/{short_id}/comments"),
        description_plain: String::new(),
        feed,
    }
}

fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| pincer_cli::ui::draw(f, app)).unwrap();
    term.backend().buffer().clone()
}

fn rendered_text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area().height {
        for x in 0..buf.area().width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn cell_of(buf: &Buffer, needle: &str) -> Option<(u16, u16)> {
    for y in 0..buf.area().height {
        let mut line = String::new();
        for x in 0..buf.area().width {
            line.push_str(buf[(x, y)].symbol());
        }
        if let Some(byte_index) = line.find(needle) {
            return Some((line[..byte_index].chars().count() as u16, y));
        }
    }
    None
}

#[test]
fn read_stories_get_a_check_marker_and_a_muted_title() {
    let mut app = App::new();
    app.stories = vec![
        story("a", Feed::Hottest, "Read story"),
        story("b", Feed::Hottest, "Unread story"),
    ];
    app.mark_story_read(Feed::Hottest, "a");

    let buf = render(&mut app, 100, 20);
    let text = rendered_text(&buf);
    assert_eq!(
        text.matches('✓').count(),
        1,
        "only the read story should carry the non-color read marker"
    );

    let (read_x, read_y) = cell_of(&buf, "Read story").expect("read title should render");
    let (unread_x, unread_y) = cell_of(&buf, "Unread story").expect("unread title should render");
    assert_ne!(
        buf[(read_x, read_y)].style().fg,
        buf[(unread_x, unread_y)].style().fg,
        "read titles must be visually muted compared to unread titles"
    );
}

#[test]
fn unread_filter_hides_read_stories_and_explains_the_empty_state() {
    let mut app = App::new();
    app.stories = vec![
        story("a", Feed::Hottest, "Read story"),
        story("b", Feed::Hottest, "Unread story"),
    ];
    app.mark_story_read(Feed::Hottest, "a");
    app.toggle_hide_read();

    let text = rendered_text(&render(&mut app, 100, 20));
    assert!(!text.contains("Read story"), "read story must be hidden");
    assert!(text.contains("Unread story"));
    assert!(text.contains("UNREAD"), "banner must surface active filter");

    app.mark_story_read(Feed::Hottest, "b");
    app.clamp_list_selection();
    let text = rendered_text(&render(&mut app, 100, 20));
    assert!(text.contains("All stories are read"));
}

#[test]
fn bookmarks_view_renders_saved_stories_with_a_saved_chip() {
    let mut app = App::new();
    app.feed = Feed::HnTop;
    app.stories = vec![story("42", Feed::HnTop, "Saved HN story")];
    assert_eq!(app.toggle_selected_bookmark(), Some(true));

    let feed_text = rendered_text(&render(&mut app, 100, 20));
    assert!(
        feed_text.contains('★'),
        "saved stories should be marked in the feed"
    );

    app.toggle_bookmarks_view();
    let text = rendered_text(&render(&mut app, 100, 20));
    assert!(text.contains("Bookmarks (1)"));
    assert!(text.contains("[S] SAVED"));
    assert!(text.contains("Saved HN story"));
    assert!(text.contains("SRC:*"));
}

#[test]
fn empty_bookmarks_view_suggests_how_to_save() {
    let mut app = App::new();
    app.toggle_bookmarks_view();
    let text = rendered_text(&render(&mut app, 100, 20));
    assert!(text.contains("No bookmarks yet"));
    assert!(text.contains("Press s"));
}

#[test]
fn unread_unbookmarked_rows_have_no_left_gutter() {
    let mut app = App::new();
    app.stories = vec![
        story("a", Feed::Hottest, "Unread title"),
        story("b", Feed::Hottest, "Read title"),
    ];
    app.mark_story_read(Feed::Hottest, "b");

    let buf = render(&mut app, 100, 20);
    let (unread_x, _) = cell_of(&buf, "Unread title").expect("unread title");
    let (read_x, _) = cell_of(&buf, "Read title").expect("read title");
    assert_eq!(
        unread_x, 1,
        "unread/unbookmarked rows must start at the list's left edge"
    );
    assert!(
        (read_x - unread_x) <= 2,
        "the read marker must stay compact, not reserve a gutter"
    );
}

#[test]
fn wide_unicode_titles_keep_metadata_by_display_width() {
    let mut app = App::new();
    app.stories = vec![story("a", Feed::Hottest, "漢字漢字漢字漢字漢字")];
    let text = rendered_text(&render(&mut app, 28, 20));
    assert!(
        text.contains("(4c)"),
        "metadata fitting must use display width, not byte length: {text}"
    );
}

#[test]
fn mixed_feed_shows_source_tokens_per_story() {
    let mut app = App::new();
    app.feed = Feed::All;
    app.stories = vec![
        story("l1", Feed::Hottest, "Lobsters story"),
        story("h1", Feed::HnTop, "HN story"),
    ];
    let text = rendered_text(&render(&mut app, 120, 20));
    assert!(text.contains("[A] ALL"));
    assert!(text.contains("SRC:A"));
    assert!(text.contains("[L]"));
    assert!(text.contains("[H]"));
}

#[test]
fn light_theme_uses_dark_text() {
    let mut app = App::new();
    app.theme = Theme::Light;
    app.stories = vec![story("a", Feed::Hottest, "Light theme story")];

    let buf = render(&mut app, 100, 20);
    let (x, y) = cell_of(&buf, "Light theme story").expect("title should render");
    assert_eq!(
        buf[(x, y)].style().fg,
        Some(Color::Black),
        "light theme must use dark text"
    );
    assert!(rendered_text(&buf).contains("THEME LIGHT"));
}

#[test]
fn ansi_theme_never_emits_truecolor_values() {
    let mut app = App::new();
    app.theme = Theme::Ansi;
    app.stories = vec![story("a", Feed::Hottest, "Ansi theme story")];

    let buf = render(&mut app, 100, 20);
    for y in 0..buf.area().height {
        for x in 0..buf.area().width {
            let style = buf[(x, y)].style();
            for color in [style.fg, style.bg].into_iter().flatten() {
                assert!(
                    !matches!(color, Color::Rgb(_, _, _)),
                    "ANSI theme must not use truecolor at ({x},{y}): {color:?}"
                );
            }
        }
    }
}
