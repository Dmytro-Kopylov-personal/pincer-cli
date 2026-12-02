# Architecture

This document describes how `pincer-cli` is put together: the runtime model, the
state machine, the data and caching layers, and the tradeoffs behind them. It is
meant to be the starting point for anyone changing the code, not a user manual
(see [README.md](README.md) for controls and configuration).

## Design goals

1. **The UI thread never blocks on network I/O.** Network work always happens on
   background threads; results arrive over channels and are applied in the main
   loop. (Startup disk-cache hydration is a bounded synchronous read.)
2. **One source of truth.** All mutable application state lives in
   [`App`](src/app.rs). Loaders return data; the main loop decides what to apply.
3. **Explicit flow.** List, comments, article, search, help, and quit are modeled
   as a small state machine rather than ad-hoc booleans.
4. **Bounded work.** Every cache is capacity-bounded, network retries are
   capped, and background prefetch has a configurable page budget.
5. **Provider-agnostic UI.** Lobsters and Hacker News are adapted behind
   [`src/api.rs`](src/api.rs); the UI only sees `Story`, `Comment`, and
   `ArticleText`.
6. **Accessibility is not color-only.** Read/bookmark/source/selection state all
   have textual or shape cues in addition to styling.

## System overview

```text
                 stdin (crossterm events)
                          │
                          ▼
┌─────────────────────────────────────────────────────────────┐
│ main.rs — terminal loop                                     │
│  • poll input, handle keys, drive flow transitions          │
│  • drain result channels, apply stale checks, draw          │
└───────────────┬───────────────────────────────┬─────────────┘
                │                               │
       reads/writes state                     spawns work
                │                               │
                ▼                               ▼
┌──────────────────────────┐       ┌───────────────────────────┐
│ app.rs — App             │       │ background loaders        │
│  • flow state machine    │       │  • stories / prefetch     │
│  • per-feed story state  │       │  • comments (progressive) │
│  • caches (stories,      │◄──────┤  • article fetch/extract  │
│    comments, article)    │ mpsc  └─────────────┬─────────────┘
│  • read/bookmark state   │                     │
│  • search/collapse state │                     ▼
└──────────┬───────────────┘       ┌───────────────────────────┐
           │                       │ api.rs                    │
           ▼                       │  • Lobsters / HN adapters │
┌──────────────────────────┐       │  • All-feed merging       │
│ ui.rs — rendering        │       │  • article extraction     │
│  • list/comments/article │       └─────────────┬─────────────┘
│  • themes, status, help  │                     │
└──────────────────────────┘                     ▼
                                   ┌───────────────────────────┐
                                   │ HTTP (reqwest, rustls)    │
                                   └───────────────────────────┘

 Auxiliary: cache.rs (TTL + on-disk cache), settings.rs (config/env),
 state.rs (persisted session state), config.rs (config schema),
 keymap.rs (actions and bindings).
```

## Module map

| Module | Responsibility |
|---|---|
| [`src/main.rs`](src/main.rs) | Terminal setup, event loop, key handling, background loaders, channel plumbing, state load/save. |
| [`src/app.rs`](src/app.rs) | `App` state, flow machine, per-feed state, selection/navigation, caches, read tracking, bookmarks, article view state, search/collapse state. |
| [`src/api.rs`](src/api.rs) | Provider adapters (Lobsters, HN), mixed `All` feed, HTTP retries/timeouts, article readability extraction, permalinks. |
| [`src/ui.rs`](src/ui.rs) | Rendering for banner/list/comments/article/status/help; theme palettes. |
| [`src/cache.rs`](src/cache.rs) | TTL story cache value plus on-disk story/comment cache. |
| [`src/settings.rs`](src/settings.rs) | Resolves defaults → config file → environment into `RuntimeSettings`. |
| [`src/state.rs`](src/state.rs) | `state.json` schema and load/save. |
| [`src/config.rs`](src/config.rs) | Config file schema and `Theme`. |
| [`src/keymap.rs`](src/keymap.rs) | `KeyAction` enum and per-context vim/plain bindings. |

## Runtime loop

The loop in [`run()`](src/main.rs) is a repeated sequence:

1. `tick_frame()` for profiling/spinner counters.
2. Drain channels (stories, prefetch, comments, article) and apply results.
3. Run scheduled work: queued refresh, keepalive refresh, tab freshness,
   infinite-scroll auto-preload.
4. Apply restored selection once stories are available.
5. Draw **only if** there was input, a redraw was requested, or a load is in
   flight.
6. Poll input: 80 ms while loading, 200 ms while idle.

### Redraw discipline

`App` carries a `needs_redraw` flag. State-mutating methods set it; the loop
consumes it after a draw. Loaders never touch the terminal. The comments
renderer reconciles scroll state during draw, so renderer-side fixes must not
request another redraw (that would spin the loop).

### Effects, not states

Loading, refreshing, browser opens, and fetches are effects. They are
represented by flags/status text and channel messages, not long-lived flow
states. The flow machine only describes what the user is looking at.

### Staleness and cancellation

- **Stories**: every load carries a request ID. `switch_feed`, refresh, and mode
  changes bump it; results for an older ID are dropped.
- **Comments**: results are applied only while `pending_comment_story_id`
  matches. Results for a canceled load are still written to the cache, but do
  not touch the UI.
- **Article**: results are applied only while `article_story_short_id` matches.
- **Prefetch**: no request ID; prefetch results only update the cache.

## Flow state machine

```text
List ──Enter──▶ Comments ──/──▶ SearchingComments
 │                 │                    │
 │                 └────Esc/Enter───────┘
 │
 ├──a──▶ Article ──/──▶ SearchingArticle
 │          │                   │
 │          └────Esc/Enter──────┘
 │
 └──Esc──▶ Quitting (unless the bookmarks view is open)

?  ──▶ Help<current>   (Help* mirrors every base state)
```

| State | Meaning |
|---|---|
| `List` | Story feed (or bookmarks view) browsing. |
| `Comments` | Threaded comments pane. |
| `SearchingComments` | Comment-search input. |
| `Article` | Article reader. |
| `SearchingArticle` | Article-search input. |
| `Help*` | Help overlay on top of the base state. |
| `Quitting` | Terminal teardown. |

`View` (`List`, `Comments`, `Article`) is derived from the flow state and drives
rendering and key context. The **bookmarks view is not a flow state**: it is a
boolean overlay on `List` that swaps the story source. `Esc` leaves it instead
of quitting.

### Pinned open story

`current_story` records the story whose comments/article are open. This matters
because the unread filter can shrink the list or move the selection while a view
is open. Permalinks, browser actions, refreshes, and article reloads target
`current_story` — never "whatever is selected right now".

## State model

### Stories and per-feed state

`App` keeps `stories` for the active feed plus a `FeedState`
(`stories`, `page`, `selected`) per visited feed. Switching feeds parks the
current state and restores the target instantly; if the field was never visited,
the app loads it from cache or the network.

`selected` is an index into the **visible** list. With the unread filter off,
visible ≡ raw. With it on, `selected_story()` maps the visible index through
`visible_story_indices()` to the raw story. This keeps navigation bounded even
when read rows are hidden.

### Story identity

Read tracking and bookmarks identify a story by `(source, short_id)`, not by
feed: the same Lobsters story can appear in Hottest and Newest, and the same HN
item can appear in Top and New. The key format persisted for read history is
`<source>:<short_id>` (for example `lobsters:abc123`, `hn:41234567`).

`Story.feed` records the concrete provider feed a story was fetched from. The
mixed `All` feed still yields concrete story feeds, so comment fetching and
permalinks remain unambiguous. Disk cache entries for concrete feeds restore
this tag on load, which also migrates older cache files.

### Read tracking and unread filter

- Opening comments, the article view, or a link/thread in a browser marks the
  story read.
- Read history is a bounded FIFO (2,000 entries) persisted in `state.json`.
- `u` toggles the unread filter. The banner shows `UNREAD`, the status line shows
  an `[UNREAD]` badge, and the list renders `✓` + a dimmed title for read rows.
- Bookmarks are never hidden by the filter: saving is an explicit signal that
  the story should remain reachable.
- Infinite-scroll triggers use the **visible** count, and the guard requires a
  non-empty visible list, so an all-read feed cannot cause an endless load loop.

### Bookmarks

Bookmarks store the complete `Story` (title, URL, score, comments URL, body
excerpt, source feed), so the bookmarks view works offline. `s` toggles the
selected story; `B` toggles the view; `Esc` returns to the feed. Removing a
bookmark from the view clamps the selection. `state.json` stores them as a
plain list in insertion order.

## Data fetching

### Providers

| Feed | Source | Mechanism |
|---|---|---|
| `Hottest` | Lobsters | `https://lobste.rs/hottest.json`, `/page/N.json` |
| `Newest` | Lobsters | `https://lobste.rs/newest.json`, `/newest/page/N.json` |
| `HnTop` | Hacker News | Firebase `topstories.json` + per-item `item/{id}.json` |
| `HnNew` | Hacker News | Firebase `newstories.json` + per-item fetch |
| `All` | Mixed | Lobsters Hottest + HN Top, interleaved by rank |

Lobsters pages are full story payloads. HN returns an ID list; the client slices
25 IDs per page and fans out item requests with up to 8 concurrent scoped
threads.

### The All feed

`fetch_stories(All, page)` fetches the Lobsters Hottest page and the HN Top page
concurrently, then interleaves the two rank-ordered lists
(`l[0], h[0], l[1], h[1], …`). Interleaving — rather than sorting by raw score —
avoids one site's score scale dominating the mix.

If one provider fails, the other's stories are still returned; an error is only
surfaced when both fail. Paging follows each provider's page N. Batched fetches
for infinite scroll merge the two providers' batches page-by-page with the same
rule.

Background prefetch deliberately **skips the mixed feed** (`ensure_feed_prefetch`
returns early for `All`): prefetching it would duplicate every provider request.
Mixed pages are fetched on demand through the normal refresh path.

### Batch fetches and pagination

- Paged mode: one page per refresh; `[`/`]` and `PgUp`/`PgDn` move pages.
- Infinite mode: initial load requests 4 pages (100 stories); the loop then
  chains pages up to `prefetch_max_pages`.
- `fetch_stories_batch` exists because HN's ID list can be fetched once and
  shared across page requests.
- Out-of-range pages fall back to page 1 when a provider returns an empty page or
  a 404/"not found" error.

### Retries and timeouts

`get_json_with_retry` and `fetch_text_with_retry` apply the runtime network
config: connect timeout, request timeout, attempt count, and exponential backoff
(base `retry_backoff_ms`, capped at 5 s). Article extraction itself is not
retried (it would fail deterministically).

## Caching

### In-memory tiers

| Cache | Capacity | Notes |
|---|---|---|
| Story pages | 50 `(feed, page)` entries | `CachedStories` with TTL. |
| Story details (comments) | 24 entries | Keyed by `short_id`. |
| Articles | 8 entries | Keyed by `short_id`; memory only. |
| Wrapped comment lines | current story | Recomputed on width change; incremental on growth. |
| Wrapped article lines | current article | Recomputed on width change. |

`CachedStories` has two TTLs: **fresh** (< 60 s) and **stale** (< 300 s).
Fresh pages are served without any network call. Stale or expired pages are
still served immediately and revalidated in the background
(serve-while-revalidate); `is_expired` additionally makes the next feed
eligible for a predictive prefetch.

Disk-seeded pages are wrapped by `CachedStories::new`, so they start "fresh" for
TTL purposes even if the file is old. The first network revalidation corrects
that.

### Disk cache

`~/.config/pincer-cli/cache/` stores:

- `stories_<feed>_p<page>.json` — story pages,
- `comments_<short_id>.json` — comment threads.

Writes are fire-and-forget on background threads (comments on final load even if
the view was canceled). Startup seeds page 1 of every concrete feed from disk
and preloads comments for the 10 most recently viewed stories, so reopening a
story is usually instant.

### Prefetch policy

- Startup: the current concrete feed deep-preloads from page 5 up to
  `prefetch_max_pages`; other feeds warm page 2 once (page 1 is seeded from
  disk).
- After a load: current feed prefetches subsequent pages; other concrete feeds
  keep page 1 warm.
- A 30 s timer revalidates page 1 of the non-active feeds.
- A 60 s timer (paged mode only, never while viewing bookmarks) revalidates the
  active page.

## Article reader

1. The selected story is pinned as `current_story` and marked read.
2. If `url` is empty or equals `comments_url` (Ask HN, Lobsters text posts), the
   body renders locally from `description_plain`.
3. Otherwise a thread fetches the page (5 MiB cap, retries) and
   `dom_smoothie` extracts the readable content in `TextMode::Formatted`.
4. The extracted body is trimmed and the leading title is removed (the UI shows
   the title in the pane border). Fewer than 40 characters means "unreadable".
5. Successful extraction is cached in memory per story; `r` invalidates and
   re-fetches.
6. Rendering wraps text to the pane width, caches lines by width, scopes
   scrolling to the viewport, and highlights `/` search matches case-insensitively
   at character granularity.

Extraction is heuristic by nature: navigation chrome, cookie banners, or
JavaScript-rendered text can leak in or be dropped. The error state offers
`r` (retry) and `o` (open in browser).

## Rendering

### Layout

Three vertical bands: a one-line mode banner, the content area, and a two-line
status/help area. The help overlay is centered at 80 % × 70 %.

### Themes

`ui::Palette` is derived per frame from `App.theme` and `high_contrast`:

- `dark` (default): white/gray text, cyan accents, truecolor selected rows.
- `light`: dark text on light terminals, magenta warnings.
- `ansi`: only the 16 ANSI colors; no truecolor values (regression-tested).
- High contrast overrides the theme with a black/white palette.

### List rendering

Rows are title-first and metadata-fitted: comment count, tags, and submitter are
added only if they fit the remaining width. The list intentionally has no score
column — the selected story's score is shown in the status line. Source tokens
(`[L]` / `[H]`) appear in the mixed feed and bookmarks view. Read and bookmark
cues (`✓`, `★`) are rendered **only when they apply**, so unread/unbookmarked
headlines start at the left edge instead of behind a reserved marker gutter.
Selection uses reverse video plus the list highlight.

### Comments rendering

The comments pane is not a `List` of variable-height rows; it is a flattened line
buffer built from `CommentLayout` spans (header + wrapped body + separator).
This allows line-accurate scrolling and pager-style navigation inside tall
comments. The renderer reports the viewport height back to `App`, which
reconciles the scroll window around the selection. Selected rows get a
background plus a `▶` marker; collapsed comments are summarized; a scrollbar
tracks the pane whenever comments are present.

### Article rendering

The article pane draws wrapped lines with a scroll offset, an optional
scrollbar, highlighted search matches, and dedicated loading/error states.
`draw_article` also updates the wrap cache and viewport size used by input
handling.

### Status and help

The status line shows the selected story's score, status text, a state prefix
(`[INFO]`/`[LOADING]`/`[ERROR]`), a source token (`SRC:L`, `SRC:H`, `SRC:A`,
`SRC:*` for bookmarks), and badges (`[UNREAD]`, `[SAVED]`), plus profiling
telemetry when enabled. The second line combines context keys with a recovery
hint. The help overlay lists the active bindings and theme values.

## Search

- **Comments**: `/` enters search input; applying it builds a filtered index
  cache (invalidated on comment changes). `n` advances matches; `H` jumps to the
  next high-score comment; movement is pager-aware for tall comments.
- **Article**: `/` searches wrapped lines; `n` advances and wraps around. The
  first match is scrolled into view on apply.

Both search modes are represented in the flow machine (`SearchingComments`,
`SearchingArticle`) so input keys take precedence over global bindings.

## Configuration and persistence

### Resolution order

Defaults → `~/.config/pincer-cli/config.json` → environment variables. An
unreadable/invalid config file is ignored with a status warning; environment
variables override valid file values. `RuntimeSettings` is a `Copy` bundle
passed through the loop.

Environment overrides:

| Variable | Effect |
|---|---|
| `PINCER_KEYMAP` | `vim` / `plain` |
| `PINCER_STARTUP_FEED` | `all`, `hottest`, `newest`, `hn-top`, `hn-new` |
| `PINCER_STARTUP_PAGE` | Initial page |
| `PINCER_STARTUP_RESTORE_FEED_PAGE` | Restore saved feed/page |
| `PINCER_HIGH_CONTRAST` | High-contrast palette |
| `PINCER_THEME` | `dark` / `light` / `ansi` |
| `PINCER_PREFETCH_MAX_PAGES` | Background page budget |
| `PINCER_HN_PROGRESSIVE_INITIAL_COMMENTS` | First progressive chunk |
| `PINCER_HN_PROGRESSIVE_STEP_COMMENTS` | Later progressive chunks |
| `PINCER_HN_COMMENTS_FETCH_CONCURRENCY` | HN comment fan-out |
| `PINCER_HTTP_CONNECT_TIMEOUT_MS` | Connect timeout |
| `PINCER_HTTP_REQUEST_TIMEOUT_MS` | Request timeout |
| `PINCER_HTTP_RETRY_ATTEMPTS` | Attempts |
| `PINCER_HTTP_RETRY_BACKOFF_MS` | Backoff base |

Navigation mode (`startup.nav_mode`) is config-file only: `paged` or `infinite`.

### Files

| Path | Contents |
|---|---|
| `~/.config/pincer-cli/config.json` | User configuration. |
| `~/.config/pincer-cli/state.json` | Feed, page, selection, recent story IDs, read history, bookmarks. |
| `~/.config/pincer-cli/cache/` | Story-page and comment disk cache. |

State is written on clean exit. Persisted fields use `#[serde(default)]` so older
state files keep loading; unknown/missing fields fall back safely.

## Error handling and UX

- Errors become status messages with an `[ERROR]` prefix and a recovery hint
  (`r` retry, `Esc` back, `o` browser).
- Loading states show a spinner and a `[LOADING]` prefix; partial comment loads
  update the UI as they arrive.
- The All feed degrades to one provider if the other fails.
- Canceled comment loads still populate the cache so re-entering is instant.
- Browser-open failures are reported instead of panicking.

## Testing

- **Unit tests** live beside the code: feed URL building, All-feed interleaving,
  article extraction, state transitions, selection/unread mapping, cache
  eviction, persistence round-trips, theme/config parsing, keymap bindings.
- **Integration tests** render with `ratatui::TestBackend` and assert on the
  frame buffer:
  - `accessibility_quick_wins` — textual source/selection indicators.
  - `article_view` — article rendering, errors, wrapping, search.
  - `comments_pager`, `comments_wrap_and_scroll` — long-thread layout/scrolling.
  - `infinite_scroll` — lookahead, append, feed switching.
  - `read_bookmarks_themes` — markers, unread filter, bookmarks view, All feed,
    theme colors.
  - `ui_highlight` — comment highlighting.
  - `ux_behavior` — feed switching, search, navigation behavior.
- **Property tests** (`fuzz_app`, proptest) apply random operation sequences and
  check invariants such as 1-based pages, in-bounds selection, and
  infinite-only lookahead.

The project review loop (`scripts/review-loop.sh`) runs fmt check, strict
clippy, the test suite, and `cargo audit`. CI runs the same checks in separate
`test` and `audit` jobs.

## Extending the app

### Add a provider/feed

1. Add a `Feed` variant, `Source` mapping, label, endpoint, `as_str`, and
   tab index in [`src/api.rs`](src/api.rs).
2. Implement single-page fetch (and a batch path if the provider supports it),
   including setting `Story.feed`.
3. Handle the variant in `fetch_stories`, `fetch_stories_batch`, and
   `fetch_story_detail[_progressive]`.
4. Add it to the concrete feed list in [`src/main.rs`](src/main.rs) if it should
   be prefetched, and to the banner/status chips in [`src/ui.rs`](src/ui.rs).
5. Update config parsing, README, and tests.

### Add a view or flow state

1. Add `AppFlowState` and `View` variants in [`src/app.rs`](src/app.rs) and map
   them in `current_view`, `is_help_visible`, `is_search_mode`, `toggle_help`,
   `mode`, and `mode_label`.
2. Add a `KeyContext` and bindings in [`src/keymap.rs`](src/keymap.rs).
3. Add handling in [`src/main.rs`](src/main.rs) and rendering in
   [`src/ui.rs`](src/ui.rs).
4. Update the help overlay, README, and flow tests.

### Add a keybinding

1. Add a `KeyAction` variant and bindings for vim/plain in
   [`src/keymap.rs`](src/keymap.rs).
2. Handle the action in [`src/main.rs`](src/main.rs).
3. Add the key to the status/help text and a keymap unit test.

### Add a config option

1. Extend the relevant struct in [`src/config.rs`](src/config.rs).
2. Resolve it in [`src/settings.rs`](src/settings.rs), including an environment
   override if appropriate.
3. Consume it through `RuntimeSettings`/`App`.
4. Document it in the README and add a deserialize test.

### Add persisted state

1. Add a `#[serde(default)]` field to `PersistedState` in
   [`src/state.rs`](src/state.rs).
2. Load it in `main()` and save it on exit; keep the field backward compatible.
3. Add a round-trip test and document the file contents.

## Invariants to preserve

1. The UI thread does no network or blocking filesystem work.
2. Loaders send data; only the main loop mutates `App`.
3. `selected` indexes the visible list, not the raw list.
4. Open comments/article always resolve through `current_story`.
5. Story identity is `(source, short_id)`; feed is provenance, not identity.
6. Stale async results are dropped by request/pending IDs.
7. Caches are bounded; TTLs decide fresh vs. revalidate vs. miss.
8. Redraw only on input, explicit request, or an in-flight load.
9. The renderer must not request redraws from inside `draw`.
10. New persisted fields must remain backward compatible via serde defaults.

## Known limitations and tradeoffs

- **Comment/article caches are keyed by `short_id` only.** A Lobsters ID and an
  HN ID that collide numerically could share a cache entry. Read/bookmark state
  is source-keyed and unaffected. This is a rare edge case left as-is for
  simplicity.
- **`All` mixes only Hottest + HN Top.** It is a rank interleave, not a unified
  hotness score, and does not deduplicate the same URL submitted to both sites.
- **No authentication.** Voting, submitting, and posting are out of scope.
- **Article extraction is best-effort.** Reader mode depends on the site's HTML;
  paywalls and JavaScript-only content fall back to the browser.
- **No mouse support.** The app is keyboard-first by design.
- **HOME-based paths only.** Config/state/cache do not honor `XDG_*` overrides.
- **State is saved on clean exit.** A crash loses the current session selection
  (read history and bookmarks are only as current as the last save).
- **Optional HTTP/3 dependencies remain in `Cargo.lock`.** `quinn` is not
  compiled unless reqwest's `http3` feature is enabled, but audit still scans it.

## Related documents

- [README.md](README.md) — features, controls, configuration.
- [PROJECT_STATUS.md](PROJECT_STATUS.md) — current state and open items.
- [CHANGELOG.md](CHANGELOG.md) — change history.
- [CONTRIBUTING.md](CONTRIBUTING.md) — development workflow and checks.
