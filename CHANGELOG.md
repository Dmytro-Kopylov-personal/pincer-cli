# Changelog

All notable changes to this project are documented in this file.

## [Unreleased]

### Added

- Lobsters and Hacker News feed support.
- Unified **All** feed that interleaves Lobsters Hottest and HN Top by rank, plus numbered feed tabs (`1`-`5`).
- Paged and infinite-scroll navigation modes (`m` toggles), with background prefetch and serve-while-revalidate caching.
- Article reader (`a` in list view): fetches the selected story's linked page in a background thread and extracts the readable article body (dom_smoothie readability), shown full-screen with line/page scrolling, in-article search with match highlighting, reload, and a browser-open fallback. Ask HN and Lobsters text posts render locally with no fetch. Articles are cached per story.
- Read/unread tracking: stories are marked read when comments, the article, or the link/thread in a browser are opened (`✓` marker + muted title), with an unread-only filter (`u`) and persisted history.
- Bookmarks: save/unsave the selected story (`s`), a bookmarks view (`B`), and persistence in `state.json`.
- Themes: `dark`, `light`, and `ansi` (16-color) palettes via `ui.theme` in config or `PINCER_THEME`.
- Detailed architecture documentation (`ARCHITECTURE.md`) with Mermaid diagrams: system context and module graph, runtime loop, concurrency model, flow state machine, data model/identity, story loading, caching/prefetch, All-feed merging, comments/article pipelines, rendering, configuration/persistence, error recovery, testing, CI, extension guides, invariants, and known limitations.
- Progressive Hacker News comment loading.
- Story-page background prefetch and cache reuse.
- Startup/performance/network/UI runtime configuration via config file and environment variables.
- Accessibility updates for non-color source and selection indicators.

### Changed

- Startup defaults now target Lobsters Hottest page 1, with optional persisted feed/page restore.
- Story list: read (`✓`) and bookmark (`★`) markers render only when they apply, removing the blank left gutter ahead of unread/unbookmarked headlines.
- Documentation and project status alignment with current behavior.

### Fixed

- Updated the HTTP/TLS dependency stack to clear RustSec advisories (rustls, rustls-webpki, webpki-roots, quinn-proto, url) and unsound/yanked warnings (tokio, rustix, lru, chacha20); `cargo audit` is clean.
- State durability: atomic temp-file/rename writes, a 5-second activity autosave, and selection restored by source-scoped story key (with the visible index as fallback). The unread filter is now persisted so restored selections keep their meaning.
- Source-scoped comment and article caches (memory and disk) plus feed-aware in-flight matching, so colliding Lobsters/HN ids cannot serve each other's content.
- Story-list metadata now fits by Unicode display width, fixing lost metadata and misalignment for CJK/emoji titles.
- Browser actions refuse non-HTTP(S) URLs before invoking the OS opener.
- A panicking HN comment worker no longer aborts the load, and a terminal guard restores the screen during panic unwinding.
