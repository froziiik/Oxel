//! Index of every setting row across all sections, for search, "Changed only", and Reset.

use settings::Settings;

use crate::route::AppSettings;

/// Metadata for one setting row in the Settings page.
pub struct SettingMeta {
    pub section: AppSettings,
    pub heading: &'static str,
    pub title: &'static str,
    pub help: &'static str,
    pub key: &'static [&'static str],
    pub file_key: &'static str,
    pub default_text: &'static str,
    pub is_changed: fn(&Settings) -> bool,
}

/// Sections that have no individual `settings.toml` rows (found by name and headings).
pub struct SectionMeta {
    pub section: AppSettings,
    pub headings: &'static [&'static str],
    pub description: &'static str,
}

pub const NON_ROW_SECTIONS: &[SectionMeta] = &[
    SectionMeta {
        section: AppSettings::Account,
        headings: &["Account", "Emails", "SSH and GPG keys", "Blocked users"],
        description: "Signed-in accounts, email visibility, SSH/GPG keys and blocked people.",
    },
    SectionMeta {
        section: AppSettings::Usage,
        headings: &["Usage", "Copilot", "Billing", "Metered usage"],
        description: "Monthly metered usage by product and Copilot premium requests.",
    },
    SectionMeta {
        section: AppSettings::Storage,
        headings: &["Storage", "Saved pages", "Cache"],
        description: "Cached response sizes by account and clearing local storage.",
    },
    SectionMeta {
        section: AppSettings::Diagnostics,
        headings: &["Diagnostics", "Crash reports", "Log", "Rate limits"],
        description: "Local crash reports, log output and GitHub API rate limits.",
    },
    SectionMeta {
        section: AppSettings::Shortcuts,
        headings: &["Keyboard shortcuts", "Everywhere", "Keybindings"],
        description: "Customize in-app keyboard shortcuts and the global shortcut.",
    },
    SectionMeta {
        section: AppSettings::Dependencies,
        headings: &["Dependencies", "Git", "Git LFS", "GitHub CLI", "gh", "Package manager", "Install"],
        description: "Check whether Git, Git LFS and GitHub CLI are installed and install missing tools.",
    },
    SectionMeta {
        section: AppSettings::Advanced,
        headings: &["Settings file", "What opens in the browser"],
        description: "Open settings.toml and see links that still open in the browser.",
    },
];

pub const CATALOG: &[SettingMeta] = &[
    // General
    SettingMeta {
        section: AppSettings::General,
        heading: "Tabs",
        title: "First tab",
        help: "It is always there and doesn't close.",
        key: &["tabs", "first"],
        file_key: "tabs.first",
        default_text: "Inbox",
        is_changed: |s| s.tabs.first != Settings::default().tabs.first,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Tabs",
        title: "New tab",
        help: "What a new tab shows.",
        key: &["tabs", "new"],
        file_key: "tabs.new",
        default_text: "Home",
        is_changed: |s| s.tabs.new != Settings::default().tabs.new,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Tabs",
        title: "Reopen tabs",
        help: "Only the first tab is pinned. It always opens at startup.",
        key: &["tabs", "restore"],
        file_key: "tabs.restore",
        default_text: "All",
        is_changed: |s| s.tabs.restore != Settings::default().tabs.restore,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Tabs",
        title: "Issue and pull request tabs",
        help: "Show the title, number or repository first on issue and PR tabs.",
        key: &["tabs", "thread_title"],
        file_key: "tabs.thread_title",
        default_text: "Title first",
        is_changed: |s| s.tabs.thread_title != Settings::default().tabs.thread_title,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Tabs",
        title: "Links in the first tab",
        help: "Open clicked links in the same tab with history, or in a new tab.",
        key: &["tabs", "first_opens"],
        file_key: "tabs.first_opens",
        default_text: "Same tab",
        is_changed: |s| s.tabs.first_opens != Settings::default().tabs.first_opens,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Tabs",
        title: "Swipe between pages",
        help: "Swipe sideways with two fingers to go back or forward.",
        key: &["tabs", "swipe"],
        file_key: "tabs.swipe",
        default_text: "On",
        is_changed: |s| s.tabs.swipe != Settings::default().tabs.swipe,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Tabs",
        title: "Double-click to pin tabs",
        help: "Double-click a tab to pin or unpin it for this session.",
        key: &["tabs", "double_click_pin"],
        file_key: "tabs.double_click_pin",
        default_text: "On",
        is_changed: |s| s.tabs.double_click_pin != Settings::default().tabs.double_click_pin,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Loading",
        title: "While a new page loads",
        help: "Show its outline or stay on the page before for up to a second.",
        key: &["view", "loading"],
        file_key: "view.loading",
        default_text: "Show its outline",
        is_changed: |s| s.view.loading != Settings::default().view.loading,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Loading",
        title: "Load links I point at",
        help: "Start loading repositories, issues and pull requests after pointing at them briefly.",
        key: &["view", "load_on_point"],
        file_key: "view.load_on_point",
        default_text: "On",
        is_changed: |s| s.view.load_on_point != Settings::default().view.load_on_point,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Loading",
        title: "Preload visible list threads",
        help: "Start loading the first ten visible issues and pull requests in a list after a short pause.",
        key: &["view", "preload_lists"],
        file_key: "view.preload_lists",
        default_text: "On",
        is_changed: |s| s.view.preload_lists != Settings::default().view.preload_lists,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Links",
        title: "Show link addresses",
        help: "Show where a link leads at the bottom of the window while you point at it.",
        key: &["view", "link_addresses"],
        file_key: "view.link_addresses",
        default_text: "On",
        is_changed: |s| s.view.link_addresses != Settings::default().view.link_addresses,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "Show hover cards",
        help: "Show a preview card when the pointer rests on a link or name.",
        key: &["cards", "enabled"],
        file_key: "cards.enabled",
        default_text: "On",
        is_changed: |s| s.cards.enabled != Settings::default().cards.enabled,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "People and organizations",
        help: "Show hover cards when pointing at users and organizations.",
        key: &["cards", "people"],
        file_key: "cards.people",
        default_text: "On",
        is_changed: |s| s.cards.people != Settings::default().cards.people,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "Repositories",
        help: "Show hover cards when pointing at repository names.",
        key: &["cards", "repositories"],
        file_key: "cards.repositories",
        default_text: "On",
        is_changed: |s| s.cards.repositories != Settings::default().cards.repositories,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "Issues and pull requests",
        help: "Show hover cards when pointing at issue and pull request links.",
        key: &["cards", "issues_and_pulls"],
        file_key: "cards.issues_and_pulls",
        default_text: "On",
        is_changed: |s| s.cards.issues_and_pulls != Settings::default().cards.issues_and_pulls,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "Commits",
        help: "Show hover cards when pointing at commit links.",
        key: &["cards", "commits"],
        file_key: "cards.commits",
        default_text: "On",
        is_changed: |s| s.cards.commits != Settings::default().cards.commits,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "Teams",
        help: "Show hover cards when pointing at organization team mentions.",
        key: &["cards", "teams"],
        file_key: "cards.teams",
        default_text: "On",
        is_changed: |s| s.cards.teams != Settings::default().cards.teams,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "Labels",
        help: "Show hover cards when pointing at label chips and links.",
        key: &["cards", "labels"],
        file_key: "cards.labels",
        default_text: "On",
        is_changed: |s| s.cards.labels != Settings::default().cards.labels,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Hover cards",
        title: "Milestones",
        help: "Show hover cards when pointing at milestone links.",
        key: &["cards", "milestones"],
        file_key: "cards.milestones",
        default_text: "On",
        is_changed: |s| s.cards.milestones != Settings::default().cards.milestones,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Scrolling",
        title: "Header",
        help: "Scroll the header and repository tabs away as you read, or keep them visible.",
        key: &["view", "header"],
        file_key: "view.header",
        default_text: "Always visible",
        is_changed: |s| s.view.header != Settings::default().view.header,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Scrolling",
        title: "Long lists",
        help: "Scroll the whole page including headings and filters, or keep lists inside their box.",
        key: &["view", "lists"],
        file_key: "view.lists",
        default_text: "Scroll the page",
        is_changed: |s| s.view.lists != Settings::default().view.lists,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Code",
        title: "Wrap long lines in files",
        help: "Wrap long lines by default when viewing repository files.",
        key: &["code", "wrap_lines"],
        file_key: "code.wrap_lines",
        default_text: "Off",
        is_changed: |s| s.code.wrap_lines != Settings::default().code.wrap_lines,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Code",
        title: "Show file tree sidebar in files",
        help: "Open the repository file tree sidebar by default when viewing a file.",
        key: &["code", "file_tree"],
        file_key: "code.file_tree",
        default_text: "Off",
        is_changed: |s| s.code.file_tree != Settings::default().code.file_tree,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Code",
        title: "Repository README",
        help: "Show, collapse or hide READMEs below repository file listings.",
        key: &["code", "readme"],
        file_key: "code.readme",
        default_text: "Show",
        is_changed: |s| s.code.readme != Settings::default().code.readme,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Home",
        title: "Show top repositories sidebar",
        help: "Show the list of your top repositories beside the Home page.",
        key: &["home", "show_sidebar"],
        file_key: "home.show_sidebar",
        default_text: "On",
        is_changed: |s| s.home.show_sidebar != Settings::default().home.show_sidebar,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Home",
        title: "Show activity feed",
        help: "Show the GitHub activity feed on the Home page.",
        key: &["home", "show_feed"],
        file_key: "home.show_feed",
        default_text: "On",
        is_changed: |s| s.home.show_feed != Settings::default().home.show_feed,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Home",
        title: "Show recent items",
        help: "Show the Recent box on the Home page.",
        key: &["home", "show_recent"],
        file_key: "home.show_recent",
        default_text: "On",
        is_changed: |s| s.home.show_recent != Settings::default().home.show_recent,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "History",
        title: "Record page history",
        help: "Save future page visits on this device.",
        key: &["history", "record"],
        file_key: "history.record",
        default_text: "On",
        is_changed: |s| !s.history.record,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Updates",
        title: "Check for updates",
        help: "Look on GitHub once a day for a newer version.",
        key: &["updates", "check"],
        file_key: "updates.check",
        default_text: "On",
        is_changed: |s| s.updates.check != Settings::default().updates.check,
    },
    SettingMeta {
        section: AppSettings::General,
        heading: "Offline",
        title: "Ask before sending",
        help: "What you do offline and still waits for your OK once GitHub is back.",
        key: &["offline", "ask"],
        file_key: "offline.ask",
        default_text: "Comments",
        is_changed: |s| s.offline.ask != Settings::default().offline.ask,
    },
    // Appearance
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Theme",
        title: "Theme mode",
        help: "Match macOS or pick light or dark.",
        key: &["theme", "mode"],
        file_key: "theme.mode",
        default_text: "System",
        is_changed: |s| s.theme.mode != Settings::default().theme.mode,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Theme",
        title: "Light theme",
        help: "Used in light mode.",
        key: &["theme", "light"],
        file_key: "theme.light",
        default_text: "GitHub Light",
        is_changed: |s| s.theme.light != Settings::default().theme.light,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Theme",
        title: "Dark theme",
        help: "Used in dark mode.",
        key: &["theme", "dark"],
        file_key: "theme.dark",
        default_text: "GitHub Dark",
        is_changed: |s| s.theme.dark != Settings::default().theme.dark,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Theme",
        title: "Accent color",
        help: "Main buttons and the contribution graph.",
        key: &["theme", "accent"],
        file_key: "theme.accent",
        default_text: "Theme default",
        is_changed: |s| s.theme.accent != Settings::default().theme.accent,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Theme",
        title: "Accent on links too",
        help: "Also on unread dots, selection and the focus ring.",
        key: &["theme", "accent_links"],
        file_key: "theme.accent_links",
        default_text: "Off",
        is_changed: |s| s.theme.accent_links != Settings::default().theme.accent_links,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Interface font",
        help: "Menus, lists, headings and comments.",
        key: &["font", "ui"],
        file_key: "font.ui",
        default_text: "Default",
        is_changed: |s| s.font.ui.as_deref().is_some_and(|v| !v.is_empty()),
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Interface size",
        help: "Menus, lists and comments.",
        key: &["font", "size"],
        file_key: "font.size",
        default_text: "14 px",
        is_changed: |s| (s.font.size - Settings::default().font.size).abs() > 0.01,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Code font",
        help: "Files, diffs, code blocks and the editor.",
        key: &["font", "code"],
        file_key: "font.code",
        default_text: "Default",
        is_changed: |s| s.font.code.as_deref().is_some_and(|v| !v.is_empty()),
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Code size",
        help: "Diffs and code blocks.",
        key: &["font", "code_size"],
        file_key: "font.code_size",
        default_text: "12 px",
        is_changed: |s| (s.font.code_size - Settings::default().font.code_size).abs() > 0.01,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Code ligatures",
        help: "Join pairs such as -> and != in files, diffs and the editor.",
        key: &["font", "ligatures"],
        file_key: "font.ligatures",
        default_text: "On",
        is_changed: |s| s.font.ligatures != Settings::default().font.ligatures,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Density",
        help: "Adjust spacing in lists and toolbars.",
        key: &["density"],
        file_key: "density",
        default_text: "Comfortable",
        is_changed: |s| s.density != Settings::default().density,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Page width",
        help: "Maximum width of page content on wide displays.",
        key: &["view", "width"],
        file_key: "view.width",
        default_text: "Default",
        is_changed: |s| s.view.width != Settings::default().view.width,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Dates",
        help: "Show \"3 days ago\" or the full local date and time.",
        key: &["dates"],
        file_key: "dates",
        default_text: "Relative",
        is_changed: |s| s.dates != Settings::default().dates,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Clock format",
        help: "Show times with a 24-hour or 12-hour clock.",
        key: &["time_format"],
        file_key: "time_format",
        default_text: "24-hour",
        is_changed: |s| s.time_format != Settings::default().time_format,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Text and spacing",
        title: "Play animated images",
        help: "Animate GIF and WebP images. When off, only the first frame is shown.",
        key: &["view", "animate_images"],
        file_key: "view.animate_images",
        default_text: "On",
        is_changed: |s| s.view.animate_images != Settings::default().view.animate_images,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Profiles",
        title: "Contribution graph",
        help: "How it looks on profiles.",
        key: &["theme", "graph"],
        file_key: "theme.graph",
        default_text: "GitHub",
        is_changed: |s| s.theme.graph != Settings::default().theme.graph,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Profiles",
        title: "Profile README",
        help: "Show, collapse or hide READMEs on user and organization profiles.",
        key: &["profile", "readme"],
        file_key: "profile.readme",
        default_text: "Show",
        is_changed: |s| s.profile.readme != Settings::default().profile.readme,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Profiles",
        title: "Show contribution graph",
        help: "Show the contribution graph and activity timeline on profiles.",
        key: &["profile", "show_graph"],
        file_key: "profile.show_graph",
        default_text: "On",
        is_changed: |s| s.profile.show_graph != Settings::default().profile.show_graph,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Profiles",
        title: "Show activity overview",
        help: "Show the activity breakdown chart below the contribution graph.",
        key: &["profile", "show_overview"],
        file_key: "profile.show_overview",
        default_text: "On",
        is_changed: |s| s.profile.show_overview != Settings::default().profile.show_overview,
    },
    SettingMeta {
        section: AppSettings::Appearance,
        heading: "Profiles",
        title: "Default profile tab",
        help: "Which tab opens first when visiting a user or organization profile.",
        key: &["profile", "default_tab"],
        file_key: "profile.default_tab",
        default_text: "Overview",
        is_changed: |s| s.profile.default_tab != Settings::default().profile.default_tab,
    },
    // Shortcuts
    SettingMeta {
        section: AppSettings::Shortcuts,
        heading: "Everywhere",
        title: "Shortcut to show Oxel",
        help: "Works in every app. Press it again to hide Oxel.",
        key: &["global_shortcut"],
        file_key: "global_shortcut",
        default_text: "None",
        is_changed: |s| !s.global_shortcut.is_empty(),
    },
    // Inbox
    SettingMeta {
        section: AppSettings::Inbox,
        heading: "Inbox",
        title: "Group by",
        help: "How notifications are grouped.",
        key: &["inbox", "group_by"],
        file_key: "inbox.group_by",
        default_text: "Date",
        is_changed: |s| s.inbox.group_by != Settings::default().inbox.group_by,
    },
    SettingMeta {
        section: AppSettings::Inbox,
        heading: "Inbox",
        title: "Mark as read when opened",
        help: "Clear the unread dot on open.",
        key: &["inbox", "mark_read_on_open"],
        file_key: "inbox.mark_read_on_open",
        default_text: "On",
        is_changed: |s| s.inbox.mark_read_on_open != Settings::default().inbox.mark_read_on_open,
    },
    SettingMeta {
        section: AppSettings::Inbox,
        heading: "Inbox",
        title: "Open notifications",
        help: "Open a clicked notification in a new tab or in the same tab.",
        key: &["inbox", "opens"],
        file_key: "inbox.opens",
        default_text: "In a new tab",
        is_changed: |s| s.inbox.opens != Settings::default().inbox.opens,
    },
    // Alerts
    SettingMeta {
        section: AppSettings::Alerts,
        heading: "Alerts",
        title: "Enable alerts",
        help: "Show macOS notifications.",
        key: &["alerts", "enabled"],
        file_key: "alerts.enabled",
        default_text: "On",
        is_changed: |s| s.alerts.enabled != Settings::default().alerts.enabled,
    },
    SettingMeta {
        section: AppSettings::Alerts,
        heading: "Alerts",
        title: "Review requests",
        help: "When your review is requested.",
        key: &["alerts", "review_requests"],
        file_key: "alerts.review_requests",
        default_text: "On",
        is_changed: |s| s.alerts.review_requests != Settings::default().alerts.review_requests,
    },
    SettingMeta {
        section: AppSettings::Alerts,
        heading: "Alerts",
        title: "Mentions",
        help: "When you or your team are mentioned.",
        key: &["alerts", "mentions"],
        file_key: "alerts.mentions",
        default_text: "On",
        is_changed: |s| s.alerts.mentions != Settings::default().alerts.mentions,
    },
    SettingMeta {
        section: AppSettings::Alerts,
        heading: "Alerts",
        title: "Failed checks",
        help: "When checks fail on your pull requests.",
        key: &["alerts", "failed_checks"],
        file_key: "alerts.failed_checks",
        default_text: "On",
        is_changed: |s| s.alerts.failed_checks != Settings::default().alerts.failed_checks,
    },
    SettingMeta {
        section: AppSettings::Alerts,
        heading: "Alerts",
        title: "Show details in desktop alerts",
        help: "Applies to new visible alert text and buttons only; OS routing metadata and earlier banners are unchanged. On: \"Fix login — Mentioned in octo/rocket #42\". Off: \"Oxel — New activity. Open Oxel to view it.\"",
        key: &["alerts", "previews"],
        file_key: "alerts.previews",
        default_text: "On",
        is_changed: |s| s.alerts.previews != Settings::default().alerts.previews,
    },
    // Pull requests
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Pull requests",
        title: "Default pull request tab",
        help: "Which tab opens first when navigating to a pull request.",
        key: &["pulls", "default_tab"],
        file_key: "pulls.default_tab",
        default_text: "Conversation",
        is_changed: |s| s.pulls.default_tab != Settings::default().pulls.default_tab,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Diffs",
        title: "View",
        help: "How changes are laid out. By width splits when there is room.",
        key: &["diff", "view"],
        file_key: "diff.view",
        default_text: "Unified",
        is_changed: |s| s.diff.view != Settings::default().diff.view,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Diffs",
        title: "Tab width",
        help: "Spaces per tab in diffs and files. Copying still gives tabs.",
        key: &["diff", "tab_width"],
        file_key: "diff.tab_width",
        default_text: "4",
        is_changed: |s| s.diff.tab_width != Settings::default().diff.tab_width,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Diffs",
        title: "Hide whitespace changes",
        help: "Start diffs without changes that are only in spaces or tabs.",
        key: &["diff", "hide_whitespace"],
        file_key: "diff.hide_whitespace",
        default_text: "Off",
        is_changed: |s| s.diff.hide_whitespace != Settings::default().diff.hide_whitespace,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Diffs",
        title: "Context lines",
        help: "Unchanged lines around each change in local diffs, at least 1 where you stage. GitHub always sends 3.",
        key: &["diff", "context"],
        file_key: "diff.context",
        default_text: "3",
        is_changed: |s| s.diff.context != Settings::default().diff.context,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Diffs",
        title: "Show file tree sidebar",
        help: "Open the changed files sidebar by default in pull request diffs.",
        key: &["diff", "file_tree"],
        file_key: "diff.file_tree",
        default_text: "On",
        is_changed: |s| s.diff.file_tree != Settings::default().diff.file_tree,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Diffs",
        title: "Show check annotations",
        help: "Display CI check annotations inline in pull request diffs.",
        key: &["diff", "check_marks"],
        file_key: "diff.check_marks",
        default_text: "On",
        is_changed: |s| s.diff.check_marks != Settings::default().diff.check_marks,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Diffs",
        title: "Collapse generated and lock files",
        help: "Start generated, vendored and lock files collapsed in pull request diffs.",
        key: &["diff", "collapse_generated"],
        file_key: "diff.collapse_generated",
        default_text: "On",
        is_changed: |s| s.diff.collapse_generated != Settings::default().diff.collapse_generated,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Reviews",
        title: "Keep line comments in Oxel until I send the review",
        help: "Otherwise they are saved as a pending review on GitHub, which only you can see.",
        key: &["reviews", "keep_drafts_local"],
        file_key: "reviews.keep_drafts_local",
        default_text: "Off",
        is_changed: |s| s.reviews.keep_drafts_local != Settings::default().reviews.keep_drafts_local,
    },
    SettingMeta {
        section: AppSettings::PullRequests,
        heading: "Merging",
        title: "Merge method",
        help: "Last used remembers your choice for each repository.",
        key: &["merge", "method"],
        file_key: "merge.method",
        default_text: "Last used",
        is_changed: |s| s.merge.method != Settings::default().merge.method,
    },
    // Git
    SettingMeta {
        section: AppSettings::Git,
        heading: "Git",
        title: "Clone folders",
        help: "Folders scanned for local repositories. Leave empty to check common code folders.",
        key: &["git", "folders"],
        file_key: "git.folders",
        default_text: "Default folders",
        is_changed: |s| !s.git.folders.is_empty(),
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Git",
        title: "Editor",
        help: "Command used to open files ({file} and {line} are replaced). Leave empty for the default app.",
        key: &["git", "editor"],
        file_key: "git.editor",
        default_text: "Default app",
        is_changed: |s| !s.git.editor.is_empty(),
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Git",
        title: "Pull strategy",
        help: "How Pull updates your current branch.",
        key: &["git", "pull"],
        file_key: "git.pull",
        default_text: "Merge",
        is_changed: |s| s.git.pull != Settings::default().git.pull,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Git",
        title: "Initial branch",
        help: "For new local repositories, including folders you publish. Leave empty to use Git's default or main.",
        key: &["git", "initial_branch"],
        file_key: "git.initial_branch",
        default_text: "Git default",
        is_changed: |s| !s.git.initial_branch.is_empty(),
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Git",
        title: "Fetch in the background",
        help: "For clones that are open in a tab. It never asks for a password, leaves your files alone, and stops on battery below 50%.",
        key: &["git", "fetch_every"],
        file_key: "git.fetch_every",
        default_text: "10 min",
        is_changed: |s| s.git.fetch_every != Settings::default().git.fetch_every,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Git",
        title: "Push after each commit",
        help: "Never with force. The button for a commit then says so, and the other one only commits.",
        key: &["git", "push_after_commit"],
        file_key: "git.push_after_commit",
        default_text: "Off",
        is_changed: |s| s.git.push_after_commit != Settings::default().git.push_after_commit,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Git",
        title: "Command that writes a commit message",
        help: "Runs this command in the clone with the staged diff to write a commit message. Leave empty for none.",
        key: &["git", "message_command"],
        file_key: "git.message_command",
        default_text: "None",
        is_changed: |s| !s.git.message_command.is_empty(),
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Look for this before a commit",
        title: "Conflict marks",
        help: "Lines such as <<<<<<< that a conflict left.",
        key: &["git", "checks", "conflict_marks"],
        file_key: "git.checks.conflict_marks",
        default_text: "On",
        is_changed: |s| s.git.checks.conflict_marks != Settings::default().git.checks.conflict_marks,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Look for this before a commit",
        title: "Secrets",
        help: "Tokens and private keys. What is found is never shown or saved.",
        key: &["git", "checks", "secrets"],
        file_key: "git.checks.secrets",
        default_text: "On",
        is_changed: |s| s.git.checks.secrets != Settings::default().git.checks.secrets,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Look for this before a commit",
        title: "Files that usually hold secrets",
        help: "New ones, such as .env.",
        key: &["git", "checks", "secret_files"],
        file_key: "git.checks.secret_files",
        default_text: "On",
        is_changed: |s| s.git.checks.secret_files != Settings::default().git.checks.secret_files,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Look for this before a commit",
        title: "Files over 50 MB",
        help: "GitHub refuses files over 100 MB.",
        key: &["git", "checks", "big_files"],
        file_key: "git.checks.big_files",
        default_text: "On",
        is_changed: |s| s.git.checks.big_files != Settings::default().git.checks.big_files,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Look for this before a commit",
        title: "Line ends that differ from the file",
        help: "Windows line ends in a file without them, or the other way round.",
        key: &["git", "checks", "line_ends"],
        file_key: "git.checks.line_ends",
        default_text: "On",
        is_changed: |s| s.git.checks.line_ends != Settings::default().git.checks.line_ends,
    },
    SettingMeta {
        section: AppSettings::Git,
        heading: "Look for this before a commit",
        title: "TODO in new lines",
        help: "And FIXME.",
        key: &["git", "checks", "todo"],
        file_key: "git.checks.todo",
        default_text: "Off",
        is_changed: |s| s.git.checks.todo != Settings::default().git.checks.todo,
    },
    // Access
    SettingMeta {
        section: AppSettings::Access,
        heading: "GitHub CLI",
        title: "Use the gh command",
        help: "For what GitHub only lets its own app do, such as opening an organization that keeps Oxel out.",
        key: &["gh", "enabled"],
        file_key: "gh.enabled",
        default_text: "On",
        is_changed: |s| s.gh.enabled != Settings::default().gh.enabled,
    },
    SettingMeta {
        section: AppSettings::Access,
        heading: "GitHub CLI",
        title: "Live pull requests",
        help: "Oxel subscribes to events of the pull request on screen through gh, on your GitHub account.",
        key: &["gh", "events"],
        file_key: "gh.events",
        default_text: "Off",
        is_changed: |s| s.gh.events != Settings::default().gh.events,
    },
    SettingMeta {
        section: AppSettings::Access,
        heading: "GitHub CLI",
        title: "Where gh is",
        help: "Leave empty to let Oxel find it.",
        key: &["gh", "path"],
        file_key: "gh.path",
        default_text: "Auto-detect",
        is_changed: |s| !s.gh.path.is_empty(),
    },
];

/// Keys in `settings::TEMPLATE` that are edited outside single setting rows, with reasons.
#[cfg(test)]
const TEMPLATE_EXCEPTIONS: &[(&str, &str)] = &[
    ("git.hidden", "Managed from the Clones page via Hide clone."),
    ("keys", "Edited in the Shortcuts section."),
    ("filters", "Edited from the Inbox sidebar."),
    ("searches", "Edited from issue and pull request lists."),
    ("replies", "Edited in the comment editor."),
    ("rules", "Edited on the Inbox rules page."),
];

pub fn by_key(key: &[&str]) -> Option<&'static SettingMeta> {
    CATALOG.iter().find(|m| m.key == key)
}

pub fn changed_count(settings: &Settings) -> usize {
    CATALOG.iter().filter(|m| (m.is_changed)(settings)).count()
}

pub fn matches_setting(meta: &SettingMeta, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let hay = format!("{} {} {} {} {}", meta.section.name(), meta.heading, meta.title, meta.help, meta.file_key)
        .to_lowercase();
    q.split_whitespace().all(|word| hay.contains(word))
}

pub fn matches_section(meta: &SectionMeta, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return false;
    }
    let hay = format!("{} {} {}", meta.section.name(), meta.headings.join(" "), meta.description).to_lowercase();
    q.split_whitespace().all(|word| hay.contains(word))
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    /// Extracts every top-level / table-scoped key name from `settings::TEMPLATE`.
    fn template_keys() -> Vec<String> {
        let mut keys = Vec::new();
        let mut table = String::new();
        for raw in settings::TEMPLATE.lines() {
            if raw.starts_with("##") {
                continue;
            }
            let line = raw.strip_prefix("# ").unwrap_or(raw).trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("[[")
                && let Some(name) = rest.split("]]").next()
            {
                let root = name.split('.').next().unwrap_or(name).trim().to_string();
                if !keys.contains(&root) {
                    keys.push(root);
                }
                table = "[[array]]".into();
                continue;
            }
            if let Some(rest) = line.strip_prefix('[')
                && let Some(name) = rest.split(']').next()
            {
                let name = name.trim();
                if name.starts_with("rules.") {
                    table = "[[array]]".into();
                } else {
                    table = name.to_string();
                }
                continue;
            }
            if table == "[[array]]" {
                continue;
            }
            if let Some((k, _)) = line.split_once('=') {
                let k = k.trim().trim_matches('"');
                if matches!(table.as_str(), "keys" | "filters" | "searches" | "replies") {
                    if !keys.contains(&table) {
                        keys.push(table.clone());
                    }
                } else if table.is_empty() {
                    keys.push(k.to_string());
                } else {
                    keys.push(format!("{table}.{k}"));
                }
            }
        }
        keys
    }

    #[test]
    fn every_template_key_is_in_catalog_or_exceptions() {
        let mut missing = Vec::new();
        for key in template_keys() {
            let in_catalog = CATALOG.iter().any(|m| m.file_key == key);
            let in_exceptions = TEMPLATE_EXCEPTIONS.iter().any(|(k, _)| *k == key);
            if !in_catalog && !in_exceptions {
                missing.push(key);
            }
        }
        assert!(missing.is_empty(), "TEMPLATE keys missing from settings catalog: {missing:?}");
    }

    #[test]
    fn search_matches_by_title_help_section_and_file_key() {
        let tab = by_key(&["diff", "tab_width"]).unwrap();
        assert!(matches_setting(tab, "diff.tab_width"));
        assert!(matches_setting(tab, "Tab width"));
        assert!(matches_setting(tab, "Pull requests spaces"));
        assert!(!matches_setting(tab, "alerts"));

        let diag = NON_ROW_SECTIONS.iter().find(|s| s.section == AppSettings::Diagnostics).unwrap();
        assert!(matches_section(diag, "crash reports"));
        assert!(matches_section(diag, "diagnostics"));

        let deps = NON_ROW_SECTIONS.iter().find(|s| s.section == AppSettings::Dependencies).unwrap();
        assert!(matches_section(deps, "git lfs"));
        assert!(matches_section(deps, "gh"));
        assert!(matches_section(deps, "dependencies"));
    }

    #[test]
    fn wrong_values_count_as_unchanged() {
        let (s, probs) = Settings::parse("[diff]\ntab_width = 99\n");
        assert!(!probs.is_empty());
        assert_eq!(changed_count(&s), 0);
    }
}
