# Contributing

## Scope

This repository contains a Rust terminal client (`pincer-cli`) for Lobsters and Hacker News.

## Architecture first

Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing the runtime loop, state
model, caching, or fetch paths. It documents the invariants that keep the UI
responsive and the caches correct.

## Development setup

1. Install Rust toolchain `1.96.0` (see `rust-toolchain.toml`).
2. Clone the repository.
3. Build and test:

```bash
cargo test
```

## Required checks

Run the review loop before opening a pull request:

```bash
./scripts/review-loop.sh
```

The loop enforces:

- `cargo fmt --all --check`
- `cargo clippy --all-targets --all-features -- -D warnings`
- `cargo test --quiet`
- `cargo audit` (must be clean)

## Pull request requirements

1. Keep changes scoped to the target issue.
2. Update tests when behavior changes.
3. Update `README.md` and `PROJECT_STATUS.md` when user-facing behavior changes.
4. Update `ARCHITECTURE.md` when the runtime model, state machine, caching,
   fetching, rendering, or extension paths change.
5. Keep documentation technical and concise.
6. Do not commit secrets or local artifacts.

## Commit guidance

- Use descriptive commit messages.
- Keep commits logically grouped.

## Reporting issues

Use issue templates for bug reports and feature requests.
