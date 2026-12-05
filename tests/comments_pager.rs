use pincer_cli::api::{Comment, Feed, StoryDetail};
use pincer_cli::app::{App, View};
use ratatui::{backend::TestBackend, Terminal};

fn mk_comment(short_id: &str, body: &str) -> Comment {
    Comment {
        short_id: short_id.to_string(),
        comment_plain: body.to_string(),
        score: 3,
        depth: 0,
        commenting_user: format!("user_{short_id}"),
        is_deleted: false,
    }
}

fn story_detail(comments: Vec<Comment>) -> StoryDetail {
    StoryDetail {
        title: "story".to_string(),
        url: String::new(),
        comments,
    }
}

fn render(app: &mut App, w: u16, h: u16) -> String {
    let backend = TestBackend::new(w, h);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| pincer_cli::ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer();
    let mut rendered = String::new();
    for y in 0..buf.area().height {
        for x in 0..buf.area().width {
            rendered.push_str(buf[(x, y)].symbol());
        }
        rendered.push('\n');
    }
    rendered
}

fn big_body() -> String {
    "word ".repeat(400)
}

#[test]
fn selected_tall_comment_is_visible_at_the_top_of_the_pane() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![
        mk_comment("small0", "hello"),
        mk_comment("small1", "hello"),
        mk_comment("big", &big_body()),
        mk_comment("small3", "hello"),
        mk_comment("small4", "hello"),
    ];
    app.comment_selected = 2;

    let out = render(&mut app, 80, 24);
    assert!(
        out.contains("user_big"),
        "selected tall comment should be visible, got:\n{out}"
    );
    assert!(
        !out.contains("user_small0"),
        "earlier comment should have scrolled off, got:\n{out}"
    );
}

#[test]
fn tall_comment_scrolls_by_lines_before_moving_to_the_next_comment() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![mk_comment("big", &big_body()), mk_comment("small", "hello")];
    app.ensure_wrapped_comments(60, 6);
    app.sync_comments_viewport(10);
    app.comment_selected = 0;

    let body_lines = app.wrapped_comment_lines(0).expect("wrapped").len();
    let max_scroll = body_lines + 1 - 10;

    for _ in 0..max_scroll {
        app.move_selection(1);
        assert_eq!(
            app.comment_selected, 0,
            "j should stay inside the tall comment"
        );
    }
    assert_eq!(app.comments_scroll(), max_scroll);

    app.move_selection(1);
    assert_eq!(
        app.comment_selected, 1,
        "j should move on once the tail is shown"
    );

    app.move_selection(-1);
    assert_eq!(
        app.comment_selected, 0,
        "k should hop back to the tall comment"
    );
    assert_eq!(
        app.comments_scroll(),
        max_scroll,
        "moving up should land on the tall comment's tail"
    );
    app.move_selection(-1);
    assert_eq!(
        app.comments_scroll(),
        max_scroll - 1,
        "k should scroll up a line"
    );
}

#[test]
fn page_keys_advance_by_a_viewport_within_a_tall_comment() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![mk_comment("big", &big_body()), mk_comment("small", "hello")];
    app.ensure_wrapped_comments(60, 6);
    app.sync_comments_viewport(10);
    app.comment_selected = 0;

    app.page_comments(true);
    assert_eq!(app.comments_scroll(), 10);
    assert_eq!(app.comment_selected, 0);

    app.page_comments(true);
    assert_eq!(app.comments_scroll(), 20);

    app.page_comments(false);
    assert_eq!(app.comments_scroll(), 10);
}

#[test]
fn esc_then_reenter_keeps_selection_for_the_same_story() {
    let mut app = App::new();
    app.enter_comments_view();
    let comments = vec![
        mk_comment("big0", &big_body()),
        mk_comment("small1", "hello"),
        mk_comment("small2", "hello"),
    ];
    app.load_comments_detail(Feed::Hottest, "s1", story_detail(comments.clone()));
    app.comment_selected = 1;
    let out1 = render(&mut app, 80, 24);
    assert!(out1.contains("user_small1"), "scroll-down view ok");

    app.return_to_list();
    app.load_comments_detail(Feed::Hottest, "s1", story_detail(comments));

    assert_eq!(app.comment_selected, 1, "re-entry must keep the selection");
    let out2 = render(&mut app, 80, 24);
    assert!(
        out2.contains("user_small1"),
        "comments should still be visible after re-entry, got:\n{out2}"
    );
}

#[test]
fn opening_a_different_story_resets_selection_and_search() {
    let mut app = App::new();
    app.enter_comments_view();
    app.load_comments_detail(
        Feed::Hottest,
        "s1",
        story_detail(vec![mk_comment("a1", "rust is great")]),
    );
    app.search_input = "rust".to_string();
    app.apply_search();
    app.comment_selected = 0;

    app.load_comments_detail(
        Feed::Hottest,
        "s2",
        story_detail(vec![mk_comment("b1", "hello world")]),
    );

    assert_eq!(app.comment_selected, 0);
    assert!(
        app.active_search.is_none(),
        "search must reset for a new story"
    );
    assert!(app.search_input.is_empty());

    let out = render(&mut app, 80, 24);
    assert!(
        out.contains("user_b1"),
        "story B comments should be visible, got:\n{out}"
    );
}

#[test]
fn return_to_list_cancels_a_pending_comments_load() {
    let mut app = App::new();
    app.begin_comments_loading(Feed::Hottest, "s1".to_string(), "story".to_string());
    assert!(app.comments_loading);

    app.return_to_list();

    assert_eq!(app.current_view(), View::List);
    assert!(!app.comments_loading);
    assert!(app.pending_comment_story_id.is_none());
}

#[test]
fn collapsing_and_expanding_a_tall_selected_comment_keeps_it_visible() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![mk_comment("big", &big_body()), mk_comment("small", "hello")];
    app.ensure_wrapped_comments(60, 6);
    app.sync_comments_viewport(10);
    app.comment_selected = 0;
    app.move_selection(1);
    app.move_selection(1);
    assert!(
        app.comments_scroll() > 0,
        "precondition: scrolled into the comment"
    );

    app.toggle_selected_comment_collapsed();
    let out = render(&mut app, 80, 24);
    assert!(
        out.contains("user_big") && out.contains("[collapsed]"),
        "collapsed tall comment must stay visible, got:\n{out}"
    );

    app.toggle_selected_comment_collapsed();
    let out = render(&mut app, 80, 24);
    assert!(
        out.contains("user_big"),
        "expanded tall comment must stay visible, got:\n{out}"
    );
}

#[test]
fn jump_bottom_on_tall_last_comment_shows_its_header() {
    let mut app = App::new();
    app.enter_comments_view();
    app.comments = vec![mk_comment("small", "hello"), mk_comment("big", &big_body())];
    app.comment_selected = 0;

    app.jump_bottom();
    assert_eq!(app.comment_selected, 1);

    let out = render(&mut app, 80, 24);
    assert!(
        out.contains("user_big"),
        "tall last comment header should be visible, got:\n{out}"
    );
    assert!(!out.contains("user_small"), "previous comment scrolled off");
}
