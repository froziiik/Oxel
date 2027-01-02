# Where is what

A map of the code. Why it's built this way is in [architecture.md](architecture.md).

Nearly every file starts with a `//!` line that says what it is for. To print them all for one crate:

```bash
for f in $(find crates/views/src -name '*.rs' | sort); do echo "$f: $(grep -m1 '^//!' "$f")"; done
```

**Contents:** [Top level](#top-level) · [I want to change…](#i-want-to-change) · [From route to page](#from-route-to-page) ·
[Areas across crates](#areas-across-crates) · [Every crate](#every-crate) · [Saved keys](#saved-keys) · [Shortcuts](#shortcuts)

## Top level

| Path | What |
|---|---|
| `crates/` | All code. See [Every crate](#every-crate) |
| `docs/` | These documents |
| `tools/` | Scripts to run, measure, photograph and bundle the app. See [testing.md](testing.md#tools) |
| `assets/` | `Info.plist`, the icon, entitlements |
| `.github/workflows/ci.yml` | CI: lint, clippy and tests on pushes to `main`, PRs and manual runs |
| `.github/workflows/release.yml` | Release packaging, macOS performance checks, smoke tests and draft releases on `v*` tags and manual runs |
| `FEATURES.md` | What is available, planned and not planned. Update it when a feature is done |
| `rustfmt.toml` | Lines up to 120 characters |
| `target/`, `dist/` | Build output, ignored by git |

## I want to change…

| What | Where |
|---|---|
| Link destination preview | `leads_to` in `crates/views/src/bits.rs` emits a window-specific `LinkPreview`. The workspace shows it at the lower left, unless `view.link_addresses` is off |
| Recording history | `history.record` in local settings, `crates/views/src/history.rs` for capture and the palette action, `crates/app/src/workspace.rs` for the recording generation of a tab |
| The tabs in the title bar | `crates/app/src/workspace/tabs.rs`, their behavior in `crates/app/src/workspace.rs` |
| The header with search | `crates/app/src/workspace/header.rs` |
| The account menu | `crates/app/src/workspace/account_menu.rs` |
| The menu that slides in from the left | `crates/app/src/workspace/menu.rs` |
| The row "Code, Issues, Pull requests…" | `crates/views/src/nav.rs` |
| What opens for an address or a link | `Route::from_url` in `crates/views/src/route.rs` |
| Going to the comment that a link points to | `Mark` in `crates/views/src/route.rs`, `crates/views/src/aim.rs`, `thread/aim.rs`, `Page::point` |
| What "Mark all as read" sends, and the inbox's refusals | `crates/views/src/inbox/read.rs`, `Action::MarkAllRead` |
| Muting, and "Why am I getting this?" | `crates/views/src/inbox/why.rs`, `Store::set_muted`. Nothing is sent to GitHub |
| Focus: the bar, its keys and which thread is next | `crates/views/src/inbox/focus.rs`. The bar is drawn by `Workspace::render` |
| What a rule does to a thread, and its group | `crates/views/src/rules.rs`. Writing rules to the file: `replace_rule` and its neighbors in `crates/settings/src/file.rs` |
| Invitations: the cards, and sending an answer once | `crates/views/src/inbox/invitations.rs`, `crates/sync/src/invitations.rs` |
| Where a notification leads | `target` in `crates/views/src/inbox.rs`, and `seek.rs` where GitHub gives no address |
| Which page a route shows | `Workspace::build` in `crates/app/src/workspace.rs` |
| Cmd-K | `crates/app/src/palette/` |
| On this Mac | `crates/views/src/local_search.rs` shares the cache search between Cmd-K and issue and pull request lists. `crates/store/src/words.rs` indexes answers and returns the latest indexed matches first. |
| Saved page sizes | `crates/views/src/settings_page/storage.rs` and `crates/store/src/storage.rs`. Counts response bytes by account. Clearing a category deletes its index entries too. |
| A shortcut of the whole app, or the menu bar | `crates/app/src/keys.rs` |
| A shortcut of one page | `keys()` in the page module, collected in `crates/views/src/keys.rs` |
| Mac alerts and their buttons | `crates/app/src/alerts.rs` (`answer` does what was clicked), for workflow runs `run_alerts.rs` |
| A color, a theme, the accent | `crates/ui/src/theme/` |
| Button sizes | `crates/ui/src/button.rs` |
| Spacing, page width, list boxes, chips, avatars | `crates/views/src/bits.rs`, `picture` in `crates/views/src/hub.rs` |
| An icon | `crates/ui/src/icons.rs` is generated: change `tools/primer/generate.py` |
| The card when the pointer rests on a name or link | `cards::pointed` and `crates/views/src/cards/mod.rs` (when, where), `cards/draw.rs` (look), `crates/sync/src/cards.rs` (the question to GitHub) |
| How a comment or README is drawn | `crates/render/src/html.rs` reads it, `crates/views/src/content.rs` draws it |
| Where a link in a README leads | `crates/render/src/links.rs` |
| The text field for comments | `crates/views/src/editor.rs` and `crates/views/src/editor/` |
| A diff in a pull request | `crates/views/src/thread/files.rs` and `thread/files/` |
| A diff of a commit or comparison | `crates/views/src/patch.rs` |
| How a diff is parsed | `crates/render/src/diff.rs` |
| Syntax colors | `crates/ui/src/highlight.rs` |
| The message "GitHub refused this" | `crates/views/src/refused.rs` |
| Which error means what | `ApiError` in `crates/github/src/http.rs` |
| What is asked for on a page | The wants of its area in `crates/sync/src/`, see [below](#areas-across-crates) |
| What a button on a page changes | The `…Change` enum of its area in `crates/sync/src/` |
| Whether a change is sent again | `repeatable` of that enum, and `send_one` in `crates/sync/src/action.rs` |
| How often a page looks for news | `crates/views/src/pace.rs` |
| How often the inbox is polled | `crates/sync/src/inbox.rs` |
| Diagnostics | `crates/views/src/settings_page/diagnostics.rs`, `crates/report/src/log.rs`, the notice in `crates/app/src/workspace/header.rs` |
| What is in the report of a crash | `crates/report/src/crash.rs`. `Route::kind` names the page, `crates/app/build.rs` the commit |
| An option in the settings file | `crates/settings/src/lib.rs`, its row in a section of `crates/views/src/settings_page/` |
| Permissions that a sign-in asks for | `SCOPES` in `crates/github/src/auth.rs`, their words in `scopes.rs` |
| The database | `crates/store/src/schema.rs`. Never edit a step that has shipped |
| Moving something to the Trash | `move_to_trash` in `crates/ui/src/trash.rs` |
| What a git command does | `crates/git/src/`, how it's started in `run.rs` |
| Dates such as "2 hours ago" | `crates/ui/src/time.rs` |
| The demo's content | `crates/testkit/src/demo/`, one file per area |

## From route to page

Built in `Workspace::build`. Files are below `crates/views/src/`.

| Route | Page | File |
|---|---|---|
| `Home` | `HomePage` | `home/mod.rs`, `home/feed.rs` |
| `Inbox` | `InboxView`, one for the whole window | `inbox.rs` |
| `Seek` | `SeekPage`, until the page of a notification is found | `seek.rs` |
| `Comment` | The page of the conversation, then `Page::point` | `aim.rs` |
| `Profile` | `ProfilePage` | `profile.rs` |
| `Team` | `TeamPage` | `org/team.rs`. The People and Teams tabs of an organization: `org/people.rs`, `org/teams.rs`. Wants: `sync/src/orgs.rs` |
| `Settings` | `SettingsPage` | `settings_page.rs` |
| `InboxRules` | `RulesPage` | `rules_page.rs` |
| `InboxRule` | `RuleForm` | `rules_page/form.rs` |
| `Watching` | `WatchingPage` | `watching.rs`, what it sends in `watching/change.rs` |
| `Drafts` | `DraftsPage` | `drafts_page.rs` |
| `Help` | `HelpPage` | `help.rs`: the welcome after the first sign-in, help, and the libraries in Oxel |
| `Waiting` | `WaitingPage` | `waiting.rs`: every change in the outbox, to edit, take back or send. `sync/src/held.rs` decides what waits for the user (`offline.ask`) |
| `History` | `HistoryPage` | `history.rs` |
| `Pulls`, `Issues` | `RepoList` if the search names one repository | `repo_list/mod.rs` |
| | `SearchView` otherwise | `search.rs` |
| `Pull`, `Issue` | `ThreadPage` | `thread/mod.rs` |
| `MergeQueue` | `MergeQueuePage` | `merge_queue.rs`, with `merge_queue.rs` in `github` and `sync` |
| `IssueDocument` | `IssueDocumentPage` | `issue_document.rs` |
| `Milestones`, `Milestone` | `MilestonesPage` | `milestones.rs`, `milestones/`, `repo_list/` |
| `Labels` | `LabelsPage` | `labels.rs`, `labels/` |
| `NewIssue`, `NewPull` | `NewIssuePage`, `NewPullPage` | `create.rs` |
| `Repo`, `Code`, `Lines` | `CodePage` | `code/mod.rs` |
| `Blame` | `BlamePage` | `code/blame.rs` |
| `Commits`, `CommitsBy` | `CommitsPage` | `code/commits.rs` |
| `Commit` | `CommitPage` | `code/commit.rs` |
| `Branches`, `Tags` | `BranchesPage`, `TagsPage` | `code/refs.rs` |
| `Compare` | `ComparePage` | `code/compare.rs` |
| `CodeSearch` | `CodeSearchPage` | `code/code_search.rs` |
| `Search` | `FindPage` | `find_all/mod.rs`, `find_all/rows.rs`, `find_all/paging.rs`, `find_all/kinds.rs`, `find_all/filters.rs`, `find_all/words.rs`, `find_all/suggest.rs` |
| `Explore` | `ExplorePage` | `explore/mod.rs` |
| `Topic` | `TopicPage` | `explore/topic.rs` |
| `Trending` | `TrendingPage` | `explore/trending.rs` |
| `Activity` | `ActivityPage` | `code/activity.rs` |
| `Deployments` | `DeploymentsPage` | `code/deployments.rs` |
| `Stargazers`, `Watchers` | `PeoplePage` | `code/people.rs` |
| `EditFile`, `NewFile` | `EditPage` | `files/edit.rs` |
| `UploadFiles` | `UploadPage` | `files/upload.rs` |
| `DeleteFile` | `DeletePage` | `files/delete.rs` |
| `Releases`, `Release` | `ReleasesPage` | `releases/list.rs` |
| `EditRelease` | `EditReleasePage` | `releases/edit.rs` |
| `Actions` | `ActionsPage` | `actions/runs.rs` |
| `Run` | `RunPage` | `actions/run.rs` |
| `CompareRuns` | `CompareRunsPage` | `actions/compare_runs.rs` |
| `Artifact` | `ArtifactPage` | `actions/artifact.rs` |
| `Caches` | `CachesPage` | `actions/caches.rs` |
| `NewWorkflow` | `StartersPage` | `actions/starters.rs` |
| `Projects` | `ProjectList` | `project/list.rs` |
| `Project` | `ProjectPage` | `project/mod.rs` |
| `ProjectSettings` | `ProjectSettingsPage` | `project/settings.rs` |
| `ProjectFields` | `ProjectFieldsPage` | `project/fields.rs` |
| `ProjectArchive` | `ProjectArchivePage` | `project/archive.rs` |
| `Discussions` | `DiscussionsPage` | `discussions/list.rs` |
| `Discussion` | `DiscussionPage` | `discussions/page.rs` |
| `NewDiscussion` | `NewDiscussionPage` | `discussions/new.rs` |
| `Wiki` | `WikiPage` | `wiki/page.rs` |
| `WikiHistory` | `WikiHistoryPage` | `wiki/history.rs` |
| `WikiEdit` | `WikiEditPage` | `wiki/edit.rs` |
| `Insights` | `InsightsPage` | `insights/mod.rs`, a file per tab |
| `Security` | `SecurityPage` | `security/mod.rs`, a file per tab |
| `Alert` | `AlertPage` | `security/alert.rs` |
| `Advisory` | `AdvisoryPage` | `security/advisory.rs` |
| `NewAdvisory` | `AdvisoryFormPage` | `security/advisory_form.rs` |
| `Advisories` | `AdvisoryDatabasePage` | `security/database.rs` |
| `KnownAdvisory` | `KnownAdvisoryPage` | `security/known.rs` |
| `MyAlerts` | `MyAlertsPage` | `security/mine.rs` |
| `RepoSettings`, `Ruleset`, `Environment`, `Webhook` | `RepoSettingsPage` | `repo_settings/mod.rs`, a file per tab |
| `Agents` | `AgentsPage` | `agents/list.rs` |
| `AgentTask` | `TaskPage` | `agents/task.rs` |
| `Automations`, `NewAutomation` | `AutomationsPage`, `NewAutomationPage` | `agents/automations.rs` |
| `Automation` | `AutomationPage` | `agents/automation.rs` |
| `Spaces`, `NewSpace` | `SpacesPage`, `NewSpacePage` | `agents/spaces.rs` |
| `Space` | `SpacePage` | `agents/space.rs` |
| `Codespaces` | `CodespacesPage` | `codespaces/list.rs`, `codespaces/secrets.rs`, dialogs in `codespaces/create.rs`, `codespaces/work.rs` and `codespaces/ports.rs` |
| `RepoPackages`, profile Packages tab | `PackageList` | `packages/list.rs` |
| `Package` | `PackagePage` | `packages/page.rs`, `packages/install.rs`, dialogs in `packages/fate.rs` and `packages/tidy.rs` |
| `Gists` | `GistsPage` | `gists/list.rs` |
| `Gist` | `GistPage` | `gists/gist.rs` |
| `NewGist`, `EditGist` | `GistForm` | `gists/form.rs` |
| `NewRepo` | `NewRepoPage` | `repos/new.rs` |
| `Import` | `ImportPage` | `repos/import.rs` |
| `Publish` | `PublishPage` | `repos/publish.rs` |
| `Forks` | `ForksPage` | `repos/forks.rs` |
| `Clones` | `ClonesPage` | `local/clones.rs` |
| `Local` | `LocalPage` | `local/mod.rs` |

## Areas across crates

One feature is spread over the same places in each crate: its types, its wants and changes, its page, its demo and its tests.
Paths are short: `github` is `crates/github/src/`, `sync` is `crates/sync/src/`, `views` is `crates/views/src/`, `demo` is
`crates/testkit/src/demo/`, and tests are in `crates/sync/tests/`.

| Area | Types in `github` | Wants and changes in `sync` | Page in `views` | `demo` | Tests |
|---|---|---|---|---|---|
| Inbox | `models.rs`, `graph.rs` | `inbox.rs`, `notices.rs`, `action.rs` | `inbox.rs`, `inbox/`, `seek.rs`, `rules.rs`, `query.rs` | `inbox.rs`, `mod.rs`, `data.rs` | `engine.rs` |
| Issues and pull requests | `models.rs`, `graph.rs` | `wants.rs`, `action.rs` | `thread/` | `mod.rs`, `data.rs` | `writes.rs`, `remarks.rs`, `waiting.rs` |
| Files changed, reviews | `changes.rs`, `graph.rs` | `wants.rs`, `reviews.rs`, `suggest.rs` | `thread/files.rs`, `thread/files/`, `thread/pending.rs` | `changes.rs`, `rich_changes.rs`, `reviews.rs` | `reviews.rs`, `finished_reviews.rs` |
| The menu of a comment: hiding, pinning, versions, who reacted, blocking | `models.rs` | `comment_tools.rs`, `action.rs` | `thread/tools.rs` | `comment_tools.rs` | `remarks.rs` |
| Relations of issues | `issue_fields.rs`, `issue_suggestions.rs` | `issue_links.rs`, `issue_fate.rs`, `task_issue.rs` | `thread/links.rs`, `thread/fate.rs`, `thread/branch.rs` | `issue_links.rs`, `issue_suggestions.rs`, `task_issue.rs` | `issue_links.rs`, `issue_fate.rs`, `task_issue.rs` |
| Repository labels and milestones | `labels.rs`, `models.rs` | `labels.rs`, `editing.rs` | `labels.rs`, `labels/`, `milestones.rs`, `milestones/`, `picker.rs` | `labels.rs` | `labels.rs` |
| Change several issues or pull requests | | `bulk.rs`, `action.rs` | `many/` | `many.rs`, `lists.rs` | `views/many/checks.rs` |
| Lists and search | `lists.rs`, `find.rs` | `lists.rs`, `wants.rs`, `find.rs` | `repo_list/`, `search.rs`, `find_all/`, `explore/`, `terms.rs` | `lists.rs`, `find.rs` | `lists.rs`, `find.rs`, `explore.rs` |
| New issue (including YAML forms), new pull request | `editing.rs` | `editing.rs`, `action.rs` | `create.rs` | `mod.rs` | `editing.rs` |
| Code, commits, branches | `code.rs` | `code.rs`, `branches.rs`, `about.rs`, `commit_talk.rs` | `code/` | `code.rs`, `code_pages.rs` | `code_pages.rs`, `commit_talk.rs` |
| Changing files | `code.rs` | `files.rs`, `commit.rs` | `files/` | `files.rs` | `files.rs`, `commit.rs` |
| Branch activity, deployments | `activity.rs` | `activity.rs` | `code/activity.rs`, `code/deployments.rs` | `activity.rs` | `commit_talk.rs` |
| Actions | `actions.rs`, `run_graph.rs`, `workflow_check.rs`, `workflow_words.rs` | `actions.rs` | `actions/` | `actions.rs`, `artifacts.rs`, `caches.rs`, `starters.rs` | `actions.rs`, `actions_extras.rs`, `rerequest_check.rs` |
| Releases | `code.rs` | `releases.rs`, `transfers.rs` | `releases/` | `releases.rs` | `releases.rs` |
| Projects | `projects.rs` | `projects.rs`, `projects/` | `project/`, `thread/projects.rs` | `projects.rs`, `projects/` | `projects.rs`, `project_setup.rs`, `thread_projects.rs` |
| Discussions | `discussions.rs` | `discussions.rs`, `discussions/change.rs` | `discussions/` | `discussions.rs` | `discussions.rs` |
| Wikis | | `wiki/` | `wiki/` | `wiki.rs` | `wiki.rs`, `wiki_write.rs` |
| Codespaces | `codespaces.rs` | `codespaces.rs`, `codespace_work.rs`, `codespace_ports.rs` (through `gh`), `codespace_secrets.rs` | `codespaces/` | `codespaces.rs` | `codespaces.rs`, `codespace_work.rs` |
| Packages | `packages.rs` | `packages.rs`, `package_fate.rs`, `package_tidy.rs` | `packages/` | `packages.rs` | `packages.rs`, `package_fate.rs` |
| Gists | `gists.rs` | `gists.rs` | `gists/` | `gists.rs` | `gists.rs` |
| Insights | `insights.rs` | `insights.rs` | `insights/` | `insights.rs` | `insights.rs` |
| Security | `security.rs` | `security.rs`, `advisories.rs` | `security/` | `security.rs` | `security.rs` |
| Repository settings | `access.rs` | `repo_settings.rs`, `repo_fate.rs` | `repo_settings/` | `settings.rs` | `repo_settings.rs` |
| Rulesets | | `rulesets.rs` | `repo_settings/ruleset.rs`, `repo_settings/older.rs`, `branch_rules.rs` | `rules.rs` | `repo_settings.rs` |
| Secrets, environments | `automation.rs` | `automation.rs` | `repo_settings/secrets.rs`, `repo_settings/values.rs`, `repo_settings/environments.rs` | `automation.rs` | `automation_secrets.rs`, `automation_rules.rs` |
| Webhooks, keys, runners | `hooks.rs` | `hooks.rs`, `permits.rs` | `repo_settings/webhooks.rs`, `repo_settings/keys.rs`, `repo_settings/runners.rs` | `hooks.rs` | `hooks.rs` |
| Custom properties | `properties.rs` | `properties.rs` | `repo_settings/properties.rs` | `properties.rs` | |
| Pages, autolinks | `site.rs` | `site.rs` | `repo_settings/pages.rs`, `repo_settings/autolinks.rs` | `site.rs` | |
| Copilot | `agents.rs`, `automations.rs`, `spaces.rs` | `agents.rs`, `automations.rs`, `spaces.rs` | `agents/` | `agents.rs`, `automations.rs`, `spaces.rs` | `agents.rs`, `automations.rs`, `spaces.rs` |
| Profiles, home | `profile.rs`, `star_lists.rs`, `feed.rs`, `account.rs`, `usage.rs` | `profile.rs`, `me.rs`, `account.rs`, `ssh_keys.rs`, `usage.rs`, `star_lists.rs`, `feed/` | `profile.rs`, `profile/{readme,activity,calendar,overview,graph,lists,status,edit,star_lists}.rs`, `home/`, `settings_page/account/`, `settings_page/usage.rs` | `profile.rs`, `star_lists.rs`, `feed.rs`, `account.rs`, `usage.rs` | `profile.rs`, `me.rs`, `account.rs`, `usage.rs`, `star_lists.rs`, `feed.rs` |
| New repositories, forks | `code.rs`, `models.rs` | `repos.rs` | `repos/` | `repos.rs` | `repos.rs` |
| Writing text | | `completions.rs`, `replies.rs`, `tasks.rs`, `attachments.rs` | `editor.rs`, `editor/` | `completions.rs`, `rich.rs` | `completions.rs`, `replies.rs`, `tasks.rs`, `attachments.rs` |
| The way through `gh` | | `gh.rs`, `live.rs` | `refused.rs`, `settings_page/access.rs` | `walled.rs` | `gh.rs`, `live.rs` |

GraphQL queries are `.graphql` files beside the module that asks, such as `crates/sync/src/pull.graphql`. Short ones are text in the Rust file.

## Every crate

### `app`

The program. The package and the binary are called `oxel`.

| File | What |
|---|---|
| `main.rs` | Startup, environment variables, where files go |
| `workspace.rs` | The window: tabs, back and forward, which route opens which page |
| `workspace/first.rs` | The first tab, which doesn't close |
| `workspace/header.rs`, `account_menu.rs`, `menu.rs`, `tabs.rs`, `terminal.rs` | The bar, the menu behind the user's picture, the side menu, the tabs, Copilot's program in the terminal |
| `keys.rs` | App shortcuts, VoiceOver, the keyboard shortcuts dialog and the menu bar |
| `palette/` | Cmd-K. `mod.rs` keys, picking and drawing, `search.rs` the first letters (`>`, `@`, `#`, `/`, `:`, `!`, `$`, `?`) and the groups, `entries.rs` what is read once on opening, `find.rs` matching and marks, `uses.rs` results by use (setting `palette.<account>`), `repository.rs` files, branches and lines |
| `alerts.rs`, `run_alerts.rs` | Mac alerts for the inbox and for workflow runs |
| `summon.rs` | The shortcut that works in every app |
| `frame.rs` | Remembers where the window was |

### `views`

Shared by all pages:

| File | What |
|---|---|
| `review_queue.rs` | Next review, shared Home search and review rounds per account. Strip in `thread/top.rs` |
| `hub.rs` | Store, engine, settings and clones for every page. Opening pages, avatars |
| `settings_page/kept.rs` | The repositories kept offline, in Settings → Storage. `sync/src/pins.rs` keeps them up to date |
| `similar.rs` | The switch "Similar words" above lists of issues, for both kinds of list. Off when GitHub refuses, not when offline |
| `shape.rs` | Groups and columns of a list: the menu, `arrange` (rows into groups), the lines above groups, the foot with "Load more". Kept per list as `lists.shape:<account>:<repo or *>:<kind>`. Tests in a window: `shape_checks.rs` |
| `shortcut_rules.rs` | Pure shortcut formatting, parsing, search matching, reserved-key refusal, key-context overlap and conflict detection |
| `ahead.rs` | Fetches the first ten threads of a list that was still for a second |
| `thread/peek.rs` | The space bar's look at a thread beside a list, `Peeking` in the three lists. Tests of both: `peek_checks.rs` |
| `page.rs`, `route.rs`, `nav.rs` | What a page offers (`Page::actions` is what the palette lists for it), places and addresses, the row of tabs |
| Release, gist, inbox and project commands | `releases/list.rs`, `gists/list.rs` and `offers.rs` in `gists/`, `inbox/` and `project/` |
| `cards/` | Hover cards. `mod.rs` decides when something is asked, when and where a card shows, `draw.rs` draws it, `checks.rs` tests the timing |
| `bits.rs` | `hstack`, `page_column`, `list_box`, `heading`, `label_chip`, `leads_to`, `icon_button` and more |
| `pace.rs` | When a page looks for news |
| `refused.rs` | Errors in words that help, and the way out through `gh` |
| `leave.rs` | Links that open the browser |
| `autolink.rs` | A repository's own autolinks (TICKET-12) in comments, commit messages and descriptions. Not in files or code |
| `sign_in.rs` | The sign-in, and `SignInAgain` for a missing permission |
| `content.rs`, `document.rs`, `embed.rs` | GitHub's HTML, a Markdown file as a page, formulas and diagrams |
| `find.rs` | Find in page (`Cmd-F`): the shared bar, `Find` state, `Findable` trait, and Unicode-safe matching |
| `patch.rs` | The read-only list of diffs for commits and comparisons |
| `diff_look.rs` | The one place that reads `[diff]` settings, plus tab expansion, copy mapping and hidden-whitespace counts |
| `many/` | `mod.rs` connects both lists, `choice.rs` keeps the selection, `header.rs` draws actions and pickers, `plan.rs` decides what to send, `question.rs` asks for confirmation, `progress.rs` shows results, `checks.rs` tests the window |
| `picker.rs` | The popover with a filter, for labels, people, branches |
| `editor.rs`, `editor/` | The Markdown field with its toolbar, completions, files, preview and slash commands |
| `saved.rs` | Saved searches: look, menu, naming, deleting |
| `saved_news.rs` | How many results each saved search has, asked in the background, and the Mac alert for new ones |
| `terms.rs`, `query.rs` | GitHub's search text with brackets, `AND` and `OR`, and the inbox's. Whoever adds terms to a search uses `terms::guarded` or `terms::set` |
| `export.rs` | The button beside a list that saves its results, up to GitHub's 1,000, as CSV or Markdown |
| `branch_rules.rs` | "Why can't I push?" |
| `terminal.rs`, `updates.rs` | Opens the user's terminal, looks for a newer Oxel and has the button to update |

`state_box` for loading, empty and failed is in `code/mod.rs`, with `format_bytes`, `format_count` and `short_sha`.

Folders with a page or more: `actions`, `agents`, `code`, `discussions`, `explore`, `files`, `find_all`, `gists`, `insights`, `local`, `packages`, `profile`, `project`,
`releases`, `repo_list`, `repo_settings`, `repos`, `security`, `settings_page`, `thread`, `wiki`. In the larger ones:

- **`thread/`**: `mod.rs` holds the page, `model.rs` what it shows, `draw.rs` how. `top.rs` is the head, `side.rs` the sidebar,
  `merge.rs` the merge box and the last confirmed method per account and repository, `blockers.rs` the list of known reasons why a pull request cannot merge, `revert.rs` reverting a merged pull request, `stack.rs` the stack box, stack actions and stack merge plan, `checks.rs` and `commits.rs` their tabs, `drafts.rs` unsent text, `pending.rs` the review being
  written, `offers.rs` what can be done right now, for the buttons and the palette, `verdict.rs` finished reviews, `live.rs` news while the page is open, `gap.rs` the hidden middle of a long conversation.
  A `Text` in `model.rs` is only parsed when something looks at it.
- **`thread/files/`**: `load.rs` reads the changes off the main thread, `draw.rs` draws them, `tree.rs` and `filter.rs` choose files,
  `pick.rs` and `review.rs` write comments, `rich.rs` shows pictures and tables, `span.rs` picks commits, `news.rs` handles a push while
  someone reads. The files ending in `checks.rs` are tests in a window, except `thread/checks.rs`.
- **`code/`**: `folder.rs`, `file.rs` and `documents.rs` draw `CodePage`, `lines.rs` the lines, `kinds/` tables, notebooks, PDF, databases, sound, archives and pictures.
  Kinds that need all their bytes, and files over 1 MB, are loaded to disk first (`sync/src/whole.rs`), and PDF and HEIC are read by the
  system on the Mac. `sync/src/native.rs` draws PDFs with `hayro` elsewhere, and asks Windows for HEIC. `ui/src/quick_look.rs` opens Quick Look. `render/src/files/fields.rs` finds what folds.
  `file.rs` also passes Mermaid, GeoJSON, TopoJSON, ASCII STL and Wavefront OBJ files to `document.rs` for local previews.
  `outline.rs` and `uses.rs` symbols, `about.rs` and `title.rs` what is around the files, `clone_search.rs` and `mac_results.rs` the search on this Mac.
- **`project/`**: `model.rs`, `ops.rs` and `dates.rs` are pure functions, `table.rs`, `board.rs` and `roadmap.rs` the three layouts,
  `actions.rs` and `edit.rs` changes, `views.rs` the tabs, `draft.rs` the panel for drafts, `status.rs` status updates, `archive.rs` the archive page.
  `list/create.rs` creates and copies projects, `settings.rs` edits them and `charts.rs` shows local charts and read-only workflows. The outbox and demo handlers are in `projects/manage.rs` in their respective crates.
  A field that belongs to the issues, not to the project, changes through `LinkChange::Field` on the issue, and `sync/src/projects/issue_field.rs` shows it in every saved project.
- **`local/`**: `changes.rs`, `history.rs` and `refs.rs` are the tabs. `graph_look.rs` holds what the graph shows (kept in the cache by clone), avatars and marks, `drag_branch.rs` dropping a branch on another. `memory.rs` offers to remember solved conflicts, lists and forgets them. `find.rs` searches the history. `file.rs` shows the history and blame of a file or selected lines. `compare.rs` compares any two states of a clone. `make_patch.rs` copies and saves patches, `apply_patch.rs` shows what is in one and applies it. `tags.rs` is the Tags part of `refs.rs`, `notes.rs` shows git notes at a commit, `fixup.rs` adds staged changes to an earlier commit, `rewrite.rs` has the forms for changing one (message, author, squash, split, moving files, drop). `bisect.rs` finds a bad commit: start form, banner and running a command. `commit_form.rs` handles messages, authors, branch drafts, staged checks (`[git.checks]`), the output of hooks and stopping them, and "Write a message", which gives the staged diff to the user's own command (`git.message_command`, empty from the start; `Repo::message_from` in `git/src/ask.rs`). `maintain.rs` is "Space on this Mac" in the tab This Mac: tidying up and lost commits. `changelists.rs` groups changed files into lists that are committed one by one (kept in the cache by clone, `Repo::commit_group` in `git/src/changelist.rs`). `signing.rs` shows how commits are signed, sets up an SSH key and marks signed commits in the history (`git/src/signing.rs`; it reads only public keys). The banner after a commit is in `mod.rs` (Undo, Push, a pull request; `git.push_after_commit`), `conflicts.rs` and `rebase.rs` their tools, `protection.rs` a stopped push,
  `away.rs` making, hiding and moving clones to the Trash, `clean.rs` untracked files and ignore rules.
  `here.rs` the This Mac tab with identity, pull, hooks and ignored files, `extent.rs` history and folders.
  `background.rs` fetching open clones by itself (`git.fetch_every`). The first branch for a new local repository
  comes from `git.initial_branch` in Settings → Git, then Git’s `init.defaultBranch`, then `main`.
  Both the folder picker in `local/away.rs` and first-time publishing in `repos/publish.rs` use it.
  `parts.rs` words of a line, splitting a hunk, selecting only spaces and the menu of a changed file, `stashes.rs` the dialogs for stashes, `remotes.rs`, `worktrees.rs`, `submodules.rs`, `lfs.rs` and `positions.rs` lists beside the branches, `back.rs` the question before a branch goes back, `gone.rs` the banner that brings one back, `edit.rs` editing the lines of a hunk in the file (`Repo::edit_hunk`).
- **`settings_page/`**: a file per section: `general.rs`, `account/` (`mod.rs`, `emails.rs`, `keys.rs`, `blocks.rs`, `checks.rs`), `usage.rs` (`usage/checks.rs`), `appearance.rs`, `shortcuts.rs` (`shortcuts_checks.rs`), `inbox.rs`, `alerts.rs`, `pulls.rs`, `git.rs`, `access.rs`, `dependencies.rs`,
  `advanced.rs`, `storage.rs`, `diagnostics.rs`. `rows.rs` has the rows they are made of (with `Default` + `Reset` on changed rows). `catalog.rs` indexes every setting for search and "Changed only" (`search_checks.rs` tests it). `portable.rs` handles Export and Import dialogs. `preview.rs`, `themes.rs` and `fonts.rs` belong to `appearance.rs`. `settings_page.rs` has the sidebar search, filter, and list beside them.
- **`repo_settings/`**: `form.rs` for settings that go through the outbox, `direct.rs` for those that go straight to GitHub, `danger.rs` for what can't be undone.

### `sync`

| File | What |
|---|---|
| `lib.rs` | `Engine`, `Config`, `Status`, sign-in and sign-out, the threads |
| `pages.rs` | `Want`, `Priority`, `PageState`, fetching |
| `action.rs` | `Action`, `Edit`, the outbox: applying, sending, failing |
| `patch.rs` | `Pages`, for showing a change in saved and arriving answers |
| `wants.rs` | Wants of issues, pull requests and searches |
| `bulk.rs` | One change to many issues: queueing, how far it is, stopping |
| `inbox.rs` | Polling notifications |
| `watching.rs` | The repositories an account watches. Changing one is `Action::Watch` |
| `invitations.rs` | Invitations to repositories and organizations. Answers don't go through the outbox: `invitation:<account>:<which>` in the settings table says what was sent |
| `notices.rs` | Finding what a notification is about by its title |
| `places.rs` | The Downloads folder of each system |
| `images.rs`, `video.rs`, `drawings.rs` | Pictures, first frames of videos (AVFoundation on the Mac, `media` elsewhere), formulas and diagrams |
| `transfers.rs` | Files of releases and artifacts, up and down |
| `self_update.rs` | Loads a newer Oxel, checks its signature and puts it in place on a restart: the app on the Mac, the installer on Windows, the AppImage on Linux. A Debian package is left alone |
| `attachments.rs` | Pictures and videos in what the user writes |
| `gh.rs` | The way through the user's `gh`, and who allowed it |
| `live.rs` | `gh event listen` |
| `stacks.rs` | Stacked pull requests, async merge tracking (`merge-async:<repo>:<number>`) and 5xx merge fallback |

The rest is one file per area: see [Areas across crates](#areas-across-crates).

### `github`

| File | What |
|---|---|
| `http.rs` | `Client`, `Way`, `Direct`, `ApiError`, `Budget`, the `Accept` headers |
| `auth.rs` | The device flow, `CLIENT_ID`, `SCOPES` |
| `session.rs` | The one place that renews a token |
| `vault.rs` | The Keychain, and `MemoryVault` for tests. `vault/windows.rs` is Credential Manager, `vault/linux.rs` the Secret Service, or the memory without one |
| `scopes.rs` | Which permission covers which, and in words |
| `bin/oxel-login.rs` | Signs in from the terminal |

The rest are models, one file per area. `run_graph.rs`, `workflow_check.rs` and `workflow_words.rs` also read workflow files.

### `store`

`lib.rs` has `Store`, accounts, saved pages and settings. `inbox.rs` has threads and items, `outbox.rs` the waiting changes (`held` ones wait for the user), `schema.rs` the tables, `pins.rs` the repositories that are kept offline, `storage.rs` what the cache takes and making the file smaller. `words.rs` indexes cached pages and searches one account with `repo:`, `author:` and `is:` filters. Migration 4 indexes existing answers on first open. The index holds private text in the same SQLite file as the pages and relies on FileVault for disk encryption.

### `git`

Methods of `Repo`, one file per subject. Most have no `//!` line, so:

| File | What |
|---|---|
| `lib.rs`, `run.rs` | `Repo`, `GitError`, starting `git`, checking names, sorting errors |
| `status.rs` | HEAD, changed files, a merge or rebase in progress |
| `patch.rs` | Diffs. Staging and unstaging whole files |
| `pick.rs` | Lines, words and halves of a hunk, into the index or out of a file. The new content is worked out byte by byte, and nothing is written when the file isn't as drawn (`GitError::Changed`). `edit_hunk` puts another text in a hunk's place, and refuses if anything in the file changed: the patch names the object that was compared |
| `discard.rs` | Discarding with a way back (`Discarded`, `undo_discard`), files only marked as to be added or assumed unchanged |
| `history.rs`, `graph.rs` | Log with its filters (hidden branches, first parent, merges closed), what isn't pushed, trees, files at a commit, blame, committing. The lines of the graph |
| `submodules.rs` | Repositories inside a clone: list, update, newest, sync, add, remove. Refuses to touch one with changes, and keeps git's rules for addresses. Its page is `views/src/local/submodules.rs` |
| `lfs.rs` | Local Git LFS via `git-lfs` (with offline `.gitattributes` and pointer fallback): status, install, track/untrack, pull, fetch, checkout, prune preview and prune, remote locks. Its view is `views/src/local/lfs.rs` |
| `positions.rs` | Where a branch or HEAD was, from the reflog, in words |
| `file_history.rs` | History and blame from the working copy, following renames and mapping lines to HEAD |
| `compare.rs` | Comparing any two commits, branches, tags, stashes or the working copy |
| `bisect.rs` | Finding a bad commit: start, answer, a command that answers, end |
| `make_patch.rs` | Patches of commits and of what isn't committed |
| `apply_patch.rs` | Reading a stranger's patch, applying it as commits (`git am`) or as changes, taking it back |
| `tags.rs` | Making, pushing, deleting and restoring tags, tags on a remote, notes at a commit |
| `fixup.rs` | Adding staged changes to an earlier commit, and finding the commit that they belong to |
| `names.rs` | Which branch a name means: `exact` for a full name, `branch_first` for one that somebody wrote. Hand full names (`refs/heads/…`) to git, never short ones |
| `onto.rs` | Merging into or rebasing a branch that isn't checked out: switches first, and back if git refuses |
| `rerere.rs` | Git's memory of solved conflicts: on and off for this clone, list, forget, which files it filled in |
| `rewrite.rs` | Changing the past: message, author, date, squash, drop, split, moving files between commits. Looks first (`look_at_rewriting`), then `rewrite`. `fixup.rs` runs through it too, and its note in the rebase's folder is what Continue and Abort read |
| `find.rs` | Searching the history by words, person, dates, path and in the changes, with results as they come. Its page is `views/src/local/find.rs` |
| `maintain.rs` | The space a clone takes, `git gc` and the tasks of `git maintenance` that throw nothing away, commits that nothing names, closed stashes among them. Git's own waiting times can't be shortened by a setting |
| `ask.rs` | A commit message from the user's own command: it gets the staged diff, runs only on a click, has a time limit, and nothing it started stays |
| `process_group.rs`, `shell.rs` | Process groups on Unix, job objects on Windows, shell selection for bisect and commit messages, and the `ssh-keygen` that came with Git for Windows |
| `hooks.rs` | Committing while the hooks' output is read, stopping it with everything a hook started, and putting back what it changed. A plain commit that fails because git's cleanup hid HEAD for a moment is tried once more |
| `branches.rs` | Branches and tags |
| `check_out.rs` | Checking something out although the `post-checkout` hook fails |
| `stash.rs` | Stashes of everything, some files or some lines, taking some files out, a branch from one, bringing back a dropped one |
| `guard.rs` | Refuses a command that would replace a file git doesn't know, ignored ones too. Everything that changes the working copy asks here first: `can_check_out`, `can_merge`, `can_apply`, `can_rebase` |
| `under_way.rs` | The same for Abort, Continue and Skip: `can_abort`, `can_go_on`. Aborting a rebase also refuses if its branch got commits meanwhile that nothing else leads to |
| `pull.rs` | Pull: fetches, looks what would be replaced, then merges or rebases as `git pull` does |
| `remote.rs` | Fetch, push, checking out a pull request, reading GitHub addresses |
| `remotes.rs` | Adding, changing, removing and pruning remotes, and bringing them back. Fetching in the background, without ever asking |
| `stack.rs` | Branch chains, linked worktree rebases and atomic pushes with leases. `views/src/local/stack.rs` publishes a chain, `views/src/create/stack.rs` offers a parent for a new pull request and `views/src/thread/restack.rs` checks stack ancestry. |
| `resolution.rs` | Pull request conflicts. `views/src/thread/resolution.rs` starts the merge in a linked worktree. `oxel-resolution.json` in its git directory records both tips and the push destination for `views/src/local/resolution.rs`. The pull request offers removal after a successful push. |
| `worktrees.rs` | Worktrees from a branch or a pull request, what would be lost with one, removing and bringing back |
| `positions.rs` | Recent positions of a branch or HEAD, going back and starting a branch there |
| `extent.rs` | Clones without history, contents or some folders, and getting the rest later |
| `here.rs` | What is set for one clone: who commits, pull, hooks, ignoring |
| `tidy.rs` | Untracked files and whole clones to the Trash, what exists only here, a folder into a repository |
| `rebase.rs` | Merge, rebase, cherry-pick, revert, conflicts, reset |
| `undo.rs` | What can be undone, snapshots, putting a branch back on an earlier commit |
| `clones.rs` | Cloning, finding and watching clones |
| `publish.rs` | A folder's first commit and push, copying from another server |
| `protection.rs` | What GitHub says when it stops a push |
| `search.rs` | `git grep` |
| `wiki.rs` | A repository that is read and changed without files |

### `render`

Pure functions without GPUI: `html.rs` (GitHub's HTML to `Block` and `Inline`), `links.rs` (links to files beside a document), `diff.rs` (diffs, changed words), `tabs.rs` (tab column stops and copy mapping), `reshape.rs` (without whitespace, more
lines around), `compare.rs` (two versions of a document or table), `paths.rs` (CODEOWNERS, `.gitattributes`), `preview.rs` (Markdown before GitHub's answer),
`tasks.rs`, `math.rs`, `mermaid.rs`, `map.rs`, `stl.rs`, `svg.rs`, `swatch.rs`, `junit.rs`, `archive.rs`, and `files/` for CSV, notebooks, fonts, fields of data files, archives and bytes.

### `ui`

| File | What |
|---|---|
| `lib.rs` | Everything other crates may use, also what is passed on from gpui-kit |
| `theme/mod.rs` | `Look`, `cx.palette()`, applying a theme |
| `fonts.rs` | Installed font discovery in the background, fixed-width detection and missing-font fallback. Linux and Windows read font metadata in a temporary index so the renderer only holds the faces it uses |
| `theme/accent.rs`, `mix.rs`, `schemes.rs` | The accent color, working out colors, themes that aren't GitHub's |
| `theme/palettes.rs`, `icons.rs` | **Generated** by `tools/primer/generate.py`. Don't edit |
| `button.rs`, `assets.rs` | Buttons in GitHub's sizes. `octicon`, `emblem`, `menu_item` |
| `rich_text.rs`, `keep_selection.rs` | Text that can be selected, also across a list that scrolls |
| `chart.rs`, `highlight.rs`, `symbols.rs`, `time.rs`, `video.rs`, `images.rs`, `completions.rs` | Charts, syntax colors, symbols of a file, dates, videos, the picture cache, completion menus |
| `words.rs`, `trash.rs` | `mac!("Show in Finder")` says what the system calls it, and the Trash of each system |

### `media`

Only Windows and Linux use it, but its tests run on the Mac too. The dialog around it is in `crates/views/src/embed.rs`.

| File | What |
|---|---|
| `player.rs` | The thread that plays, its clock, and what the dialog shows |
| `track.rs` | Where the samples of a video are in an MP4 or MOV file |
| `picture.rs` | Decodes them, turns upright videos, seeks, and makes the first picture for previews |
| `sound.rs` | Sound of any file, also of a video, from a given time on |
| `source.rs` | Loads an address into a temporary file |

### `settings`

`lib.rs` has `Settings`, the template of the file and `Settings::parse`. `file.rs` has `SettingsFile`, which watches and edits it. The watcher coalesces changes and ignores reads, including those made by the reload itself. `portable.rs` has the allowlist and pure export/import logic.

### `gh`

`lib.rs` finds and starts `gh`, `process.rs` runs it with a time limit (`job.rs` ends all it started on Windows), `api.rs` is `gh api`, `event.rs` reads `gh event listen`.

### `testkit`

`lib.rs` is `FakeGitHub`, `wiki.rs` serves wikis over git's protocol, `demo/` is the invented content, `bin/demo.rs` starts it. See [testing.md](testing.md).

## Saved keys

What `Store::setting` keeps, besides saved pages. `<…>` is filled in.

| Key | What | Owner |
|---|---|---|
| `crash_told` | File name of the last crash announced | `workspace.rs` in `app` |
| `search_counts`, `search_look:<account>:<text>` | Results of each saved search, and which ones an alert has seen | `views/src/saved_news.rs` |
| `inbox_alert:<account>` | The tag of the last alert that has no page of its own. The next one takes its place | `crates/app/src/alerts.rs` |
| `tabs`, `window` | Open tabs, the window's place | `workspace.rs`, `frame.rs` in `app` |
| `history` | Recently visited pages (up to 500) | `views/src/history.rs`, recorded in `workspace.rs` |
| `palette.<account>` | What was picked in the palette, for its order | `palette/uses.rs` in `app` |
| `find_recent:<account>` | Last ten searches typed on the search page | `views/src/find_all/suggest.rs` |
| `feed_filter:<account>` | Active filter on the Home activity feed | `views/src/home/feed.rs` |
| `project_chart:<project id>` | Grouping and split fields on this Mac | `views/src/project/charts.rs` |
| `created:<entry>` | What a form's change made: a `Created` | `crates/sync/src/action.rs` |
| `bulk:<account>` | Which entries of the outbox are one change to many issues, and which were stopped | `crates/sync/src/bulk.rs` |
| `extra_scopes:<account>` | Permissions beyond the usual ones | `crates/sync/src/lib.rs` |
| `asked-codespaces:<account>` | Codespaces that were asked for without a clear answer. Each holds back a second one | `crates/sync/src/codespace_work.rs` |
| `deleted-packages:<account>` | Packages that Oxel deleted, for restoring. GitHub has no list of them | `crates/sync/src/package_fate.rs` |
| `gh_owners:<account>` | Owners that are reached through `gh` | `crates/sync/src/gh.rs` |
| `live_events:<account>` | Since when `gh event listen` doesn't work | `crates/sync/src/live.rs` |
| `traffic:<account>` | A repository's traffic beyond GitHub's 14 days | `crates/sync/src/insights.rs` |
| `pending_names:<repo>#<number>`, `pending_restarted:…` | The review being written | `crates/sync/src/reviews.rs` |
| `link_outs` | How often something had to open in the browser | `crates/views/src/leave.rs` |
| `watched-runs` | Workflow runs to give an alert for | `crates/views/src/actions/watched.rs` |

Signing out (`Store::remove_account`) deletes the caches of the account: `palette.`, `find_recent:`, `traffic:`, `extra_scopes:`,
`live_events:`, `gh_owners:`, `bulk:`, `alerted:`, `inbox_alert:`, `search_look:` and `started:`, and its pages in `history`, `tabs` and `watched-runs`. A new cache of an account belongs in
`CACHED_FOR_ACCOUNT` there, and is written with `set_account_setting`, so that a late save can't bring it back. Lists of
pages of all accounts go through `set_places`. Drafts stay, and what keeps something from being sent twice.

Unsent text. A new kind that should show on the Drafts page has to be added to `PREFIXES` in `crates/views/src/drafts_page.rs`:

| Key | What |
|---|---|
| `draft:<account>:<repo>#<number>` | A comment. With `:reply:…`, `:edit:…`, `:lines:…` a reply, an edit, a comment on lines |
| `new-issue:<account>:<repo>`, `new-pull:<account>:<repo>:<head>` | The forms |
| `discussion-comment:<account>:<repo>#<number>`, `new-discussion:<account>:<repo>:<category>` | Discussions |
| `gist-draft:<account>:<id>`, `gist-comment:<account>:<id>` | Gists |
| `commit-draft:<path>\n<branch>`, `commit-sign-off:<path>` | Local commit message and co-authors per branch (outside Drafts), sign-off per clone |
| `commit-comment:<account>:<repo>@<sha>`, `wiki-draft:<account>:<repo>:<page>` | Commits, wikis |
| `file-draft:<account>:<repo>:<branch>:<path>`, `review:<account>:<repo>#<number>`, `agent-draft:<account>` and others | Kept, but not on the Drafts page |

## Shortcuts

In issue and pull request lists, `x` toggles the row reached with `j` or `k`. Shift-X or Shift-click extends the last
choice over a range. Cmd-A toggles all loaded rows. Enter confirms a change. Escape cancels it or clears the selection.

The app table is in `crates/app/src/keys.rs`. Page modules return their shortcuts from `keys()`.
`crates/views/src/keys.rs` collects them in dispatch order. Only `local` still binds its own (listed as fixed rows via `local::fixed_keys`).
Settings groups the defaults by section. In `[keys]`, values are space-separated action names to add, `-action` to remove a default from that action only, or `""` to unbind the key everywhere. Press `?` to see the active shortcuts for the focused page.
