//! What is at the top of a repository's main page: its name, and Watch, Fork and Star.

use std::rc::Rc;

use gpui_kit::{prelude::*, *};
use store::{OutboxEntry, OutboxState};
use sync::{
    Action, Priority, Watching,
    me::{MeChange, SCOPE},
    star_lists::{self, StarListChange},
};
use ui::{
    ActiveLook, Button, ButtonVariants, ContextMenuExt, DropdownMenu, Octicon, Palette, PopupMenuItem, Selectable,
    color, menu_item,
};

use super::format_count;
use crate::{
    How, PageAction, Route,
    bits::{counter, has_profile, heading, hstack, leads_to, page_row, tag},
    cards::{self, Subject},
    hub, picture,
    repos::{fork, git_address},
};

fn act(account: u64, action: Action, cx: &App) {
    // If it can't even be written down, there is nothing better to do than to leave it as it was.
    let _ = hub(cx).read(cx).engine.act(account, action);
}

/// The green button of github.com: everything about getting the code onto this Mac.
/// On a template it's the plain one: starting from the template comes first there.
pub fn code_button(
    account: u64,
    repo: &str,
    branch: String,
    primary: bool,
    zip: Rc<dyn Fn(&mut App)>,
    cx: &App,
) -> impl IntoElement + use<> {
    let clone = hub(cx).read(cx).clone_of(repo).map(|c| c.path.clone());
    let repo = repo.to_string();
    Button::new("get-code")
        .when(primary, ButtonVariants::primary)
        .icon(Octicon::Code)
        .label("Code")
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let web = format!("https://github.com/{repo}");
            let https = format!("{web}.git");
            let from = git_address(&repo, false);
            let first = match clone.clone() {
                Some(path) => menu_item(ui::mac!("Open the clone on this Mac"), Octicon::DeviceDesktop).on_click(
                    move |_, _, cx| {
                        let route = Route::Local { path: path.clone() };
                        hub(cx).clone().update(cx, |hub, cx| hub.open_as(How::Tab, 0, route, cx));
                    },
                ),
                None => {
                    let url = from.clone();
                    menu_item(ui::mac!("Clone to this Mac…"), Octicon::RepoClone).on_click(move |_, _, cx| {
                        let url = url.clone();
                        hub(cx).clone().update(cx, |hub, cx| {
                            hub.clone_prefill = Some(url);
                            hub.open_as(How::Tab, 0, Route::Clones, cx);
                        });
                    })
                }
            };
            let copy = |name: &'static str, text: String| {
                menu_item(name, Octicon::Copy).on_click(move |_, window, cx| ui::copy_text(text.clone(), window, cx))
            };
            let (space, branch) = (repo.clone(), branch.clone());
            let space = menu_item("New codespace…", Octicon::Codespaces).on_click(move |_, window, cx| {
                crate::new_codespace(account, space.clone(), None, branch.clone(), window, cx);
            });
            menu.item(first)
                .item(space)
                .separator()
                .item(copy("Copy repository full name", repo.clone()))
                .item(copy("Copy HTTPS address", https))
                .item(copy("Copy SSH address", format!("git@github.com:{repo}.git")))
                .separator()
                .item(menu_item("Download ZIP", Octicon::FileZip).on_click({
                    let zip = zip.clone();
                    move |_, _, cx| zip(cx)
                }))
                .item(
                    menu_item("Open on github.com", Octicon::LinkExternal)
                        .on_click(move |_, _, cx| crate::leave(&web, crate::Gap::SamePage, cx)),
                )
        })
}

pub fn use_template(account: u64, repo: &str) -> impl IntoElement + use<> {
    let route = Route::NewRepo { template: Some(repo.into()) };
    Button::new("use-template").primary().label("Use this template").on_click(move |e, _, cx| {
        let (route, background) = (route.clone(), e.modifiers().secondary(cx));
        hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
    })
}

const WATCHING: [(Watching, &str, &str); 3] = [
    (Watching::Unsubscribed, "Participating and @mentions", "Watch: participating and @mentions"),
    (Watching::Subscribed, "All activity", "Watch: all activity"),
    (Watching::Ignored, "Ignore", "Watch: ignore"),
];

/// Star, Watch and Fork, and what a repository's pages can start, for the palette.
pub fn repo_actions(account: u64, repo: &str, cx: &App) -> Vec<PageAction> {
    let Some(head) = hub(cx).read(cx).repo_head(account, repo) else { return vec![] };
    let mut all = vec![];
    let starred = head.viewer_has_starred;
    let (icon, name) = if starred { (Octicon::StarFill, "Unstar") } else { (Octicon::Star, "Star") };
    // What it was called when it was listed is what it does, even if that is so by now.
    let send =
        |id, name, icon, action: Action| PageAction::new(id, name, icon, move |_, cx| act(account, action.clone(), cx));
    all.push(send("star", name, icon, Action::Star { repo: repo.into(), starred: !starred }));
    let watching = head.viewer_subscription.clone().unwrap_or_default();
    for (choice, _, name) in WATCHING {
        if choice.name() != watching {
            let id = match choice {
                Watching::Unsubscribed => "watch-mentions",
                Watching::Subscribed => "watch-all",
                Watching::Ignored => "watch-ignore",
            };
            all.push(send(id, name, Octicon::Eye, Action::Watch { repo: repo.into(), watching: choice }));
        }
    }
    let to_fork = repo.to_string();
    let name = if fork::my_fork(account, repo, cx).is_some() { "Open your fork" } else { "Fork…" };
    all.push(PageAction::new("fork", name, Octicon::RepoForked, move |window, cx| {
        fork::fork_or_open(account, &to_fork, window, cx);
    }));
    let to_keep = repo.to_string();
    let pins = hub(cx).read(cx).store.pins().unwrap_or_default();
    let kept = pins.iter().any(|pin| pin.account == account && pin.repo.eq_ignore_ascii_case(repo));
    let name = if kept { "Kept offline…" } else { "Keep offline" };
    all.push(PageAction::new("keep-offline", name, Octicon::CloudOffline, move |_, cx| {
        if !kept {
            for keep in crate::settings_page::USUAL {
                let _ = hub(cx).read(cx).engine.keep(account, &to_keep, keep, true);
            }
        }
        let storage = crate::Route::Settings(crate::route::AppSettings::Storage);
        hub(cx).clone().update(cx, |hub, cx| hub.open(account, storage, false, cx));
    }));
    all
}

/// The key that does the same, at the end of a field.
pub fn key_hint(key: &'static str, p: &Palette) -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .rounded(px(4.))
        .border_1()
        .border_color(color(p.border_default))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(color(p.fg_muted))
        .child(key)
}

/// How tall the row with the name is, with the line under it.
pub const HEIGHT: f32 = 65.;

/// Failed star or star-list changes for `repo`, to show as banners on the repository page.
pub(crate) fn refused_repo_actions(account: u64, repo: &str, cx: &App) -> Vec<(OutboxEntry, String)> {
    let entries = hub(cx).read(cx).store.outbox(Some(account)).unwrap_or_default();
    entries
        .into_iter()
        .filter(|e| e.state == OutboxState::Failed)
        .filter_map(|entry| match serde_json::from_str::<Action>(&entry.action).ok()? {
            Action::Star { repo: r, starred } if r.eq_ignore_ascii_case(repo) => {
                let label = if starred { "Couldn't star repository" } else { "Couldn't unstar repository" };
                Some((entry, label.into()))
            }
            Action::Me { change: MeChange::StarList(StarListChange::SetRepo { repo: r, .. }) }
                if r.eq_ignore_ascii_case(repo) =>
            {
                Some((entry, "Couldn't update star lists".into()))
            }
            _ => None,
        })
        .collect()
}

/// The owner's picture, the name, and the buttons on the right, as on github.com.
pub fn repo_title(account: u64, repo: &str, star_focus: Option<&FocusHandle>, cx: &App) -> Div {
    let p = cx.palette();
    let name = repo.split('/').next_back().unwrap_or(repo).to_string();
    let head = hub(cx).read(cx).repo_head(account, repo);
    let full = repo.to_owned();
    let copy_name = full.clone();
    // Not `heading`, which would put a line of its own text above the name.
    let title = div()
        .flex_initial()
        .min_w_0()
        .text_size(px(20.))
        .line_height(px(32.))
        .font_weight(FontWeight::SEMIBOLD)
        .debug_selector(|| "repository-name".into())
        .id("repository-name")
        .aria_label(repo.to_owned())
        .role(Role::Heading)
        .tooltip(move |window, cx| ui::Tooltip::new(full.clone()).build(window, cx))
        .context_menu(move |menu, _, _| {
            let name = copy_name.clone();
            menu.item(menu_item("Copy repository full name", Octicon::Copy).on_click(move |_, window, cx| {
                ui::copy_text(name.clone(), window, cx);
            }))
        })
        .child(ui::RichText::plain("repository-name-text", 0, name));
    let row = hstack(8.).w_full().h(px(HEIGHT)).border_b_1().border_color(color(p.border_muted));
    let Some(head) = head else {
        return row.child(title);
    };
    let kind = match (head.is_private, head.is_archived) {
        (false, false) if head.is_template => "Public template",
        (true, false) if head.is_template => "Private template",
        (false, false) => "Public",
        (true, false) => "Private",
        (false, true) => "Public archive",
        (true, true) => "Private archive",
    };
    let tint =
        if head.is_archived { (p.fg_attention, p.border_attention_muted) } else { (p.fg_muted, p.border_default) };
    let parent = head.parent.as_ref().filter(|_| head.is_fork).map(|parent| {
        let from = parent.name_with_owner.clone();
        let link = div().id("parent").aria_label(from.clone()).hover(|s| s.underline());
        let link = leads_to(link, account, Route::Repo(from.clone())).child(from);
        let line = hstack(4.).flex_none().text_size(px(12.)).text_color(color(p.fg_muted));
        line.child("forked from").child(link)
    });

    // The number is a link of its own, to the people it counts.
    let who = |id: &'static str, count: u64, what: &str, route: Route| {
        let who = leads_to(counter(format_count(count), p).id(id).debug_selector(move || id.into()), account, route);
        let who = who.aria_label(format!("{count} {what}")).hover(|s| s.text_color(color(p.fg_link)));
        who.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    };
    let small = |id, icon, label: &'static str, count: u64, says: String, who: Stateful<Div>| {
        Button::new(id)
            .small()
            .icon(icon)
            .label(label)
            .child(who)
            .accessibility_label(format!("{says}, {count} so far"))
    };
    let watching = head.viewer_subscription.clone().unwrap_or_default();
    let (icon, label) = match watching.as_str() {
        "SUBSCRIBED" => (Octicon::Eye, "Unwatch"),
        "IGNORED" => (Octicon::BellSlash, "Ignoring"),
        _ => (Octicon::Eye, "Watch"),
    };
    let watchers = who("watchers", head.watchers.total_count, "watching", Route::Watchers(repo.into()));
    let watch = small("watch", icon, label, head.watchers.total_count, label.into(), watchers);
    let name_for_menu = repo.to_string();
    let watch = watch.dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
        menu = menu.label("Notifications");
        for (choice, text, _) in WATCHING {
            let repo = name_for_menu.clone();
            let item = PopupMenuItem::new(text).checked(choice.name() == watching);
            menu = menu.item(item.on_click(move |_, _, cx| {
                act(account, Action::Watch { repo: repo.clone(), watching: choice }, cx);
            }));
        }
        menu
    });
    let mine = fork::my_fork(account, repo, cx);
    let says = mine.map_or("Fork this repository".into(), |fork| format!("Open your fork, {fork}"));
    let (to_fork, forks) = (repo.to_string(), Route::Forks(repo.into()));
    let fork = Button::new("fork").small().icon(Octicon::RepoForked).label("Fork").child(who(
        "forks",
        head.fork_count,
        "forks",
        forks,
    ));
    let fork = fork
        .accessibility_label(says.clone())
        .tooltip(says)
        .on_click(move |_, window, cx| fork::fork_or_open(account, &to_fork, window, cx));
    let starred = head.viewer_has_starred;
    let (icon, label) = if starred { (Octicon::StarFill, "Starred") } else { (Octicon::Star, "Star") };
    let name_to_star = repo.to_string();
    let gazers = who("stargazers", head.stargazer_count, "stars", Route::Stargazers(repo.into()));
    let star = small("star", icon, label, head.stargazer_count, label.into(), gazers).selected(starred).on_click(
        move |_, _, cx| {
            act(account, Action::Star { repo: name_to_star.clone(), starred: !starred }, cx);
        },
    );
    let star_repo = repo.to_string();
    let star_group = hstack(2.)
        .id("star-group")
        .when_some(star_focus, |d, focus| d.track_focus(focus))
        .on_hover(move |hovered, _, cx| {
            if *hovered && hub(cx).read(cx).engine.has_scope(account, SCOPE) == Some(true) {
                hub(cx).read(cx).engine.want(account, star_lists::for_repo(&star_repo), Priority::Now, 60);
            }
        })
        .child(star)
        .child(crate::profile::repo_star_menu(account, repo, starred, cx));
    let owner = repo.split('/').next().unwrap_or_default();
    let owner_pic = picture(account, &head.owner.avatar_url, 24., 6., cx);
    let owner_avatar = if has_profile(owner) {
        let link = div().id("repo-owner-avatar").aria_label(owner.to_owned()).flex_none();
        let link = leads_to(link, account, Route::profile(owner)).child(owner_pic);
        cards::pointed(link, account, Subject::Person { login: owner.to_owned() }).into_any_element()
    } else {
        owner_pic
    };
    row.child(owner_avatar)
        .child(title)
        .child(tag(kind, tint.0, tint.1))
        .children(parent)
        .child(div().flex_1())
        .child(watch)
        .child(fork)
        .child(star_group)
}

/// The name of a page inside a repository, and a word on what it shows.
pub fn page_heading(text: impl Into<SharedString>, about: impl Into<SharedString>, window: &Window, cx: &App) -> Div {
    let about = div().min_w_0().truncate().pt(px(3.)).text_color(color(cx.palette().fg_muted)).child(about.into());
    let title = hstack(8.).child(heading(text)).child(about);
    page_row(window, title).flex_none().pt(px(16.)).pb(px(8.))
}

/// Releases and tags are two sides of one page on github.com. `new` adds one, for who may.
pub fn releases_or_tags(account: u64, repo: &str, tags: bool, new: Option<Button>, window: &Window) -> Div {
    let one = |id: &'static str, icon, label: &'static str, on: bool, route: Route| {
        let button = Button::new(id).icon(icon).label(label).when(!on, ButtonVariants::ghost);
        button.selected(on).on_click(move |e, _, cx| {
            let (route, background) = (route.clone(), e.modifiers().secondary(cx));
            hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
        })
    };
    let releases = one("releases", Octicon::Package, "Releases", !tags, Route::Releases(repo.into()));
    let row = hstack(4.).child(releases).child(one("tags", Octicon::Tag, "Tags", tags, Route::Tags(repo.into())));
    let row = row.child(div().flex_1()).children(new);
    page_row(window, row).flex_none().pt(px(16.)).pb(px(8.))
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use crate::code::testing;

    use super::*;

    struct Head;

    impl Render for Head {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            repo_title(1, "acme/rocket", None, cx).debug_selector(|| "repository-head".into())
        }
    }

    #[gpui_kit::test]
    fn the_name_is_one_line_in_the_middle_of_its_row(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        let (_, vcx) = cx.add_window_view(|_, _| Head);
        vcx.run_until_parked();
        let row = vcx.debug_bounds("repository-head").unwrap();
        let name = vcx.debug_bounds("repository-name").unwrap();
        assert_eq!(name.size.height, px(32.));
        assert!((name.center().y - row.center().y).abs() <= px(1.));
    }

    #[gpui_kit::test]
    fn clicking_watch_fork_and_star_counters_opens_their_people_pages(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        cx.update(|cx| {
            hub(cx).read(cx).engine.want(1, sync::profile::repo_head("acme/rocket"), Priority::Now, 0);
        });
        testing::until(cx, "repo head loaded", |cx| {
            cx.read(|cx| hub(cx).read(cx).repo_head(1, "acme/rocket").is_some())
        });
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Route>::new()));
        cx.update(|cx| {
            let shared = hub(cx).clone();
            let opened = opened.clone();
            cx.subscribe(&shared, move |_, open: &crate::Open, _| {
                opened.borrow_mut().push(open.place.route.clone());
            })
            .detach();
        });
        let (_, vcx) = cx.add_window_view(|_, _| Head);
        vcx.run_until_parked();

        for (selector, expected) in [
            ("watchers", Route::Watchers("acme/rocket".into())),
            ("forks", Route::Forks("acme/rocket".into())),
            ("stargazers", Route::Stargazers("acme/rocket".into())),
        ] {
            let bounds = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_click(bounds.center(), Modifiers::none());
            vcx.run_until_parked();
            assert_eq!(opened.borrow().last(), Some(&expected), "clicking {selector}");
        }
        let outbox = vcx.read(|cx| hub(cx).read(cx).store.outbox(Some(1)).unwrap());
        assert!(outbox.is_empty(), "clicking counters must not trigger star or watch mutations");
    }
}
