# Architecture

This document describes how `pincer-cli` is put together: the runtime model, the
state machine, the data and caching layers, and the tradeoffs behind them. It is
meant to be the starting point for anyone changing the code, not a user manual
(see [README.md](README.md) for controls and configuration).

Diagrams use [Mermaid](https://mermaid.js.org/) and render on GitHub.

## Contents

1. [Design goals](#1-design-goals)
2. [System context](#2-system-context)
3. [Module map](#3-module-map)
4. [Runtime loop](#4-runtime-loop)
5. [Concurrency model](#5-concurrency-model)
6. [Flow state machine](#6-flow-state-machine)
7. [Data model and identity](#7-data-model-and-identity)
8. [Story loading lifecycle](#8-story-loading-lifecycle)
9. [Caching](#9-caching)
10. [Providers and the All feed](#10-providers-and-the-all-feed)
11. [Comments pipeline](#11-comments-pipeline)
12. [Article pipeline](#12-article-pipeline)
13. [Rendering](#13-rendering)
14. [Search](#14-search)
15. [Configuration and persistence](#15-configuration-and-persistence)
16. [Error handling and recovery](#16-error-handling-and-recovery)
17. [Performance notes](#17-performance-notes)
18. [Security and robustness](#18-security-and-robustness)
19. [Testing](#19-testing)
20. [CI and release](#20-ci-and-release)
21. [Extending the app](#21-extending-the-app)
22. [Invariants to preserve](#22-invariants-to-preserve)
23. [Known limitations and future work](#23-known-limitations-and-future-work)
24. [Glossary](#24-glossary)

## 1. Design goals

1. **The UI thread never blocks on network I/O.** Network work always happens on
   background threads; results arrive over channels and are applied in the main
   loop. (Startup disk-cache hydration is a bounded synchronous read.)
2. **One source of truth.** All mutable application state lives in
   [`App`](src/app.rs). Loaders return data; the main loop decides what to apply.
3. **Explicit flow.** List, comments, article, search, help, and quit are modeled
   as a small state machine rather than ad-hoc booleans.
4. **Bounded work.** Every cache is capacity-bounded, network retries are
   capped, and background prefetch has a configurable page budget.
5. **Provider-agnostic UI.** Lobsters, Hacker News, and custom RSS/Atom feeds
   are adapted behind [`src/api/`](src/api/mod.rs); the UI only sees `Story`,
   `Comment`, and `ArticleText`.
6. **Accessibility is not color-only.** Read/bookmark/source/selection state all
   have textual or shape cues in addition to styling.
7. **Fail soft.** A failed provider, stale cache, canceled load, or unreadable
   article degrades to a message and a recovery path instead of a panic.

## 2. System context

```mermaid
flowchart LR
  User["User (keyboard)"] --> Loop["main.rs event loop"]
  Loop --> App["App state<br/>app.rs"]
  Loop --> Workers["Bounded WorkerPools<br/>worker.rs"]
  Workers --> Api["api/ adapters"]
  Api --> Net["Lobsters / HN / RSS / articles"]
  Workers --> Caches["BoundedCache +<br/>pruned disk cache"]
  App --> Ui["ui/ renderer"]
  Ui --> Term["Terminal"]
  Loop <--> StateFile["state.json"]
  Cfg["config.json + env"] --> Loop
  Term --> Loop
```

The process is single-threaded from the UI's point of view. Everything that
touches the network runs on bounded worker pools (`pincer-io` for interactive
requests and `pincer-bg` for speculative prefetch, hover previews, and inline
images); the terminal loop keeps polling input and redrawing from in-memory
state.

## 3. Module map

```mermaid
flowchart TD
  Main["main.rs<br/>loop + loaders"] --> AppM["app.rs<br/>state machine"]
  Main --> ApiM["api/<br/>providers, net, article, pdf, sanitize"]
  Main --> WorkerM["worker.rs<br/>bounded pools"]
  Main --> CacheM["cache.rs<br/>BoundedCache + disk"]
  Main --> ConfigM["config.rs<br/>schema"]
  Main --> KeymapM["keymap.rs<br/>actions"]
  Main --> SettingsM["settings.rs<br/>resolution"]
  Main --> StateM["state.rs<br/>session state"]
  Main --> UiM["ui/<br/>theme, list, article, comments, overlays"]

  AppM --> ApiM
  AppM --> CacheM
  AppM --> ConfigM

  UiM --> AppM
  UiM --> ApiM
  UiM --> ConfigM

  SettingsM --> ApiM
  SettingsM --> AppM
  SettingsM --> ConfigM
  SettingsM --> KeymapM

  CacheM --> ApiM
  StateM --> ApiM
  ConfigM --> KeymapM
```

| Module | Responsibility |
|---|---|
| [`src/main.rs`](src/main.rs) | Terminal setup, event loop, key/mouse/paste handling, worker-pool dispatch, channel plumbing, state load/save. |
| [`src/worker.rs`](src/worker.rs) | Fixed-size, bounded-queue `WorkerPool` used for interactive (`pincer-io`) and background (`pincer-bg`) tasks. |
| [`src/app.rs`](src/app.rs) | `App` state, orthogonal view/search/overlay/list-source state, per-feed state, selection/navigation, `BoundedCache` instances, read tracking, bookmarks, article/image view state. |
| [`src/api/`](src/api/mod.rs) | Split into `mod.rs` (models, `ApiError`, `Feed`/`ConcreteFeed`), `net.rs` (`ValidatedPublicUrl`, `PublicOnlyResolver`, bounded DNS pool, HTTP clients, `send_with_retry`, decompression), `sanitize.rs` (ANSI/Bidi/HTML sanitization, URL extraction), `article.rs` (readability/fallback extraction & bounded image decode), `pdf.rs` (`pdftotext` + pure-Rust fallback), and `providers.rs` (Lobsters, HN, Algolia search, RSS/Atom). |
| [`src/ui/`](src/ui/mod.rs) | Split into `mod.rs` (frame layout, header/tabs/ribbon, status bar), `theme.rs` (7 palettes + rich text & Unicode search highlighting), `list.rs` (compact/cozy lists + split-pane preview), `article.rs` (reader + inline images + lightbox), `comments.rs` (threaded rails + rich comments), and `overlays.rs` (link picker + adaptive help modal). |
| [`src/cache.rs`](src/cache.rs) | Generic `BoundedCache<K, V>`, age-preserving `CachedStories` TTL wrapper, and background-pruned on-disk story/comment cache. |
| [`src/settings.rs`](src/settings.rs) | Resolves defaults → config file → environment into `RuntimeSettings` (with startup warning preservation). |
| [`src/state.rs`](src/state.rs) | Atomic, symlink-safe `0600` `state.json` schema and load/save. |
| [`src/config.rs`](src/config.rs) | Config file schema, `ListDensity`, and `Theme`. |
| [`src/keymap.rs`](src/keymap.rs) | `KeyAction` enum and deduplicated common + Vim-extra bindings. |

## 4. Runtime loop

```mermaid
sequenceDiagram
  autonumber
  participant T as Terminal
  participant M as Main loop
  participant A as App
  participant CH as Channels
  participant W as Workers
  participant U as Renderer

  loop Every tick
    M->>A: tick_frame()
    M->>CH: try_recv()
    CH-->>M: Stories / Prefetch / Comments / Article results
    M->>A: apply results if still current
    M->>A: scheduled work (refresh, keepalive, preload)
    alt input, needs_redraw, or loading
      M->>U: draw()
      U->>A: read state and update wrap caches and viewports
    end
    M->>T: poll(80 ms loading / 200 ms idle)
    T-->>M: key or resize
    M->>A: handle_key()
    M->>W: spawn loaders for effects
  end
```

### Tick phases

| Phase | What happens |
|---|---|
| 1 | `tick_frame()` advances the spinner/profiling counter. |
| 2 | Drain all four channels (stories, prefetch, comments, article). |
| 3 | Apply queued refresh; paged-mode keepalive; tab-top freshness; infinite auto-preload. |
| 4 | Apply the restored selection once stories are available. |
| 5 | Draw if there was input, `needs_redraw` is set, or a load is in flight. |
| 6 | Poll for input, then dispatch one key/resize event. |

The poll interval is 80 ms while stories, comments, article, or a background
refresh is active, and 200 ms when idle. Drawing is skipped on idle ticks with no
state change, which keeps CPU usage low.

### Redraw discipline

`App` carries a `needs_redraw` flag. State-mutating methods set it; the loop
consumes it after a draw. Loaders never touch the terminal. The comments
renderer reconciles scroll state during draw, so renderer-side fixes must not
request another redraw (that would spin the loop).

```mermaid
flowchart TD
  Tick["Tick complete"] --> Input{"Input received?"}
  Input -- yes --> Draw["Draw + consume redraw"]
  Input -- no --> Redraw{"needs_redraw?"}
  Redraw -- yes --> Draw
  Redraw -- no --> Loading{"Loading?"}
  Loading -- yes --> Draw
  Loading -- no --> Idle["Skip draw"]
```

### Effects, not states

Loading, refreshing, browser opens, and fetches are effects. They are represented
by flags/status text and channel messages, not long-lived flow states. The flow
machine only describes what the user is looking at.

### Startup and shutdown

```mermaid
sequenceDiagram
  participant Main as main()
  participant Cfg as config
  participant Set as settings
  participant St as state
  participant Cache as disk cache
  participant Run as run loop

  Main->>Main: raw mode + alternate screen
  Main->>Cfg: load config.json
  Main->>Set: resolve config + env
  Main->>St: load state.json
  Note over Main,St: feed/page restore (optional), selection,<br/>read history, bookmarks
  Main->>Cache: preload recent comments
  Main->>Run: run()
  Run->>Cache: seed page 1 of concrete feeds
  Run-->>Main: quit
  Main->>St: save state.json
  Main->>Main: disable raw mode + leave alternate screen
```

Session state is autosaved every 5 seconds while there is activity and again on
exit. Writes go through a sibling temp file plus rename and fsync, so a crash
cannot leave a truncated `state.json`; at worst the last few seconds of
navigation are lost.

## 5. Concurrency model

```mermaid
flowchart LR
  subgraph UI [UI thread]
    Loop["main loop"]
    Rx["result channels"]
  end
  subgraph BG [Background workers]
    SW["stories"]
    PW["prefetch"]
    CW["comments"]
    AW["article"]
    DW["disk writes"]
  end

  Loop -- "spawn + Sender clone" --> SW
  Loop -- "spawn + Sender clone" --> PW
  Loop -- "spawn + Sender clone" --> CW
  Loop -- "spawn + Sender clone" --> AW
  SW -- StoriesLoadResult --> Rx
  PW -- StoriesPrefetchResult --> Rx
  CW -- CommentsLoadResult --> Rx
  AW -- ArticleLoadResult --> Rx
  Loop -- "fire-and-forget" --> DW
```

### Channels and messages

| Channel | Payload | Producer | Consumer | Matching rule |
|---|---|---|---|---|
| `stories` | `StoriesLoadResult` | `pincer-io` / `pincer-bg` | main loop | `request_id` must be current |
| `prefetch` | `StoriesPrefetchResult` | `pincer-bg` | main loop | cache-only; no request ID |
| `comments` | `CommentsLoadResult` | `pincer-io` | main loop | `pending_comments_request_id` + `pending_comment_feed` + `pending_comment_story_id` |
| `article` | `ArticleLoadResult` | `pincer-io` | main loop | `pending_article_request_id` + `article_story_feed` + `article_story_short_id` |
| `image` | `ArticleImageLoadResult` | `pincer-bg` | main loop | `pending_article_request_id` + open article story |
| `search` | `GlobalSearchResult` | `pincer-io` | main loop | `pending_search_request_id` + `global_search_query` |
| `preview` | `PreviewCommentsResult` | `pincer-bg` | main loop | cache-only (bounded `preview_in_flight`) |

### Threading by workload

| Workload | Threading model | Concurrency |
|---|---|---|
| Interactive loads (stories, comments, articles, HN search) | `pincer-io` `WorkerPool` | 6 workers, 32-job bounded queue |
| Speculative work (prefetch, tab keepalive, hover preview, inline images) | `pincer-bg` `WorkerPool` | 4 workers, 48-job bounded queue |
| HN page items | Scoped threads inside the page fetch | 8 items at a time |
| Comment tree | Scoped threads per chunk, recursive | `hn_comments_fetch_concurrency` (default 12) |
| DNS resolution (`PublicOnlyResolver`) | Dedicated bounded DNS pool | 8 workers, 64-job bounded queue |
| Disk cache writes & pruning | Dedicated `pincer-disk-cache` worker | 1 writer thread, 64-job bounded queue |

Shared synchronization is limited to the generation-versioned HTTP clients,
`API_RUNTIME_CONFIG`, `CUSTOM_RSS_FEEDS`, bounded pool queues, and scoped-thread
joins. There is no shared mutable `App` state across threads.

### Staleness and cancellation

- **Stories**: every load carries a monotonic `request_id`. `switch_feed`,
  refresh, and mode changes bump it; stale results are dropped.
- **Comments**: results must match `pending_comments_request_id`,
  `pending_comment_feed`, and `pending_comment_story_id`. Final results for a
  canceled load are still cached without touching the UI.
- **Article & images**: results must match `pending_article_request_id` and the
  open `(feed, short_id)`. Returning to the list bumps both comment and article
  request IDs.
- **Global search**: results must match `pending_search_request_id` and
  `global_search_query`.
- **Prefetch & preview**: cache-only; never replace visible state.
- **Background refresh**: flagged separately; its results update the cache but
  never replace the visible list.

```mermaid
flowchart TD
  Start["Async result arrives"] --> Kind{"Which channel?"}
  Kind -- stories --> SId{"request_id current?"}
  SId -- no --> Drop["Drop"]
  SId -- yes --> SBg{"background refresh?"}
  SBg -- yes --> CacheOnly["Cache only"]
  SBg -- no --> ApplyStories["Apply to visible list"]
  Kind -- comments --> CId{"pending story matches?"}
  CId -- no --> CacheComment["Cache final only"]
  CId -- yes --> ApplyComments["Apply partial/final"]
  Kind -- article --> AId{"open article matches?"}
  AId -- no --> Drop
  AId -- yes --> ApplyArticle["Apply article"]
```

## 6. Flow state machine

```mermaid
stateDiagram-v2
  [*] --> List
  List --> Comments: Enter
  List --> Article: a
  Comments --> SearchingComments: slash
  Article --> SearchingArticle: slash
  SearchingComments --> Comments: Enter or Esc
  SearchingArticle --> Article: Enter or Esc
  Comments --> List: Esc
  Article --> List: Esc
  List --> Quitting: q
  Comments --> Quitting: q
  Article --> Quitting: q
  note right of List : ? opens Help over the current state. Esc leaves bookmarks instead of quitting.
```

| Axis | Type | Variants / Values |
|---|---|---|
| Screen | `View` | `List`, `Comments`, `Article` |
| List backing store | `ListSource` | `Feed`, `Bookmarks`, `GlobalSearch` (mutually exclusive) |
| Active search prompt | `Option<SearchMode>` | `List`, `Global`, `Comments`, `Article` |
| Top-most modal | `Overlay` | `Help > ThemePicker > LinkPicker > ImageLightbox > None` |
| Shutdown | `bool` (`quitting`) | Signals terminal teardown |

`App::current_view()`, `App::is_search_mode()`, and `App::active_overlay()` are
the single source of truth shared by rendering ([`src/ui/`](src/ui/mod.rs)) and
keyboard/mouse/paste dispatch ([`src/main.rs`](src/main.rs)).

### Help and modal overlays

Help (`help_visible: bool`) is orthogonal to both `view` and `search_mode`, so
toggling `?` twice (or pressing `Esc`) restores the exact underlying screen and
search prompt. `App::active_overlay()` enforces strict modal precedence
(`Help > ThemePicker > LinkPicker > ImageLightbox > None`) consistently across
rendering and input handlers.

### List sources (`ListSource`)

Bookmarks and global HN Algolia search are modeled as variants of `ListSource`
(`Feed | Bookmarks | GlobalSearch`) rather than independent booleans, making
conflicting states unrepresentable at compile time while preserving
`feed_selected` for restoration on exit.

### Pinned open story

`current_story` records the story whose comments/article are open. This matters
because the unread filter can shrink the list or move the selection while a view
is open. Permalinks, browser actions, refreshes, and article reloads target
`current_story` — never "whatever is selected right now".

## 7. Data model and identity

```mermaid
classDiagram
  class Story {
    +String short_id
    +String title
    +String url
    +i32 score
    +i32 comment_count
    +Vec~String~ tags
    +String submitter_user
    +String comments_url
    +String description_plain
    +Feed feed
  }
  class Comment {
    +String short_id
    +String comment_plain
    +i32 score
    +usize depth
    +String commenting_user
    +bool is_deleted
  }
  class StoryDetail {
    +String title
    +String url
    +Vec~Comment~ comments
  }
  class ArticleText {
    +String title
    +String text
  }
  class Feed {
    <<enumeration>>
    All
    Hottest
    Newest
    HnTop
    HnNew
  }
  class Source {
    <<enumeration>>
    Lobsters
    HackerNews
  }

  Story --> Feed : provenance
  Feed --> Source : adapter
  StoryDetail *-- Comment
```

| Entity | Notes |
|---|---|
| `Story` | List payload plus `description_plain` (local text posts) and `feed` (provenance). `feed` defaults to `Hottest` for older payloads/cache files. |
| `Comment` | Flattened tree node: `depth` is thread depth, not a parent pointer. |
| `StoryDetail` | A story's comments plus canonical title/URL. |
| `ArticleText` | Extracted readable title/body. |
| `Feed` | Concrete feed or the mixed `All` feed. |
| `Source` | Provider (Lobsters / Hacker News) behind a concrete feed. |

### Per-feed state

`App` keeps `stories` for the active feed plus a `FeedState`
(`stories`, `page`, `selected`) per visited feed. Switching feeds parks the
current state and restores the target instantly; if the field was never visited,
the app loads it from cache or the network.

### Visible selection

`selected` is an index into the **visible** list. With the unread filter off,
visible ≡ raw. With it on, `selected_story()` maps the visible index through
`visible_story_indices()` to the raw story. `needs_more_stories()` also uses the
visible count, and requires a non-empty visible list so an all-read feed cannot
trigger endless loading.

### Story identity

Read tracking and bookmarks identify a story by `(source, short_id)`, not by
feed: the same Lobsters story can appear in Hottest and Newest, and the same HN
item can appear in Top and New. The persisted read key is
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
  The filter state is persisted so selection indices keep their meaning across
  restarts.
- The selected story is persisted by source-scoped key, with the visible index
  as a fallback for older state files or a story that is no longer present.
- Bookmarks are never hidden by the filter: saving is an explicit signal that
  the story should remain reachable.

### Bookmarks

Bookmarks store the complete `Story` (title, URL, score, comments URL, body
excerpt, source feed), so the bookmarks view works offline. `s` toggles the
selected story; `B` toggles the view; `Esc` returns to the feed. Removing a
bookmark from the view clamps the selection. `state.json` stores them as a plain
list in insertion order.

## 8. Story loading lifecycle

```mermaid
sequenceDiagram
  participant U as User
  participant M as Main loop
  participant A as App
  participant W as Worker
  participant C as Cache
  participant Api as api.rs

  U->>M: Enter / r / Tab / page key
  M->>A: begin_stories_loading() or allocate_request_id()
  alt fresh cache available
    A-->>M: cached stories
    M->>A: replace visible list
  else stale cache available
    A-->>M: cached stories
    M->>A: show immediately
    M->>W: spawn background revalidation
  else cache miss
    M->>A: mark loading
    M->>W: spawn fetch (single page or batch)
  end
  W->>Api: fetch_stories / fetch_stories_batch
  Api-->>W: stories or error
  W-->>M: StoriesLoadResult(request_id)
  M->>A: apply only if request_id is current
  M->>C: update memory + disk cache
```

### Cache decision path

```mermaid
flowchart TD
  Start(["refresh_stories"]) --> Fresh{"cached and fresh?"}
  Fresh -- yes --> Serve["Serve cache, no network"]
  Serve --> Next["Prefetch next pages"]
  Fresh -- no --> Has{"page cached at all?"}
  Has -- yes --> Show["Serve stale immediately + background refresh"]
  Has -- no --> Loading["Show loading + fetch in worker"]
  Show --> Apply["Apply only if request ID current"]
  Loading --> Apply
```

### Pagination vs. infinite scroll

| Mode | Initial load | Navigation | Preload |
|---|---|---|---|
| `Paged` | 1 page | `[`/`]`, `PgUp`/`PgDn` | Background prefetch + keepalive |
| `Infinite` | 4 pages (100 stories) | selections near the bottom trigger more | Auto-chain to `prefetch_max_pages` |

Out-of-range pages fall back to page 1 when a provider returns an empty page or
a 404/"not found" error.

### Batch fetches

`fetch_stories_batch` exists because HN's ID list can be fetched once and shared
across page requests. Lobsters pages are fetched in parallel scoped threads; HN
fetches the ID list once, then each page's items with 8-way scoped concurrency.

### Prefetch schedule

| Trigger | Work |
|---|---|
| Startup | Current concrete feed deep-preloads pages 5..`prefetch_max_pages`; other feeds warm page 2 once. |
| After a load | Current feed prefetches subsequent pages; other concrete feeds keep page 1 warm. |
| 30 s timer | Revalidate page 1 of non-active feeds if stale. |
| 60 s timer | Paged mode only, never while viewing bookmarks: revalidate the active page. |
| Infinite auto-preload | Chain the next page whenever the previous one completes, up to the budget. |

The mixed `All` feed is deliberately excluded from background prefetch: doing so
would duplicate every provider request. Its pages are fetched on demand.

## 9. Caching

```mermaid
flowchart LR
  Net["Network"] --> Mem["In-memory caches"]
  Mem --> Ui["UI"]
  Mem --> Disk["~/.config/pincer-cli/cache"]
  Disk --> Mem
  Disk --> Ui
```

| Cache | Capacity | Lifetime | Notes |
|---|---|---|---|
| Story pages | 50 `(feed, page)` entries | 60 s fresh / 300 s stale | `CachedStories`; LRU-ish eviction. |
| Story details (comments) | 24 entries | session | Keyed by `<source>:<short_id>`; disk-backed. |
| Articles | 8 entries | session | Keyed by `<source>:<short_id>`; memory only. |
| Wrapped comment lines | current story | invalidated by width/story | Incremental as comments grow. |
| Wrapped article lines | current article | invalidated by width/article | Recomputed on width change. |

### TTL lifecycle

```mermaid
stateDiagram-v2
  [*] --> Fresh: fetched or disk-seeded
  Fresh --> Stale: 60 s
  Stale --> Expired: 300 s
  Stale --> Fresh: revalidated
  Expired --> Fresh: revalidated
```

Fresh pages are served without any network call. Stale or expired pages are
still served immediately and revalidated in the background
(serve-while-revalidate); `is_expired` additionally makes the next feed eligible
for a predictive prefetch.

### Disk cache

`~/.config/pincer-cli/cache/` stores:

- `stories_<feed>_p<page>.json` — story pages,
- `comments_<source>_<short_id>.json` — comment threads.

```json
// stories_hottest_p1.json (shape)
{ "stories": [ /* Story objects */ ] }

// comments_lobsters_abc123.json (shape)
{
  "title": "Story title",
  "url": "https://example.com/story",
  "comments": [ /* Comment objects */ ]
}
```

Comment cache keys are source-level, so Hottest and Newest share one entry.
Files written before this scheme (`comments_<short_id>.json`) are still read as
a fallback.

Writes are fire-and-forget on background threads (comments on final load even if
the view was canceled). Disk reads are startup-oriented: page 1 of every concrete
feed is seeded into memory, and comments for the 10 most recently viewed stories
are preloaded. Other disk entries are not read on demand.

The disk cache has no eviction policy; it grows with browsing. Clearing the
directory is safe.

## 10. Providers and the All feed

| Feed | Source | Mechanism |
|---|---|---|
| `Hottest` | Lobsters | `https://lobste.rs/hottest.json`, `/page/N.json` |
| `Newest` | Lobsters | `https://lobste.rs/newest.json`, `/newest/page/N.json` |
| `HnTop` | Hacker News | Firebase `topstories.json` + per-item `item/{id}.json` |
| `HnNew` | Hacker News | Firebase `newstories.json` + per-item fetch |
| `All` | Mixed | Lobsters Hottest + HN Top, interleaved by rank |

```mermaid
sequenceDiagram
  participant W as Worker
  participant Api as api.rs
  participant L as Lobsters
  participant H as HN

  W->>Api: fetch_stories(All, page)
  par
    Api->>L: Hottest page N
    L-->>Api: stories
  and
    Api->>H: Top page N
    H-->>Api: stories
  end
  Api->>Api: interleave by rank (l0, h0, l1, h1, ...)
  Note over Api: one provider failing returns the other's stories
  Api-->>W: merged stories with concrete feed tags
```

Interleaving — rather than sorting by raw score — avoids one site's score scale
dominating the mix. Batched fetches for infinite scroll merge the two providers'
batches page-by-page using the same rule. If both providers fail, the error is
surfaced; if only one fails, the feed degrades gracefully.

### Retries and timeouts

`get_json_with_retry` and `fetch_text_with_retry` apply the runtime network
config: connect timeout, request timeout, attempt count, and exponential backoff
(base `retry_backoff_ms`, capped at 5 s). Article extraction itself is not
retried (it would fail deterministically).

## 11. Comments pipeline

```mermaid
sequenceDiagram
  participant M as Main loop
  participant W as Comment worker
  participant Api as api.rs

  M->>W: open story (feed + short_id)
  W->>Api: fetch detail / progressive
  Api-->>W: first chunk
  W-->>M: Partial result
  M->>M: update comments incrementally
  Api-->>W: more chunks
  W-->>M: Partial results
  Api-->>W: final chunk
  W-->>M: Final result
  M->>M: cache, disk save, status, recent story
```

HN threads load progressively: the first chunk is emitted quickly, then further
chunks follow as the tree is traversed. Lobsters returns a single detail payload.
Results are matched against `pending_comment_story_id`; canceled loads still
write to the disk cache.

### Comment layout math

The pane is a flattened line buffer, not a list of variable-height rows. Each
comment contributes:

- 1 header line (marker, indentation, user, score),
- `body` wrapped body lines (or 1 `[collapsed]` line),
- 1 trailing blank separator.

`CommentSpan { index, start, body }` records where each block begins;
`content_end() = start + body + 1` and `block_lines() = body + 2`. The renderer
reports the viewport height back to `App`, which reconciles the scroll window
around the selection. This gives line-accurate paging inside very tall comments.

Movement is pager-style: pressing `j`/`k` first scrolls within the selected
comment if it is taller than the viewport, only then moving to the neighbor.
`PgUp`/`PgDn` move the viewport and select the comment covering the new top.

### Comment search, collapse, and high-score jump

- Search builds a filtered index cache, invalidated when comments change.
- `z` toggles a per-story collapsed set; collapsed blocks render one summary line.
- `H` jumps to the next comment with score ≥ 5 (wrapping around).

## 12. Article pipeline

```mermaid
flowchart TD
  Open(["Press a on a story"]) --> Pin["Pin current_story + mark read"]
  Pin --> Local{"url empty or equals comments_url?"}
  Local -- yes --> LocalText["Render description_plain locally"]
  Local -- no --> Cached{"Cached article?"}
  Cached -- yes --> Render["Render cached text"]
  Cached -- no --> Fetch["Worker fetch with retries"]
  Fetch --> Extract["dom_smoothie readability<br/>TextMode::Formatted"]
  Extract --> Title["Trim body + strip leading title"]
  Title --> Length{"At least 40 chars?"}
  Length -- yes --> Store["Cache + render"]
  Length -- no --> Error["Error view: r retry, o browser, Esc back"]
```

- HTML downloads are capped at 5 MiB; extraction below 40 characters is treated
  as unreadable (paywall/JS-only/non-article).
- Text posts (Ask HN, Lobsters self-posts) render their inline body with no fetch.
- Successful extraction is cached in memory per story; `r` invalidates and
  re-fetches.
- The article body is rendered as plain text; links and images are not
  interactive.

## 13. Rendering

### Layout

```mermaid
flowchart TB
  Header["List: 2 lines (feed tab bar + mode/theme ribbon)<br/>Comments/Article: 1 line compact banner"]
  Content["flexible: rounded pane (list / comments / article) + slim scrollbar"]
  Status["2 lines: semantic status/score + keycap help/recovery"]
  Header --> Content --> Status
```

The help overlay is a centered two-column rounded modal at 84 % × 78 %, rendered
on top of the current view, displaying grouped keybindings alongside the active
theme and list density.

### Themes

`ui::Palette` is derived per frame from `App.theme` and `high_contrast`. Seven
built-in themes are supported (`T` cycles them live):

| Theme | Style |
|---|---|
| `dark` (default) | Truecolor slate dark palette with cyan/coral/amber accents |
| `pincer` | Signature warm crustacean palette (lobster coral + sunset amber) |
| `catppuccin` | Catppuccin Mocha palette |
| `tokyo-night` | Tokyo Night palette |
| `gruvbox` | Gruvbox Dark palette |
| `light` | Dark-on-light truecolor palette (`Color::Black` primary text) |
| `ansi` | Strictly 16 ANSI colors (zero `Color::Rgb` values anywhere) |

High contrast overrides all themes with a high-visibility palette.

### List rendering

Two density modes are supported (`v` toggles, persisted in `state.json`,
configurable via `ui.density` / `PINCER_DENSITY`):

- **Compact (default)**: One line per story, title-first and metadata-fitted by
  Unicode display width (not byte length): comment count, heat-colored score
  (`▲`), italic domain pill, deterministic tag colors, and submitter. Source
  tokens (`[L]` / `[H]`) appear in the mixed feed and bookmarks view. Read and
  bookmark cues (`✓`, `★`) are rendered **only when they apply**, so
  unread/unbookmarked headlines start at the left edge without a reserved gutter.
- **Cozy**: Two-line story cards with a left selection bar (`▎`), an aligned
  heat-colored score column, italic domain on line 1, and dedicated tag pills,
  comment count, and submitter on line 2.

Selection uses a subtle theme background fill (`palette.selected_bg`) rather than
reverse video so score, tag, and status colors remain legible on the active row.

### Comments rendering

The pane is a flattened line buffer built from `CommentLayout` spans inside a
rounded frame. It uses `Clear` before redrawing the visible window so stale rows
cannot linger when scrolling back from the end. Nested replies draw rainbow
depth-colored vertical thread rails (`│`) down both headers and wrapped bodies
while preserving the capped indent width. Comment headers show `▶` on the
selected row, an `OP` pill when the commenter matches the story submitter, and
heat-colored scores. Collapsed comments show `▸ [collapsed]` with descendant
reply counts (`(+N replies)`). Body lines apply lightweight rich text styling
(`▎` blockquotes, `` `inline code` ``, underlined `http(s)` URLs, and active
search highlights). While progressive HN loading is in flight, the top-right
border shows a live progress bar (`⠋ loaded/expected ████░░░░`).

### Article rendering

The article pane wraps text to a comfortable reading column (capped at 86
columns and horizontally centered on wide terminals), displays domain,
estimated reading time (`~N min read`), and image count in the top-right
border, and renders a reading progress bar (`████░░░░ 48%`) in the bottom-right
border. Body lines share the rich-text quote/code/link/search renderer.
Extracted raster images (`<img>` and `og:image`, up to 8 per article, capped at
5 MB each, HTTP(S) only) download asynchronously in background threads and
render inline via `ratatui-image`'s `SlicedImage` (auto-detected Kitty for
Ghostty, iTerm2 inline images, Sixel, or halfblocks fallback; automatically
disabled in `ansi` and `high_contrast` modes). Pressing `i` opens a centered
full-resolution image lightbox (`←`/`→` step, `o` opens the image URL in the
browser); `I` toggles inline images live. `draw_article` also updates the wrap
cache and viewport size used by input handling.

### Status and help

The status line renders semantic colored badges (`[INFO]`/`[LOADING]`/`[ERROR]`),
source tokens (`SRC:L`, `SRC:H`, `SRC:A`, `SRC:*`), active filter badges
(`[UNREAD]`, `[SAVED]`), a braille spinner, the selected story's heat-colored
score, status text, and optional profiling telemetry. The second line renders
bold accented keycaps with muted descriptions and recovery hints (or a
highlighted `SEARCH:` prompt during search input).

## 14. Search

| Context | Query storage | Matching | Navigate |
|---|---|---|---|
| Comments | `active_search` + filtered index cache | body/user, lowercased substring | `n` next match; `H` next high score |
| Article | `article_active_search` | wrapped lines, case-insensitive char scan | `n` next match, wraps |

Both search modes are represented in the flow machine (`SearchingComments`,
`SearchingArticle`) so input keys take precedence over global bindings. Article
match highlighting works at character granularity so Unicode case folding cannot
drift byte offsets.

## 15. Configuration and persistence

### Resolution order

```mermaid
flowchart LR
  D["Built-in defaults"] --> C["config.json"]
  C --> E["Environment variables"]
  E --> R["RuntimeSettings"]
  R --> App["App / loaders"]
```

An unreadable or invalid config file is ignored with a status warning;
environment variables override valid file values. `RuntimeSettings` is a `Copy`
bundle passed through the loop.

Environment overrides:

| Variable | Effect |
|---|---|
| `PINCER_KEYMAP` | `vim` / `plain` |
| `PINCER_STARTUP_FEED` | `all`, `hottest`, `newest`, `hn-top`, `hn-new` |
| `PINCER_STARTUP_PAGE` | Initial page |
| `PINCER_STARTUP_RESTORE_FEED_PAGE` | Restore saved feed/page |
| `PINCER_HIGH_CONTRAST` | High-contrast palette |
| `PINCER_THEME` | `dark` / `pincer` / `catppuccin` / `tokyo-night` / `gruvbox` / `light` / `ansi` |
| `PINCER_DENSITY` | `compact` / `cozy` |
| `PINCER_IMAGES` | `true` / `false` (inline article images) |
| `PINCER_SPLIT_PANE` | `true` / `false` (split-pane preview on wide terminals) |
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
| `~/.config/pincer-cli/state.json` | Feed, page, selection identity, read filter, recent story keys, read history, bookmarks, list density. |
| `~/.config/pincer-cli/cache/` | Story-page and comment disk cache. |

```json
// state.json (shape)
{
  "feed": "Hottest",
  "page": 1,
  "selected": 3,
  "selected_story": "lobsters:abc123",
  "hide_read": true,
  "recent_story_keys": ["lobsters:abc123", "hn:41234567"],
  "read_stories": ["lobsters:abc123", "hn:41234567"],
  "bookmarks": [
    {
      "short_id": "abc123",
      "title": "Example story",
      "url": "https://example.com/story",
      "score": 42,
      "comment_count": 7,
      "tags": ["rust"],
      "submitter_user": "alice",
      "comments_url": "https://lobste.rs/s/abc123",
      "description_plain": "",
      "feed": "Hottest"
    }
  ],
  "list_density": "compact"
}
```

Persisted fields use `#[serde(default)]` so older state files keep loading;
unknown fields are ignored. State writes are atomic, and selection is restored
by story key first, falling back to the saved visible index.

## 16. Error handling and recovery

| Situation | Behavior |
|---|---|
| Story fetch fails | `[ERROR]` status + "press r to retry"; page 1 fallback for page > 1 on 404/empty. |
| One provider fails in `All` | Other provider's stories are shown. |
| Both providers fail in `All` | Error status; retry available. |
| Comments fetch fails | Loading ends with an error status; the comments pane shows an empty state. |
| Comments load canceled | Final result is cached; UI is untouched. |
| Article fetch/extract fails | Article error view with `r` retry, `o` browser, `Esc` back. |
| Worker thread panics | Scoped HN joins convert panics into item errors; the load continues with successful items and a terminal guard restores the screen on unwind. |
| Browser URL is not HTTP(S) | Refused with a status message before the OS opener is invoked. |
| State write fails | Status warning; the previous `state.json` remains intact because writes are atomic. |
| Browser open fails | Error status message. |
| Config parse fails | Warning status; built-in defaults are used. |
| State parse fails | Warning status; session starts fresh. |
| Disk cache unreadable | Silently ignored. |
| Stale async result | Dropped by request/pending ID. |

## 17. Performance notes

- **Idle CPU**: draws are skipped unless input arrived, a redraw was requested,
  or a load is active; idle polling is 200 ms.
- **List rendering** is O(visible stories) per frame; metadata fitting is linear
  in row width.
- **Comments** wrapped lines are rebuilt only when the width or comment set
  changes, and are extended incrementally as progressive loads arrive; filtered
  indices are cached. Rendering and navigation then work over line spans rather
  than re-wrapping every frame.
- **Filtered comment indices** are cached and invalidated by a dirty flag.
- **Network concurrency** is bounded: 8 ways for HN items, configurable fan-out
  for comment chunks, one request per page worker.
- **Prefetch** is bounded by `prefetch_max_pages`; the mixed feed is excluded to
  avoid doubling requests.
- **Memory** is bounded by cache capacities and the 5 MiB article HTML cap.
- **Progressive HN loading** clones the current comment prefix at each emit
  threshold; very large threads pay some copying cost, traded for responsive
  first paint.

## 18. Security and robustness

- HTTPS is handled by `reqwest` with rustls; the dependency audit is part of CI.
- Article HTML is untrusted input parsed by `dom_smoothie`; extracted text is
  rendered as plain text, never executed or interpreted as markup.
- Article downloads are size-capped (5 MiB) and require a minimum readable
  length.
- Provider payloads are deserialized into typed structs; malformed JSON becomes a
  status error, not a panic.
- No credentials, cookies, or authenticated actions are supported.
- Browser actions validate that a URL is `http`/`https` before handing it to the
  OS opener, so provider payloads cannot open local files or custom URI handlers.
- Config, state, and cache live under `$HOME/.config/pincer-cli`.
- The HTTP client is rebuilt when runtime timeouts change.

## 19. Testing

| Test binary | Focus |
|---|---|
| `accessibility_quick_wins` | Textual source/selection indicators, help/status visibility. |
| `article_view` | Article rendering, loading/error states, wrapping, search. |
| `comments_pager` | Pager-style movement through tall comments. |
| `comments_wrap_and_scroll` | Long-thread wrapping and scroll bounds. |
| `fuzz_app` | Proptest operation sequences and state invariants. |
| `infinite_scroll` | Lookahead, append behavior, feed switching. |
| `read_bookmarks_themes` | Markers, unread filter, bookmarks view, All feed, theme colors. |
| `ui_highlight` | Comment selection/highlight rendering. |
| `ux_behavior` | Feed switching, search, navigation behavior. |
| `ux_power_features` | Subtree folding, root/parent jumps, list `/` filter, split-pane preview, OSC 52 yank. |
| `visual_flare` | Feed tabs, cozy cards, thread rails, OP badge, rich text, centered article, all 7 themes & ANSI-16 safety. |

Unit tests live beside the code (feed URLs, All-feed merging, article extraction,
state transitions, cache eviction, persistence round-trips, theme/config parsing,
keymap bindings). Integration tests render with `ratatui::TestBackend` and
assert on the frame buffer. Property tests apply random operations and check
invariants such as 1-based pages, in-bounds selection, and infinite-only
lookahead.

## 20. CI and release

```mermaid
flowchart LR
  Push["push / pull request"] --> CI["ci.yml"]
  CI --> Test["test job<br/>fmt + clippy + tests"]
  CI --> Audit["audit job<br/>cargo audit"]
  Tag["version tag"] --> Release["release.yml"]
  Release --> Artifacts["release artifacts<br/>provenance attestation<br/>main ancestry check"]
```

The local `scripts/review-loop.sh` runs the same code checks plus `cargo audit`.
Actions are pinned to immutable SHAs in both workflows.

## 21. Extending the app

### Add a provider/feed

1. Add `Feed` and `ConcreteFeed` variants, `Source` mapping, label, endpoint,
   `as_str`, and tab index in [`src/api/mod.rs`](src/api/mod.rs).
2. Implement single-page fetch (and a batch path if the provider supports it)
   in [`src/api/providers.rs`](src/api/providers.rs), including setting
   `Story.feed`.
3. Handle the variant in `fetch_stories`, `fetch_stories_batch`, and
   `fetch_story_detail[_progressive]`.
4. Add it to the concrete feed list in [`src/main.rs`](src/main.rs) if it should
   be prefetched, and to the banner/status chips in [`src/ui/mod.rs`](src/ui/mod.rs).
5. Update config parsing, README, and tests.

### Add a view or overlay

1. Add a `View`, `SearchMode`, `ListSource`, or `Overlay` variant in
   [`src/app.rs`](src/app.rs) and update `mode`, `mode_label`, and
   `active_overlay`.
2. Add a `KeyContext` and bindings in [`src/keymap.rs`](src/keymap.rs).
3. Add handling in [`src/main.rs`](src/main.rs) and rendering in
   [`src/ui/`](src/ui/mod.rs).
4. Update the help overlay (`src/ui/overlays.rs`), README, and flow tests.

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

## 22. Invariants to preserve

1. The UI thread does no network or blocking filesystem work while running.
2. Loaders send data; only the main loop mutates `App`.
3. `selected` indexes the visible list, not the raw list.
4. Open comments/article always resolve through `current_story`.
5. Story identity is `(source, short_id)`; feed is provenance, not identity. The
   same key is used for read history, bookmarks, recent-story tracking, and
   comment/article caches.
6. Stale async results are dropped by request/pending IDs.
7. Caches are bounded; TTLs decide fresh vs. revalidate vs. miss.
8. Redraw only on input, explicit request, or an in-flight load.
9. The renderer must not request redraws from inside `draw`.
10. New persisted fields must remain backward compatible via serde defaults.
11. Persisted state is written atomically; a failed write must not truncate the
    previous copy.
12. URLs opened externally are HTTP(S) only.

## 23. Known limitations and future work

- **The disk cache is startup-oriented.** Only page 1 of concrete feeds and
  recent comments are hydrated on startup; disk cache growth is bounded by the
  background writer's file-count (200), total-byte (128 MiB), and stale-temp
  pruner.
- **`All` mixes only Hottest + HN Top.** It is a rank interleave, not a unified
  hotness score, and does not deduplicate the same URL submitted to both sites.
- **No authentication.** Voting, submitting, and posting are out of scope.
- **Article extraction is best-effort.** Reader mode depends on the site's HTML;
  paywalls and JavaScript-only content fall back to the browser.
- **No mouse support.** The app is keyboard-first by design.
- **HOME-based paths only.** Config/state/cache do not honor `XDG_*` overrides.
- **Autosave is activity-driven.** A crash can lose the last few seconds of
  navigation; the file itself is never left truncated.
- **The article size cap is checked after download**, so a very large response
  can still consume memory before being rejected.
- **Optional HTTP/3 dependencies remain in `Cargo.lock`.** `quinn` is not
  compiled unless reqwest's `http3` feature is enabled, but audit still scans it.
- **No live-network tests.** The suite is deterministic; provider behavior is
  verified manually.

Possible follow-ups: configurable cache directories and pruning, URL
deduplication in `All`, authenticated actions, mouse support, and
fixture-driven extraction tests.

## 24. Glossary

| Term | Meaning |
|---|---|
| Feed | A named source list (`Hottest`, `Newest`, `HnTop`, `HnNew`, or mixed `All`). |
| Source | Provider behind a feed (`Lobsters` or `HackerNews`). |
| Fresh / stale | Cache age bands (under 60 s / under 300 s). |
| Serve-while-revalidate | Show cached data immediately, then refresh it in the background. |
| Visible list | The story list after applying the unread filter; `selected` indexes this. |
| Pinned story | `current_story`, the story whose comments/article are open. |
| Span | A `CommentSpan` describing one comment block's line range. |
| Tick | One iteration of the terminal loop. |
| Effect | I/O or status work (load, refresh, browser open) rather than a UI mode. |

## Related documents

- [README.md](README.md) — features, controls, configuration.
- [PROJECT_STATUS.md](PROJECT_STATUS.md) — current state and open items.
- [CHANGELOG.md](CHANGELOG.md) — change history.
- [CONTRIBUTING.md](CONTRIBUTING.md) — development workflow and checks.
