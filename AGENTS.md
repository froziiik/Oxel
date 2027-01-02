# AGENTS.md

Engineering rules and invariants for coding agents working on **Oxel** (a native Rust + GPUI desktop client for GitHub and Git, GPL-3.0-or-later, no webview, no server, no telemetry).

Everything here is enforceable. Read the relevant section before editing, and verify every change against the gates at the end.

---

## 1. Read First

Do not guess how Oxel is wired. Look it up in `docs/` before searching or inventing patterns:

- [`docs/architecture.md`](docs/architecture.md) — layers, store/sync/outbox data flow, threading, crash privacy.
- [`docs/where-is-what.md`](docs/where-is-what.md) — exact file ownership and route-to-page map.
- [`docs/adding-things.md`](docs/adding-things.md) — recipes for pages, `Want`s, `Action`s, `Route`s, settings, shortcuts, themes, and permissions.
- [`docs/gpui-notes.md`](docs/gpui-notes.md) — GPUI layout, focus, list, text, and memory traps. **Read before touching any UI code.**
- [`docs/testing.md`](docs/testing.md) — fake GitHub (`demo`), `tools/shot.sh`, `tools/measure.py`, test helpers, and environment variables.

---

## 2. Workspace Layout & Crate Boundaries

Twelve crates live under `crates/` (Rust edition 2024, `rustfmt.toml`: `max_width = 120`, `use_small_heuristics = "Max"`):

| Crate | Owns | Strict boundary |
|---|---|---|
| `github` | GitHub REST/GraphQL client, response models, OAuth device flow, `session.rs`, `vault.rs` | No Oxel crate deps. Never decides *when* to fetch. |
| `gh` | Running the user's `gh` CLI | No Oxel crate deps. |
| `git` | Local Git reads (`gix`) and writes (`git` CLI via `run.rs`), undo snapshots (`undo.rs`), ignored-file guards (`guard.rs`), wikis | No Oxel crate deps. Calls block — run off the UI thread. |
| `render` | Pure parsing/layout of GitHub HTML, diffs, files, logs, charts, archives, notebooks, 3D/GeoJSON/JUnit | No GPUI, no network, no Oxel crate deps. Treats all input as untrusted. |
| `report` | Crash reports and diagnostic log (`report::log::line`) | No Oxel crate deps. Strictly static/privacy-safe data only. |
| `settings` | `settings.toml` parsing, validation, watching, editing | No Oxel crate deps. Single source of truth for user settings. |
| `ui` | Themes (`Palette`), icons (`Octicon`), reusable non-GitHub components, `RecentImages`, `RichText`, `keep_selection` | **The only crate that imports `gpui-kit` UI components.** |
| `store` | SQLite cache (`oxel.db`) + `store::Change` notifications | Depends only on `github`. |
| `sync` | Sync `Engine`, `Want`s, `Action`s, outbox, bulk edits, polling, pins, uploads/downloads, `gh` detour | Plain OS threads (`Mutex<State>` + `Condvar`), **no async runtime**. |
| `views` | Pages, `Hub`, `Route`, `bits`, `pace`, `leave`, `nav`, `refused`, local Git views | Imports `ui::Button` etc., never `gpui_kit::component::*` directly. |
| `app` | `oxel` binary: window, `Workspace`, tabs, menus, shortcuts (`keys.rs`), OS alerts | Thin shell over `views`, `ui`, `sync`, `store`, `settings`, `github`. |
| `testkit` | Fake GitHub server (`FakeGitHub`) and stateful `demo` server | No Oxel crate deps. Invented demo data only. |

Keep naming uniform across layers: an area like `gists` has the same module/file name in `github`, `sync`, `views`, `testkit/src/demo`, and `sync/tests`.

---

## 3. Core Architectural Invariants

1. **Pages never touch the network.** Views render cached data from `store` / `Hub::saved` and ask the sync engine via `engine.want(account, want, priority, max_age)` or mutate via `engine.act(account, action)` / `engine.create(...)`. After a direct non-outbox write, call `engine.renew(account, want)` (not `want`, which skips in-flight stale requests). The only direct I/O from views is local Git clones via `crates/git` on `cx.background_spawn`.
2. **Never edit a shipped migration in `crates/store/src/schema.rs`.** Migrations are positional. Prefer cached pages (`Want`) or `store.set_setting` over new tables.
3. **Never put `#` in a `Want` key.** `#2`, `#3`, … mark paginated REST tails, and `Change::Page` strips `#…`. Read paginated lists with `Store::list`, single responses with `Store::page_as`, and hot per-frame reads with `Hub::saved::<T>`.
4. **Wire every `Action` completely.** Adding a variant to an area's `*Change` enum or `crates/sync/src/action.rs` requires updating **all** of: `apply`/`patch`, `send`, `touches`, `repeatable`, `fine_if_gone`, and `recover_created` (whenever `repeatable` is `false`).
   - Anything that creates or appends (comments, issues, PRs, etc.) **must** set `repeatable() == false`.
   - `apply` must be **idempotent**: `save_answer` replays pending outbox actions onto fresh responses, so applying to a response that already reflects the change must not double-count or corrupt it.
   - Add `#[serde(default)]` to any new field on persisted `Action`, `Route`, or API response types.
   - Use direct (non-outbox) requests only for secrets or irreversible actions that must not execute hours later (see `automation.rs`, `hooks.rs`, `repo_fate.rs`).
5. **Routes must round-trip and browser exits must be counted.** Every `Route` variant in `crates/views/src/route.rs` needs `url`, `from_url`, `title`, `icon`, `section` (if repo-scoped), `same_page` (if in-place), `Workspace::build`, and a case in `addresses_round_trip`. Never call `open_url` directly from `views`/`app` — use `leave::leave` or `leave::outside` with a `Gap` (`every_way_out_is_counted` enforces this).
6. **Respect permissions, scopes, and themes.**
   - Gate mutation controls on GitHub's capability fields (`viewerCan…` in GraphQL, `permissions` in REST) and OAuth scopes (`engine.has_scope` + `SignInAgain`). Never add destructive scopes to default `SCOPES`.
   - Never hardcode hex colors in pages — always read `cx.palette()`. Use semantic tokens (`fg_open`, `fg_success`) for meaning, accent colors for GitHub brand chrome.
   - Use `ui::mac!("…")` for platform terminology and `cmd` / `modifiers().secondary(cx)` for shortcuts so macOS, Linux, and Windows map cleanly.

---

## 4. Anti-Slop & Code Craft Rules

- **Inspect before editing.** Read existing sibling implementations (e.g., `crates/views/src/actions/caches.rs` for a small page, `crates/sync/src/gists.rs` for wants/actions) and match their idioms instead of inventing parallel frameworks.
- **No speculative abstractions or dead code.** Do not add unused helpers, wrapper types, trait layers, config flags, or fallback paths "for future flexibility". Delete obsolete code rather than leaving it commented out.
- **Keep diffs tight and scoped.** Fix the root cause cleanly. Do not reformat unrelated code, rename unrelated symbols, or refactor adjacent modules outside your task.
- **Write plain, direct Rust.**
  - Comments explain **why** (invariants, edge cases, non-obvious trade-offs), never **what** the next line does. No redundant docblocks restating function names.
  - Test names are clear sentences describing the behavior under test.
  - Avoid `.unwrap()` / `.expect()` on runtime, user, filesystem, network, or FFI data. Handle errors explicitly or propagate them.
  - Never silence Clippy or compiler warnings with `#[allow(...)]` unless the reason is documented and unavoidable.
- **Dependencies and licensing.** Do not add crates to `Cargo.toml` unless genuinely needed and GPL-3.0-or-later compatible. Whenever `Cargo.lock` changes, run `python3 -I tools/libraries.py` to update `assets/libraries.txt` (CI fails on `--check`).
- **Keep docs in sync in the same commit.** When adding/moving a crate, module, page, route, rule, tool, or env var, update `docs/` and `FEATURES.md` in the same commit.
- **Commit hygiene.** Make each logical change its own focused commit (with its matching tests and docs) — do not bundle unrelated fixes, features, or refactors into one commit. Never add AI attribution or `Co-Authored-By` trailers to commits or PRs.

---

## 5. Performance & Memory Budgets

Oxel is measured continuously by `tools/measure.py` (release build):
- **Targets:** ≤ 500 ms launch, ≤ 50 ms tab switch, ≤ 250 MB memory (10 tabs), ≤ 0.5% idle CPU.
- **Hard CI gates:** `launch_median_ms <= 2000`, `tab_median_ms <= 200`, `memory_mb <= 250`, `idle_cpu_percent <= 5`, `slowest_median_ms <= 34` (large scrolling views), `large_memory_mb <= 700`, `grown_mb <= 60` (after 100 tab-switch rounds).

Enforce these rules on every change:

1. **Keep `render()` fast and pure.**
   - Never parse JSON, query SQLite, run Git, highlight syntax, or sort/filter large collections inside `render()`. Compute and store plain fields in `reload()`, or read via `Hub::saved::<T>` (cached by `TypeId` + account + key until invalidated).
   - Never trigger an unconditional `cx.notify()` from a `cx.defer` scheduled inside `render()` (causes 100% CPU redraw loops). Only redraw if new work was actually queued.
   - Move Git operations, syntax highlighting, large file/diff parsing, PDF/media work, and diagnostics disk reads to `cx.background_spawn` or dedicated workers.
2. **Virtualize long content and cap pathological lines.**
   - Render comments, diffs, logs, file trees, and large tables row-by-row with `list` or `uniform_list`, never as one giant stacked `div`.
   - Cap/truncate extremely long single lines before shaping or highlighting (single 100k+ char lines stall frames for 30–40 ms).
   - Never write `O(n²)` algorithms over lines, diffs, XML siblings, comments, or tree-sitter matches. Bound query match counts and recursion depths.
3. **Every cache, map, queue, and history stack must be bounded.**
   - Cap in-memory caches, timestamp maps (e.g., hover cards), error maps, drawing caches, `loaded_ahead` sets, transfer lists, and back/forward/closed tab stacks (`PAGES_KEPT`).
   - Clear **all** per-account sync caches, pin state, and pending alert lookups on sign-out or unpin.
   - Prune shrunk paginated REST tails when a list gets shorter.
4. **Control image, media, and GPU memory.**
   - Enforce byte and pixel/dimension limits **before** decoding pasted attachments, artifact previews, notebooks, or remote images.
   - Shrink images to display size before loading, decode animated GIF/WebP through `RecentImages` (48 MiB / 1,024-frame budget), and set explicit small `width`/`height` on bundled SVGs (GPUI rasterizes SVGs at 2× declared size and loads system fonts for text in SVGs).
   - Explicitly release GPU textures, `AVPlayer` instances, preview assets, and temporary files on drop or view/item switch.
   - Limit concurrent heavy workers (e.g., video thumbnails).
5. **Lock discipline and zero idle CPU.**
   - Never hold `sync`'s `Mutex<State>` across HTTP calls, disk I/O, or image cache lookups. Hold the `pages` lock across optimistic cache updates + outbox writes so incoming responses cannot interleave.
   - Use `pace::keep_looking` (`crates/views/src/pace.rs`) for periodic refreshes — never build ad-hoc polling timers. Break `Clock`/`Task` reference cycles so timers cancel immediately on drop.
   - Scope `Hub` subscriptions to the owning component (e.g., popovers/pickers) so opening/closing them never leaks listeners on parent pages.

---

## 6. Correctness, Concurrency & Safety Rules

These reflect real defect classes caught and fixed across Oxel. Check every one that applies to your change:

### Async & State Lifecycle
- **Prevent stale async races.** Every `cx.background_spawn` task (file loads, PR diffs, syntax highlighting, PDF/text search) must cancel superseded tasks or check a monotonic generation/request ID before applying results. Never let a slow load overwrite a newer navigation, reload, or account switch.
- **Deduplicate in-flight work.** Deduplicate `Want`s by key, skip busy keys, and deduplicate background search/load tasks.
- **Flush and clear drafts deterministically.** Flush pending drafts on release/close; clear comment drafts immediately on send.
- **Guard signed-out and disabled states.** Skip signed-out accounts and respect `alerts.enabled` in background watchers and notification pipelines.

### Bounds, Arithmetic & Parsing
- **Never slice strings blindly.** Validate bounds and `str::is_char_boundary` before slicing UTF-8 (tabs, markdown tasks, headings, TOML spans).
- **Guard numeric & geometric edge cases.** Check for zero width/height in image/video layout, empty PDFs (page count `0`), non-finite (`NaN`/`Inf`) or extreme floats in charts and HTML attributes, and integer overflow/underflow in diff line offsets and timestamps (use saturating/checked math).
- **Harden untrusted input (`crates/render`, `crates/github`, downloads).**
  - Missing or `null` JSON fields from GitHub must not panic or blank a page (`#[serde(default)]`, covered by `odd_answers.rs`).
  - Bound ZIP sizes/Zip64 headers/entry counts, JUnit XML node counts/sizes, GeoJSON nesting depth/coordinates, notebook outputs, 3D preview text/raster budgets, and update/artifact download sizes (and verify free disk space before writing).
  - Validate URL schemes and redirects; reject non-HTTP(S) / unexpected schemes in media and downloads; quarantine downloaded artifacts where appropriate.

### Subprocesses, Threads & Filesystem (`crates/git`, `crates/gh`, `crates/sync`, `crates/store`)
- **Never spawn through a shell.** Invoke `git`, `gh`, and helpers directly via argv.
- **Prevent pipe deadlocks and zombie processes.**
  - Drain stdout and stderr concurrently with stdin writes (use a worker thread when needed) and cap stderr/stdout buffers.
  - Always reap child processes and join worker threads on normal exit, early error, drop, or panic via RAII `Drop` guards.
  - On Windows, attach child process groups (`git`, `gh`) to a Job Object with `KILL_ON_JOB_CLOSE`.
  - Check the engine stop signal inside background loops so shutdown exits cleanly without hanging.
- **Write state files atomically.** Use `atomic_write` (`crates/git/src/run.rs`) or a unique temp file + flush + **close before rename** (required on Windows). Clean up temp files and temporary branches/worktrees on error or `Drop`.
- **Defend against argument, ref, and path injection.**
  - Always separate option flags from paths/filenames with `--` (e.g., `open_text`, `git` commands); reject flag-like `gh api` paths.
  - Validate branch ref formats, tag OIDs, and wiki/remote URLs before running commands; percent-encode dynamic URL path segments (e.g., codespace names).
  - Block `.git` path traversal, reject embedded NUL bytes, guard against symlink/newline injection, and skip Windows NTFS reparse points when walking trees.
  - Before destructive working-copy operations, snapshot with `undo.rs` and check ignored files with `guard.rs`.

### Platform & SQLite
- **macOS FFI:** wrap AppKit, PDFKit, and AVFoundation calls on worker threads in an `autoreleasepool`; verify CoreFoundation ABI types (e.g., `Boolean` vs `bool`, 64-bit bitflags) and keep responders alive across multi-window updates.
- **Windows / Unix FFI:** check null pointers and return values (`localtime_r`, `time_t` conversions), and wrap OS handles/credentials (`CredFree`) in RAII guards.
- **SQLite (`crates/store`):** set `busy_timeout` before enabling WAL; coordinate reader locks during sign-out compaction; recover gracefully from poisoned mutexes in settings/watchers.

---

## 7. GPUI & UI Rules

Before writing UI, check [`docs/gpui-notes.md`](docs/gpui-notes.md). Non-negotiable checklist:

- **Five page states:** every page renders normal, loading, empty, failed, and offline-with-cached-data (`code::state_box`), plus `refused::banners` for failed outbox actions.
- **Sizes & layout:** use `ui::Button` (32 px default, `.small()` 28 px, `.xsmall()` 24 px), `ui::menu_item`, and `views::bits` (`page_column`, `page_row`, `gutter`, `list_box`, `side_column`). Never let a list touch the window edge (except project table/board/roadmap).
- **Accessibility & testability:** every clickable element needs `.id(...)`, `.role(...)`, and `.aria_label(...)` (required for VoiceOver and `tools/shot.sh`).
- **List traps:** rows need `w_full()` and `flex().flex_col()` (to avoid margin leak on borders). Never call methods on `ListState` (including `item_count`, `splice`, `remeasure`) from inside its own row callback — defer mutations with `cx.defer`.
- **Text & selection:** wrap lists containing `RichText` with `ui::keep_selection` and keep `RichText::order` monotonic; give each block its own `TextSelectionHandle`; keep `StyledText::with_highlights` sorted, non-overlapping byte ranges; add `ui::hand_over_text()` inside clickable wrappers around `RichText`.
- **Popovers, scrolling & focus:**
  - Render tooltips/menus inside `overflow_hidden` containers via `deferred(anchored().snap_to_window_with_margin(px(8.)))`.
  - Add `restrict_scroll_to_axis()` to any `overflow_x_scroll` container so vertical wheel scrolling works.
  - Ensure `Page::focus_handle` always returns a currently drawn handle (otherwise window shortcuts break); give popovers/sub-inputs their own `key_context` (e.g. `"Thread > Input"`).
  - Watch inputs with `cx.subscribe` + `InputEvent::Change`, never `cx.observe`.
  - Buttons inside the title bar must call `cx.stop_propagation()` on mouse down.
  - Pop any global/thread-local drawing stack with a `Drop` guard so panics don't corrupt state.
- **Compiler trap:** in test modules importing `gpui_kit::*`, add `use core::prelude::v1::test;` to avoid `#[test]` macro recursion errors.

---

## 8. Security & Privacy

- **Zero token leakage:** OAuth tokens live exclusively in `vault.rs` (OS Keychain / Credential Manager). Only `crates/github/src/session.rs` may renew tokens (under its lock file, persisting to the vault before use, because renewal immediately revokes the old token). Never print, log, store in SQLite/JSON, or pass un-scrubbed tokens into streaming `gh` output or crash reports.
- **Static-only diagnostics:** `report::log::line` accepts only `&'static str` labels and `i64` counts. Never log or record repo names, issue titles, usernames, paths, URLs, error text, or identifiers in logs or crash reports.
- **Read-only enforcement:** `OXEL_READ_ONLY=1` must block every write path (REST, GraphQL mutations, and `gh` invocations).
- **Never test writes against a real GitHub account.** Always use `testkit`'s fake GitHub (`demo`) and an isolated `OXEL_HOME`, or a disposable local Git repository (`tools/demo_repo.sh`).

---

## 9. Verification & Testing Gate

On macOS, prefix heavy `cargo` commands with `tools/careful.sh` (prevents builds from exhausting disk space and honors `OXEL_POWER_SAVE=1`):

```bash
tools/careful.sh cargo fmt --all --check
tools/careful.sh cargo clippy --locked --workspace --all-targets -- -D warnings
tools/careful.sh cargo test --workspace --locked
```

Additional checks when applicable:
- **`Cargo.lock` changed:** `python3 -I tools/libraries.py --check` (regenerate with `python3 -I tools/libraries.py`).
- **Every release, including RCs:** Update the `README.md` release announcement and `site/index.html` in the version bump commit. Match the badge, preview text, notes, checksums and all four download links to the tag and published package filenames. Run `sh tools/check-release.sh` before merging or tagging. After publication, verify the deployed site and each asset link. See `docs/testing.md`.
- **CI and release workflows (`.github/workflows/ci.yml`, `.github/workflows/release.yml`):** Keep CI (`ci.yml`) and release packaging (`release.yml`) separate so `v*` tag pushes never skip or cancel `main` CI runs (keeping the README CI badge accurate). In `ci.yml`, keep workflow-level `concurrency` cancelling superseded `main`/PR runs while isolating `workflow_dispatch` by `github.run_id`, and keep `mac` serialized via `CI-macos-latest` (`cancel-in-progress: false`). In `release.yml`, keep `cancel-in-progress: false` so tag builds are never cancelled, keep `verify` gating all package jobs, and keep intermediate macOS binary artifacts named outside `oxel-*` so `draft`'s `oxel-*` download collects only final packages.
- **Icons or Primer color tokens changed:** `python3 tools/primer/generate.py` and verify all themes in `crates/ui/src/theme/schemes.rs`.
- **UI changes:** inspect in **both light and dark themes** using `tools/shot.sh` or `tools/run.sh` against `testkit`'s `demo` server (`OXEL_HOME=/tmp/oxel-demo OXEL_GITHUB=http://127.0.0.1:4810 OXEL_FAKE_TOKENS=1:demo-1`). Never overwrite a running macOS binary in place (delete first) and never run two `tools/shot.sh` invocations concurrently against the same app bundle.
- **Performance / memory / scrolling changes:** run `tools/measure.py --demo --check`, `tools/measure.py --large --check`, and `tools/measure.py --rounds 100 --check` on a release build with no other heavy work running. Never measure idle CPU during a `shot.sh` `wait` (the test driver redraws hidden windows at 60 Hz during `wait`).

### Required Test Coverage
- **No `sleep` in tests.** Wait for state transitions with `until(...)`.
- **Audit tests for CI races and flakiness before committing or tagging.** Double-check every new or touched test for async ordering races that pass on a fast local Mac but fail on slower Windows or Linux CI runners:
  - Wait for **all** async sources that mutate rows, layout, or state (e.g., `files_settled`, `entries`, `latest_commit`, `readme_blocks`, `list.item_count()`) before setting/asserting scroll offsets or row indices.
  - Isolate synthetic in-memory page state from background engine fetches (e.g., clear watched `keys` or pre-populate `store`) so an asynchronous `127.0.0.1:1` failure emitting `Change::Page` cannot wipe synthetic items mid-draw.
  - Wait for the actual loaded state/label (not just a placeholder offer/action ID that can appear before detail responses arrive), and never rely on cross-test timing or shared process-wide globals.
- **Bug fixes:** always add a focused regression test that fails before the fix and passes after.
- **Outbox `Action`s:** test all three behaviors — optimistic apply shows immediately, action sends once, and GitHub refusal rolls back cleanly.
- **Routes & API models:** update `addresses_round_trip` for new routes; verify new/changed API models survive missing/null fields (`crates/sync/tests/odd_answers.rs`).
- **Fast iteration:** run targeted suites while iterating (`cargo test -p sync --test <area>`, `cargo test -p views <test>`, `cargo test -p git --test <suite>`), then run the full workspace check before finishing.
