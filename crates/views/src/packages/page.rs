//! Installation, version history and the repository's README.
use super::{Requests, fate, install, permission, refused_scope, repository, tidy};
use crate::{
    Gap, Page, Route,
    bits::{has_profile, heading, hstack, leads_to, page_column, page_room, subheading, tag, vstack},
    cards::{self, Subject},
    content::{Draw, Fold, OnFold},
    hub, outside, refused,
};
use github::packages::{Package, PackageKind, PackageVersion};
use gpui_kit::{prelude::*, *};
use render::{html::Block, links::FilePlace};
use std::{collections::HashSet, rc::Rc};
use store::Change;
use sync::{
    Priority, code,
    package_fate::{self, PackageFate},
    packages::{self, Owner, PackageAt},
};
use ui::{ActiveLook, Button, ButtonVariants, Octicon, Selectable, color, time};

pub struct PackagePage {
    account: u64,
    login: String,
    repo: Option<String>,
    at: PackageAt,
    requests: Requests,
    package: Option<Rc<Package>>,
    pub(super) versions: Vec<PackageVersion>,
    /// Versions that can be restored.
    deleted: Vec<PackageVersion>,
    /// Oxel deleted the whole package, and GitHub still keeps it.
    gone: bool,
    /// Versions are being tidied up, and this page redraws meanwhile.
    watching: bool,
    filter: &'static str,
    shown: Vec<usize>,
    readme: Vec<Block>,
    readme_source: Option<(String, u64)>,
    folds: HashSet<Fold>,
    list: ListState,
    focus: FocusHandle,
}

impl PackagePage {
    pub fn new(
        account: u64,
        login: String,
        repo: Option<String>,
        kind: PackageKind,
        name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&hub(cx).clone(), |this: &mut Self, _, change: &Change, cx| match change {
            Change::Page(id, key) if *id == this.account && this.requests.keys.contains(key) => this.reload(cx),
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();
        let at = PackageAt { owner: Owner::User(login.clone()), kind, name };
        let mut this = Self {
            account,
            login,
            repo,
            at,
            requests: Requests::default(),
            package: None,
            versions: vec![],
            deleted: vec![],
            gone: false,
            watching: false,
            filter: "All",
            shown: vec![],
            readme: vec![],
            readme_source: None,
            folds: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, px(500.)),
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let account = self.account;
        let Some(owner) = self.requests.owner(account, &self.login, None, 60, cx) else { return };
        self.at.owner = owner;
        let hub = hub(cx).read(cx);
        let package = packages::package(&self.at);
        let versions = packages::versions(&self.at);
        if [&package, &versions].iter().any(|w| refused_scope(account, &w.key(), cx)) {
            self.requests.denied = true;
            return;
        }
        for want in [&package, &versions] {
            self.requests.ask(account, want.clone(), Priority::Now, 30, cx)
        }
        self.package = hub.saved(account, &package);
        if self.package.is_none() {
            self.requests.missing(account, &package, &self.at.name, cx)
        }
        self.versions = hub.store.list(account, &versions.key()).ok().flatten().unwrap_or_else(|| {
            self.requests.missing(account, &versions, "Versions", cx);
            vec![]
        });
        self.versions.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        self.gone = package_fate::deleted_packages(&hub.store, account).iter().any(|gone| gone.at == self.at);
        self.deleted.clear();
        if let Some(want) = packages::deleted_versions(&self.at) {
            self.requests.ask(account, want.clone(), Priority::Now, 30, cx);
            // Only who may delete sees these. For everybody else there's nothing to say about them.
            self.deleted = hub.store.list(account, &want.key()).ok().flatten().unwrap_or_default();
            self.deleted.sort_by(|a, b| b.deleted_at.cmp(&a.deleted_at));
        }
        let mut readme_changed = false;
        if let Some(repo) = self.package.as_ref().and_then(|p| p.repository.as_ref()) {
            let want = code::readme(&repo.full_name, "");
            self.requests.ask(account, want.clone(), Priority::Now, 60, cx);
            let key = want.key();
            let saved = hub.store.page(account, &key).ok().flatten();
            let next_source = saved.as_ref().map(|page| {
                use std::hash::{DefaultHasher, Hash, Hasher};
                let mut h = DefaultHasher::new();
                page.body.hash(&mut h);
                (key.clone(), h.finish())
            });
            if next_source != self.readme_source {
                self.readme_source = next_source;
                let place = FilePlace::new(&repo.full_name, "", "README.md");
                self.readme = saved.map(|page| render::html::parse_at(&page.body, Some(&place))).unwrap_or_default();
                readme_changed = true;
            }
        } else if !self.readme.is_empty() {
            self.readme.clear();
            self.readme_source = None;
            readme_changed = true;
        }
        self.arrange(readme_changed);
        self.watch(cx);
    }

    /// Follows tidying up, whoever started it.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let run = hub(cx).read(cx).engine.tidying(self.account);
        if !self.watching && run.is_some_and(|run| run.at == self.at && run.end.is_none()) {
            self.watching = true;
            tidy::watch(self.account, cx, |this| this.watching = false);
        }
    }

    fn listed(&self) -> &[PackageVersion] {
        if self.filter == "Deleted" { &self.deleted } else { &self.versions }
    }

    fn arrange(&mut self, readme_changed: bool) {
        let shown: Vec<usize> = self
            .listed()
            .iter()
            .enumerate()
            .filter(|(_, v)| match self.filter {
                "Tagged" => v.tags().is_some_and(|t| !t.is_empty()),
                "Untagged" => v.tags().is_some_and(|t| t.is_empty()),
                _ => true,
            })
            .map(|(i, _)| i)
            .collect();
        let old_count = self.list.item_count();
        let new_count = 2 + shown.len() + self.readme.len();
        let versions_changed = shown != self.shown;
        self.shown = shown;
        if old_count == 0 {
            self.list.reset(new_count);
        } else if versions_changed || readme_changed || old_count != new_count {
            let prefix = if versions_changed { 1 } else { 1 + self.shown.len() };
            let prefix = prefix.min(old_count).min(new_count);
            self.list.splice(prefix..old_count, new_count - prefix);
        }
    }

    fn details(&self, p: &Package, cx: &Context<Self>) -> Div {
        let mut details = vstack(10.)
            .py(px(24.))
            .child(subheading("Details"))
            .child(format!("Updated {}", time::ago(&p.updated_at, time::now())))
            .child(format!("Versions · {}", p.version_count))
            .child(format!("Visibility · {}", visibility_name(&p.visibility)))
            .children(repository(self.account, p, cx));
        if p.html_url.starts_with("https://github.com/") {
            details = details.child(outside(
                "package-settings",
                "Package settings",
                Gap::Access,
                format!("{}/settings", p.html_url.trim_end_matches('/')),
            ));
        }
        if self.may_change() {
            let delete = Button::new("package-delete").danger().label("Delete package");
            details = details.child(delete.on_click(cx.listener(|this, _, window, cx| {
                this.decide(PackageFate::Delete { version: None }, String::new(), window, cx);
            })));
        }
        details
    }

    /// GitHub doesn't say who may delete. What belongs to another person is certain, the rest it refuses.
    fn may_change(&self) -> bool {
        !self.gone && package_fate::can_restore(&self.at.owner)
    }

    fn decide(&self, fate: PackageFate, version: String, window: &mut Window, cx: &mut App) {
        let url = self.package.as_ref().map(|p| p.html_url.clone()).unwrap_or_default();
        fate::open(self.account, self.at.clone(), fate, version, url, window, cx);
    }

    fn head(&self, p: &Package, cx: &Context<Self>) -> Div {
        let colors = cx.palette();
        let owner = leads_to(div().id("owner"), self.account, Route::profile(&self.login))
            .text_color(color(colors.fg_link))
            .child(self.login.clone());
        let owner = if has_profile(&self.login) {
            cards::pointed(owner, self.account, Subject::Person { login: self.login.clone() })
        } else {
            owner
        };
        let mut head = vstack(14.)
            .py(px(20.))
            .child(hstack(8.).flex_wrap().child(heading(p.name.clone())).child(p.package_type.name()).child(tag(
                visibility_name(&p.visibility),
                colors.fg_muted,
                colors.border_default,
            )))
            .child(hstack(12.).flex_wrap().child(owner).children(repository(self.account, p, cx)));
        let repo = p
            .repository
            .as_ref()
            .and_then(|r| r.full_name.split_once('/'))
            .map(|(_, name)| name)
            .or(self.repo.as_deref());
        if self.gone {
            let words = format!(
                "You deleted this package. It can be restored for {} days after that.",
                package_fate::KEPT_DAYS
            );
            let back = Button::new("package-restore").primary().label("Restore package");
            let back = back.on_click(cx.listener(|this, _, window, cx| {
                this.decide(PackageFate::Restore { version: None }, String::new(), window, cx);
            }));
            return head.child(hstack(12.).flex_wrap().child(words).child(back));
        }
        let commands = install::commands(self.at.kind, &self.login, repo, &p.name, &self.versions);
        if !commands.is_empty() {
            head = head.child(subheading("Install"))
        }
        for (i, command) in commands.into_iter().enumerate() {
            if i == 1 {
                head = head.child(if self.at.kind == PackageKind::Npm { "package.json" } else { "Gemfile" })
            }
            head = head.child(
                hstack(8.)
                    .p(px(12.))
                    .rounded(px(6.))
                    .bg(color(colors.bg_muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(13.))
                            .child(command.clone()),
                    )
                    .child(refused::copy_command(("install", i), command).label("Copy")),
            );
        }
        let mut bar = hstack(8.).flex_wrap().child(subheading("Versions"));
        let image = self.at.kind == PackageKind::Container;
        let bin = !self.deleted.is_empty() || self.filter == "Deleted";
        let filters = [("All", image || bin), ("Tagged", image), ("Untagged", image), ("Deleted", bin)];
        for (filter, _) in filters.into_iter().filter(|(_, shown)| *shown) {
            bar = bar.child(Button::new(filter).small().label(filter).selected(self.filter == filter).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.filter = filter;
                    this.arrange(false);
                    cx.notify();
                }),
            ));
        }
        let loose = self.versions.iter().any(|v| v.tags().is_some_and(<[String]>::is_empty));
        if image && loose && self.may_change() {
            let tidy = Button::new("package-tidy").small().label("Tidy up…");
            bar = bar.child(div().flex_1()).child(tidy.on_click(cx.listener(|this, _, window, cx| {
                tidy::open(this.account, this.at.clone(), this.versions.clone(), window, cx);
            })));
        }
        head = head
            .child(bar)
            .children(tidy::progress(self.account, &self.at, cx))
            .children(self.requests.errors.iter().cloned());
        if self.requests.loading {
            head = head.child("Loading versions…")
        } else if self.shown.is_empty() && self.requests.errors.is_empty() {
            head = head.child(if self.filter == "Deleted" {
                "No version that could be restored."
            } else if self.versions.is_empty() {
                "No versions published."
            } else {
                "No versions match this filter."
            })
        }
        head
    }

    fn version(&self, v: &PackageVersion, cx: &Context<Self>) -> Div {
        let p = cx.palette();
        let mut row = hstack(8.).flex_wrap().py(px(14.)).border_t_1().border_color(color(p.border_muted));
        for t in v.tags().unwrap_or_default() {
            row = row.child(tag(t.clone(), p.fg_link, p.border_default))
        }
        if let Some(hash) = v.name.strip_prefix("sha256:") {
            row = row.child(format!("sha256:{}…", hash.chars().take(12).collect::<String>())).child(copy_digest(v));
        } else {
            row = row.child(v.name.clone())
        }
        let deleted = self.filter == "Deleted";
        let when = match &v.deleted_at {
            Some(when) if deleted => format!("deleted {}", time::ago(when, time::now())),
            _ => time::ago(&v.created_at, time::now()),
        };
        let row = row.child(div().flex_1()).child(div().text_color(color(p.fg_muted)).text_size(px(12.)).child(when));
        if !self.may_change() {
            return row;
        }
        let (id, name) = (v.id, called(v));
        row.child(if deleted {
            let label = format!("Restore {name}");
            Button::new(("version-restore", id)).small().label("Restore").accessibility_label(label).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.decide(PackageFate::Restore { version: Some(id) }, name.clone(), window, cx);
                }),
            )
        } else {
            let label = format!("Delete {name}");
            Button::new(("version-delete", id)).icon(Octicon::Trash).ghost().accessibility_label(label).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.decide(PackageFate::Delete { version: Some(id) }, name.clone(), window, cx);
                }),
            )
        })
    }

    fn row(&self, i: usize, width: f32, wide: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(p) = &self.package else { return div() };
        if i == 0 {
            return self.head(p, cx).w(px(width));
        }
        if let Some(index) = self.shown.get(i - 1) {
            return self.version(&self.listed()[*index], cx).w(px(width));
        }
        let i = i - 1 - self.shown.len();
        if i == 0 {
            return vstack(12.)
                .when(!wide, |d| d.child(self.details(p, cx)))
                .when(!self.readme.is_empty(), |d| d.py(px(16.)).child(subheading("README")));
        }
        let b = i - 1;
        let view = cx.weak_entity();
        let fold: OnFold = Rc::new(move |fold, _, cx| {
            let _ = view.update(cx, |this, cx| {
                if !this.folds.remove(&fold) {
                    this.folds.insert(fold);
                }
                this.list.remeasure();
                cx.notify();
            });
        });
        let mut draw = Draw::new(self.account, 2, &self.folds, fold, width).document().at(b, b as u64);
        vstack(0.).pb(px(16.)).child(draw.block(&self.readme[b], Some(window), cx))
    }
}

fn copy_digest(v: &PackageVersion) -> Button {
    let digest = v.name.clone();
    let button = Button::new(("digest", v.id)).icon(Octicon::Copy).small().ghost();
    button.accessibility_label("Copy digest").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(digest.clone()));
    })
}

fn visibility_name(visibility: &str) -> &str {
    match visibility {
        "public" => "Public",
        "private" => "Private",
        "internal" => "Internal",
        other => other,
    }
}

/// What the dialog calls a version: its tags, its number, or the start of its digest.
fn called(v: &PackageVersion) -> String {
    match v.tags() {
        Some(tags) if !tags.is_empty() => format!("the version tagged {}", tags.join(", ")),
        _ if v.name.starts_with("sha256:") => {
            format!("the untagged version {}…", v.name.chars().take(19).collect::<String>())
        }
        _ => format!("version {}", v.name),
    }
}

impl Focusable for PackagePage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Page for PackagePage {
    fn title(&self, _: &App) -> SharedString {
        self.at.name.clone().into()
    }
    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Package, cx.palette().fg_muted)
    }
}
impl Render for PackagePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = page_column(window).h_full().flex().gap(px(32.)).track_focus(&self.focus);
        if self.requests.denied {
            return root.child(permission());
        }
        let Some(p) = &self.package else {
            return root.child(
                vstack(12.)
                    .p(px(24.))
                    .child(if self.requests.errors.is_empty() {
                        "Loading package…"
                    } else {
                        "Could not load this package."
                    })
                    .children(self.requests.errors.iter().cloned()),
            );
        };
        let width = page_room(window);
        let wide = width > 840.;
        let width = if wide { width - 288. } else { width };
        let view = cx.entity();
        let rows = list(self.list.clone(), move |i, window, cx| {
            view.update(cx, |this, cx| this.row(i, width, wide, window, cx).into_any_element())
        })
        .w(px(width))
        .h_full();
        root.child(rows).when(wide, |d| d.child(self.details(p, cx).w(px(256.))))
    }
}
