use pincer_cli::api::{Comment, Feed, Story, StoryDetail};
use pincer_cli::app::{osc52_clipboard_sequence, App};
use ratatui::{backend::TestBackend, Terminal};

fn render(app: &mut App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| pincer_cli::ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area().height {
        for x in 0..buf.area().width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn mk_story(id: &str, title: &str, url: &str, tags: &[&str], user: &str) -> Story {
    Story {
        short_id: id.to_string(),
        title: title.to_string(),
        url: url.to_string(),
        score: 88,
        comment_count: 14,
        tags: tags.iter().map(|t| t.to_string()).collect(),
        submitter_user: user.to_string(),
        comments_url: format!("https://lobste.rs/s/{id}"),
        description_plain: String::new(),
        feed: Feed::Hottest,
    }
}

fn mk_comment(id: &str, depth: usize, body: &str) -> Comment {
    Comment {
        short_id: id.to_string(),
        comment_plain: body.to_string(),
        score: 10,
        depth,
        commenting_user: format!("user_{id}"),
        is_deleted: false,
    }
}

#[test]
fn collapsing_comment_hides_entire_reply_subtree_and_restores_on_expand() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![
        mk_comment("r0", 0, "Root zero body"),
        mk_comment("c1", 1, "Child reply hidden when folded"),
        mk_comment("c2", 2, "Grandchild reply hidden when folded"),
        mk_comment("r1", 0, "Next root body"),
    ];
    app.comment_selected = 0;

    let expanded = render(&mut app, 100, 26);
    assert!(expanded.contains("Child reply hidden when folded"));
    assert!(expanded.contains("Grandchild reply hidden when folded"));

    app.toggle_selected_comment_collapsed();
    let folded = render(&mut app, 100, 26);
    assert!(folded.contains("[collapsed] (+2 replies)"));
    assert!(!folded.contains("Child reply hidden when folded"));
    assert!(!folded.contains("Grandchild reply hidden when folded"));
    assert!(folded.contains("Next root body"));

    // Stepping down skips directly past the folded subtree to r1 (index 3)
    app.move_selection(1);
    assert_eq!(app.comment_selected, 3);

    // Expanding r0 brings descendants back
    app.comment_selected = 0;
    app.toggle_selected_comment_collapsed();
    let restored = render(&mut app, 100, 26);
    assert!(restored.contains("Child reply hidden when folded"));
}

#[test]
fn comment_thread_jumps_navigate_roots_and_parents() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![
        mk_comment("r0", 0, "Root 0"),
        mk_comment("c1", 1, "Child 1"),
        mk_comment("c2", 2, "Grandchild 2"),
        mk_comment("r1", 0, "Root 1"),
        mk_comment("c3", 1, "Child 3"),
    ];
    app.comment_selected = 2; // Grandchild 2

    assert!(app.jump_to_parent_comment());
    assert_eq!(app.comment_selected, 1, "parent of depth 2 is depth 1");
    assert!(app.jump_to_parent_comment());
    assert_eq!(app.comment_selected, 0, "parent of depth 1 is depth 0");
    assert!(!app.jump_to_parent_comment(), "root comment has no parent");

    assert!(app.next_root_comment());
    assert_eq!(app.comment_selected, 3, "J should jump to Root 1");
    assert!(!app.next_root_comment(), "no root after Root 1");

    app.comment_selected = 4; // Child 3 under Root 1
    assert!(app.prev_root_comment());
    assert_eq!(
        app.comment_selected, 3,
        "K from child jumps to its root first"
    );
    assert!(app.prev_root_comment());
    assert_eq!(app.comment_selected, 0, "K from Root 1 jumps to Root 0");
}

#[test]
fn list_search_filters_by_title_tag_domain_and_author() {
    let mut app = App::new();
    app.stories = vec![
        mk_story(
            "s1",
            "Fast Rust Terminal UI",
            "https://rust-lang.org/tui",
            &["rust", "tui"],
            "alice",
        ),
        mk_story(
            "s2",
            "OpenBSD Web Server Guide",
            "https://openbsd.org/httpd",
            &["openbsd", "security"],
            "bob",
        ),
        mk_story(
            "s3",
            "Kernel Fuzzing Notes",
            "https://lwn.net/fuzz",
            &["linux", "security"],
            "carol",
        ),
    ];

    app.start_list_search();
    assert!(app.is_search_mode());
    app.search_input = "#security openbsd".to_string();
    app.sync_live_list_search();

    let visible = app.visible_story_indices();
    assert_eq!(visible, vec![1]);

    let text = render(&mut app, 110, 24);
    assert!(text.contains("FILTER: #security openbsd"));
    assert!(text.contains("OpenBSD Web Server Guide"));
    assert!(!text.contains("Fast Rust Terminal UI"));

    app.search_input = "nonexistent-xyz".to_string();
    app.sync_live_list_search();
    let empty_text = render(&mut app, 110, 24);
    assert!(empty_text.contains("No stories match filter"));

    app.clear_list_search();
    assert!(!app.is_search_mode());
    assert_eq!(app.visible_story_count(), 3);
}

#[test]
fn split_pane_preview_renders_story_metadata_cached_comments_and_hit_regions() {
    let mut app = App::new();
    app.stories = vec![mk_story(
        "s1",
        "Fast Rust Terminal UI",
        "https://rust-lang.org/tui",
        &["rust", "tui"],
        "alice",
    )];
    app.cache_story_detail(
        Feed::Hottest,
        "s1".to_string(),
        StoryDetail {
            title: "Fast Rust Terminal UI".to_string(),
            url: "https://rust-lang.org/tui".to_string(),
            comments: vec![mk_comment("c1", 0, "Love the split pane layout!")],
        },
    );
    assert!(app.toggle_split_pane());

    let text = render(&mut app, 130, 28);
    assert!(text.contains("SPLIT"));
    assert!(text.contains("Preview"));
    assert!(text.contains("Love the split pane layout!"));
    assert!(app.hit_regions.tab_rects[0].is_some());
    assert!(app.hit_regions.list_inner.is_some());
}

#[test]
fn split_pane_preview_scrolls_long_content_and_ignores_empty_cached_comments() {
    let mut app = App::new();
    let mut long_story = mk_story(
        "s_long",
        "Long Self Post",
        "https://lobste.rs/s/s_long",
        &["rust"],
        "alice",
    );
    long_story.description_plain = (0..60)
        .map(|i| format!("Preview body paragraph line {i} with enough detail."))
        .collect::<Vec<_>>()
        .join("\n");
    app.stories = vec![long_story];
    app.toggle_split_pane();

    let top = render(&mut app, 130, 22);
    assert!(top.contains("Preview body paragraph line 0"));

    app.scroll_preview(25);
    let scrolled = render(&mut app, 130, 22);
    assert!(
        app.preview_scroll > 0,
        "preview scroll must not be clamped to 0 for tall preview content"
    );
    assert!(
        scrolled.contains("Preview body paragraph line 30"),
        "scrolled preview should reveal later lines:\n{scrolled}"
    );

    // A story with 0 cached comments should show quick actions instead of an empty comments header.
    let mut empty_comments_story = mk_story(
        "s_zero",
        "No Comments Yet",
        "https://example.com/zero",
        &["rust"],
        "bob",
    );
    empty_comments_story.comment_count = 0;
    app.stories = vec![empty_comments_story];
    app.selected = 0;
    app.preview_scroll = 0;
    app.cache_story_detail(
        Feed::Hottest,
        "s_zero".to_string(),
        StoryDetail {
            title: "No Comments Yet".to_string(),
            url: "https://example.com/zero".to_string(),
            comments: Vec::new(),
        },
    );
    let fallback = render(&mut app, 130, 22);
    assert!(fallback.contains("Open threaded comments"));
    assert!(!fallback.contains("Top comments (0 total)"));
}

#[test]
fn osc52_clipboard_sequence_encodes_direct_and_tmux_payloads() {
    let direct = osc52_clipboard_sequence("https://lobste.rs", false);
    assert_eq!(direct, "\x1b]52;c;aHR0cHM6Ly9sb2JzdGUucnM=\x07");

    let tmux = osc52_clipboard_sequence("https://lobste.rs", true);
    assert!(tmux.starts_with("\x1bPtmux;\x1b\x1b]52;c;"));
    assert!(tmux.ends_with("\x07\x1b\\"));
}

#[test]
fn link_picker_lists_urls_from_comments_and_articles() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![mk_comment(
        "c1",
        0,
        "Read https://rust-lang.org/ and https://lobste.rs/about for details.",
    )];
    app.comment_selected = 0;

    assert!(app.open_link_picker());
    assert_eq!(app.link_picker_links.len(), 2);
    let rendered = render(&mut app, 110, 28);
    assert!(rendered.contains("Comment Links"));
    assert!(rendered.contains("https://rust-lang.org/"));
    assert!(rendered.contains("https://lobste.rs/about"));

    app.move_link_picker(1);
    assert_eq!(
        app.selected_picker_link().map(|l| l.url.as_str()),
        Some("https://lobste.rs/about")
    );
    app.close_link_picker();
    assert!(!app.link_picker_open);
}

#[test]
fn global_hn_search_view_and_ask_show_rss_tabs_render() {
    let mut app = App::new();
    app.feed = Feed::HnAsk;
    let ask_text = render(&mut app, 130, 24);
    assert!(ask_text.contains("6 Ask"));
    assert!(ask_text.contains("7 Show"));
    assert!(ask_text.contains("8 RSS"));
    assert!(ask_text.contains("HN: Ask"));

    app.feed = Feed::Rss;
    let rss_empty = render(&mut app, 130, 24);
    assert!(rss_empty.contains("[R] RSS"));
    assert!(rss_empty.contains("No custom RSS feeds configured"));

    app.begin_global_search_fetch("ratatui".to_string());
    let loading = render(&mut app, 130, 24);
    assert!(loading.contains("HN Search: \"ratatui\""));
    assert!(loading.contains("[H] SEARCH"));

    app.apply_global_search_results(
        "ratatui".to_string(),
        vec![mk_story(
            "42",
            "Show HN: Ratatui 0.30",
            "https://ratatui.rs",
            &["hn"],
            "orhun",
        )],
    );
    let results = render(&mut app, 130, 24);
    assert!(results.contains("Show HN: Ratatui 0.30"));
}
