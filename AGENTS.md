# Repository Guidelines

## Project Structure & Module Organization
`src/` contains the Rust backend: `lib.rs` is the library shared by every front end, `reports.rs` holds the synchronous report queries they call, `main.rs` dispatches CLI commands or boots the Axum server, `cli.rs` implements import/export commands, `handlers.rs` exposes HTTP endpoints, `db.rs` manages SQLite sync and migrations, and `pricing.rs` / `timeline.rs` handle pricing and session reconstruction. `desktop/` is the native panel (GPUI Kit) with its own workspace, `Cargo.lock` and pinned Rust version; it reads the database only through `reader.rs` and must never open a port. `static/` holds the dashboard frontend, while `public/` contains the GitHub Pages landing page. `npm/` contains the thin npx wrapper, release downloader, checksum validation, and prepublish checks. `shell/` contains helper scripts and `systemd` unit templates. Official prices live in `prices/v1.json`: every price has an effective date, usage is priced at the time it happened, and `.github/workflows/prices.yml` checks the official pages daily and publishes the file to the `prices` branch. Prices that already took effect must never be edited or removed. `pricing.csv` is no longer read; it ships only because older updaters refuse a release without it.

## Build, Test, and Development Commands
Use `cargo run` to start the local dashboard on `http://localhost:3003`. Use `cargo build --release` for production builds or before installing the `systemd` service. Run `cargo test` to execute the current Rust test suite. Run `cargo fmt` before committing; use `cargo clippy --all-targets --all-features` for an extra lint pass when touching backend logic. For service installs, render the unit file with `sed "s|<PROJECT_DIR>|$PWD|g" shell/token-usage-insights.service`. On Windows, `scripts\build.ps1` runs `cargo test --release` then `cargo build --release --all-targets` and fails the build if the compiler emits any warning (use `-AllowWarnings` only for local iteration, never for a final build).

For npm packaging changes, run `npm ci --ignore-scripts`, `npm test`, and `npm pack --dry-run --ignore-scripts`. The publish precheck additionally requires the current commit to have the exact version tag and all matching GitHub Release assets to exist.

**Crucial Rule**: Every build (`cargo build`, `cargo build --release`, `cargo test`, and `scripts\build.ps1`) must complete with zero compiler warnings and zero errors across the unified `token-usage-insights` bin target before code is considered done. Treat warnings as build failures: fix them at the source (e.g. remove unused imports/`mut`, or add a narrowly-scoped `#[allow(...)]` with a comment explaining why) rather than suppressing them globally or ignoring them.

## Coding Style & Naming Conventions
Follow standard Rust formatting with 4-space indentation and `snake_case` for functions, modules, and variables. Keep route handlers thin and push data access or parsing into dedicated modules under `src/`. In frontend files, keep plain JavaScript readable and use descriptive camelCase names such as `currentAssistant` and `monthlyChartInstance`. Preserve existing bilingual UI text and avoid renaming assistant identifiers like `antigravity`, `copilot`, or `codex`.

## Testing Guidelines
The repository currently uses Rust unit/integration-style tests embedded under `#[cfg(test)]`, notably in `src/handlers.rs`. Add new backend tests close to the code they exercise unless a dedicated `tests/` directory becomes necessary. Prefer deterministic fixtures by pointing `INSIGHTS_DIR` to a temporary folder, matching the existing yearly handler test pattern. Run `cargo test` after any API, database, or parsing change.

## Commit & Pull Request Guidelines
- **Automatic Detailed Commit on Completion**: Every time code editing and verification are done, create a git commit immediately. Do not leave uncommitted code changes after concluding a task unless explicitly instructed otherwise.
- **Full Detailed Traditional Chinese (`zh-TW`) Commit Log**: Every commit message must be written in comprehensive, detailed Traditional Chinese (`zh-TW`) using Taiwan terminology. Follow Conventional Commits format (e.g. `feat(web):`, `fix(pricing):`, `fix(web):`). Structure the commit message with:
  1. Imperative, specific subject line in Traditional Chinese.
  2. Concise problem context and user impact overview.
  3. Detailed file-by-file / module-by-module change breakdown (`變更細節`).
  4. Explicit verification commands and test results (`驗證項目`), including compiler zero-warning checks, unit tests, clippy, and browser / manual verification.
- **PRs**: PRs should describe the user-visible change, note any schema or env var impact, and include screenshots for `static/` UI changes. Link related issues when applicable and list the verification commands you ran.

## Release & Changelog Guidelines
Every release must update `CHANGELOG.md` in the same release change before creating the version tag. Move the relevant items from the `Unreleased` / `未發行` section into a version heading with the release date, and derive the entries from both the Git log and the actual diff from the previous tag. Record user-visible additions, changes, fixes, removals, security changes, migrations, environment variable changes, and breaking changes when applicable; do not list a version bump by itself as a product change.

Merging a new version into `main` publishes it: once every check passes, `.github/workflows/release.yml` creates the tag and the GitHub Release from the assets tested in that same run. Do not push version tags by hand. The Release notes come from the matching `CHANGELOG.md` section and its compare link at the bottom of the file; preview them with `bash scripts/release-notes.sh X.Y.Z`. Start the section with a one-sentence summary.

Keep `Cargo.toml`, `Cargo.lock`, `package.json`, `package-lock.json`, and the README version examples on the same version. This fork is not published to npm; `docs/npm-publishing.md` describes the upstream package.

### AI-assisted Release Completion Prompt
When an AI agent is authorized to publish a version, the release is not complete when the PR is merged or the workflow starts:

> Wait for the `CI and Release` run on `main` to finish and verify that it succeeded. Then verify that the public GitHub Release exists, is neither a draft nor a prerelease, points to the merged commit, and contains the four platform archives and `SHA256SUMS`. Re-read the published notes and confirm that they describe the real changes in Traditional Chinese using Taiwan terminology and that the comparison link works.

## Security & Configuration Tips
This project is local-first and reads data from `~/.token-usage-insights`, `~/.gemini/antigravity-cli`, `~/.copilot`, `~/.codex`, `~/.claude`, `~/.cursor`, `~/.grok`, `~/.pi`, `~/.omp`, and `~/.minimax/v2` unless overridden by `INSIGHTS_DIR`, `ANTIGRAVITY_DIR`, `COPILOT_DIR`, `CODEX_DIR`, `CLAUDE_DIR`, `CURSOR_DIR`, `GROK_DIR`, `PI_DIR`, `OMP_DIR`, or `MCODE_DIR`. Do not commit local database files, session logs, or personal paths captured during testing.
