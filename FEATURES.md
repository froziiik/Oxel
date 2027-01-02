# Features

This list describes [Oxel](README.md) on macOS, Windows and Linux. Where a system differs, the list says so. For features missing from Oxel, open the page on GitHub in your browser.

## ✅ Available

| Area | What works |
|---|---|
| **Inbox** | Notifications of all accounts in one list, invitations to accept or decline, rules with a form or by hand, groups by day, repository, reason or your own, Focus (one thread after the other), muting for good, why you get a notification, search, saved filters, snoozing, mark as read (also a group, a repository or everything) or done, unsubscribe, Mac alerts with Done, Snooze and Open on them, the repositories you watch with their level, one or many changed at once. Every kind of notification opens here, conversations at their newest comment |
| **Pull requests** | Lists with GitHub's search (brackets, `AND` and `OR` too) and filter menus, saved searches with icon, color, count and Mac alerts, saving a list as CSV or Markdown, changing several at once, creating, drafts, conversation, commits, checks, reviews that can be started here and finished on github.com or the other way round, dismissing a review, changing a sent one, several suggestions in one commit, reviewers with suggested ones and code owners, changing the base, updating the branch, live updates through the `gh` command (off until you switch them on in the settings), a queue of those waiting for your review |
| **Changed files** | Side by side or unified, of all commits, some, or those since your review. Filters by name, type and owner, code owners, viewed marks, hiding whitespace, more lines around changes, moved lines. Comments on lines and whole files, suggestions, marks of checks on lines. Pictures, Markdown, notebooks and tables compared as they look, package changes of lock files with known vulnerabilities. New pushes wait until you want to see them |
| **Merging** | Resolving pull request conflicts in a separate worktree with a push back to the head branch and optional cleanup, merge, squash, rebase, auto-merge, merge queue with its own page, updating a branch by merge or rebase, maintainer edits switch on fork pull requests, archiving and unarchiving pull requests, deleting and restoring the branch, reverting a merged pull request, every known reason why it can't be merged in one list, showing, extending from the new pull request form, changing and merging stacks |
| **Issues** | Lists, changing several at once, creating from Markdown templates and YAML issue forms, comments, pictures and videos pasted or dropped into them, reactions, labels, assignees, milestones, types, issue fields and status, sub-issues and their order, turning a task list item into a sub-issue, parents, what blocks an issue and what it blocks, related issues and duplicates, linked branches and pull requests, creating a branch and checking it out, closing with a reason, locking, pinning, transferring to another repository, deleting, changes that agents suggest, documents, a page for a repository's labels with copying from another repository, pages for milestones |
| **Comments** | Hiding with a reason, a pinned one on top of an issue, folding, earlier versions with what changed, who reacted, quoting selected words with `r` or **Quote reply**, a new issue from a comment, reporting. If someone else changed a text while you did, you see both and choose. Blocking people is built, but waits for a permission that the sign-in doesn't ask for yet |
| **In comments and READMEs** | Task lists to tick and reorder (in comments), math, the usual Mermaid diagrams with git graphs, mindmaps, journeys and timelines, maps, 3D models, videos, color dots, footnotes and heading links that jump (in release notes, gists and the preview too), pictures opened large |
| **Projects** | Creating and copying with optional drafts, settings (title, description, Markdown README, visibility, closing and reopening, organization templates, linking and unlinking repositories, deleting), read-only workflows, local bar charts with optional stacks and weekly closures, lists (paging by scrolling), table, board and roadmap views, status updates (badge, list, creating, editing and deleting), creating and changing views and fields, local view settings, editing fields (an issue's own fields too, which change on the issue), dragging cards, table rows, columns and roadmap bars, adding items, drafts (and converting drafts to issues), archiving items and whole columns or groups, archive page with search, restore and delete, projects and their fields beside issues and pull requests, choosing them for new ones, filtering lists by project |
| **Writing** | Preview (GitHub Markdown with local fallback), saved replies, slash commands, continuing lists and quotes, pasting links on words and spreadsheet cells as tables, drafts that survive closing the app and a page that lists them, writing in your own editor, completions for people, teams, issues, pull requests and discussions, also of other repositories |
| **Discussions** | A repository's list with categories, pinned ones, search, sorting and filters, answers, polls and replies. Starting and editing them, commenting, marking answers, voting, upvotes, reactions, labels, closing, locking, hiding and deleting |
| **Wikis** | Reading pages with their sidebar, footer and contents, the history, comparing versions, old versions. Also offline. Writing new pages, editing, renaming and deleting them, pasting pictures, reverting changes |
| **Codespaces** | See yours by repository, with their unsaved work. Create one from a branch or a pull request with a machine, region, dev container and the time after which it stops. Start, stop, rename, rebuild, change the machine, export changes to a branch, delete. Open in the browser, VS Code or the terminal. Ports, and your secrets for codespaces |
| **Packages** | Browse by person, organization or repository. Filter by name, type and visibility. View versions, container tags and digests, installation commands and the repository README. Delete and restore packages and versions. Tidy up untagged container versions |
| **Gists** | Lists (mine, starred, public), searching loaded gists, viewing with Code, Revisions and Forks tabs, writing, editing, starring, forking, commenting, deleting, cloning, embed code, creating from selected file lines, job logs or the clipboard |
| **Actions** | Runs, jobs, logs, also step by step while a job runs, starting a workflow by hand, re-running, cancelling, approving deployments, switching workflows on or off, deleting artifacts, graph of a run, looking inside artifacts, downloading them, test results, caches, comparing two runs, starter workflows, checks and completions for workflow files |
| **Repositories** | Creating, from a template too, forking, syncing a fork, importing, publishing a local folder |
| **Search** | Searching repositories, people, commits, topics and discussions with counts by kind, sidebar filters, qualifier and recent-search completions, search syntax help, sorting, starring and following from results, and links to code, issue and pull request searches |
| **Explore** | Explore page with new and popular repositories this week, topics of your stars, and featured topics; topic pages with related topics, sorting and repository lists; new and popular repositories filtered by language and time window |
| **Home** | Top repositories, review queue, pull requests and assigned issues, recent items, and the activity feed (grouped stars, releases, repositories and work with filters and repository cards), with settings to show or hide the sidebar, feed and recent box |
| **Repository shortcuts** | Copy the repository or branch name. Right-click Copy path for just the filename or a commit SHA for its short form. Compare a selected branch with the default branch or return to it directly |
| **Code** | Repository page, files, README, highlighting, CSV and TSV tables, Jupyter notebooks, Mermaid diagrams, GeoJSON and TopoJSON maps, three views of STL and Wavefront OBJ models, PDF with search, SQLite tables, fonts, AVIF pictures, HEIC pictures (Mac, and Windows with Microsoft's extensions), video and sound (H.264 video on Windows and Linux), Quick Look for Office and other files (Mac) and open with default app (Windows and Linux), files up to 100 MB, folding and the field's path in JSON, YAML, TOML and XML, rendered AsciiDoc/reStructuredText/Org, images with zoom and backgrounds, symbols of a file, definitions and uses of a name (by name, in clones on this computer), zip and tar listings, Git LFS files from a clone, hex view of binary files, blame, history, commits, branches, tags (creating and deleting), compare, code search, wrapping and very long lines, jumping to a line, documents and license summary, contributors, submodules and links, ignored revisions in blame, checks and signatures beside commits, making, renaming, deleting and restoring branches, editing About, citing, downloading files and zips, stargazers and watchers, comments on commits and their lines, activity with restoring of lost commits, deployments, instant search in your clones on any branch |
| **Releases** | Reading, writing, editing, publishing, deleting, generating notes, uploading and downloading files with checksum verification, verifying with `gh`, comparing releases, reactions |
| **Changing files** | Writing, uploading, moving and deleting files without a clone, on a branch, with a pull request or in a fork |
| **Copilot's agent** | Giving it a task or an issue, asking it for a review, following its log, letting it fix a pull request, opening it in the terminal, automations that start it by themselves, spaces |
| **People** | Creating and copying projects from personal and organization profiles, profiles with editing your own profile in place (name, bio, company, location, website and social links), profile README (shown, collapsed or hidden, and editing your own), setting and clearing your status (with emoji, Busy, expiry and organization visibility), star lists (viewing, creating, editing, deleting, and ticking lists from a repository's Star menu), account settings (emails with primary visibility, SSH, signing and GPG keys with "Add this Mac's key" from `~/.ssh/*.pub`, and blocked people), usage settings (monthly metered usage by product, Copilot premium requests by model, included share bars and billing link), contribution graph in the style of GitHub or GitLab with click-to-filter day activity, month-by-month contribution activity, repositories, stars, followers, an organization's people, following, starring, watching. Fork authors and maintainers with permission can resolve pull request conflicts locally. People with push access can create stacks from local branches and rebase them in a separate worktree |
| **Git client** | Cloning with optional history, file contents, Git LFS pointers and folders, finding and hiding clones, choosing the initial branch when making a repository of a folder, moving clones and untracked files to the Trash, ignoring files, per-clone identity, pull settings and hooks, Git LFS (tracking and untracking patterns with optional lockable rules, viewing downloaded, cached and pointer files, pulling, fetching, checking out cached objects, pruning the local cache with a preview and remote verification, remote file locks and pointer diff notes), staging by file, hunk, line or word, splitting hunks, editing the lines of a hunk in the diff, selecting only changes of spaces, discarding with Undo, files assumed unchanged, commit, amend, message templates and history, a message written by a command of your own (it gets the staged diff, and none is set from the start), drafts per branch, issue numbers, co-authors, sign-off, email warnings, checks before committing, the output of hooks while they run, stopping them or going without them once, pushing or opening a pull request after a commit, changelists that are committed one by one, signing with GPG or SSH with help to set up an SSH key, signatures of local commits, tidying up a clone and bringing back lost commits, stashing everything, some files or some lines, taking some files out of a stash, branches from stashes, bringing back a dropped stash, also a long closed one, branches, tags, worktrees (also from a pull request), submodules, recent positions of a branch with going back to one, managing remotes, fetching in the background, fetch, pull, push, history graph with hidden branches, only the first parent, merged branches closed, your own commits marked and commits that aren't pushed, dragging a branch onto another to merge or rebase, searching the history, history and blame of a file or of lines in a clone, also with uncommitted changes, finding the commit that broke something (bisect), by hand or by a command, comparing any two commits, branches, tags, stashes or the working copy, copying and saving patches, applying them from files, the clipboard or an address on GitHub as commits or as changes, adding staged changes to an earlier commit and finding the right one, changing earlier commits (message, author and date, squash, drop, split, moving files between two), plain and signed tags with pushing and deleting them on a remote, git notes at a commit, merge, conflicts, solutions that git remembers for the next time (off until you switch it on for a clone), cherry-pick, revert, interactive rebase, undo (after a commit your changes stay staged), checking out a pull request |
| **Organizations** | Members with role, visibility and two-factor (owners), search and filters, outside collaborators and invitations (owners), the tree of teams with search, a page for each team with its members, repositories and teams, opening organizations that block Oxel through your `gh` login |
| **Repository settings** | Name, default branch, features, ways to merge, collaborators and teams, invitations, limits on who may take part, visibility, transferring, archiving, deleting, rulesets with earlier versions and files, the older branch protection, "Why can't I push?" on the branches page, after a refused push and in the merge box, secrets and variables for Actions, Dependabot, Codespaces and agents: one by one or from a `.env` file, with the workflows that use them, environments with their rules, secrets and variables, deploy keys, webhooks with what they sent, what Actions may do, cache retention and storage limits, self-hosted runners and their labels, the website (Pages) with its source, domain, https and builds, autolinks (Oxel makes links of them too), custom properties |
| **Offline** | Everything you opened stays readable and searchable, repositories you keep (open and closed issues and pull requests, discussions, releases, wiki, front page) with their size and age, a sign with since when GitHub can't be reached, changes made offline: comments and reviews wait for your OK (or everything, or nothing), on a page where you see what others wrote since, edit, take back and send |
| **Help** | A welcome after the first sign-in, a page with keys, search words, rules, where files are and what opens in the browser, the libraries in Oxel with their licenses, news of a newer version (previews too, if you have one), installed after a click (Mac, Windows and AppImage) |
| **Diagnostics** | Local crash reports, issue drafts, a log without private details, storage use and GitHub request limits |
| **Tabs and links** | Close tabs to either side of a tab, copy a tab as Markdown, see issue and pull request state in tab tooltips, preview destinations of internal links. Double-click unused space beside the new tab button to open a tab |
| **Page history** | Pause or resume recording in General settings, on the History page or from the command palette. Existing history stays readable and can be cleared while paused |
| **The app** | Everything a pull request, issue, run, release, gist, project or notification lets you do, in the command palette, finding text in a page with Cmd-F (files, logs, conversations, READMEs, wikis, discussions), `g` and a letter to move around a repository, `?` for the shortcuts of a page, lists in groups (repository, milestone, assignee, label, review state) with the columns you choose, looking at a thread from a list with the space bar without opening it, searching issues for similar words, long conversations that open fast, several accounts, tabs that survive a restart, command palette with first letters for people, files, branches and lines, cards when pointing at people, organizations, repositories, issues, commits, labels and more (configurable per kind or turned off), a history of the pages you opened (only on this computer), Ctrl-Tab by last use, global shortcut (on Wayland through the desktop's portal), editable keyboard shortcuts with search, chords, conflict checks and reset, all 14 GitHub themes and 20 others, accent color, interface and code fonts with search, sizes and code ligatures, a preview of the look in the settings, checking Git, Git LFS and GitHub CLI in Settings → Dependencies, searching settings with "Changed only", per-row reset, and private-safe export and import, settings file that reloads by itself, local count of what opens in the browser, choosing how changes start out (unified, split or by width, tab width, without whitespace changes, lines around a local change), relative or full dates, hiding the address of the link you point at |
| **Insights** | Pulse, contributors, commits, code frequency, traffic with a longer history kept on this computer, stars over time, dependencies with export, community standards, Actions performance |
| **Security** | Dependabot, code scanning and secret scanning alerts: filter, group, close several with a reason, reopen, assign, Copilot fixes, a secret shown only on a click. Advisories: drafts with a CVSS calculator, private reports, CVE, private fork, publishing. GitHub's advisory database, one list over all your repositories, switches for admins, and push protection in the git client. Policy and code quality to read |

### YAML issue forms

Native issue forms support inputs, text areas, dropdowns and checkboxes. Forms over 32 fields or 128 combined fields and options open as Markdown without required-field checks.

The template chooser reads up to 16 YAML files of at most 64 KiB each from `.github/ISSUE_TEMPLATE`, skipping `config.yml` and `config.yaml`.

## 🚧 Coming later

### Planned

| Area | What's coming |
|---|---|
| **Inbox** | Quiet hours, a summary at chosen times instead of single alerts, answering from an alert, the offer of a rule when bots comment a lot |
| **Writing** | Rarer kinds of Mermaid diagrams, side-by-side preview, spelling |
| **Pull requests** | Very large pull requests |
| **Comments** | Blocking people for an organization |
| **Projects** | Managing access and editing workflows open on github.com |
| **Discussions** | Forms of a category, an organization's discussions |
| **Wikis** | The first page of a new wiki, editing pages in other formats than Markdown |
| **Code** | Replacing in files |
| **Actions** | An alert for every run you start, progress in the Dock |
| **Releases** | Verifying without the `gh` command |
| **Organizations** | Managing people and teams, settings |
| **Repository settings** | Adding teams and apps to the list of actors who can bypass a rule |
| **Insights and security** | What a change does to the dependencies, a note about open alerts above the files, choosing who sees a draft advisory |
| **The app** | The rest of GitHub's keyboard shortcuts, finding text on the pages that still lack it, your own themes, several windows, a menu bar item, Spotlight, VoiceOver |
| **Platforms** | GitHub Enterprise Server and `ghe.com` |
| **Plugins** | Proposed drop-in `.oxelplugin` files from any developer, with a Rust SDK for native GPUI views, layouts, commands, settings and AI agents. No release assigned |

## ❌ Not planned

| What | Why |
|---|---|
| Copilot Chat | GitHub has no API for it |
| Password, two-factor, passkeys, sessions | No API, and they belong on github.com |
| Marketplace, Sponsors, billing and payments | Payments belong on github.com |
| Creating polls and discussion categories, pinning discussions | No API |
| Choosing pinned repositories, achievements | No API |
| Changing saved replies | The API can only read them |
| Images in review comments, discussions and gists | No way to upload them outside github.com |
| Output of a step while it's running | GitHub only gives out a step's log once the step is done |
| Creating project workflows, showing github.com's saved project charts | No API. Oxel will draw its own charts |
| Classroom, GitHub Models, migrations, managing GitHub Apps, private registries, Copilot seats, administering an enterprise | Rarely needed in a desktop app |

If GitHub adds an API for one of these, it can move up. Oxel's interface stays native, with no webview.

## RC4 additions

- Right-click a tab to copy all tab links as a Markdown list, including local tabs.

- The tab menu lists up to 15 recently closed pages, newest first.

- The command palette also highlights matching repository names when creating issues and pull requests.

- Type ~ in the command palette to search open tabs by title, repository or number.

- Right-click a loaded pull request tab to copy its source branch name.

- Double-click or right-click to pin a tab for this session. Bulk closes skip pins. Disable the gesture with tabs.double_click_pin in General.

- In Files changed, the down arrow beside the viewed count skips reviewed and filtered files.

- Files changed can hide common lockfiles, minified assets, source maps and generated code by filename. Repository Linguist overrides are unavailable.

- On a failed workflow attempt, copy up to 30 failed steps or jobs with a link, without raw logs.

- Clear all filters resets the inbox, issue and pull request lists, or the current workflow query.

- Repository READMEs show estimates of three minutes or more at 220 prose words per minute, excluding code blocks.

- The offline header shows when the active page or inbox last refreshed, when known.

- New issue forms validate required fields and checkbox options before submitting Markdown. Try Flight report in acme/rocket on the demo.

- Profile overview includes a four-axis contribution chart, repository links, organization filters and a local visibility setting.
