# Changelog

## 0.1.0-rc.6

The sixth preview brings Windows and Linux closer to the Mac version and adds Git LFS on all three platforms.

- **Windows and Linux** can play H.264 video and audio, search PDFs and display AVIF images. Oxel also handles crash reports, battery power and metered networks on these systems. The global shortcut works on Wayland desktops with the GlobalShortcuts portal.
- **Updates** can install after a click on Windows and with the Linux AppImage starting with rc.6. If you have rc.5 on either, download rc.6 by hand. Debian packages still need manual updates.
- **Git LFS** lets you track patterns, clone with pointers, fetch or pull files, check out cached objects, preview pruning and manage remote locks. Settings → Dependencies checks for Git, Git LFS and GitHub CLI.
- **Organization cards** show details when you point at an organization link or avatar.
- **macOS** may ask once for access to the Keychain item renamed from `dev.oxel.Oxel` to `Oxel`. Restart preparation runs in the background. The old item stays until the first window opens. If GitHub has already invalidated the old token during renewal, rolling back may require signing in again.

Compare your download with SHA256SUMS. When reporting problems, include your system, Oxel version and steps to reproduce them. Omit private details.

## 0.1.0-rc.5

The fifth preview expands Settings across the app, rebuilds the account menu and profile activity overview to match github.com, and speeds up scrolling and page reloads.

- **Settings** — Choose page width (default, wide or full), 24-hour or 12-hour clock format, whether animated GIF and WebP images play or freeze, whether link destinations appear on hover, whether visible lists preload in the background, and which hover card kinds appear. Control Home page sections, profile README/graph/overview visibility and default tab, repository README and default file tree visibility, file line wrapping, default pull request tab, and diff file tree, check annotations and generated-file collapsing. The header now stays visible by default.
- **Account menu and profiles** — Rebuilt the header account menu like github.com with **About Oxel**, laid out the profile activity overview with organizations contributed to, and rendered contribution activity line by line so busy months scroll smoothly.
- **Performance and rendering** — Spliced list updates across pages to preserve scroll position, virtualized Tags, made Code and Releases reloads incremental and asynchronous, moved thread assignee loading off the UI thread, fixed GitHub stats panels and animated SVGs, and refreshed updated proxied Camo badges.
- **Fixes** — Added pointer cursors on interactive controls, fixed hover highlights and hover-revealed controls, improved horizontal scrolling axis locking and swipe guards, pinned overlay scrollbars on profiles and project tables, linked repository sidebar stats and external Git submodules, and fixed commit diff card border alignment.

Compare your download with SHA256SUMS. Report problems with your system, Oxel version and reproduction steps, omitting private details.

## 0.1.0-rc.4

The fourth preview adds an activity breakdown to profiles and native controls for YAML issue forms. Filter contributions by organization, follow repository links, or hide the overview in Contribution settings. Required answers are checked before sending and saved with drafts.

- **Tabs** — Type `~` in the command palette to switch tabs. Double-click to protect a tab from bulk closes for the session. Turn off the gesture with `tabs.double_click_pin = false`. The context menu can restore specific closed tabs, copy all links as Markdown and copy a pull request’s source branch.
- **Reviews and Actions** — Jump to the next unviewed file, hide likely generated files by name and copy failed steps from the selected workflow attempt.
- **Everyday use** — Clear filters in one click, see reading estimates on longer READMEs, see how old an offline page is and spot highlighted matches in repository selection.
- **Fixes** — Workflow runs appear in whole-page scrolling mode. List headers align with rows, contributors include co-authors and failed profile README images retry.

Compare your download with SHA256SUMS. Report problems with your system, Oxel version and reproduction steps, omitting private details.

## 0.1.0-rc.3

The third release candidate focuses on making Oxel feel more like **github.com** day to day, alongside targeted fixes and privacy controls.

### Feels like github.com

- **Browser-style navigation:** links inside the first tab stay in that tab with Back/Forward history, inbox notifications open in a new tab (only one inbox tab is kept), mouse Back/Forward buttons and two-finger trackpad swipes step through history, middle-click opens in a new tab, and right-clicking links offers **Open in new tab**.
- **Calmer first visits:** repositories, issues, pull requests, lists, profiles, actions, and releases show quiet gray outlines while loading instead of jumping or flashing placeholder empty states. Pointing at a link briefly prefetches it in the background on AC power.
- **Whole-page scrolling:** the header and repository tabs scroll away as you read and come back as soon as you scroll up a little. Major lists (issues, pull requests, workflow runs, history, drafts, and inbox) scroll the whole page together while keeping bulk-action bars in reach.
- **Selectable text:** headings, repository names, branch names, commit SHAs, discussion titles, inbox rows, release titles, and links can be selected directly without accidentally opening the row.

### Fixes and small features

- **Tab titles:** choose between title first, number first (`#42 · Fix login`), or repository first (`rocket#42 · Fix login`) under Settings → General. Full `owner/repo` names remain visible on hover and accessibility labels.
- **Copy reference:** issue and pull request tabs offer **Copy reference** (for example `octo/rocket#42`) right after **Copy link**.
- **Hover card status:** profile hover cards show active user status with emoji at the top of the card, separated cleanly from other details.
- **Menus and pickers:** clicking an open menu or picker trigger button a second time closes it cleanly instead of reopening it.
- **Hide renamed files:** pull request **Files changed** → **Filter** adds **Hide renamed files** with a live hidden count, quick **Show renamed** recovery, **Clear filters** empty state, and protection for active line-comment editors.
- **Branch comparison counts:** deep-linked and cached branches show ahead/behind counts relative to the default branch, linked to the comparison view.
- **Hide details in desktop alerts:** local-only `alerts.previews` setting replaces newly posted visible alert text with generic text and removes action buttons while keeping click routing intact.
- **Pause page history:** local-only `history.record` setting and **Pause history** / **Resume history** controls stop recording future visits while keeping history readable, filterable, and clearable, and reject late titles from paused visits.
- **Polish across the app:** includes link destination previews, copy confirmations without exposing clipboard content, double-click in unused tab strip space for a new tab, repository full-name copying on the heading, cached folder refresh indicators, timestamp tooltips, stable spinner button widths, and singular/plural label polish.

### Restoring previous behavior

Every changed default can be switched back in Settings or `settings.toml`:

- `tabs.first_opens = "tab"` — always open links from the first tab in a new tab.
- `inbox.opens = "here"` — open inbox notifications in the same tab.
- `tabs.swipe = false` — disable two-finger swipe navigation.
- `view.loading = "previous_page"` — stay on the previous page for up to 1 second while a new page loads.
- `view.load_on_point = false` — disable hover prefetching.
- `view.header = "stays"` — keep the header and repository tabs always visible.
- `view.lists = "box"` — scroll long lists inside their bordered box.

Compare your download with SHA256SUMS. If a change has an uncertain delivery status, check GitHub before retrying. Please report problems with your system, its version, the Oxel version and the steps to reproduce. Remove private repository details from examples.

## 0.1.0-rc.2

The second release candidate brings Oxel to **Windows and Linux**.

- **macOS 13 or later:** a universal disk image for Apple silicon and Intel. Oxel isn't notarized by Apple, so macOS blocks its first start. Open it once, then choose **Open Anyway** under System Settings → Privacy & Security.
- **Windows x64:** an installer for your user. It isn't signed, so SmartScreen may warn you about it.
- **Linux x86_64:** a Debian package and an AppImage, for recent distributions with Vulkan. Without a Secret Service keyring, Oxel keeps your sign-in in memory until you quit.

Oxel needs Git on all three. Windows and Linux are experimental: videos open in your own player, and on Linux global shortcuts need X11.

**On the Mac, Oxel can now update itself.** It checks that an update is signed with our key, installs it after a click and restarts. macOS shouldn't block later versions again, so this should be the last time you need **Open Anyway**.

If you have 0.1.0-rc.1 on a Mac, download this version once more by hand and replace the app. Your accounts and settings stay, but macOS may ask you to allow Oxel to use its Keychain items again. Search in the command palette is faster.

Compare your download with SHA256SUMS. If a change has an uncertain delivery status, check GitHub before retrying. Please report problems with your system, its version, the Oxel version and the steps to reproduce. Remove private repository details from examples.

## 0.1.0-rc.1

This first release candidate brings GitHub notifications, issues, pull requests, reviews, Actions, Projects and local Git work into a native desktop app. You can keep selected repositories available offline and review queued comments before sending them.

This release candidate is for macOS 13 or later, as a universal disk image for Apple silicon and Intel. **Windows and Linux are coming with the second release candidate, 0.1.0-rc.2.**

The app has no Apple notarization yet, so macOS blocks its first start. Open it once, then choose **Open Anyway** under System Settings → Privacy & Security. Updates are announced in the app and installed manually.

Verify your download against SHA256SUMS. If a change has an uncertain delivery status, check GitHub before retrying. Please report problems with your macOS version, Oxel version and steps to reproduce. Remove private repository details from examples.

## 0.1.0-dev.1

Oxel brings GitHub inboxes, issues, pull requests, Actions and a local Git client into one desktop app.

This development build uses ad hoc signing on macOS. It has no Apple notarization. Windows and Linux support is still in development.
