//! The lists on a profile: repositories, stars and people.

use std::rc::Rc;

use github::{
    profile::{ListAnswer, Person, RepoCard},
    star_lists::StarListItemsAnswer,
};
use gpui_kit::{prelude::*, *};
use sync::profile as wants;
use ui::{ActiveLook, Button, DropdownMenu, Input, Octicon, PopupMenuItem, color, octicon, time};

use super::{FRESH, ProfilePage};
use crate::{
    Route, avatar,
    bits::{has_profile, hstack, language_dot, leads_to, one_line, strong, tag, vstack},
    cards::{self, Subject},
    code::{format_count, state_box_outline},
    hub,
    route::ProfileTab,
};

/// Which repositories of a list to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    All,
    Sources,
    Forks,
    Archived,
    Templates,
}

impl Kind {
    const EVERY: [(Self, &str); 5] = [
        (Self::All, "All"),
        (Self::Sources, "Sources"),
        (Self::Forks, "Forks"),
        (Self::Archived, "Archived"),
        (Self::Templates, "Templates"),
    ];

    fn has(self, repo: &RepoCard) -> bool {
        match self {
            Self::All => true,
            Self::Sources => !repo.is_fork,
            Self::Forks => repo.is_fork,
            Self::Archived => repo.is_archived,
            Self::Templates => repo.is_template,
        }
    }
}

/// Language, stars and forks below a repository's description.
pub fn numbers(account: u64, repo: &RepoCard, id: impl Into<SharedString>, cx: &App) -> Div {
    let p = cx.palette();
    let prefix = id.into();
    let stat = |kind: &'static str, icon, n: u64, what: &'static str, route: Route| {
        let el = hstack(4.)
            .id(SharedString::from(format!("{prefix}-{kind}")))
            .aria_label(format!("{n} {what}"))
            .child(octicon(icon, p.fg_muted))
            .child(format_count(n));
        leads_to(el, account, route).hover(|s| s.text_color(color(p.fg_link)))
    };
    hstack(16.)
        .flex_none()
        .text_size(px(12.))
        .text_color(color(p.fg_muted))
        .children(repo.primary_language.as_ref().map(|l| language_dot(&l.name, l.hex().unwrap_or(p.fg_muted))))
        .children((repo.stargazer_count > 0).then(|| {
            stat("stars", Octicon::Star, repo.stargazer_count, "stars", Route::Stargazers(repo.name_with_owner.clone()))
        }))
        .children((repo.fork_count > 0).then(|| {
            stat("forks", Octicon::RepoForked, repo.fork_count, "forks", Route::Forks(repo.name_with_owner.clone()))
        }))
}

/// Whether what the user typed is in the name or description.
fn matches(repo: &RepoCard, words: &str) -> bool {
    let text = format!("{} {}", repo.name_with_owner, repo.description.as_deref().unwrap_or_default()).to_lowercase();
    words.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

impl ProfilePage {
    pub(super) fn has_filter(&self) -> bool {
        matches!(self.tab, ProfileTab::Repositories | ProfileTab::Stars)
    }

    pub(super) fn read_list(&mut self, cx: &App) {
        let Some(kind) = self.listed() else { return };
        let hub = hub(cx).read(cx);
        (self.repos, self.people, self.next) = (vec![], vec![], None);
        self.loaded = false;
        if self.star_list_slug.is_some() {
            let Some(id) = self.star_list_id.as_deref() else {
                return;
            };
            for cursor in &self.cursors {
                let want = sync::star_lists::list_items(id, cursor.as_deref());
                let Some(answer) = hub.saved::<StarListItemsAnswer>(self.account, &want) else {
                    self.next.clone_from(cursor);
                    return;
                };
                self.loaded = true;
                let Some(node) = &answer.node else { return };
                self.repos.extend(node.items.nodes.iter().flatten().cloned());
                self.next = node.items.page_info.end_cursor.clone().filter(|_| node.items.page_info.has_next_page);
            }
            return;
        }
        for cursor in &self.cursors {
            let want = wants::list(&self.login, kind, cursor.as_deref());
            let Some(answer) = hub.saved::<ListAnswer>(self.account, &want) else {
                // The rest comes after a page that is still on its way.
                self.next.clone_from(cursor);
                return;
            };
            self.loaded = true;
            let Some(owner) = &answer.owner else { return };
            let info = if let Some(repos) = &owner.repos {
                self.repos.extend(repos.nodes.iter().flatten().cloned());
                &repos.page_info
            } else if let Some(people) = &owner.people {
                self.people.extend(people.nodes.iter().flatten().cloned());
                &people.page_info
            } else {
                return;
            };
            self.next = info.end_cursor.clone().filter(|_| info.has_next_page);
        }
        if self.tab == ProfileTab::Overview {
            self.repos.truncate(10);
            self.next = None;
        }
    }

    /// Asks for the next page, once.
    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.next.is_none() || self.cursors.last() == Some(&self.next) {
            return;
        }
        self.cursors.push(self.next.clone());
        self.ask(FRESH, cx);
        // It may be saved from last time.
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = view.update(cx, |this, cx| this.reload(cx));
        });
    }

    /// The repositories that the filters leave, by their place in the list.
    pub(super) fn shown_repos(&self, cx: &App) -> Vec<usize> {
        if !self.has_filter() {
            return (0..self.repos.len()).collect();
        }
        let words = self.filter.read(cx).value();
        let shown = self.repos.iter().enumerate().filter(|(_, repo)| {
            let language = repo.primary_language.as_ref().map(|l| &l.name);
            self.kind.has(repo)
                && (self.language.is_none() || self.language.as_ref() == language)
                && matches(repo, &words)
        });
        shown.map(|(i, _)| i).collect()
    }

    pub(super) fn repo_row(&self, index: usize, cx: &App) -> AnyElement {
        let p = cx.palette();
        let Some(repo) = self.repos.get(index) else { return div().into_any_element() };
        // Stars are someone else's repositories, so their owner is part of the name.
        let name = match self.tab {
            ProfileTab::Stars => repo.name_with_owner.replace('/', " / "),
            _ => repo.name().to_string(),
        };
        let link = div().id(("repo", index)).aria_label(repo.name_with_owner.clone()).min_w_0().truncate();
        let link = cards::pointed(
            leads_to(link, self.account, Route::Repo(repo.name_with_owner.clone()))
                .text_size(px(20.))
                .line_height(px(32.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .child(name),
            self.account,
            Subject::Repo { repo: repo.name_with_owner.clone() },
        );
        let small = || div().text_size(px(12.)).text_color(color(p.fg_muted));
        let parent = repo.parent.as_ref().filter(|_| repo.is_fork).map(|parent| {
            let from = parent.name_with_owner.clone();
            let link = div().id(("parent", index)).aria_label(from.clone()).hover(|s| s.underline());
            let link = cards::pointed(
                leads_to(link, self.account, Route::Repo(from.clone())).child(from.clone()),
                self.account,
                Subject::Repo { repo: from },
            );
            small().flex().gap(px(4.)).child("Forked from").child(link)
        });
        let license = repo.license_info.as_ref().map(|l| l.spdx_id.clone().unwrap_or_else(|| l.name.clone()));
        let license = license.filter(|l| !l.is_empty() && l != "NOASSERTION");
        let updated = repo.pushed_at.as_deref().map(|at| time::ago(at, time::now())).filter(|t| !t.is_empty());
        vstack(4.)
            .py(px(24.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(hstack(8.).child(link).child(tag(repo.visibility(), p.fg_muted, p.border_default)))
            .children(parent)
            .children(
                repo.description
                    .as_deref()
                    .map(one_line)
                    .filter(|d| !d.is_empty())
                    .map(|d| div().pt(px(4.)).max_w(px(620.)).text_color(color(p.fg_muted)).child(d)),
            )
            .child(
                numbers(self.account, repo, format!("profile-repo-{index}"), cx)
                    .pt(px(8.))
                    .children(license.map(|l| hstack(4.).child(octicon(Octicon::Law, p.fg_muted)).child(l)))
                    .children(updated.map(|t| format!("Updated {t}"))),
            )
            .into_any_element()
    }

    pub(super) fn person_row(&self, index: usize, cx: &App) -> AnyElement {
        let p = cx.palette();
        let Some(person) = self.people.get(index) else { return div().into_any_element() };
        let Person { login, name, avatar_url, bio, company, location, .. } = person;
        let some = |text: &Option<String>| text.clone().filter(|t| !t.trim().is_empty());
        let fact = |icon, text: Option<String>| {
            text.map(|t| hstack(4.).min_w_0().child(octicon(icon, p.fg_muted)).child(div().truncate().child(t)))
        };
        let (company, location) = (some(company), some(location));
        let facts = company.is_some() || location.is_some();
        let picture = div().id(("face", index)).aria_label(login.clone()).flex_none();
        let title = hstack(6.)
            .id(("person", index))
            .aria_label(login.clone())
            .hover(|s| s.text_color(color(p.fg_link)))
            .child(div().text_size(px(16.)).child(some(name).unwrap_or_else(|| login.clone())))
            .child(div().text_color(color(p.fg_muted)).child(login.clone()));
        let picture =
            leads_to(picture, self.account, Route::profile(login)).child(avatar(self.account, avatar_url, 48., cx));
        let title = leads_to(title, self.account, Route::profile(login));
        let (picture, title) = if has_profile(login) {
            (
                cards::pointed(picture, self.account, Subject::Person { login: login.clone() }),
                cards::pointed(title, self.account, Subject::Person { login: login.clone() }),
            )
        } else {
            (picture, title)
        };
        div()
            .flex()
            .gap(px(16.))
            .py(px(16.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(picture)
            .child(
                vstack(4.)
                    .flex_1()
                    .min_w_0()
                    .child(div().flex().child(title))
                    .children(some(bio).map(|b| div().text_size(px(12.)).child(b)))
                    .when(facts, |d| {
                        let line = hstack(12.).text_size(px(12.)).text_color(color(p.fg_muted));
                        let company = fact(Octicon::Organization, company);
                        d.child(line.children(company).children(fact(Octicon::Location, location)))
                    }),
            )
            .into_any_element()
    }

    /// The row of filters above a list, or what the list is about.
    pub(super) fn list_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let bar = hstack(8.).flex_none().pt(px(24.)).pb(px(16.)).border_b_1().border_color(color(p.border_default));
        let title = match self.tab {
            ProfileTab::Followers => "Followers",
            ProfileTab::Following => "Following",
            _ => "",
        };
        if !title.is_empty() {
            return bar.text_size(px(16.)).child(strong(title)).into_any_element();
        }
        let view = cx.weak_entity();
        let now = self.kind;
        let kinds = Button::new("kind").label("Type").dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
            for (kind, name) in Kind::EVERY {
                let view = view.clone();
                menu = menu.item(PopupMenuItem::new(name).checked(kind == now).on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.kind = kind;
                        this.arrange(cx);
                    });
                }));
            }
            menu
        });
        let mut names: Vec<_> =
            self.repos.iter().filter_map(|r| r.primary_language.as_ref()).map(|l| l.name.clone()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        let view = cx.weak_entity();
        let now = self.language.clone();
        let languages =
            Button::new("language").label("Language").dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
                for name in std::iter::once(None).chain(names.iter().cloned().map(Some)) {
                    let view = view.clone();
                    let label = name.clone().unwrap_or_else(|| "All".into());
                    menu = menu.item(PopupMenuItem::new(label).checked(name == now).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.language.clone_from(&name);
                            this.arrange(cx);
                        });
                    }));
                }
                menu.scrollable(true)
            });
        bar.child(div().flex_1().min_w_0().child(
            Input::new(&self.filter).prefix(octicon(Octicon::Search, p.fg_muted)).aria_label("Find a repository"),
        ))
        .child(kinds)
        .child(languages)
        .into_any_element()
    }

    /// What to say in place of a list with nothing in it.
    pub(super) fn empty_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = self.listed().filter(|_| self.tab != ProfileTab::Overview)?;
        if !self.rows.is_empty() {
            return None;
        }
        let hub = hub(cx).read(cx);
        let key = if self.star_list_slug.is_some() {
            self.star_list_id
                .as_deref()
                .map(|id| sync::star_lists::list_items(id, None).key())
                .unwrap_or_else(|| sync::star_lists::lists(&self.login).key())
        } else {
            wants::list(&self.login, kind, None).key()
        };
        let mut state = hub.engine.page_state(self.account, &key);
        if self.loaded {
            // What is saved is right until something else arrives.
            state.loading = false;
        }
        let says = match self.tab {
            _ if !self.repos.is_empty() => "No repository matches.",
            ProfileTab::Stars if self.star_list_slug.is_some() => {
                if self.star_lists_loaded && self.star_list_id.is_none() {
                    "This list could not be found."
                } else {
                    "No repositories in this list yet."
                }
            }
            ProfileTab::Repositories => "No public repositories yet.",
            ProfileTab::Stars => "No starred repositories yet.",
            ProfileTab::Followers => "No followers yet.",
            ProfileTab::Following => "Not following anybody yet.",
            _ => "Nothing here.",
        };
        let view = cx.weak_entity();
        let again = Rc::new(move |cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.ask(0, cx);
                cx.notify();
            });
        });
        Some(state_box_outline(self.account, &state, says, again, (6, 72.), cx))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn filters_repositories() {
        let repo = RepoCard {
            name_with_owner: "acme/Rocket".into(),
            description: Some("Launches things".into()),
            is_fork: true,
            ..Default::default()
        };
        assert!(matches(&repo, "") && matches(&repo, "rocket THINGS") && !matches(&repo, "rocket boat"));
        assert!(Kind::Forks.has(&repo) && Kind::All.has(&repo) && !Kind::Sources.has(&repo));
    }
}
