use pincer_cli::api::{Comment, Feed, Story};
use pincer_cli::app::App;
use pincer_cli::config::{ListDensity, Theme};
use ratatui::{backend::TestBackend, buffer::Buffer, style::Color, Terminal};

fn sample_story() -> Story {
    Story {
        short_id: "s1".to_string(),
        title: "Building a Fast Terminal UI in Rust".to_string(),
        url: "https://www.rust-lang.org/blog/tui".to_string(),
        score: 142,
        comment_count: 34,
        tags: vec!["rust".to_string(), "tui".to_string()],
        submitter_user: "alice".to_string(),
        comments_url: "https://lobste.rs/s/s1".to_string(),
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
fn tab_bar_and_domain_and_score_render_in_list_view() {
    let mut app = App::new();
    app.stories = vec![sample_story()];

    let text = rendered_text(&render(&mut app, 130, 24));
    assert!(text.contains(">< pincer"));
    assert!(text.contains("1 All"));
    assert!(text.contains("2 Lobsters Hot"));
    assert!(text.contains("4 HN Top"));
    assert!(text.contains("▲142"));
    assert!(text.contains("(rust-lang.org)"));
}

#[test]
fn cozy_density_renders_two_line_cards_with_score_and_tags() {
    let mut app = App::new();
    app.list_density = ListDensity::Cozy;
    app.stories = vec![sample_story()];

    let text = rendered_text(&render(&mut app, 110, 24));
    assert!(text.contains("COZY"));
    assert!(text.contains("▲142"));
    assert!(text.contains("(rust-lang.org)"));
    assert!(text.contains("[rust]"));
    assert!(text.contains("[tui]"));
    assert!(text.contains("34 comments"));
    assert!(text.contains("by alice"));
}

#[test]
fn comments_render_thread_rails_op_badge_collapsed_count_and_rich_text() {
    let mut app = App::new();
    let story = sample_story();
    app.set_current_story(story);
    app.enter_comments_view();
    app.comments = vec![
        Comment {
            short_id: "c1".to_string(),
            comment_plain: "> quoted line\nCheck `cargo test` at https://example.com/docs"
                .to_string(),
            score: 42,
            depth: 0,
            commenting_user: "alice".to_string(),
            is_deleted: false,
        },
        Comment {
            short_id: "c2".to_string(),
            comment_plain: "nested reply one".to_string(),
            score: 12,
            depth: 1,
            commenting_user: "bob".to_string(),
            is_deleted: false,
        },
        Comment {
            short_id: "c3".to_string(),
            comment_plain: "deeply nested reply".to_string(),
            score: 5,
            depth: 2,
            commenting_user: "carol".to_string(),
            is_deleted: false,
        },
    ];
    app.comments_loading = true;
    app.comments_expected_total = Some(10);

    let text = rendered_text(&render(&mut app, 110, 30));
    assert!(
        text.contains("OP"),
        "submitter comment should carry OP badge"
    );
    assert!(
        text.contains("▎"),
        "blockquote should render left quote rail"
    );
    assert!(
        text.contains("│"),
        "nested replies should render thread rails"
    );
    assert!(
        text.contains("3/10"),
        "progressive loading gauge should show progress"
    );

    app.comment_selected = 0;
    app.toggle_selected_comment_collapsed();
    let collapsed = rendered_text(&render(&mut app, 110, 30));
    assert!(collapsed.contains("[collapsed] (+2 replies)"));
}

#[test]
fn article_view_renders_reading_time_and_progress_on_wide_terminal() {
    let mut app = App::new();
    let story = sample_story();
    app.set_current_story(story.clone());
    app.begin_article(Feed::Hottest, story.short_id, story.title);
    let body = "word ".repeat(500);
    app.load_article_text("Building a Fast Terminal UI in Rust".to_string(), body);

    let text = rendered_text(&render(&mut app, 140, 26));
    assert!(text.contains("rust-lang.org"));
    assert!(text.contains("min read"));
    assert!(text.contains('%'));
}

#[test]
fn all_themes_cycle_and_render_and_ansi_stays_16_color_everywhere() {
    let mut t = Theme::Dark;
    let mut seen = Vec::new();
    for _ in 0..Theme::ALL.len() {
        seen.push(t);
        t = t.cycle();
    }
    assert_eq!(t, Theme::Dark, "cycle must wrap back to start");
    assert_eq!(seen.len(), 10);

    for theme in Theme::ALL {
        let mut app = App::new();
        app.theme = theme;
        app.stories = vec![sample_story()];
        app.list_density = ListDensity::Cozy;
        let buf = render(&mut app, 120, 28);
        if theme == Theme::Ansi {
            assert_no_rgb(&buf, "cozy list");
        }

        // Theme picker and toast must also stay strictly 16-color in ANSI mode.
        app.show_toast(pincer_cli::app::StatusLevel::Success, "Copied story URL");
        let toast_buf = render(&mut app, 120, 28);
        if theme == Theme::Ansi {
            assert_no_rgb(&toast_buf, "toast");
        }
        app.open_theme_picker();
        let picker_buf = render(&mut app, 120, 28);
        if theme == Theme::Ansi {
            assert_no_rgb(&picker_buf, "theme picker");
        }
        app.confirm_theme_picker();

        app.set_current_story(sample_story());
        app.enter_comments_view();
        app.comments = vec![Comment {
            short_id: "c1".to_string(),
            comment_plain: "> quote\n`code` https://example.com".to_string(),
            score: 120,
            depth: 1,
            commenting_user: "alice".to_string(),
            is_deleted: false,
        }];
        let buf = render(&mut app, 120, 28);
        if theme == Theme::Ansi {
            assert_no_rgb(&buf, "comments");
        }

        app.toggle_help();
        let buf = render(&mut app, 120, 28);
        if theme == Theme::Ansi {
            assert_no_rgb(&buf, "help overlay");
        }
    }
}

fn assert_no_rgb(buf: &Buffer, label: &str) {
    for y in 0..buf.area().height {
        for x in 0..buf.area().width {
            let style = buf[(x, y)].style();
            for color in [style.fg, style.bg].into_iter().flatten() {
                assert!(
                    !matches!(color, Color::Rgb(_, _, _)),
                    "ANSI theme emitted truecolor in {label} at ({x},{y}): {color:?}"
                );
            }
        }
    }
}

#[test]
fn extra_visual_flare_badges_skeleton_theme_picker_toast_and_reader_blocks() {
    let mut app = App::new();
    // 1. Skeleton loader renders shimmer lines while loading an empty list
    app.stories_loading = true;
    let loading_text = rendered_text(&render(&mut app, 100, 22));
    assert!(loading_text.contains("Loading stories..."));
    assert!(loading_text.contains('━'));
    app.stories_loading = false;

    // 2. Content-type badges ([PDF], [VID], [TEXT]), Cozy heat meter, and list search highlight
    let mut pdf_story = sample_story();
    pdf_story.short_id = "pdf1".to_string();
    pdf_story.title = "Rust Formal Verification Paper".to_string();
    pdf_story.url = "https://arxiv.org/pdf/2601.00001.pdf".to_string();
    pdf_story.score = 220;

    let mut vid_story = sample_story();
    vid_story.short_id = "vid1".to_string();
    vid_story.title = "Conference Talk on Rust Async".to_string();
    vid_story.url = "https://youtu.be/dQw4w9WgXcQ".to_string();
    vid_story.score = 45;

    let mut ask_story = sample_story();
    ask_story.short_id = "ask1".to_string();
    ask_story.title = "Ask HN: Best Rust TUI crates?".to_string();
    ask_story.url = "https://news.ycombinator.com/item?id=ask1".to_string();
    ask_story.comments_url = ask_story.url.clone();
    ask_story.description_plain = "Looking for recommendations".to_string();

    app.stories = vec![pdf_story, vid_story, ask_story];
    app.list_density = ListDensity::Cozy;
    app.list_search_query = Some("rust".to_string());
    let list_text = rendered_text(&render(&mut app, 130, 24));
    assert!(list_text.contains("[PDF]"));
    assert!(list_text.contains("[VID]"));
    assert!(list_text.contains("[TEXT]"));
    assert!(list_text.contains("▂▅█"));

    // 3. Visual theme picker live-previews and reverts cleanly on cancel
    app.open_theme_picker();
    let picker_text = rendered_text(&render(&mut app, 110, 28));
    assert!(picker_text.contains("Theme Picker"));
    assert!(picker_text.contains("rose-pine"));
    assert!(picker_text.contains("nord"));
    assert!(picker_text.contains("dracula"));
    assert!(picker_text.contains("██"));
    app.step_theme_picker(1);
    assert_eq!(app.theme, Theme::Pincer);
    app.cancel_theme_picker();
    assert_eq!(app.theme, Theme::Dark);

    // 4. Floating toast notification renders above the footer
    app.show_toast(pincer_cli::app::StatusLevel::Success, "Saved story");
    let toast_text = rendered_text(&render(&mut app, 110, 24));
    assert!(toast_text.contains("✓ Saved story"));

    // 5. Article hero header, dynamic ETA, fenced code blocks, and bullets
    let story = sample_story();
    app.set_current_story(story.clone());
    app.begin_article(Feed::Hottest, story.short_id, story.title);
    let body = format!(
        "# Heading One\n\n- Bullet item\n\n```rust\nfn main() {{}}\n```\n\n{}",
        "prose word ".repeat(300)
    );
    app.load_article_text("Building a Fast Terminal UI in Rust".to_string(), body);
    let art_text = rendered_text(&render(&mut app, 120, 28));
    assert!(art_text.contains("words"));
    assert!(art_text.contains("left") || art_text.contains("done"));
    assert!(art_text.contains("─── rust ───"));
    assert!(art_text.contains("• Bullet item"));

    // 6. Connected comment tree rails (├─ / └─) and dashed root thread divider (╌)
    app.enter_comments_view();
    app.comments = vec![
        Comment {
            short_id: "r1".to_string(),
            comment_plain: "first root".to_string(),
            score: 10,
            depth: 0,
            commenting_user: "alice".to_string(),
            is_deleted: false,
        },
        Comment {
            short_id: "c1".to_string(),
            comment_plain: "child reply".to_string(),
            score: 5,
            depth: 1,
            commenting_user: "bob".to_string(),
            is_deleted: false,
        },
        Comment {
            short_id: "r2".to_string(),
            comment_plain: "second root".to_string(),
            score: 8,
            depth: 0,
            commenting_user: "carol".to_string(),
            is_deleted: false,
        },
    ];
    let comments_text = rendered_text(&render(&mut app, 100, 24));
    assert!(comments_text.contains("└─"));
    assert!(comments_text.contains('╌'));
}
