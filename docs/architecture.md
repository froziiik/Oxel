# Architecture

How Oxel is put together, and the rules that keep it that way. For "which file do I open", see
[where-is-what.md](where-is-what.md). For step-by-step recipes, see [adding-things.md](adding-things.md).

## The one rule

**Pages never touch the network.** They draw what is in a local SQLite store and tell a sync engine what they want.
The engine fetches it, writes it into the store, and the store announces the change. Everything else follows from this:
pages open at once, work offline, and a change shows before GitHub has heard of it.

```
             want(account, Want, Priority, max_age)
   ┌──────┐ ───────────────────────────────────────▶ ┌────────┐   HTTP    ┌────────┐
   │ page │                                          │ engine │ ────────▶ │ GitHub │
   │      │ ── act(account, Action) ───────────────▶ │ (sync) │ ◀──────── │        │
   └──────┘                                          └────────┘           └────────┘
      ▲                                                  │ save_page
      │ GPUI event            store::Change              ▼
   ┌──────┐ ◀───────────────────────────────────── ┌────────┐
   │ hub  │                                        │ store  │  oxel.db
   └──────┘ ── page_as / list / saved ───────────▶ └────────┘
```

Clones on this Mac are the exception. Views call the `git` crate for them directly, on the background executor. Most of
that is in `crates/views/src/local/`. It's git's work, not GitHub's API.

## Crates

Crates in `crates/`. An arrow means "depends on".

| Crate | What it is | Depends on |
|---|---|---|
| `github` | API client, response models, sign-in, token storage | nothing here |
| `gh` | Runs GitHub's own `gh` command | nothing here |
| `git` | Git engine: reads with `gix`, writes with the `git` command | nothing here |
| `render` | Pure functions: GitHub's HTML, diffs and files to plain data | nothing here |
| `settings` | `settings.toml`: parsed, checked, watched, edited | nothing here |
| `ui` | Theme, icons, components. The only crate that uses gpui-kit's components | nothing here |
| `report` | The log and crash reports, for every other crate | nothing here |
| `media` | Plays sound and H.264 video on Windows and Linux | `report` |
| `store` | SQLite cache with change notices | `github` |
| `sync` | The engine: fetching, polling, the outbox, uploads and downloads | `store`, `github`, `gh`, `git`, `render`, and `media` except on the Mac |
| `views` | One module per page | `sync`, `store`, `github`, `git`, `render`, `settings`, `ui`, and `media` except on the Mac |
| `app` | The program `oxel`: window, tabs, menus, shortcuts, alerts | `views`, `ui`, `sync`, `store`, `settings`, `github` |
| `testkit` | A fake GitHub for tests, and the demo | nothing here |

Where code belongs:

- A type for an API answer goes in `github`. So does nothing that decides when to ask.
- What to ask for (a `Want`) and what to change (an `Action`) go in `sync`.
- Parsing and layout of text without a window go in `render`. It must stay free of GPUI and of the network, and it gets
  untrusted input, so it needs limits.
- Drawing goes in `views`. A component that isn't about GitHub goes in `ui`.
- `views` and `app` may use the GPUI part of gpui-kit, because the derive macros need it. Its components are wrapped
  and re-exported by `ui`, so import `ui::Button`, never the kit's.

## Reading: from page to GitHub and back

1. A page builds a **`Want`** (`crates/sync/src/pages.rs`) with a function such as `sync::code::repository(repo)`.
2. It calls `engine.want(account, want, priority, max_age)`. Nothing happens if the saved answer is younger than
   `max_age` seconds, or if it's already on its way.
3. One of four fetcher threads takes the job, asks through `github::Client` with the saved ETag, and saves the answer
   with `Store::save_page` under `want.key()`.
4. The store announces `Change::Page(account, key)`. `Hub` passes it on as a GPUI event.
5. The page compares the key with the ones it asked for, reads the store again, and redraws.

### Wants

| Variant | For | Key in the store |
|---|---|---|
| `Rest(path)` | A REST list, followed to its last page (30 at most) | the path, then `path#2`, `path#3`… |
| `One(path)` | A REST answer where the first page is enough | the path |
| `Accept { path, accept, max_bytes }` | A GET with its own `Accept` header, such as raw files | `accept:path` |
| `Tail { path, keep }` | Text such as a log, only the last `keep` bytes | `text:path` |
| `Graph { name, query, variables }` | A GraphQL query | `graphql:name:variables` |
| `Markdown { repo, text }` | Unsaved text, as GitHub would show it | `markdown:repo:hash` |
| `Wiki { repo, ask }` | Something from a wiki, answered by git | `wiki:repo:…` |

- Read a list with `Store::list`, which joins the further pages. `Store::page_as` reads only the first.
- **A key must not contain `#`.** It marks the further pages, and changes are announced without what follows it.
- `Priority::Now` goes to the front of the queue, so the newest request is served first. `Priority::Background` is
  prefetching. It's skipped once half of the hourly budget is gone.
- `Hub::saved::<T>(account, &want)` gives an answer parsed once and kept until it changes. Use it for what is read on
  every frame.
- `engine.page_state(account, key)` says whether an answer is loading, what went wrong, and whether a permission is
  missing. The end of loading is always announced, also when nothing new came.
- For some addresses a 404 means "none" instead of an error. They are listed in `empty_on_404`, in `pages.rs`.
- Pages nobody used for 60 days are deleted.

### Staying fresh

A page that should notice news by itself calls `pace::keep_looking` (`crates/views/src/pace.rs`). It picks the pause:

| `Pace` | Seconds | When |
|---|---|---|
| `Eager` | 3 | The user just did something whose result shows in a moment. For less than a minute |
| `Busy` | 10 | Something is at work, such as a run |
| `Open` | 30 | Something people talk about |
| `Quiet` | 60 | A list, or something that is over |
| `Told` | 300 | `gh event listen` reports the news |

All but `Eager` double on battery. A page that isn't on screen never looks. Don't write timers of your own for this.

The inbox is different: `crates/sync/src/inbox.rs` has one polling thread per account.

## Changing: the outbox

Everything the user changes on GitHub is a **`sync::Action`** (`crates/sync/src/action.rs`).

1. `engine.act(account, action)` applies the change to every saved answer that shows it, and writes it to the table
   `outbox`. The page redraws at once.
2. One sender thread takes the changes in order, one at a time, at least a second apart.
3. When GitHub accepted it, the answers in `touches` are fetched again, and only then is the entry deleted. Otherwise the
   page would flicker.
4. When GitHub refused it, the answers are fetched again and the entry stays as `Failed` with GitHub's words. The page shows
   it with "Try again" and "Discard": `engine.retry`, `engine.discard`, or `engine.take_back` to get the text back.

`engine.create` does the same as `act` and returns the entry's id. When the new thing exists, its number is in the setting
`created:<id>` as a `Created`, so the form can open it.

**Waiting changes are put into every answer that arrives.** `save_answer` runs them over it before saving. So `apply` has to
work on a saved answer and on one that just came, and doing it to an answer that already has the change must be harmless.

What an action has to say about itself:

| Method | Question |
|---|---|
| `apply` / `patch` | How do saved answers look with this change? Works on `patch::Pages`. |
| `send` | Which requests make it? Returns a `Created` if something new came out. |
| `touches` | Which wants are out of date once it's done? |
| `repeatable` | May it be sent twice? **False for whatever would happen twice**, such as a comment. |
| `fine_if_gone` | Is a 404 as good as success? True for deleting. |
| `undo` | Only for marks in the inbox. Pages are fetched again instead. |
| `files` | Attachments that have to go up first, through `gh`. |

A change that isn't `repeatable` is marked as sending before it goes out. If the answer never comes, Oxel looks whether it
arrived (`recover_created`) and otherwise leaves the decision to the user. It never sends it again by itself.

Each area has its own enum, such as `GistChange` in `crates/sync/src/gists.rs`, with the same methods. `Action` only passes them on.

### One change to many

`engine.bulk(account, name, items)` in `crates/sync/src/bulk.rs` queues one `Action` per issue or pull request, together with a
record under the setting `bulk:<account>` that says which entries belong together. They differ from other changes:

- **Pages and lists show them once GitHub has them**, not before. So stopping has nothing to put back.
- Each is marked as sending first, although all may be sent twice. That way `stop_bulk` knows which one is on its way.
- `stop_bulk` writes down which entries must not go out before it deletes them. Neither a restart nor a lost connection sends one after all.
- A change to another issue overtakes them (`next_to_send`), so it needn't wait for forty others.
- `engine.bulks` says how far each is. What GitHub refused stays until `retry`, `discard` or `close_bulk`.

### What does not go through the outbox

Some changes go straight to GitHub, and the page waits for the answer. Either a secret must not lie on the disk, or the
change must not happen hours later when the Mac is online again:

| File in `crates/sync/src/` | What |
|---|---|
| `automation.rs` | Secrets, variables, environments. Secrets are encrypted before they leave |
| `hooks.rs` | Webhooks and deploy keys |
| `permits.rs` | What workflows may do, and runners |
| `site.rs` | GitHub Pages and autolinks |
| `repo_fate.rs` | Renaming, transferring, archiving and deleting a repository |
| `package_fate.rs` | Deleting and restoring packages and their versions |
| `package_tidy.rs` | Deleting untagged container versions, one per second, only while Oxel runs. Asks GitHub about the tags right before each |

`issue_fate.rs` (deleting or transferring an issue) has an entry in the outbox, but it's sent once and never repeated.
`task_issue.rs` (a sub-issue from a task list item) writes the item's text down before it sends. After that it only looks whether the issue is there, so it may be tried again but never makes a second one.

## The store

`crates/store`. One SQLite file, `oxel.db`, with one connection for writing and one that can only read.

| Table | Holds |
|---|---|
| `account` | Signed-in accounts |
| `thread`, `thread_mark` | Notifications, and what the user did with them here: saved, snoozed, done, muted |
| `item` | Issues and pull requests Oxel came across: for the inbox, Cmd-K and completions |
| `page` | Every saved answer: `account`, `key`, `body`, `etag`, `next`, times |
| `outbox` | Changes on their way: the `Action` as JSON, its state, the error |
| `setting` | Anything else, as JSON under a key: open tabs, visit history (`history`), drafts, remembered choices |

- **Never edit a step in `crates/store/src/schema.rs` that has shipped.** They are counted by position. A new kind of data
  rarely needs a step: use a saved page or `set_setting`.
- `store::Change` has these variants: `Accounts`, `Inbox`, `Items`, `Page`, `Outbox`, `Image`, `Status`, `Transfers`.
- `save_page` announces a change only if the text is different.
- The user's settings are **not** here. They are in `settings.toml`, see below.

## The hub and pages

`hub(cx)` (`crates/views/src/hub.rs`) is a global entity that every page shares: `store`, `engine`, `settings`, `accounts`,
the clones on this Mac, and the page in front. It sends these events:

| Event | When |
|---|---|
| `store::Change` | Something in the store changed |
| `Open` | Something wants another page. `Workspace` listens |
| `SettingsChanged` | The settings file changed, here or in an editor |
| `ClonesChanged` | The list of local clones changed |
| `RepoMoved`, `IssueMoved` | A repository or an issue has another address |
| `FrontChanged` | Another tab came to the front, or the Mac woke up |

A page is a GPUI entity that implements `Page` (`crates/views/src/page.rs`): a title, an icon, and if it moves in place,
`route` and `go`. The usual shape is:

- `new` subscribes to the hub, asks for what it needs and reads what is saved.
- `keys` remembers which wants it asked for, so it ignores other changes.
- `reload` reads the store into plain fields. **`render` doesn't parse and doesn't query.**
- `render` draws the normal state and four others: loading, empty, failed, and offline with what was saved.

[crates/views/src/actions/caches.rs](../crates/views/src/actions/caches.rs) is small and has all of it.

### Routes

A `Route` (`crates/views/src/route.rs`) is a place in the app. `Route::url` gives its github.com address, and
`Route::from_url` reads one. A `Place` is a route with an account. Links in comments, pasted addresses, "Copy link" and
saved tabs all depend on both directions, and the test `addresses_round_trip` checks them.

`Workspace::build` (`crates/app/src/workspace.rs`) is the only place that turns a route into a page. `Route::section` decides
which tab of a repository is lit, and `crates/views/src/nav.rs` draws those tabs.

To go somewhere, use `hub.open(account, route, background, cx)`, `hub.open_as(How::…)`, or `bits::leads_to` for something
clickable. A click stays in the tab. Cmd-click opens a new one.

To leave for the browser, use `leave::leave` or `leave::outside` with a `Gap`. They count what is missing in Oxel. The test
`every_way_out_is_counted` fails if a file in `views` or `app` calls `open_url` itself. The few that may are listed there.

### Tabs

`Workspace` keeps the tabs, up to 50 visits of history each, and the last three pages of a tab alive. A tab's page is built when
it's first shown. Open tabs are saved under the setting `tabs`. Inbox, Settings, Clones, Drafts and local repositories always
have a tab of their own.

## The way to GitHub

`crates/github/src/http.rs`. `Client` knows requests, ETags, rate limits and errors. How a request travels is a `Way`:

- `Direct` is Oxel's own sign-in. The token goes only to GitHub's API and its upload server.
- `Detour` (`crates/sync/src/gh.rs`) sends through the user's `gh` command. It is for organizations that keep Oxel out, and
  only for owners that the user allowed.

`ApiError` has a variant for each thing a page treats differently: `Offline`, `RateLimited`, `AppBlocked`, `NeedsSso`,
`NeedsScope`, `ReadOnly`, `NotFound` and more. `is_temporary` means "try later", `may_have_arrived` means "nobody knows".

**Signing in** is GitHub's device flow (`auth.rs`). Oxel is an OAuth App and has no client secret.
Tokens last eight hours. Renewing one ends the old one at once, so only `session.rs` renews. It holds a lock file,
and saves the new token to the Keychain before anything uses it. Tokens live in the Keychain (`vault.rs`) and nowhere else:
never print, log or save one.

A permission that Oxel didn't ask for at first needs a new sign-in. `engine.has_scope(account, scope)` says whether it's there, and the
action `SignInAgain` opens the sign-in.

## Threads

`Engine::start` (`crates/sync/src/lib.rs`) starts plain threads. There is no async runtime in `sync`.

| Threads | Work |
|---|---|
| 4 | Pages |
| 4 | Pictures |
| 1 per account | The inbox |
| 1 | The outbox |
| 1 | Following asynchronous merges (`stacks.rs`) |
| 2 | Files of releases and artifacts: one up, one down |
| 1 | Cleaning up at the start |
| up to 3 | `gh event listen` for the pull requests on screen |

They share one `Mutex<State>` and one `Condvar`. Don't hold the lock during a request. A second lock, `pages`, keeps an answer
from being saved between showing a change and writing it to the outbox. Dropping the engine ends and joins all of them.

In `views` and `app` the main thread draws. Git, parsing of long files and highlighting go to `cx.background_spawn`.

## Git

`crates/git`. `Repo` is cheap to clone, and **its calls block**, so views run them in the background. Reading uses
`gix`. Everything that writes runs the user's `git` without a shell (`run.rs`), so hooks, signing and credentials work as
in the terminal. Before something is thrown away, `undo.rs` takes a snapshot. Its list is in `.git/oxel/undo.json`, and the
commits are under `refs/oxel/snapshots/`. If a file was staged and then changed again, the
snapshot's second parent has the staged files, and `restore_staged` stages them again.
Undoing a commit or an amend only moves the branch, so its changes are staged again. It is offered on the branch that it was
made on. Undoing anything else moves the files too, after a snapshot.
Ignored files are in no snapshot, and git replaces them without a word. So whatever changes the working copy asks `guard.rs` first.
While a rebase, merge or pick waits, new ones can come, so `under_way.rs` asks again before Abort, Continue and Skip. A bisect's answer lets git choose the next commit without checking it out (`BISECT_HEAD`), looks at the files, and only then checks it out. If it can't, the answer is taken back.
`git reset --keep` forgets what was staged, so `keep_staged` stages it again.
Git also ends with an error when only the `post-checkout` hook failed, though everything is checked out. So `check_out.rs` goes by where `HEAD` is.

Wikis have no API. `crates/git/src/wiki.rs` and `crates/sync/src/wiki/` keep a clone of the wiki without files and
work on git's objects.

## Settings

`crates/settings`. The file is `~/.config/oxel/settings.toml`. The settings page, the `hub.set` call and a text editor all change
the file, and everything else follows from it. Nothing keeps a second copy. A mistake in the file becomes a `Problem` with its line,
and the option falls back to its default.

What belongs where: a choice that a person might want to write by hand goes in `settings.toml`. What Oxel just remembers,
such as a draft or a folded panel, goes in the store's `setting` table.

## Drawing

- Colors come from `cx.palette()`, never from a hex value in a page. Accent color and theme are the user's choice.
- Sizes and spacing are GitHub's. The shared pieces are in `crates/views/src/bits.rs`.
- GitHub's rendered HTML goes through `render::html` and is drawn by `crates/views/src/content.rs`. There is no webview.
- Long content is a `list` with one row per block.
- Everything clickable needs a role and a label, for VoiceOver and for the test driver.

Read [gpui-notes.md](gpui-notes.md) before writing UI. It lists the traps with focus, lists, text and memory.

## Startup

`crates/app/src/main.rs`, in this order:

1. The store is opened. The vault is the Keychain, or a fake one with `OXEL_GITHUB`.
2. The settings are read and the theme is applied.
3. `Engine::start`, then `Hub::install`.
4. Settings are applied: shortcuts, the global shortcut, `gh`. They are applied again after every change.
5. `workspace::open` makes the window and restores the tabs.
6. `run_alerts::watch` and `alerts::watch` listen for what deserves a Mac alert.

## Files on disk

| Where | What |
|---|---|
| `~/Library/Application Support/Oxel/` | `oxel.db`, pictures, wikis, attachments, lock files. `OXEL_HOME` moves it |
| `~/.config/oxel/settings.toml` | The settings. With `OXEL_HOME` they are in that folder instead |
| Keychain, service `Oxel` (migrated from `dev.oxel.Oxel`) | One item per account |
| `.git/oxel/undo.json` in a clone | What can be undone there |
| `.git/oxel/bisect.json` in a clone | The stash that a bisect brings back |

## Kept offline

`pinned` holds what the user wants to keep of a repository (`sync::pins::Keep`), and when that was complete last. `Inner::keep_pins` runs on a thread
of its own and looks every five minutes for something older than an hour. It asks for the same answers that the pages ask for, so a kept page opens
like any other. It stops at half of the hourly budget, below 30% battery, on a hotspot and in Low Data Mode (`sync/src/power.rs`), and goes on where it
was: a thread whose saved timeline is newer than the thread's last change isn't fetched again. `forget_old_pages` leaves pages of kept repositories alone.

The cache isn't encrypted by Oxel. FileVault, BitLocker or LUKS do that for the whole disk, and a key next to the file would add nothing. Settings →
Storage can leave the folder out of Time Machine. The file shrinks (`Store::shrink`) at launch when more than half of it is empty and the
computer is on its charger, and after clearing.

## When Oxel crashes

`crates/report` depends on nothing of Oxel, so that every other crate can use it. `crash::install` sets a panic hook that writes a report to
`OXEL_HOME/crashes`, at most ten. **Nothing is sent, and nothing private may get in.** The message of a panic can hold a title, a path or a token, so
the report never cleans a text. It only takes what was fixed when Oxel was built: messages without values, names of functions, places in Oxel's own files
and the name of the `Route` variant in front. Oxel deletes the reports of its own run when it quits as usual, since that panic only took a part of it down.
The workspace header offers to show the newest report once. Diagnostics reads the reports and file sizes off the main thread.
Opening an issue adds a fenced report to a local draft. The user reviews and sends it.

`report::log::line` accepts only static words and integer fields. Keep names, paths, addresses, error messages and identifiers out.
At 512 KB the next line moves `logs/oxel.log` to `logs/oxel.old.log`, replacing the previous copy. Diagnostics copies up to
64 KB of whole lines across both files. It asks for GitHub's limits only when opened.

Code that catches panics on purpose runs in `crash::caught`. Outside of Rust, a fatal signal
(`crash/signals.rs`) or an unhandled exception on Windows (`crash/windows.rs`) leaves a smaller report with the build, the system and its number.

### Sign-ins during a Mac update

Restart preparation runs off the window thread. The old process stops renewing under the account locks once the helper
succeeds. A failed handoff restores missing items and leaves the app running. The new version reads the current Keychain
service first. Only after the first window opens does it migrate remaining legacy items and remove the old copies.
Rollback to rc.5 can use the old item unless GitHub has already invalidated it through renewal. In that case sign in again.
