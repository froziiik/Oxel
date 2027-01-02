//! One module per GitHub page. Draws from the store, never from the network.

mod actions;
mod agents;
mod ahead;
mod aim;
mod autolink;
mod bits;
mod branch_rules;
mod cards;
mod code;
mod codespaces;
mod content;
pub use content::markdown_link;
mod create;
pub mod desktop_alert;
mod diff_look;
mod discussions;
mod document;
mod drafts_page;
mod editor;
mod embed;
mod explore;
mod files;
mod find;
mod find_all;
mod gists;
mod help;
pub mod history;
mod home;
mod hub;
mod inbox;
mod insights;
mod issue_document;
mod milestones;
mod rules_page;
mod waiting;
mod watching;
pub use milestones::MilestonesPage;
mod labels;
mod leave;
pub use labels::LabelsPage;
mod export;
mod local;
mod many;
mod nav;
mod org;
pub use org::TeamPage;
mod seek;
pub use seek::{SeekPage, Sought};
pub mod local_search;
pub mod merge_queue;
pub use merge_queue::MergeQueuePage;
pub mod pace;
mod packages;
mod page;
mod patch;
#[cfg(test)]
mod peek_checks;
mod picker;
mod profile;
mod project;
mod query;
mod refused;
pub mod releases;
mod repo_list;
mod repo_settings;
pub mod repos;
pub mod review_queue;
mod route;
pub mod rules;
mod saved;
pub mod saved_news;
mod search;
mod security;
mod settings_page;
mod shape;
#[cfg(test)]
mod shape_checks;
#[cfg(test)]
mod shape_more_checks;
pub mod shortcut_rules;
mod sign_in;
mod similar;
#[cfg(test)]
mod similar_checks;
pub mod terminal;
mod terms;
mod thread;
pub mod updates;
mod wiki;

pub use actions::{
    ActionsPage, ArtifactPage, CachesPage, CompareRunsPage, RunPage, StartersPage, WatchedRun, watch_run, watched_runs,
};
pub use agents::{
    AgentsPage, AutomationPage, AutomationsPage, NewAutomationPage, NewSpacePage, SpacePage, SpacesPage, TaskPage,
};
pub use bits::link_menu;
pub use cards::{cards, pointed_route};
pub use code::{
    ActivityPage, BlamePage, BranchesPage, CodePage, CodeSearchPage, CommitPage, CommitsPage, ComparePage,
    DeploymentsPage, NamedSymbol, PeoplePage, TagsPage, best_symbols, symbols_in_clone, symbols_in_file,
};
pub use codespaces::{CodespacesPage, new_codespace};
pub use create::{NewIssuePage, NewPullPage};
pub use discussions::{DiscussionPage, DiscussionsPage, NewDiscussionPage};
pub use drafts_page::DraftsPage;
pub use editor::{
    Bold as EditorBold, Code as EditorCode, Italic as EditorItalic, Link as EditorLink, Outside as EditorOutside,
    PastePlain as EditorPastePlain, Quote as EditorQuote,
};
pub use explore::{ExplorePage, TopicPage, TrendingPage};
pub use files::{DeletePage, EditPage, UploadPage};
pub use find::{Next as FindNext, Open as FindOpen, Previous as FindPrevious};
pub use find_all::FindPage;
pub use gists::{GistForm, GistPage, GistsPage, new_gist_with};
pub use help::{HelpPage, HelpTopic};
pub use history::HistoryPage;
pub use home::{HomePage, Search as SearchFromHome};
pub use hub::{
    CloneGone, CloneInfo, ClonesChanged, How, Hub, IssueMoved, LinkContextMenu, LinkPreview, Open, RepoMoved,
    SettingsChanged, avatar, hub, is_avatar_url, open_link, picture, try_hub,
};
pub use inbox::{FocusDone, FocusNext, FocusSnooze, FocusStep, InboxView, focus_bar, page_of};
pub use insights::InsightsPage;
pub use issue_document::IssueDocumentPage;
pub use leave::{Gap, leave, outside};
pub use local::{ClonesPage, LocalPage};
pub use nav::page_nav;
pub use packages::{PackageList, PackagePage};
pub use page::{AnyPage, Page, PageAction};
pub use profile::{ProfilePage, active_status, open_status_dialog};
pub use project::{ProjectArchivePage, ProjectFieldsPage, ProjectList, ProjectPage, ProjectSettingsPage};
pub use releases::{EditReleasePage, ReleasesPage};
pub use repo_list::RepoList;
pub use repos::{ForksPage, ImportPage, NewRepoPage, PublishPage};
pub use route::{
    AppSettings, GistTab, InsightsTab, MY_ISSUES, MY_PULLS, Mark, Place, ProfileTab, PullTab, Route, Section,
    SecurityTab, SettingsTab, TeamTab,
};
pub use rules_page::{RuleForm, RulesPage};
pub use waiting::WaitingPage;
pub use watching::WatchingPage;
pub use wiki::{WikiEditPage, WikiHistoryPage, WikiPage};

pub use repo_settings::RepoSettingsPage;
pub use search::SearchView;
pub use security::{
    AdvisoryDatabasePage, AdvisoryFormPage, AdvisoryPage, AlertPage, KnownAdvisoryPage, MyAlertsPage, SecurityPage,
};
pub use settings_page::SettingsPage;
pub use sign_in::{SignInAgain, SignInView, SignedIn};
pub use thread::{ThreadPage, state_icon};

pub mod keys;
pub use keys::{bind_keys, bind_keys_filtered};
