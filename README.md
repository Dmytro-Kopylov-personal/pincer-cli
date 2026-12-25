# pincer-cli

Terminal client for Lobsters, Hacker News, and custom RSS/Atom feeds.

Supports story listing, a unified mixed feed, threaded comments, an in-terminal article & PDF reader with inline images, local & global search, read tracking, bookmarks, paging/infinite scroll, and browser-open actions.

For internals — runtime loop, state machine, caching/prefetch, and concurrency — see [ARCHITECTURE.md](ARCHITECTURE.md).

## Screenshots

### Main page (compact)

![pincer-cli main page screenshot](assets/pincer-cli-main.png)

### Cozy cards & unified All feed (`v` toggle, `pincer` theme)

![pincer-cli cozy mode screenshot](assets/pincer-cli-cozy.png)

### Split-pane preview (`w` toggle)

![pincer-cli split-pane screenshot](assets/pincer-cli-split.png)

### Comments view (thread rails, OP badge & rich text)

![pincer-cli comments screenshot](assets/pincer-cli-comments-v2.png)

### Article reader (centered column & reading progress)

![pincer-cli article reader screenshot](assets/pincer-cli-article.png)

### Infinite mode

![pincer-cli infinite mode screenshot](assets/pincer-cli-infinite.png)

---

## Features

- **Story feeds**: Lobsters (Hottest/Newest) + HN (Top/New/Ask/Show) + custom **RSS/Atom** feeds + a unified **All** feed that interleaves Lobsters & HN by rank; interactive clickable top feed tab bar (`1`-`8`, `B` Saved) and `Tab` cycling
- **Story list views**: press `v` to toggle between **compact** (1-line) and **cozy** (2-line story cards with a left selection bar, aligned score column, and 3-cell heat micro-bar `▁▄▇`); press `w` on wide screens (`100+` cols) for a **live debounced split-pane preview** (story list + scrollable preview card that auto-fetches top comments or shows cached articles/self-posts); press `/` for live local filtering with inline match highlighting (`title`, `#tag`, domain, submitter) or `S` for **global HN Algolia search**; `[PDF]`/`[VID]`/`[TEXT]` content-type pills, animated shimmer skeleton loading, heat-colored scores (`▲`), italic domain cues, deterministic tag hues, and soft selection highlights
- **Mouse & clipboard**: click feed tabs (`1`–`8`, `B`), scroll wheel in every view (including the split-pane preview and theme picker), click/re-click stories to select/open, press `y` anywhere to copy the current story, comment permalink, or lightbox image URL via OSC 52 (works natively in Ghostty, iTerm2, and over SSH), and enjoy transient bottom-right toast notifications (`✓ Copied`, `★ Saved`, `Theme: ...`)
- **Navigation modes**: paged or infinite scroll (`m` toggles), with background prefetch and serve-while-revalidate caching
- **Article & PDF reader**: press `a` to open the linked HTML article, plain-text post, or **PDF paper** (via `pdftotext` when installed or built-in pure-Rust PDF text extractor) inside a centered terminal column (capped at 86 cols on wide screens) with a scrollable hero metadata header (domain, word count, read time, images/links), dynamic remaining read time (`42% · ~2m left`), **inline terminal images** (auto-detected Kitty for Ghostty, iTerm2 inline images, Sixel, and universal halfblocks fallback), full-screen image lightbox (`i`), live toggle (`I`), **inline link picker (`L`)**, and rich typography (tinted code blocks with left accent rails, heading hierarchy, accented bullet points, quotes, and underlined links; cached; paywalled/JS-only/scanned sites show a clear recovery hint)
- **Read tracking**: opening comments, the article, or the link/thread in a browser marks a story read (`✓` marker, dimmed title); `u` hides read stories; history and filter state persist across restarts
- **Bookmarks**: `s` saves/unsaves the selected story and `B` opens the saved-stories view, persisted across restarts with enough metadata to browse offline
- **Threaded comments** with rainbow vertical thread guide rails (`│`) + connected `├─`/`└─` tree branches, subtle dashed root-thread dividers (`╌`), `OP` author badge, styled collapse pills (`▸ [collapsed] (+N replies)`), root/parent thread jumps (`J`/`K`/`P`), progressive loading progress gauge, and lightweight rich text (`>` blockquotes, `` `inline code` ``, bullets, underlined URLs)
- **Comment tools**: search (`/`), next match (`n`), fold subtree (`z`), jump to next/prev root (`J`/`K`), jump to parent (`P`), high-score jump (`H`), inline link picker (`L`), copy permalink (`y`)
- **Open in browser**:
  - story link (`o`)
  - comments thread (`b`)
  - selected comment permalink (`c`)
- **Themes & Visual Theme Picker**: 10 built-in palettes — `dark` (default), `pincer`, `catppuccin`, `tokyo-night`, `gruvbox`, `rose-pine`, `nord`, `dracula`, `light`, and `ansi` (strictly 16-color, zero RGB) — press `T` to open the live-preview Theme Picker modal with color swatches (`██ ██ ██ ██ ██`), or configure via file/env; subtle truecolor gradient on the `>< pincer` brand badge
- **Performance behavior**:
  - non-blocking comment/article loading
  - progressive HN comment loading (quick preview, then full thread)
  - cached comment/story/article data + background page prefetch
  - clear status + recovery hints
  - help overlay (`?`)
- **Accessibility**:
  - visible selected marker (`▶`) in comments
  - non-color read (`✓`) and bookmark (`★`) cues in the story list
  - source indicators include text tokens (`[L]` / `[H]` / `[R]` / `[A]` and `SRC:L` / `SRC:H` / `SRC:R` / `SRC:A`) so source does not rely on color
  - typed status badges (`[ERROR]`, `[WARN]`, `[LOADING]`, `[INFO]`)
  - optional high-contrast mode and adaptive single-column help layout on narrow terminals
- **Security & safety**:
  - public-IP & DNS-rebinding SSRF enforcement (`PublicOnlyResolver`, `ValidatedPublicUrl`, `no_proxy` on untrusted fetches, HTTPS-downgrade & cross-host API redirect blocks)
  - full ANSI/CSI/OSC, C1 control, Bidi override, and combining-mark sanitization on all untrusted feed/article/comment text, plus bracketed paste handling
  - strict decompression, DOM, PDF, and image dimension/allocation budgets
  - atomic, symlink-safe `0600` state persistence and bounded on-disk cache pruning
- **Startup defaults**: Lobsters Hottest, page 1, paged mode (configurable)
- **State persistence** across restarts (selection, read history, bookmarks, density, split-pane; optional feed/page restore)
- **Orthogonal state machine** for views, list sources, search prompts, overlays, and quitting

---

## Quick start

### Requirements

- Rust stable toolchain 1.96.1+ (see `rust-toolchain.toml`)
- Cargo

### Run

```bash
cargo run
```

### Build release binary

```bash
cargo build --release
./target/release/pincer-cli
```

---

## Keybindings

### List view

- `j` / `k` or `↓` / `↑`: move selection
- `g` / `G`: top / bottom
- `Tab`: cycle feeds (All, Lobsters Hottest/Newest, HN Top/New/Ask/Show, RSS)
- `1`-`8`: jump to feed tab (`1`=All, `2`=Lobsters Hot, `3`=Lobsters New, `4`=HN Top, `5`=HN New, `6`=Ask HN, `7`=Show HN, `8`=Custom RSS)
- `m`: toggle paged / infinite-scroll navigation
- `r`: refresh current feed/page (or re-run active global HN search)
- `[` / `]` or `PgUp` / `PgDn`: previous / next page (paged mode) or jump a screen (infinite mode)
- `Enter`: open selected story comments
- `a`: open the selected story's article as readable text
- `o`: open selected story URL in browser
- `b`: open selected story thread in its source site
- `s`: bookmark / unbookmark the selected story
- `B`: toggle the bookmarks view
- `u`: hide / show read stories
- `v`: toggle compact / cozy (2-line card) story list density
- `w`: toggle live split-pane preview on wide terminals (`100+` cols); `{` / `}` or mouse wheel scrolls the preview
- `/`: live filter loaded stories by title, `#tag`, domain, or submitter (`Esc` clears)
- `S`: search all of Hacker News via Algolia (`Esc` returns to feed)
- `y`: copy selected story URL to clipboard (OSC 52)
- `Esc`: clear active filter, leave search results or bookmarks view, or quit from the feed

### Article view

- `j` / `k` or `↓` / `↑`: scroll one line
- `PgDn` / `PgUp` or `Space`: scroll one page
- `g` / `G`: top / bottom
- `/`: search within the article
- `n`: next search match
- `i`: open / close full-screen image lightbox (`←`/`→` or `h`/`l` step images, `o` opens image in browser, `y` copies image URL)
- `I`: toggle inline article images on / off
- `L`: open inline link picker (`Enter`/`o` browser, `a` read in-app, `y` copy URL)
- `r`: reload (re-fetch + re-extract)
- `Esc`: back to list

### Comments view

- `j` / `k` or `↓` / `↑`: move selection
- `g` / `G`: top / bottom
- `/`: start search
- `n`: next search match
- `H`: jump to next high-score comment
- `J` / `K`: jump to next / previous top-level root comment
- `P`: jump to parent comment
- `z`: fold / unfold selected comment and its reply subtree
- `L`: open inline link picker for URLs in the selected comment (or thread)
- `c`: open selected comment permalink
- `y`: copy selected comment permalink (OSC 52)
- `Esc` or `Backspace`: back to list

### Global

- `?` or `F1`: toggle help overlay (2-column on wide terminals, 1-column on narrow terminals)
- `T`: open visual theme picker (`j`/`k`/`T` live-preview, `Enter` apply, `Esc` cancel)
- `m`: toggle navigation mode
- `p`: toggle profiling info in status line
- `q`: quit

---

## Flow model

The app separates navigation into orthogonal, type-safe state axes:

| Axis | Variants | Meaning |
|---|---|---|
| `View` | `List`, `Comments`, `Article` | Active primary screen |
| `ListSource` | `Feed`, `Bookmarks`, `GlobalSearch` | Story collection backing `View::List` (mutually exclusive) |
| `SearchMode` | `List`, `Global`, `Comments`, `Article` | Optional active search/filter input prompt |
| `Overlay` | `Help`, `ThemePicker`, `LinkPicker`, `ImageLightbox`, `None` | Top-most modal overlay with strict precedence (`Help > ThemePicker > LinkPicker > ImageLightbox > None`) |

Transitions are intentionally simple:

- `List -> Comments` on `Enter` (RSS stories open `Article` directly)
- `List -> Article` on `a`
- `List -> SearchMode::List` on `/`, `List -> SearchMode::Global` on `S`
- `Comments -> SearchMode::Comments` on `/`, `Article -> SearchMode::Article` on `/`
- Active `SearchMode` closes on `Enter` or `Esc`
- `?` / `F1` toggles `Overlay::Help` without losing the underlying view or search prompt
- `Comments | Article -> List` on `Esc` or `Backspace` (cancelling in-flight fetches)
- `q` (or `Esc` from a clean feed list) sets `quitting` for clean terminal teardown

Loading, refreshes, browser opens, and comment/article/image fetches are modeled as background effects correlated by monotonic request IDs rather than UI flow states.

---

## Architecture

At a high level: `main.rs` owns the terminal loop and dispatches background work
onto bounded `WorkerPool` lanes (`worker.rs`); `app.rs` owns mutable state and
orthogonal view/source/overlay transitions; `api/` (`net`, `sanitize`, `article`,
`pdf`, `providers`) adapts Lobsters/HN/RSS and performs article/PDF extraction;
`ui/` (`theme`, `list`, `article`, `comments`, `overlays`) renders. Network
results arrive over channels and are applied only if their monotonic request ID
is still current. Memory caches use a shared `BoundedCache<K, V>`, backed by an
age-preserving, pruned on-disk cache.

See [ARCHITECTURE.md](ARCHITECTURE.md) for the detailed design with Mermaid
diagrams: system context and module graph, runtime loop and concurrency model,
flow state machine, data model/identity, story loading and caching/prefetch,
All-feed merging, comments/article pipelines, rendering, configuration,
testing, extension guides, invariants, and known limitations.

## Documentation

- [README.md](README.md) — features, controls, configuration.
- [ARCHITECTURE.md](ARCHITECTURE.md) — internals and design decisions.
- [PROJECT_STATUS.md](PROJECT_STATUS.md) — current state and open items.
- [CHANGELOG.md](CHANGELOG.md) — change history.
- [CONTRIBUTING.md](CONTRIBUTING.md) — development workflow and checks.

---

## Configuration

### Keymap preset

Set preset in `~/.config/pincer-cli/config.json`:

```json
{
  "keymap": "vim",
  "startup": {
    "feed": "hottest",
    "page": 1,
    "restore_feed_page": false,
    "nav_mode": "paged"
  },
  "performance": {
    "prefetch_max_pages": 20,
    "hn_progressive_initial_comments": 10,
    "hn_progressive_step_comments": 20,
    "hn_comments_fetch_concurrency": 12
  },
  "network": {
    "connect_timeout_ms": 5000,
    "request_timeout_ms": 12000,
    "retry_attempts": 2,
    "retry_backoff_ms": 200
  },
  "ui": {
    "high_contrast": false,
    "theme": "dark",
    "density": "compact",
    "images": true,
    "split_pane": false
  },
  "feeds": [
    { "name": "Rust Blog", "url": "https://blog.rust-lang.org/feed.xml" }
  ]
}
```

Supported values:
- `"vim"` (default)
- `"plain"`
- `startup.feed`: `"all"`, `"hottest"`, `"newest"`, `"hn-top"`, `"hn-new"`, `"hn-ask"`, `"hn-show"`, `"rss"`
- `startup.nav_mode`: `"paged"` (default), `"infinite"`
- `ui.theme`: `"dark"` (default), `"pincer"`, `"catppuccin"`, `"tokyo-night"`, `"gruvbox"`, `"rose-pine"`, `"nord"`, `"dracula"`, `"light"`, `"ansi"` (16-color only)
- `ui.density`: `"compact"` (default), `"cozy"`
- `ui.images`: `true` (default), `false`
- `ui.split_pane`: `false` (default), `true`

You can also override by environment variable:

```bash
PINCER_KEYMAP=plain cargo run
PINCER_STARTUP_FEED=all PINCER_STARTUP_PAGE=1 cargo run
PINCER_STARTUP_RESTORE_FEED_PAGE=true cargo run
PINCER_THEME=pincer cargo run
PINCER_DENSITY=cozy cargo run
PINCER_IMAGES=false cargo run
PINCER_SPLIT_PANE=true cargo run
PINCER_PREFETCH_MAX_PAGES=30 cargo run
PINCER_HN_PROGRESSIVE_INITIAL_COMMENTS=12 PINCER_HN_PROGRESSIVE_STEP_COMMENTS=24 cargo run
PINCER_HN_COMMENTS_FETCH_CONCURRENCY=16 cargo run
PINCER_HTTP_CONNECT_TIMEOUT_MS=3000 PINCER_HTTP_REQUEST_TIMEOUT_MS=15000 cargo run
PINCER_HTTP_RETRY_ATTEMPTS=3 PINCER_HTTP_RETRY_BACKOFF_MS=250 cargo run
```

### High contrast mode

High contrast overrides the selected theme with a black-and-white palette:

```bash
PINCER_HIGH_CONTRAST=1 cargo run
```

### Themes

```json
{ "ui": { "theme": "pincer", "density": "cozy" } }
```

Built-in themes:
- `dark` (default) — crisp slate dark palette with cyan/coral/amber accents
- `pincer` — signature crustacean palette (lobster coral + sunset amber on warm charcoal)
- `catppuccin` — Catppuccin Mocha palette
- `tokyo-night` — Tokyo Night palette
- `gruvbox` — Gruvbox Dark palette
- `rose-pine` — Rosé Pine muted pine, rose love, and foam palette
- `nord` — Nord Arctic frost blue and aurora palette
- `dracula` — Dracula vibrant purple, cyan, and pink palette
- `light` — dark-on-light palette for light terminals
- `ansi` — strictly 16 ANSI colors (zero truecolor RGB) so the UI follows your terminal's own palette

Press `T` at any time to open the live-preview Theme Picker modal, or override at startup with `PINCER_THEME=dark|pincer|catppuccin|tokyo-night|gruvbox|rose-pine|nord|dracula|light|ansi`. Toggle list density with `v` or set `PINCER_DENSITY=compact|cozy`.

---

## Data files

- App state: `~/.config/pincer-cli/state.json` (feed/page, selection identity, read filter/history, recent stories, bookmarks)
- Config: `~/.config/pincer-cli/config.json`
- Cache: `~/.config/pincer-cli/cache/`

---

## Troubleshooting

- **I got stuck on an invalid page after restart**  
  Out-of-range pages fall back to page 1 automatically.

- **No stories shown**  
  Check network access to Lobsters/Hacker News endpoints, then press `r`.

- **Article shows an error or "no readable article content found"**  
  The site may require JavaScript, a login, or a bot-verification check (e.g., Cloudflare/WAF or HTTP `401`/`403`/`429`). Press `o` to open it in your browser, or `r` to retry extraction.

- **A browser action failed**  
  Confirm your OS has a default browser configured.

---

## Development

Read [ARCHITECTURE.md](ARCHITECTURE.md) before making structural changes; it
documents the invariants that keep the loop responsive and the caches correct.

Run tests:

```bash
cargo test --quiet
```

Run the local quality/security loop:

```bash
./scripts/review-loop.sh
```

## Project policies

- Architecture: `ARCHITECTURE.md`
- Contributing: `CONTRIBUTING.md`
- Code of Conduct: `CODE_OF_CONDUCT.md`
- Security policy: `SECURITY.md`
- Support: `SUPPORT.md`

---

## License

Licensed under either:

- MIT (`LICENSE-MIT`)
- Apache-2.0 (`LICENSE-APACHE`)
