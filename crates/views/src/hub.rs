//! What every page shares: the store, the sync engine, and a way to open other pages.

use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use git::Repo;
use github::{
    models::Repository,
    profile::{RepoHead, RepoHeadAnswer},
};
use gpui_kit::{prelude::*, *};
use serde::de::DeserializeOwned;
use settings::{Settings, SettingsError, SettingsFile};
use store::{Account, Change, Store};
use sync::{Engine, Priority, Want, profile as wants};
use ui::{ActiveLook, color};

use crate::{
    local::util::scan_roots,
    route::{Place, Route},
};

/// Summary of a local git clone discovered on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneInfo {
    pub path: PathBuf,
    pub name: String,
    pub github: Option<String>,
    pub branch: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub changes: usize,
}

pub struct Hub {
    pub(crate) rounds: HashMap<u64, crate::review_queue::Round>,
    pub store: Arc<Store>,
    pub engine: Arc<Engine>,
    /// The page on screen, `None` while the window can't be seen.
    pub(crate) front: Option<EntityId>,
    pub settings: Settings,
    pub history_generation: u64,
    /// What is wrong with the settings file, in words for the user.
    pub settings_problems: Vec<String>,
    pub settings_file: SettingsFile,
    /// Signed-in accounts, in the user's order.
    pub accounts: Vec<Account>,
    /// The account whose inbox shows. `None` shows all of them.
    pub scope: Option<u64>,
    /// Local git clones found on this Mac.
    pub clones: Vec<CloneInfo>,
    pub clones_scanning: bool,
    pub(crate) pushed_resolutions: Vec<(git::PullTarget, PathBuf, String)>,
    pub(crate) blocked_tree: Option<PathBuf>,
    /// Optional repository URL to pre-fill when opening the Clones page clone form.
    pub clone_prefill: Option<String>,
    /// The threads that Focus goes through, while it does.
    pub(crate) focusing: Option<crate::inbox::Focusing>,
    /// Files that were dropped on a repository, for the upload page that opens for them.
    pub dropped: Vec<PathBuf>,
    /// Room for work in progress, such as a repository on its way from one server to another.
    pub scratch: PathBuf,
    /// Waits a moment before fetching what the user points at.
    preload: Option<Task<()>>,
    scan_clones: Option<Task<()>>,
    /// Saved answers that something draws on every frame, already read. `None` if there is none.
    parsed: RefCell<Parsed>,
}

type Parsed = HashMap<(u64, String, TypeId), Option<Rc<dyn Any>>>;

/// How to get to another page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// In the tab the user is in, as a click on a link does.
    Here,
    /// In the tab that already shows it, or a new one.
    Tab,
    /// In a new tab, staying where the user is. For Cmd-click.
    Background,
    /// In place of this page, which can't be gone back to.
    Replace,
}

/// Something wants another page.
#[derive(Debug, Clone)]
pub struct Open {
    pub place: Place,
    pub how: How,
}

/// A clone on this Mac is gone.
#[derive(Debug, Clone)]
pub struct CloneGone(pub PathBuf);

/// A repository has another name or owner, or without `to` is gone.
#[derive(Debug, Clone)]
pub struct RepoMoved {
    pub from: String,
    pub to: Option<String>,
}

/// An issue is in another repository now, with another number.
#[derive(Debug, Clone)]
pub struct IssueMoved {
    pub from: (String, u64),
    pub to: (String, u64),
}

/// The settings file changed, here or in an editor.
pub struct SettingsChanged;

/// The list of local clones changed.
pub struct ClonesChanged;

impl EventEmitter<SettingsChanged> for Hub {}
impl EventEmitter<ClonesChanged> for Hub {}
impl EventEmitter<Change> for Hub {}
pub struct LinkPreview {
    pub window: WindowId,
    pub url: String,
    pub hovered: bool,
}
impl EventEmitter<LinkPreview> for Hub {}
pub struct LinkContextMenu {
    pub window: WindowId,
    pub account: u64,
    pub route: Route,
    pub position: Point<Pixels>,
}
impl EventEmitter<LinkContextMenu> for Hub {}
impl EventEmitter<Open> for Hub {}
impl EventEmitter<CloneGone> for Hub {}
impl EventEmitter<RepoMoved> for Hub {}
impl EventEmitter<IssueMoved> for Hub {}

struct Shared(Entity<Hub>);
impl Global for Shared {}

pub fn hub(cx: &App) -> &Entity<Hub> {
    &cx.global::<Shared>().0
}

pub fn try_hub(cx: &App) -> Option<&Entity<Hub>> {
    cx.try_global::<Shared>().map(|shared| &shared.0)
}

impl Hub {
    pub fn install(store: Arc<Store>, engine: Arc<Engine>, settings_file: SettingsFile, cx: &mut App) -> Entity<Self> {
        let accounts = store.accounts().unwrap_or_default();
        let changes = store.changes();
        let hub = cx.new(|cx| {
            let mut hub = Self {
                store,
                engine,
                front: None,
                settings: Settings::default(),
                history_generation: 0,
                settings_problems: vec![],
                settings_file,
                rounds: HashMap::new(),
                accounts,
                scope: None,
                clones: vec![],
                clones_scanning: false,
                clone_prefill: None,
                pushed_resolutions: vec![],
                blocked_tree: None,
                focusing: None,
                // A script can't drop files on a window.
                dropped: std::env::var_os("OXEL_DROP").map_or(vec![], |all| std::env::split_paths(&all).collect()),
                scratch: std::env::temp_dir().join("oxel-scratch"),
                preload: None,
                scan_clones: None,
                parsed: RefCell::default(),
            };
            hub.reload_settings();
            hub.keep_earlier_diff_choices();
            Self::look_for_updates(cx);
            // Once the window is up: looking through folders can wait.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |hub: &mut Self, cx| hub.refresh_clones(cx));
            })
            .detach();
            hub
        });
        cx.set_global(Shared(hub.clone()));
        crate::pace::follow_sleep(cx);
        cx.spawn({
            let hub = hub.downgrade();
            async move |cx| {
                while let Ok(first) = changes.recv().await {
                    // Sync writes in bursts. Handle what piled up in one go, each change once.
                    let mut batch = vec![first];
                    while let Ok(more) = changes.try_recv() {
                        if !batch.contains(&more) {
                            batch.push(more);
                        }
                    }
                    let alive = hub.update(cx, |hub, cx| {
                        for change in batch {
                            match &change {
                                Change::Accounts => hub.reload_accounts(),
                                Change::Page(account, key) => {
                                    let page_of = |k: &str| {
                                        k.strip_prefix(&**key).is_some_and(|n| n.is_empty() || n.starts_with('#'))
                                    };
                                    hub.parsed.get_mut().retain(|(a, k, _), _| a != account || !page_of(k));
                                    hub.review_changed(*account, key, cx);
                                    if let Some(repo) = crate::autolink::repo_of_key(key) {
                                        crate::autolink::ask(hub, *account, repo);
                                    }
                                }
                                _ => {}
                            }
                            cx.emit(change);
                        }
                        cx.notify();
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            }
        })
        .detach();
        hub
    }

    /// How diffs and profiles look was once only remembered, not a setting. Moves those choices to the settings file, once.
    fn keep_earlier_diff_choices(&mut self) {
        let was_on = |key| self.store.setting::<bool>(key).ok().flatten() == Some(true);
        let mut moved = false;
        for (key, path, value) in [
            ("split_diff", &["diff", "view"][..], settings::Value::from("split")),
            ("diff_without_whitespace", &["diff", "hide_whitespace"][..], settings::Value::from(true)),
            ("profile.hide_overview", &["profile", "show_overview"][..], settings::Value::from(false)),
            ("wrap_lines", &["code", "wrap_lines"][..], settings::Value::from(true)),
        ] {
            if was_on(key) && self.settings_file.edit(path, value).is_ok() {
                let _ = self.store.set_setting(key, &false);
                moved = true;
            }
        }
        if self.store.setting::<bool>("diff_marks").ok().flatten() == Some(false)
            && self.settings_file.edit(&["diff", "check_marks"], settings::Value::from(false)).is_ok()
        {
            let _ = self.store.forget_setting("diff_marks");
            moved = true;
        }
        if moved {
            self.reload_settings();
        }
    }

    pub fn reload_settings(&mut self) {
        let (settings, problems) = self.settings_file.current();
        ui::time::set_full_dates(settings.dates == settings::Dates::Full);
        ui::time::set_twelve_hour(settings.time_format == settings::TimeFormat::Twelve);
        ui::set_animate_images(settings.view.animate_images);
        crate::bits::set_page_width(settings.view.width);
        if self.settings.history.record != settings.history.record {
            self.history_generation = self.history_generation.saturating_add(1);
        }
        self.settings = settings;
        self.settings_problems = problems.iter().map(|p| format!("Line {}: {}", p.line, p.message)).collect();
    }

    /// Changes one value in the settings file. Everything follows from the file, so an edit
    /// made here and one made in an editor work the same.
    pub fn set(&mut self, key: &[&str], value: impl Into<settings::Value>, cx: &mut Context<Self>) {
        self.change_settings(|file| file.edit(key, value), cx);
    }

    pub(crate) fn try_change_settings(
        &mut self,
        change: impl FnOnce(&SettingsFile) -> Result<(), SettingsError>,
        cx: &mut Context<Self>,
    ) -> Result<(), SettingsError> {
        change(&self.settings_file)?;
        self.reload_settings();
        cx.emit(SettingsChanged);
        cx.notify();
        Ok(())
    }

    pub fn change_settings(
        &mut self,
        change: impl FnOnce(&SettingsFile) -> Result<(), SettingsError>,
        cx: &mut Context<Self>,
    ) {
        match change(&self.settings_file) {
            Ok(()) => self.reload_settings(),
            Err(e) => self.settings_problems = vec![e.to_string()],
        }
        cx.emit(SettingsChanged);
        cx.notify();
    }

    /// Cancels any pending pointer-hover prefetch timer when the pointer leaves a link.
    pub fn cancel_preload(&mut self) {
        self.preload = None;
    }

    /// Fetches a page the user points at or selected, unless they move on at once.
    pub fn preload(&mut self, account: u64, route: &Route, cx: &mut Context<Self>) {
        if !self.settings.view.load_on_point {
            return;
        }
        let page = route.clone().split().0;
        let wants = match &page {
            Route::Pull { repo, number, .. } => sync::wants::thread(repo, *number, true),
            Route::Issue { repo, number } => sync::wants::thread(repo, *number, false),
            Route::Repo(repo) => {
                let rev = self.default_branch(account, repo).unwrap_or_else(|| "HEAD".into());
                vec![
                    sync::code::repository(repo),
                    sync::code::contents(repo, &rev, ""),
                    sync::code::tree(repo, &rev, true),
                    sync::code::commits(repo, &rev, "", 1),
                    sync::code::readme(repo, &rev),
                ]
            }
            _ => return,
        };
        let engine = self.engine.clone();
        self.preload = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            cx.background_executor().spawn(async move { engine.prefetch_point(account, wants) }).await;
        }));
    }

    fn reload_accounts(&mut self) {
        self.accounts = self.store.accounts().unwrap_or_default();
        self.parsed.get_mut().clear();
        if self.scope.is_some_and(|s| !self.accounts.iter().any(|a| a.id == s)) {
            self.scope = None;
        }
    }

    /// The account to act as where only one makes sense.
    pub fn main_account(&self) -> Option<&Account> {
        self.accounts.iter().find(|a| Some(a.id) == self.scope).or(self.accounts.first())
    }

    pub fn account(&self, id: u64) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// Follows a link. `background` is for Cmd-click.
    pub fn open(&self, account: u64, route: Route, background: bool, cx: &mut Context<Self>) {
        let how = if background { How::Background } else { How::Here };
        cx.emit(Open { place: Place { account, route }, how });
    }

    pub fn open_as(&self, how: How, account: u64, route: Route, cx: &mut Context<Self>) {
        cx.emit(Open { place: Place { account, route }, how });
    }

    /// A saved answer, read once until it changes.
    pub fn saved<T: DeserializeOwned + 'static>(&self, account: u64, want: &Want) -> Option<Rc<T>> {
        let key = want.key();
        let id = (account, key.clone(), TypeId::of::<T>());
        let known = self.parsed.borrow().get(&id).cloned();
        let read = || {
            let page = self.store.page_as::<T>(account, &key).ok().flatten();
            let page = page.map(|page| Rc::new(page) as Rc<dyn Any>);
            let mut parsed = self.parsed.borrow_mut();
            // Enough for every open tab. Reading one again takes a moment, not more.
            if parsed.len() > 200 {
                parsed.clear();
            }
            parsed.insert(id.clone(), page.clone());
            page
        };
        known.unwrap_or_else(read)?.downcast().ok()
    }

    /// The pages of a saved list, as far as they are here. Each is read once until the list changes.
    pub fn saved_pages<T: DeserializeOwned + 'static>(&self, account: u64, list: &Want) -> Vec<Rc<T>> {
        let key = list.key();
        let page = |n: usize| if n == 1 { key.clone() } else { format!("{key}#{n}") };
        (1..).map_while(|n| self.saved(account, &Want::One(page(n)))).collect()
    }

    /// Stars, counts and more of a repository, if they were fetched before.
    pub fn repo_head(&self, account: u64, repo: &str) -> Option<RepoHead> {
        self.saved::<RepoHeadAnswer>(account, &wants::repo_head(repo))?.repository.clone()
    }

    /// Default branch if already known from repository cache, repo head, or the user's repo list.
    pub fn default_branch(&self, account: u64, repo: &str) -> Option<String> {
        if let Some(info) = self.saved::<Repository>(account, &sync::code::repository(repo))
            && !info.default_branch.is_empty()
        {
            return Some(info.default_branch.clone());
        }
        if let Some(head) = self.repo_head(account, repo)
            && let Some(branch) = head.default_branch
            && !branch.name.is_empty()
        {
            return Some(branch.name);
        }
        if let Some(repos) = self.my_repos(account)
            && let Some(found) = repos.iter().find(|r| r.full_name.eq_ignore_ascii_case(repo))
            && !found.default_branch.is_empty()
        {
            return Some(found.default_branch.clone());
        }
        None
    }

    /// Repositories the user works in, the latest first.
    pub fn my_repos(&self, account: u64) -> Option<Rc<Vec<Repository>>> {
        self.saved(account, &wants::my_repos())
    }

    /// Fetches what the header shows around a page.
    pub fn ask_around(&self, place: &Place) {
        if let Some((repo, _)) = place.route.section() {
            self.engine.want(place.account, sync::agents::copilot(&repo), Priority::Background, 24 * 3600);
            crate::autolink::ask(self, place.account, &repo);
            // Says whether there is a tab "Settings".
            self.engine.want(place.account, sync::code::repository(&repo), Priority::Now, 10 * 60);
            self.engine.want(place.account, wants::repo_head(&repo), Priority::Now, 60);
        }
        if let Route::Profile { login, .. } = &place.route {
            self.engine.want(place.account, wants::profile(login), Priority::Now, 60);
        }
    }

    /// Scans configured (or default) clone folders on the background executor.
    pub fn refresh_clones(&mut self, cx: &mut Context<Self>) {
        let configured = self.settings.git.folders.clone();
        self.clones_scanning = true;
        let work = cx.background_spawn(async move {
            let roots = scan_roots(&configured);
            let found = git::find_clones(&roots, 3);
            let mut infos: Vec<CloneInfo> =
                found.into_iter().map(|(path, remotes)| inspect_clone(path, Some(remotes))).collect();
            infos.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.path.cmp(&b.path)));
            infos
        });
        self.scan_clones = Some(cx.spawn(async move |this, cx| {
            let infos = work.await;
            let _ = this.update(cx, |this, cx| {
                this.clones = infos.into_iter().filter(|info| !this.hidden(&info.path)).collect();
                this.clones_scanning = false;
                this.scan_clones = None;
                cx.emit(ClonesChanged);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Adds or updates a single clone in the shared list on the background executor.
    pub fn register_clone(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let work = cx.background_spawn(async move { inspect_clone(path, None) });
        cx.spawn(async move |this, cx| {
            let info = work.await;
            let _ = this.update(cx, |this, cx| this.put_clone(info, cx));
        })
        .detach();
    }

    fn hidden(&self, path: &Path) -> bool {
        self.settings.git.hidden.iter().any(|name| Path::new(name) == path)
    }

    pub fn put_clone(&mut self, info: CloneInfo, cx: &mut Context<Self>) {
        if self.hidden(&info.path) {
            return;
        }
        match self.clones.iter_mut().find(|c| c.path == info.path) {
            Some(known) if *known == info => return,
            Some(known) => *known = info,
            None => {
                self.clones.push(info);
                self.clones.sort_by(|a, b| {
                    a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.path.cmp(&b.path))
                });
            }
        }
        cx.emit(ClonesChanged);
        cx.notify();
    }

    /// Finds a local clone matching a GitHub `"owner/name"` repository.
    pub fn clone_of(&self, repo: &str) -> Option<&CloneInfo> {
        self.clones.iter().find(|c| c.github.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(repo)))
    }

    /// Finds a known local clone by its working tree path.
    pub fn clone_at(&self, path: &Path) -> Option<&CloneInfo> {
        self.clones.iter().find(|c| c.path == path)
    }
}

fn inspect_clone(path: PathBuf, remotes: Option<Vec<git::Remote>>) -> CloneInfo {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.display().to_string());
    let Ok(repo) = Repo::open(&path) else {
        return CloneInfo { path, name, github: None, branch: None, ahead: 0, behind: 0, changes: 0 };
    };
    let remotes = remotes.unwrap_or_else(|| repo.remotes().unwrap_or_default());
    let github = remotes
        .iter()
        .find(|r| r.name == "origin")
        .and_then(|r| r.github.clone())
        .or_else(|| remotes.iter().find_map(|r| r.github.clone()));
    match repo.status() {
        Ok(status) => CloneInfo {
            path,
            name,
            github,
            branch: status.head.branch,
            ahead: status.head.ahead,
            behind: status.head.behind,
            changes: status.files.len(),
        },
        Err(_) => {
            let head = repo.head().ok();
            CloneInfo {
                path,
                name,
                github,
                branch: head.as_ref().and_then(|h| h.branch.clone()),
                ahead: head.as_ref().map_or(0, |h| h.ahead),
                behind: head.as_ref().map_or(0, |h| h.behind),
                changes: 0,
            }
        }
    }
}

/// Opens a link from a comment: here if Oxel has a page for it, else in the browser.
pub fn open_link(account: u64, url: &str, background: bool, cx: &mut App) {
    if let Some(route) = Route::from_url(url) {
        hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
    } else if crate::leave::is_web(url) {
        cx.open_url(url);
    }
}

/// Whether `url` is a fixed-size GitHub avatar image that never changes row heights when decoded.
pub fn is_avatar_url(url: &str) -> bool {
    url.starts_with("https://avatars.githubusercontent.com/")
}

/// A round picture of someone. A plain circle until it has loaded.
pub fn avatar(account: u64, url: &str, size: f32, cx: &App) -> AnyElement {
    picture(account, url, size, size / 2., cx)
}

/// A picture with rounded corners, which organizations have.
pub fn picture(account: u64, url: &str, size: f32, corners: f32, cx: &App) -> AnyElement {
    let base = div().size(px(size)).flex_none().rounded(px(corners)).overflow_hidden();
    let p = cx.palette();
    let placeholder = |d: Div| d.bg(color(p.bg_neutral_muted)).into_any_element();
    if url.is_empty() {
        return placeholder(base);
    }
    // Twice the size, for sharp edges on a Retina display.
    let url = format!("{url}{}s={}", if url.contains('?') { '&' } else { '?' }, (size * 2.) as u32);
    match hub(cx).read(cx).engine.image(account, &url) {
        Some(picture) => base.child(img(picture.file).size_full().rounded(px(corners))).into_any_element(),
        None => placeholder(base),
    }
}
