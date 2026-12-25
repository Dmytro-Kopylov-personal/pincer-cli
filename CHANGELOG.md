# Changelog

All notable changes to this project are documented in this file.

## [Unreleased]

### Added

- **Visual flare & UI polish**:
  - **3 new palettes** (`rose-pine`, `nord`, `dracula` — 10 total) plus a live-preview **Visual Theme Picker modal (`T`)** with palette color swatches (`██`), keyboard/mouse preview, `Enter` apply, and `Esc` revert.
  - **Transient floating toast notifications** anchored above the footer for quick feedback (`✓ Copied`, `★ Saved`, `Theme`, `Density`, `Split preview`, `Unread filter`, `Images`).
  - **Story list cues**: `[PDF]` / `[VID]` / `[TEXT]` content-type badges, inline search match highlighting when filtering with `/`, 3-cell vertical heat micro-bars (`▁▄▇`) in Cozy mode, and an animated shimmer skeleton loader on empty loading panes.
  - **Article reader typography**: scrollable 2-row hero metadata band (domain, word count, read time, images/links + divider rule), dynamic remaining reading time (`42% · ~2m left`), tinted fenced/indented code blocks with left accent rails (`▎`), distinct `H1`/`H2`/`H3` heading styling, and accented bullet list markers (`•`).
  - **Comments tree polish**: connected `├─`/`└─` thread branch connectors, faint dashed horizontal dividers (`╌`) between top-level root threads, and styled collapse count pills (`▸ [collapsed] (+N replies)`).
  - **Subtle truecolor brand gradient** on the `>< pincer` badge (preserving strict 16-color `ansi` and `high_contrast` accessibility).

### Security

- **SSRF & network hardening**: enforced public-IP validation on URLs, redirects, and resolved DNS addresses via `PublicOnlyResolver` backed by a bounded DNS worker pool (with dropped-future cancellation), bypassed proxy env vars (`no_proxy`) on untrusted article/image/RSS fetches, blocked HTTPS-to-HTTP downgrade redirects and cross-host API redirects, and rejected userinfo credentials and non-public IPv4/IPv6 ranges (including CGNAT, ULA, link-local, metadata, 6to4, Teredo, and NAT64).
- **Terminal & input hardening**: stripped ANSI CSI/OSC/ESC sequences, C1 controls, Unicode Bidi/invisible format characters, and excessive combining marks across stories, comments, articles, errors, and status bars; enabled bracketed paste (guarded while help is open); lazily initialized `ratatui_image::Picker` only when images are active and restored tmux `allow-passthrough` on exit.
- **Parser & resource budgets**: enforced strict decompressed byte limits on `gzip`/`deflate` HTTP responses, pre-decode image dimension/memory limits with 8-bit downscaling, DOM element/subtree caps for readability & HTML fallback, bounded `pdftotext` subprocess timeouts and pure-Rust PDF stream/inflation/wall-clock limits, RSS feed/description caps, and bookmark/infinite-list caps.
- **Persistence & supply chain**: hardened state/config/cache I/O against symlinks, oversized files, and directory traversal with `0600` private permissions, bounded disk-cache pruning (file count, total bytes, and stale temp-file reaping), bumped Rust toolchain to `1.96.1` and `serde_json` to `1.0.157`, pinned `cargo-audit =0.23.0`, and pinned GitHub Actions workflow refs to full commit SHAs.

### Changed

- **Type-safe API & cache internals**: introduced typed `ApiError` (replacing error-string sniffing for retryability and HTTP `404`), `ValidatedPublicUrl` newtype, `ConcreteFeed`, and generic `BoundedCache<K, V>` (replacing 5 hand-rolled `HashMap` + `VecDeque` caches in `App`).
- **Orthogonal App state & unified overlays**: replaced the 15-variant `AppFlowState` and parallel `bookmarks_view`/`global_search_view` booleans with orthogonal `View`, `ListSource`, `SearchMode`, and single-source-of-truth `Overlay` precedence (`Help > LinkPicker > ImageLightbox > None`).
- **Code deduplication**: unified HTTP retry loops (`send_with_retry`), client caching, HN story/comment helpers, and `Keymap` Vim/Plain bindings.
- **Modularization & bounded worker pools**: introduced a bounded `WorkerPool` (`src/worker.rs`) with separate interactive (`pincer-io`) and background (`pincer-bg`) lanes so speculative prefetch/previews/images never starve user fetches or spawn unbounded OS threads, and decomposed `src/api.rs` (`net`, `sanitize`, `article`, `pdf`, `providers`) and `src/ui.rs` (`theme`, `list`, `article`, `comments`, `overlays`) into focused submodules.

### Fixed

- **Article & feed preview reliability**: added `gzip`/`deflate` HTTP decompression (without double-inflating corrupt zlib), ISO-8859-1 / Windows-1252 fallback decoding, fast-fail bot-challenge and `4xx` handling, stripped-DOM HTML fallback extraction, and RSS/Atom `<![CDATA[...]]>` + `<link>` normalization.
- **HTML & RSS correctness**: decoded HN URL entities (`&#x2F;`, `&nbsp;`, `&mdash;`, decimal/hex entities) while preserving bare `&` (e.g., `R&D`), handled HTML tags with attributes/self-closing syntax, stabilized RSS story IDs across new-item prepends, and fixed duplicate-title stripping around word boundaries and hero image markers.
- **Async & state race fixes**: added monotonic `request_id` correlation for comments, articles, images, and global search; prevented `stories_loading` hangs on aborted multi-page batches; cleared `background_refreshing` on explicit loads and nav-mode toggles; preserved startup config warnings past initial fetch; fixed disk cache TTL age across restarts; fixed `r` in global HN search and `Event::Paste` while help is visible; reset `preview_scroll` on `g`/`G`; tracked `state_dirty` on mouse actions; and prevented per-frame inline image encode retry loops.
- **UI & accessibility fixes**: fixed `high_contrast` chip contrast and `Theme::Ansi` muted/quote legibility, eliminated double-wrap/double-encode in `draw_article`, fixed Unicode multi-char lowercase search highlighting (e.g., `'İ'`), replaced substring `"error"` status sniffing with typed `StatusLevel`, fixed score spacer alignment and Help vs. LinkPicker status precedence, wrapped empty-state/lightbox messages, and added single-column help layout on narrow terminals.

## [0.2.0] - 2026-12-09

### Added

- More sources: **Ask HN** (`6`), **Show HN** (`7`), and user-configured **RSS / Atom** feeds (`8`, configured via `"feeds"` in `config.json`).
- **Global HN Search (`S`)**: search all of Hacker News via the Algolia HN Search API right inside the TUI.
- **Inline Link Picker (`L`)**: inspect all `http(s)` links in the current comment, thread, or article — open in browser (`Enter`/`o`), read directly in the in-terminal article reader (`a`), or copy (`y`).
- **PDF text reader**: extracts readable text from `.pdf` links (via `pdftotext` when installed, with a built-in pure-Rust FlateDecode + PDF text-operator fallback) so papers open directly in the centered reader.
- **Live debounced split-pane preview (`w`)**: auto-fetches top comments after resting on a story for ~300ms and supports scrolling the preview pane with `{`/`}` or mouse wheel.
- Multi-platform GitHub release workflow (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`) with SHA256 checksums, provenance attestation, and a Homebrew formula template (`Formula/pincer-cli.rb`).
- Lobsters and Hacker News feed support.
- Unified **All** feed that interleaves Lobsters Hottest and HN Top by rank, plus numbered feed tabs (`1`-`5`).
- Paged and infinite-scroll navigation modes (`m` toggles), with background prefetch and serve-while-revalidate caching.
- Article reader (`a` in list view): fetches the selected story's linked page in a background thread and extracts the readable article body (dom_smoothie readability), shown full-screen with line/page scrolling, in-article search with match highlighting, reload, and a browser-open fallback. Ask HN and Lobsters text posts render locally with no fetch. Articles are cached per story.
- Read/unread tracking: stories are marked read when comments, the article, or the link/thread in a browser are opened (`✓` marker + muted title), with an unread-only filter (`u`) and persisted history.
- Bookmarks: save/unsave the selected story (`s`), a bookmarks view (`B`), and persistence in `state.json`.
- Themes & visual polish: 7 built-in palettes (`dark`, `pincer`, `catppuccin`, `tokyo-night`, `gruvbox`, `light`, `ansi` 16-color) via `ui.theme` / `PINCER_THEME`, plus live theme cycling (`T`).
- Visual chrome & feed tab bar: interactive top feed tab bar (`>< pincer`, `1`-`5`, `B` Saved), context mode/theme ribbon, rounded pane borders, slim blended scrollbars, semantic status badges, bold footer keycaps, and a two-column `?` help modal.
- Story list enhancements: heat-colored scores (`▲`), italic domain cues, deterministic tag hues, soft selection highlight, and a `v` toggle between `compact` (1-line) and `cozy` (2-line story cards) persisted in `state.json` and configurable via `ui.density` / `PINCER_DENSITY`.
- Comments & article visual upgrades: rainbow vertical thread rails (`│`), `OP` submitter badge, collapsed descendant reply counts, progressive HN comment loading bar, lightweight rich text (`▎` blockquotes, `` `inline code` ``, underlined URLs), and a centered article reading column with domain, estimated reading time, and reading progress bar.
- Article reader images: inline terminal images inside articles (auto-detected Kitty for Ghostty, iTerm2 inline images, Sixel, and halfblocks fallback via `ratatui-image`), full-screen image lightbox (`i`, `←`/`→`, `o`), and live/config toggle (`I`, `ui.images`, `PINCER_IMAGES`).
- Article reader safety: rejects PDF/binary URLs, non-text `Content-Type` headers, and binary magic bytes cleanly before extraction, strips terminal control/escape sequences, and displays the failure reason inside the article pane.
- Power-user navigation & ergonomics: true comment subtree folding (`z` hides all descendant replies), comment thread jumps (`J`/`K` next/prev root, `P` parent), live story-list filtering (`/` by title, `#tag`, domain, or submitter), split-pane preview on wide terminals (`w`, `ui.split_pane`, `PINCER_SPLIT_PANE`), OSC 52 clipboard yank (`y`), and mouse support (clickable feed tabs, scroll wheel, row clicks).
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
