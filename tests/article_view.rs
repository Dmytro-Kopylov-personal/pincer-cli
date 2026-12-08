use pincer_cli::api::{Feed, Story};
use pincer_cli::app::App;
use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

fn story() -> Story {
    Story {
        short_id: "s1".to_string(),
        title: "Story title".to_string(),
        url: "https://example.com/s1".to_string(),
        score: 10,
        comment_count: 3,
        tags: Vec::new(),
        submitter_user: "alice".to_string(),
        comments_url: "https://example.com/s1/comments".to_string(),
        description_plain: String::new(),
        feed: Feed::Hottest,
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

#[test]
fn article_view_renders_title_and_wrapped_body() {
    let mut app = App::new();
    app.stories = vec![story()];
    app.begin_article(Feed::Hottest, "s1".to_string(), "Story title".to_string());
    app.load_article_text(
        "Story title".to_string(),
        "paragraph one with plenty of words to wrap\n\nparagraph two continues the body text"
            .to_string(),
    );

    let text = rendered_text(&render(&mut app, 40, 20));
    assert!(
        text.contains("MODE ARTICLE"),
        "banner must show ARTICLE mode"
    );
    assert!(text.contains("paragraph one with plenty"));
    assert!(text.contains("paragraph two continues"));
    assert!(
        !text.contains("Story title\nStory title"),
        "no duplicate title line"
    );
}

#[test]
fn article_loading_and_error_states_render_recovery_hints() {
    let mut app = App::new();
    app.stories = vec![story()];
    app.begin_article(Feed::Hottest, "s1".to_string(), "Story title".to_string());
    app.begin_article_fetch("https://example.com/s1".to_string());
    let text = rendered_text(&render(&mut app, 60, 20));
    assert!(text.contains("Loading article..."));

    app.fail_article(
        "Error loading article: PDF documents cannot be previewed in the terminal".to_string(),
    );
    let text = rendered_text(&render(&mut app, 80, 20));
    assert!(text.contains("Could not load the article"));
    assert!(text.contains("PDF documents cannot be previewed in the terminal"));
    assert!(text.contains("Press r to retry"));
    assert!(text.contains("Esc to go back"));
}

#[test]
fn long_article_scrolls_without_overflowing_borders() {
    let mut app = App::new();
    app.stories = vec![story()];
    app.begin_article(Feed::Hottest, "s1".to_string(), "Story title".to_string());
    let long_body: String = (0..120)
        .map(|i| format!("sentence number {i} keeps the text flowing."))
        .collect::<Vec<_>>()
        .join("\n\n");
    app.load_article_text("Story title".to_string(), long_body);

    let width = 40u16;
    let buf = render(&mut app, width, 20);
    let border_col = width - 1;
    let mut saw_border = false;
    for y in 0..buf.area().height {
        let sym = buf[(border_col, y)].symbol();
        if sym == "\u{2502}" || sym == "\u{2510}" || sym == "\u{2518}" {
            saw_border = true;
        }
    }
    assert!(
        saw_border,
        "article text must never overwrite the right border"
    );

    // Scrolling: bottom of the article must be reachable without panics.
    app.jump_bottom();
    render(&mut app, width, 20);
    app.article_page(-1);
    render(&mut app, width, 20);
}

#[test]
fn article_search_jumps_to_match_region() {
    let mut app = App::new();
    app.stories = vec![story()];
    app.begin_article(Feed::Hottest, "s1".to_string(), "Story title".to_string());
    let body: String = (0..40)
        .map(|i| format!("filler line number {i} with nothing to find"))
        .chain(std::iter::once("the TARGET phrase sits here".to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    app.load_article_text("Story title".to_string(), body);
    // The real UI wraps the article during the draw that precedes input,
    // so the search operates on the wrapped lines; mirror that here.
    app.ensure_article_lines(77);

    app.start_article_search();
    app.search_input = "target".to_string();
    app.apply_article_search();
    assert!(app.article_scroll > 0, "scroll must jump to the match");

    let buf = render(&mut app, 80, 24);
    assert!(rendered_text(&buf).contains("the TARGET phrase sits here"));
}
