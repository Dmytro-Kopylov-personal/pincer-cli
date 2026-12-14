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

    // Long error reasons must wrap inside narrow terminals instead of clipping.
    app.fail_article(
        "Error loading article: site blocked automated access (HTTP 403 — press o to open in browser) TAIL_TOKEN_VISIBLE".to_string(),
    );
    let narrow_text = rendered_text(&render(&mut app, 44, 20));
    assert!(
        narrow_text.contains("TAIL_TOKEN_VISIBLE"),
        "long article error should wrap instead of clipping:\n{narrow_text}"
    );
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

#[test]
fn article_renders_inline_images_and_lightbox_and_respects_ansi_theme() {
    use pincer_cli::api::ArticleImage;
    use pincer_cli::config::Theme;

    let mut app = App::new();
    app.stories = vec![story()];
    app.begin_article(Feed::Hottest, "s1".to_string(), "Image Story".to_string());
    let images = vec![
        ArticleImage {
            url: "https://example.com/a.png".to_string(),
            alt: "System diagram".to_string(),
        },
        ArticleImage {
            url: "https://example.com/b.png".to_string(),
            alt: "Benchmark chart".to_string(),
        },
    ];
    app.load_article_content(
        "Image Story".to_string(),
        "Intro paragraph.\n\n[[PINCER_IMG:0]]\n\nMiddle paragraph.\n\n[[PINCER_IMG:1]]\n\nEnd."
            .to_string(),
        images,
    );

    let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([40, 180, 220, 255]),
    ));
    app.apply_article_image_loaded(
        0,
        "https://example.com/a.png".to_string(),
        img.clone(),
        None,
        0,
    );
    app.apply_article_image_loaded(1, "https://example.com/b.png".to_string(), img, None, 0);

    let buf = render(&mut app, 100, 32);
    let text = rendered_text(&buf);
    assert!(text.contains("2 imgs"), "header must show image count");
    assert!(
        text.contains("Figure 1: System diagram"),
        "inline caption should render below image"
    );
    assert!(
        text.contains('▀') || text.contains('▄'),
        "halfblocks fallback should render pixel cells in TestBackend"
    );

    // Open lightbox and step to image 2
    assert!(app.toggle_image_lightbox());
    let lb_text = rendered_text(&render(&mut app, 100, 32));
    assert!(lb_text.contains("Image 1/2"));
    assert!(lb_text.contains("System diagram"));
    assert!(lb_text.contains("Halfblocks"));

    app.step_image_lightbox(1);
    let lb2_text = rendered_text(&render(&mut app, 100, 32));
    assert!(lb2_text.contains("Image 2/2"));
    assert!(lb2_text.contains("Benchmark chart"));

    // ANSI theme must disable pixel images and never emit Color::Rgb
    app.theme = Theme::Ansi;
    let ansi_lb = render(&mut app, 100, 32);
    assert_no_rgb(&ansi_lb);
    app.close_image_lightbox();
    let ansi_article = render(&mut app, 100, 32);
    assert_no_rgb(&ansi_article);
    assert!(rendered_text(&ansi_article).contains("Image 1: System diagram"));

    // Toggle images off/on
    app.theme = Theme::Dark;
    assert!(!app.toggle_images_enabled());
    let off_text = rendered_text(&render(&mut app, 100, 32));
    assert!(off_text.contains("Image 1: System diagram"));
    assert!(app.toggle_images_enabled());
}

fn assert_no_rgb(buf: &Buffer) {
    use ratatui::style::Color;
    for y in 0..buf.area().height {
        for x in 0..buf.area().width {
            let style = buf[(x, y)].style();
            for color in [style.fg, style.bg].into_iter().flatten() {
                assert!(
                    !matches!(color, Color::Rgb(_, _, _)),
                    "ANSI theme must not emit truecolor at ({x},{y}): {color:?}"
                );
            }
        }
    }
}
