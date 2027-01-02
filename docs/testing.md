# Running and testing

**Contents:** [Run it](#run-it) · [The demo GitHub](#the-demo-github) · [Tests](#tests) · [Look at the interface](#look-at-the-interface) ·
[Tools](#tools) · [Environment variables](#environment-variables) · [CI](#ci)

## Run it

```bash
tools/run.sh --release
```

It builds and starts the app, on Windows from Git Bash. On a Mac it signs it too, so always start it this way there: an unsigned build makes macOS ask for Keychain access every time.

**With a real account, only read.** Try every change on the demo GitHub. `OXEL_READ_ONLY=1` blocks all changes to GitHub.

## The demo GitHub

`testkit` has a fake GitHub with invented content. It remembers changes until it stops. Start it:

```bash
cargo run -p testkit --bin demo -- 4810
```

Then start Oxel in a second terminal, with a cache of its own:

```bash
OXEL_HOME=/tmp/oxel-demo OXEL_GITHUB=http://127.0.0.1:4810 OXEL_FAKE_TOKENS=1:demo-1 tools/run.sh
```

- `demo-1` is account 1, `mona-dev`. `demo-2` is account 2, `sam-work`. For both: `OXEL_FAKE_TOKENS=1:demo-1,2:demo-2`.
- To try a change to several rows, select issues in `acme/rocket` including #370. Only #370 refuses the change.
- Most of the content is in `acme/rocket`. Pull request 43 is there to test diffs, 45 to test files that are more than text.
- **To see a refusal,** write `fail422` in a comment or another text field called `body`. **To see something slow,** write `slow`: the answer
  takes five seconds.
- `demo/long.rs` is `moonbase/api#109`, an issue with 1,000 comments. `thread/long_checks.rs` measures how long it takes to open
  (run it with `--nocapture`).
- `priya-ops` has as many contributions in every month as Oxel asks for, to test how a long profile scrolls.
- `demo/walled.rs` is an organization that keeps Oxel out. Reaching it through `gh` needs the stand-in `crates/gh/tests/fake_gh.sh`: set
  `path` in the `[gh]` part of the settings to it.
- `POST /demo/push/OWNER/REPO/NUMBER` to the demo is a force push to that pull request.
- `tools/demo_repo.sh DIR` makes a clone with history, branches and changes, for the local git pages. It **deletes `DIR` first**.

## Tests

| Where | What it tests |
|---|---|
| `crates/sync/tests/` | The engine against a fake GitHub, one file per area. The most important tests |
| `crates/views/src/`, inside the files | Pure functions, and pages in a test window |
| `crates/render/src/`, `crates/github/src/`, inside the files | Parsing |
| `crates/git/tests/` | The git engine on repositories made for the test |
| `crates/report/tests/` | What a crash leaves behind, and that nothing private is in it |
| `crates/gh/tests/` | Running `gh`, with `fake_gh.sh` in its place |
| `crates/settings/tests/` | Reading and editing the settings file |

One crate, one file, one test:

```bash
cargo test -p sync
```

```bash
cargo test -p sync --test gists
```

```bash
cargo test -p views addresses_round_trip
```

### A test of the engine

Each file in `crates/sync/tests/` has a small `World`: a `FakeGitHub`, a `Store` in a temporary folder and an `Engine`. Copy it from
`crates/sync/tests/gists.rs`, which uses the demo's content, or from `crates/sync/tests/actions.rs`, which starts with an empty GitHub.
The engine is the first field, so that it's dropped before the server it still asks.

`until("what", || …)` waits for something. Never sleep for a fixed time.

| `FakeGitHub` | |
|---|---|
| `start()`, `testkit::demo::install(&github)` | Empty, or with the demo's content |
| `set(path, json)` | What a GET answers |
| `on_write(method, path, status, json)` | What a change answers |
| `on_graphql(part of the query, json)` | What GraphQL answers |
| `fail_next(method, path, status, headers, json)` | Refuses one request |
| `refuse_next_change(message)` | Refuses the next GraphQL mutation |
| `set_offline(true)`, `hold()` | No connection, or no answer until the guard is dropped |
| `testkit::quiet_port()`, `start_configured(port, …)` | A port without a server for now, and the server that comes later. Never free a port of the system for this: another test gets it |
| `hold_answer(method, path)` | The next answer to this is made at once but sent when the guard is dropped, as if something changed while it was on its way |
| `requests()` | What was asked so far |

**A change needs a test for three things:** it shows at once, it's sent once, and it goes away when GitHub refuses it.

### A test in a window

`crates/views/src/code/testing.rs` installs a hub whose engine reaches nothing and leaves every change waiting in the outbox (`Config::hold_changes`), so no attempt to send races with the test. Put answers into the store, open the page and look at its fields. `crates/views/src/code/people.rs`
is a short example. To see what a page sends, `testing::demo` signs it in to the demo GitHub, whose `requests()` can be counted, and `testing::until` waits
for an answer: `crates/views/src/codespaces/create.rs`. A test module there needs `use core::prelude::v1::test;`, or the compiler reports a recursion limit.

## Look at the interface

`tools/shot.sh` drives the app from a script and takes screenshots, always read-only:

```bash
printf 'wait 900\nclick 130 218\nscreenshot /tmp/shot.png\nquit\n' | OXEL_HOME=/tmp/oxel-shots SIZE=1240x860 tools/shot.sh
```

Add `OXEL_GITHUB` and `OXEL_FAKE_TOKENS` to point it at the demo. The commands and their traps are in [gpui-notes.md](gpui-notes.md#checking-the-interface).
It ends after 40 seconds: `LIMIT=120` allows more.

## Tools

| Tool | What |
|---|---|
| `tools/run.sh [--release]` | Builds and starts the app, and signs it on a Mac. `PRINT=1` only prints the program's path |
| `tools/careful.sh COMMAND` | Runs a heavy command only while there are 6 GB of free disk. Exits with 75 otherwise |
| `tools/shot.sh` | Drives the app and takes screenshots |
| `tools/measure.py --demo --check` | Launch time, page speed, memory and idle CPU of a release build, on all three systems. `--check` fails above the limits, which were set on Macs. Only `--offline` needs macOS |
| `tools/measure.py --large --check` | Scrolls very long pages of the demo and prints how long their frames took |
| `tools/measure.py --rounds 100 --check` | Changes the page 1,000 times and compares the memory with 100 changes |
| `tools/libraries.py` | Writes `assets/libraries.txt`, the list of libraries under Help, and fails on a license that doesn't go with the GPL. Run it after `Cargo.lock` changed: CI fails with `--check` if the list is old |
| `tools/bundle.sh` | `Oxel.app` and a DMG in `dist/`, from a release build. Set `OXEL_DIST` to an existing folder for an isolated build in a fresh subfolder. `OXEL_DMG_LOOK=1` arranges the DMG's window with the Finder, as CI does |
| `tools/demo_repo.sh DIR` | A clone for the local git pages |
| `tools/primer/generate.py` | Generates the icons and GitHub's colors in `ui` |

Measure alone, with nothing else busy, and only after the build succeeded.

## Environment variables

For Oxel:

| Variable | What |
|---|---|
| `OXEL_CRASH=1` | With `driver` only, panic on the main thread after two seconds with an invented private title. Unset it before restarting to see the notice |
| `OXEL_HOME=DIR` | Another folder for the cache and the settings |
| `OXEL_GITHUB=http://127.0.0.1:PORT` | Use a fake GitHub. Other addresses are ignored |
| `OXEL_FAKE_TOKENS=1:demo-1` | Accounts for it, as `id:token`, with commas between them |
| `OXEL_FAKE_SCOPES="repo gist"` | What these sign-ins may do, to see pages without a permission |
| `OXEL_READ_ONLY=1` | Blocks every change to GitHub |
| `OXEL_LOCAL=DIR` | Opens a clone in a tab |
| `OXEL_DROP=FILE:FOLDER` | Hands files to the first upload page, as if they were dropped |
| `OXEL_GIT=DIR` | A folder that takes the place of the git server, with a fake GitHub |
| `OXEL_TIMING=1`, `tabs`, `scroll` or `rounds:100` | Prints how long the launch, each tab, or the frames of a scrolled page took. The last goes through all tabs so often |

For the demo:

| Variable | What |
|---|---|
| `DEMO_LOG=1` or `all` | Prints every change that arrives, or everything, also what is read |
| `DEMO_DELAY=400` | Holds back each answer by so many milliseconds, outside the demo state lock |
| `DEMO_LONG_LOG=100000` | Makes the logs of finished jobs so many lines longer |
| `DEMO_PATCH=FILE` | What the demo sends as the patch of any pull request, for "Apply a patch…" in a clone |
| `DEMO_SCOPES="repo gist"` | Without `project` in it, projects answer that the permission is missing |
| `DEMO_COPILOT=none`, `personal` or `business` | What kind of Copilot the user has |
| `DEMO_REFUSE="PUT /notifications"` | Refuses that change. Several are separated by commas. `PUT /notifications=502` answers with that status, as if nobody knew |
| `OXEL_DEMO_UPDATE=v9.0.0` | A newer version of Oxel, to see how it's offered |

For the tools: `OXEL_POWER_SAVE=1` (or the file `/tmp/oxel-power-save`) makes `careful.sh` run one command at a time and stop on a low battery.
`SIZE` and `LIMIT` are for `shot.sh`. `OXEL_SIGN_IDENTITY`, `NOTARY_PROFILE` and `NOTARY_KEYCHAIN` are for `bundle.sh`.

## CI

CI and release packaging are split into two workflows on GitHub's standard runners, which are free for public repositories:

- **`.github/workflows/ci.yml` (CI):**
  - A push to `main` runs version/license checks, format, clippy and tests on Linux (with `mold` and `cargo-nextest`), workspace tests on macOS (with `cargo-nextest`), and clippy and workspace tests on Windows (with `cargo-nextest`). A newer push cancels the earlier run. Changes to Markdown, `docs/` and `site/` alone don't count.
  - A pull request that is ready for review runs the Linux and Windows jobs. Changes to Markdown and `docs/` alone don't.
  - By hand (`workflow_dispatch`), with a choice of Mac, Linux and Windows. Manual runs use their own concurrency group so they never cancel a push to `main`, and the Mac job serializes against `main` (`CI-macos-latest`, `cancel-in-progress: false`) to avoid runner capacity timeouts.
  - Because `v*` tags don't trigger `ci.yml`, tagging a release never skips or cancels `main` CI, so the README CI badge always reflects `main`.
- **`.github/workflows/release.yml` (Release):**
  - A version tag such as `v1.2.3` runs a fast `verify` job (version, tag match, release notes, site/README links, licenses), then builds and smoke-tests packages for Linux, Windows and macOS (building `arm64` + `tools/measure.py` and `x86_64` in parallel before combining and signing the universal DMG), and creates or updates the draft release. Tag runs never cancel each other (`cancel-in-progress: false`).
  - By hand (`workflow_dispatch`), with a choice of Mac, Linux and Windows, to build and upload packages and run macOS performance checks without creating a release.

The Mac release jobs check the native `arm64` build for speed (`tools/measure.py`) in parallel with the Intel (`x86_64`) build, then combine both slices into a signed universal DMG. The Windows job uses Inno Setup 6 for a per-user x64 installer. Linux builds an amd64 Debian package and an x86_64 AppImage.
The AppImage combines the same payload with a checksum-pinned runtime. It uses host libraries.
Windows CI runs the whole workspace. Only the lines or tests that need permissions, symlinks or file names Windows refuses are marked `#[cfg(unix)]`. Whole files are only when they put a shell script in the place of `git` or `gh` (`git`'s `commit_again.rs`, `gh`'s `gh.rs`, and `sync`'s `agents.rs`, `attachments.rs`, `gh.rs` and `live.rs`). A folder link on Windows is a junction, which needs no rights. Git for Windows ends lines with CRLF by default, so a test that compares whole files sets `core.autocrlf` to `false` in its repository, and takes real paths from `dunce::canonicalize`.

Keep Git on PATH for the demo server, which creates local wiki repositories. For a Windows build on a
non-Windows host, set `GPUI_SHADERS_DIR` to the folder containing the 16 `.cso` files from a Windows
build of the same `gpui_renderer_d3d11` version and shader source. Without these files a cross-compiled
debug build can pass its unit tests but fail to open the first window. Native Windows builds use the SDK's
`fxc.exe` automatically.

Each builder runs `python3 tools/smoke-package.py PATH_TO_EXECUTABLE` with a release build of
`testkit` and port 4810 free. It starts the local demo, uses a disposable profile and waits up to 60 seconds
for an inbox frame with a thread. It then kills the process and repeats with the same cache to check recovery.
On Windows, `--installer PATH` then installs again as an update does, and waits for the installer to open Oxel.
The test uses the mounted DMG, installed Windows and Debian programs, and the runtime-extracted AppImage.
On Apple silicon with Rosetta, CI repeats both mounted launches with `--arch x86_64` to test the Intel slice.
If Rosetta is unavailable, check the DMG on an Intel Mac before publishing.
Also try mounting the AppImage on a Linux desktop with FUSE. CI extraction does not exercise that path.

Before tagging, run all three jobs on the same revision. On each system check first launch, sign-in after
restart, account switching, sign-out and a cached inbox offline. Use a disposable repository for Git operations
and the demo for GitHub writes. Test duplicate retries, a failed send edited in another view, and shutdown
during a write. Record platform, scaling, package checksum and failures. On Linux check both a running keyring
and a fresh process without one. On Windows check 125% and 150% scaling and Git for Windows.

On Unix, fatal signals with default dispositions can leave a minimal local report containing the build,
system and signal. Existing handlers, including stack overflow handlers, take precedence. On Windows an unhandled exception leaves the same with its code.

Use `0.1.0-dev.1` for development builds, `0.1.0-rc.1` for release candidates and `0.1.0` for stable releases.
Increment the counter for each preview. Start at 1 when the target version or channel changes.

For every candidate and stable release, change the site badge, version text, notes, checksum and package links in `site/index.html` with the workspace version. Run `sh tools/check-release.sh` before merging and tagging. The Pages workflow deploys on main, while tags create draft releases. After publishing, verify the live badge, notes and all five asset links against the release, including the renamed Debian file.

A tag must match the workspace version with a leading `v`. Use a heading like `## 0.1.0-rc.1` in `CHANGELOG.md`.
The tag job needs all three systems to pass. `tools/release-packages.sh` checks the SHA-256 sums of the four packages and writes one `SHA256SUMS`, then the job creates a draft. A hyphen in the version
marks a prerelease. With the secrets `APPLE_CERTIFICATE` (a Developer ID Application certificate as .p12, in base64), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_NOTARY_KEY` (.p8 in base64), `APPLE_NOTARY_KEY_ID` and `APPLE_NOTARY_ISSUER`, the Mac job signs and notarizes. Without them it signs ad hoc and warns. Run `tools/careful.sh sh tools/check-release.sh` to exercise the version and notes checks.

**Signing without Apple.** `tools/make-signing-keys.sh FOLDER` makes a certificate of our own and the key for updates, once for all versions. With
`--upload FOLDER` they become the secrets `OXEL_CERTIFICATE`, `OXEL_CERTIFICATE_PASSWORD` and `OXEL_UPDATE_KEY`. Gatekeeper doesn't know the certificate, and
without an Apple Team ID `login.keychain-db` still pins each item's Partition ID to the build's `cdhash`, so `crates/sync/src/self_update.rs` hands saved
Keychain items to the verified new binary (`--adopt-keychain`) over a stdin pipe right before swapping. `tools/sign-sums.sh` signs `SHA256SUMS`, and
`crates/sync/src/self_update.rs` installs only what that signature covers. Without the secrets a tag fails. Lose the keys, and installed copies can't update
themselves any more. With a fake GitHub, `OXEL_UPDATE_KEY` is another public key (hex) to trust.

`tools/release-mac.sh` does the Mac job's work on your own Mac, from the last commit and in a folder of its own. With `--draft` it also pushes the
tag and makes the draft. It is a script because GitHub advises against runners of your own in public repositories.
The separate dependency workflow runs `cargo audit` and `cargo machete` weekly or by hand. Advisories that don't reach Oxel are listed with the reason in `.cargo/audit.toml`.

To compare linked test sizes, run `python3 tools/test-size.py -p git` and repeat with `--compact`. Both use
`careful.sh` and Cargo timings. Omit the package to measure the whole workspace. The byte counts cover the
test executables Cargo reported for that run. Elapsed time includes build locks and cached work, so compare
only runs with similar cache state and no competing builds.

Before committing, run the three commands in [Before a commit](adding-things.md#before-a-commit) yourself.

`.cargo/config.toml` turns off git's cleanup for everything that cargo starts. In a test's repository it would run in the
background after about 100 loose objects, and the test's next git command could fail. Started without cargo, a test doesn't have it.

`crates/sync/tests/odd_answers.rs` leaves out each field of the demo's answers once, or makes it `null`, and expects no panic and no emptied page. `html.rs`, `diff.rs`, `log.rs` and `terms.rs` each have a short random run with a fixed seed.

## Local search and storage

Run `tools/careful.sh cargo test -p store large_cache -- --ignored --nocapture` to build a temporary cache of
100,000 synthetic issues and report its size and the median of five searches. The test covers one rare word,
one common word and a common word narrowed by repository, author and kind. The size includes SQLite side files.
Storage in Settings counts response bodies alone, so it will show a smaller figure than Diagnostics.

For a manual check, open a thread in the demo, copy a distinctive word from a comment and look it up in
Cmd-K. Try the same word on the issue list. Cached matches appear under **On this Mac** and work without
a network connection. Try clearing that category in Settings on a disposable demo account. Search again
and check that another account's results and any drafts are still there.

The PDF tests build damaged samples in memory. `crates/media` plays short clips from `crates/media/tests/data`, also damaged ones,
without a sound device. Its tests run on all three systems. To see how fast a video of your own is decoded:

```bash
OXEL_VIDEO=clip.mp4 cargo test -p media --release -- --ignored --nocapture speed
```

The Git LFS integration test pushes to a disposable local bare repository and clones with smudging disabled.
Run `tools/careful.sh cargo test -p git --test lfs -- --nocapture` to see a local skip if Git LFS is absent.
CI requires Git LFS. The demo clone uses a pointer when the executable is missing and real content otherwise.
