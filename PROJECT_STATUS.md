# pincer-cli

A terminal client for Lobsters + Hacker News, built with Rust + ratatui.

## Status

Functional local client with responsive list, comments, and article browsing;
explicit flow-state management; paged/infinite navigation; read tracking and
bookmarks; persistence; and CI/release workflows.

## Current functionality

- **Story list**: feed/source variants (Lobsters Hottest/Newest, HN Top/New/Ask/Show, custom **RSS/Atom** feeds, and a unified **All** feed), top clickable feed tab bar (`1`-`8`, `B`), live local filter (`/`), global HN Algolia search (`S`), live debounced split-pane preview (`w`, `{`/`}` scroll), heat-colored scores (`▲`), italic domain cues, deterministic tag hues, compact / cozy 2-line card density toggle (`v`), mouse wheel & click support, OSC 52 URL yank (`y`), selection, refresh, paged / infinite navigation (`m`), and per-feed state so switching back is instant.
- **Article & PDF reader**: `a` opens the selected story's linked HTML article, plain-text post, or PDF paper (via `pdftotext` or pure-Rust extractor) inside a centered column (capped at 86 chars on wide terminals) with inline terminal images (auto-detected Kitty/iTerm2/Sixel/Halfblocks via `ratatui-image`), full-screen image lightbox (`i`), live image toggle (`I`), inline link picker (`L`), domain, estimated reading time, reading progress bar, and lightweight quote/code/link styling. External pages are fetched in a background thread (rejecting non-previewable binaries and stripping terminal escape sequences) and reduced to their readable body with dom_smoothie (readability); Ask HN / Lobsters text posts render their story text locally. Cached per story, with in-article search (`/`, `n`), page scrolling, reload, and browser-open fallback.
- **Read tracking**: opening a story's comments, article, or link/thread in a browser marks it read (persisted `✓` marker + muted title); `u` toggles an unread-only filter that hides read stories from feeds.
- **Bookmarks**: `s` saves/unsaves the selected story and `B` toggles a saved-stories view that is browsable without a network request; bookmarks persist in `state.json`.
- **Comments view**: threaded rendering with rainbow vertical thread rails (`│`), capped indentation, `OP` submitter badge, collapsed reply counts, progressive HN loading bar, lightweight rich text (`>` quotes, `` `code` ``, underlined URLs), selected-row highlighting, slim scrollbar, comment permalink open (`c`), collapse/expand toggle (`z`), in-thread search (`/` + Enter), next search hit (`n`), and jump to next high-score comment (`H`). Comments/article requests are pinned to the story that was opened, so filtering or selection changes cannot retarget them.
- **Browser actions**: story link (`o`), story comments (`b`), selected comment permalink (`c`) with explicit status/error feedback.
- **Themes**: 10 built-in palettes (`dark`, `pincer`, `catppuccin`, `tokyo-night`, `gruvbox`, `rose-pine`, `nord`, `dracula`, `light`, and strictly 16-color `ansi`) selectable via config, `PINCER_THEME`, or the live-preview Visual Theme Picker modal (`T`); high contrast remains a separate override.
- **Performance improvements**:
  - comments/article load in background threads (UI stays responsive),
  - progressive HN comment loading (first chunk, then full thread),
  - bounded in-memory story-detail/comments/article caches for fast reopen,
  - background story-page prefetch + cache warmup across feeds, with TTL serve-while-revalidate and an on-disk cache,
  - the mixed feed is excluded from background prefetch to avoid duplicate provider requests,
  - shared `reqwest` client reuse,
  - cached wrapped comment/article lines by width.
- **UI behavior**:
  - in-app help overlay (`?`) with active keybindings,
  - profiling mode (`p`) showing frame/load telemetry in status,
  - status/help line adapts for search mode input,
  - source visibility chips in the top banner (Lobsters, HN, All, or Saved view), with text tokens so source never relies on color.
- **Flow model**:
  - orthogonal state axes (`View`, `ListSource`, `SearchMode`, `Overlay`, `quitting`) eliminate conflicting boolean states and enforce unified modal precedence (`Help > ThemePicker > LinkPicker > ImageLightbox > None`),
  - loading/error/browser actions remain request-ID-correlated background effects on bounded `WorkerPool` lanes (`pincer-io` and `pincer-bg`).
- **Accessibility**:
  - explicit mode visibility in the status area (`SEARCH: ...` prompt while entering comment/article search),
  - help visibility indicator via dedicated keybindings overlay (`?`) with in-context controls,
  - non-color selected-row cue in comments (`▶` marker) in addition to highlight styling,
  - non-color read (`✓`) and bookmark (`★`) cues in the story list,
  - non-color source indicators (`[L]` / `[H]` / `[A]` in banner and `SRC:*` token in status),
  - story metadata fits by Unicode display width so CJK/emoji titles stay aligned,
  - keymap discoverability cues shown in help text for alternate paths (for example `j/k` and paging keys like `pgup/pgdn`, `[`/`]`).
- **Persistence**:
  - selection is restored by source-scoped story key (visible index as fallback), and the unread filter is persisted so the selection keeps its meaning,
  - read history (bounded), recent-story keys, and bookmarks are persisted to `~/.config/pincer-cli/state.json` via atomic writes plus a 5-second activity autosave,
  - startup defaults are configurable, including optional feed/page restore from persisted state.
- **Reliability**:
  - network timeouts and simple retry policy are applied for API requests,
  - comment/article caches and in-flight matching are source-scoped,
  - browser actions accept HTTP(S) URLs only,
  - a terminal guard restores the screen on panic unwinding.
- **Configurability**:
  - keymap/startup/performance/network/UI (including theme) options are supported via `~/.config/pincer-cli/config.json`,
  - environment variables override config file values.

## Controls

- **Global/list**: `j/k`, arrows, mouse wheel/click, `g/G`, `tab` / `1`-`8` (feeds), `/` (live filter), `S` (global HN search), `w` (split-pane preview, `{`/`}` scroll), `y` (OSC 52 copy URL), `v` (compact/cozy), `T` (cycle theme), `m` (nav mode), `r`, `enter`, `a` (article reader), `s` (bookmark), `B` (bookmarks view), `u` (unread filter), `o`, `b`, `[`/`]`, `PageUp`/`PageDown`, `?`, `p`, `q`
- **Article**: `j/k`, arrows, mouse wheel, `g/G`, `Space`/`PageUp`/`PageDown`, `/`, `n`, `i` (image lightbox), `I` (toggle images), `L` (link picker), `y` (copy URL), `o`, `r`, `T`, `Esc`, `?`, `p`, `q`
- **Comments**: `j/k`, arrows, mouse wheel, `g/G`, `/`, `n`, `J`/`K` (next/prev root), `P` (parent), `H`, `z` (fold subtree), `L` (link picker), `y` (copy permalink), `o`, `b`, `c`, `T`, `Esc`, `?`, `p`, `q`

### Accessibility usage notes

- Press `/` in comments or the article view to enter search mode; the status/help area switches to `SEARCH: ...` with Enter/Esc guidance.
- Press `?` to open the keybindings overlay at any time, then `?` or `Esc` to close it.
- In comments, the selected entry uses a visible `▶` marker so selection remains clear even without color differentiation.
- In the story list, read stories show `✓` and bookmarks show `★`, both alongside the usual styling.
- Press `u` to hide read stories; the banner and status line show an `UNREAD` badge while the filter is active.

## Architecture

`main.rs` owns the terminal loop and dispatches background work onto bounded
`WorkerPool` lanes (`worker.rs`); `app.rs` owns all mutable state and orthogonal
view/source/overlay transitions; `api/` adapts Lobsters/HN/RSS and performs
hardened article/PDF extraction; `ui/` renders. Results arrive over channels and
are applied only when their monotonic request ID is still current; memory caches
share `BoundedCache<K, V>` and disk caches preserve age and prune automatically.

Detailed design, invariants, and extension guidance:
[ARCHITECTURE.md](ARCHITECTURE.md).

- `src/main.rs`: terminal loop, input/mouse/paste handling, worker-pool dispatch, persistence load/save hooks.
- `src/worker.rs`: fixed-size, bounded-queue `WorkerPool` separating interactive (`pincer-io`) and background (`pincer-bg`) workloads.
- `src/app.rs`: orthogonal app state (`View`, `ListSource`, `SearchMode`, `Overlay`), `BoundedCache` instances, comments/wrap caches, article/image state, read tracking + unread filter, bookmarks, selection/navigation helpers.
- `src/api/`: modularized into `mod.rs` (models, `ApiError`, `ConcreteFeed`), `net.rs` (`ValidatedPublicUrl`, `PublicOnlyResolver`, bounded DNS pool, retries, decompression), `sanitize.rs` (ANSI/Bidi/HTML sanitization), `article.rs` (readability/fallback + bounded image decode), `pdf.rs` (`pdftotext` + pure-Rust fallback), and `providers.rs` (Lobsters, HN, Algolia search, RSS/Atom).
- `src/cache.rs`: generic `BoundedCache<K, V>`, age-preserving `CachedStories` TTL wrapper, and bounded pruned on-disk story/comments cache.
- `src/settings.rs`: config + environment resolution with startup warning preservation.
- `src/state.rs`: atomic, symlink-safe `0600` persisted local state load/save.
- `src/ui/`: modularized into `mod.rs` (header/tabs/ribbon/status), `theme.rs` (7 palettes + rich text & Unicode search highlighting), `list.rs` (compact/cozy + split-pane preview), `article.rs` (reader + inline images + lightbox), `comments.rs` (threaded rails + rich comments), and `overlays.rs` (link picker + adaptive help modal).
- `tests/*.rs`: render-oriented regression and proptest fuzz tests via `ratatui::TestBackend`.

## Test/quality status

- Current suite passes (`cargo test --quiet`: 97 unit + 73 integration = 170 tests).
- Clippy-clean with strict `-D warnings` across `--all-targets --all-features`.
- `cargo audit` is clean; the hosted CI `test` and `audit` jobs pass.

## Documentation

- [README.md](README.md) — features, controls, configuration.
- [ARCHITECTURE.md](ARCHITECTURE.md) — detailed internals with Mermaid diagrams:
  runtime model, state machine, caching, fetching, rendering, testing,
  invariants, and extension guide.
- [CHANGELOG.md](CHANGELOG.md) — change history.
- [CONTRIBUTING.md](CONTRIBUTING.md) — development workflow and checks.

## Dev workflow

- `scripts/review-loop.sh` runs iterative code + security review checks until green:
  - `cargo fmt --all --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --quiet`
  - `cargo audit` if installed (or enforce with `--require-audit`)
- GitHub workflows:
  - `.github/workflows/ci.yml` for fmt/clippy/tests/security audit (actions pinned to immutable SHAs).
  - `.github/workflows/release.yml` for tagged release artifact publishing with pinned actions, provenance attestation, and main-branch ancestry verification.

## Open items

- Keep the dependency audit green as upstream advisories land (the CI `audit` job is now passing).
- Expand release artifacts beyond Linux x86_64 if multi-platform distribution is required.
- Configure GitHub environment protection rules for `release` and protected tag policies in repository settings.

## Dependencies

`ratatui 0.30`, `ratatui-image 12`, `image 0.25`, `crossterm 0.29`, `reqwest 0.12` (blocking, rustls-tls, json), `serde`/`serde_json 1.0.157`, `flate2 1`, `open 5`, `anyhow`, `textwrap 0.16`, `dom_smoothie 0.20` (article readability extraction), `unicode-width 0.2` (display-width layout), `url 2` (URL validation), and `libc 0.2` (unix). Dev: `proptest 1`.
