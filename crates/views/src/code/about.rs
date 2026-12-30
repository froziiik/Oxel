//! What is right of a repository's files: what it is about, its latest release, and its languages.

use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Octicon, Tooltip, color, octicon, time};

use super::{CodePage, about_form, contributors, format_count, language_color};
use crate::{
    Route, autolink,
    bits::{counter, hstack, icon_button, leads_to, one_line, strong, subheading, tag, vstack},
    hub, terms,
};

/// Search qualifier for a language, quoted when its name has spaces or punctuation.
pub(super) fn language_query(name: &str) -> String {
    terms::term("language", name)
}

/// How wide this column is, and how far from the files.
pub const WIDTH: f32 = 272.;
pub const GAP: f32 = 40.;

impl CodePage {
    /// What the repository says about itself, if anything.
    pub(super) fn description(&self) -> Option<String> {
        let text = self.repo_info.as_ref()?.description.as_deref().map(one_line)?;
        Some(text).filter(|s| !s.is_empty())
    }

    pub(super) fn about(&self, cx: &App) -> Div {
        let p = cx.palette();
        let section = |first: bool| {
            vstack(12.).pb(px(16.)).when(!first, |d| d.pt(px(16.)).border_t_1().border_color(color(p.border_muted)))
        };
        vstack(0.)
            .w(px(WIDTH))
            .child(self.what_it_is(section(true), cx))
            .children(self.newest_release(section(false), cx))
            .when(!self.packages.is_empty(), |d| {
                let route = Route::RepoPackages { repo: self.repo.clone() };
                let title = leads_to(div().id("repo-packages").aria_label("Packages"), self.account, route)
                    .hover(|s| s.text_color(color(p.fg_link)))
                    .child(subheading("Packages"));
                let login = self.repo.split('/').next().unwrap_or_default();
                let links = self.packages.iter().take(5).map(|p| crate::packages::link(self.account, login, p, cx));
                d.child(section(false).child(title).children(links))
            })
            .children(
                super::deployments::section(self.account, &self.repo, self.deployed.as_ref(), cx)
                    .map(|there| section(false).child(there)),
            )
            .children(contributors::section(self.account, &self.repo, &self.contributors, section(false), cx))
            .children(self.written_in(section(false), cx))
    }

    fn what_it_is(&self, section: Div, cx: &App) -> Div {
        let p = cx.palette();
        let info = self.repo_info.as_ref();
        let line = |icon, text: String| {
            let text = div().min_w_0().truncate().child(text);
            hstack(8.).text_color(color(p.fg_muted)).child(octicon(icon, p.fg_muted)).child(text)
        };
        let homepage = info.and_then(|r| r.homepage.clone()).filter(|s| !s.is_empty()).map(|url| {
            let open = url.clone();
            hstack(8.)
                .id("repo-homepage")
                .role(Role::Link)
                .aria_label(url.clone())
                .cursor_pointer()
                .text_color(color(p.fg_link))
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|s| s.underline())
                .on_click(move |_, _, cx| {
                    if crate::leave::is_web(&open) {
                        cx.open_url(&open);
                    }
                })
                .child(octicon(Octicon::Link, p.fg_muted))
                .child(div().min_w_0().truncate().child(url))
        });
        let topics = info.filter(|r| !r.topics.is_empty()).map(|r| {
            hstack(4.).flex_wrap().children(r.topics.iter().enumerate().map(|(i, topic)| {
                let chip = div()
                    .id(("about-topic", i))
                    .aria_label(format!("Topic {topic}"))
                    .px(px(10.))
                    .rounded_full()
                    .bg(color(p.bg_accent_muted))
                    .text_color(color(p.fg_accent))
                    .text_size(px(12.))
                    .line_height(px(22.))
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|s| s.underline())
                    .child(topic.clone());
                leads_to(chip, self.account, Route::Topic(topic.clone()))
            }))
        });
        let license = info.and_then(|r| r.license.as_ref()).filter(|l| !l.name.is_empty());
        let head = hub(cx).read(cx).repo_head(self.account, &self.repo);
        let account = self.account;
        let numbers = head.into_iter().flat_map(|head| {
            let count =
                |n: u64, one: &str, many: &str| format!("{} {}", format_count(n), if n == 1 { one } else { many });
            let stat = |id: &'static str, icon, label: String, route: Route| {
                leads_to(
                    line(icon, label.clone()).id(id).debug_selector(move || id.into()).aria_label(label),
                    account,
                    route,
                )
                .hover(|s| s.text_color(color(p.fg_link)))
            };
            [
                stat(
                    "about-stars",
                    Octicon::Star,
                    count(head.stargazer_count, "star", "stars"),
                    Route::Stargazers(self.repo.clone()),
                ),
                stat(
                    "about-watchers",
                    Octicon::Eye,
                    count(head.watchers.total_count, "watching", "watching"),
                    Route::Watchers(self.repo.clone()),
                ),
                stat(
                    "about-forks",
                    Octicon::RepoForked,
                    count(head.fork_count, "fork", "forks"),
                    Route::Forks(self.repo.clone()),
                ),
            ]
        });
        let edit = info.filter(|r| !r.archived && (r.permissions.admin || r.permissions.maintain)).cloned();
        let edit = edit.map(|info| {
            icon_button("edit-about", Octicon::Gear, "Edit repository details", p)
                .tooltip(|w, cx| Tooltip::new("Edit repository details").build(w, cx))
                .on_click(move |_, window, cx| about_form::open(account, &info, window, cx))
        });
        let text = div().text_size(px(16.)).line_height(px(24.));
        section
            .child(hstack(8.).child(subheading("About").flex_1()).children(edit))
            .when(self.repo_info.is_some() || self.description().is_some(), |d| {
                d.child(match self.description() {
                    Some(about) => text.child(autolink::plain("about", about, account, &self.repo, cx)),
                    None => text.text_color(color(p.fg_muted)).child("No description provided."),
                })
            })
            .children(homepage)
            .children(topics)
            .child(
                vstack(8.)
                    .children(license.map(|l| line(Octicon::Law, l.name.clone())))
                    .child(
                        leads_to(
                            line(Octicon::Pulse, "Activity".into()).id("about-activity").aria_label("Activity"),
                            account,
                            Route::Activity { repo: self.repo.clone(), filter: Default::default() },
                        )
                        .hover(|s| s.text_color(color(p.fg_link))),
                    )
                    .children(numbers),
            )
            .children(self.cite_button().map(|cite| div().flex().ml(px(-8.)).child(cite)))
    }

    fn newest_release(&self, section: Div, cx: &App) -> Option<Div> {
        let p = cx.palette();
        let release = self.latest_release.as_ref()?;
        let name = release.name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| release.tag_name.clone());
        let when = release.published_at.as_deref().unwrap_or(&release.created_at);
        let total = hub(cx).read(cx).repo_head(self.account, &self.repo).map_or(0, |h| h.releases.total_count);
        let to_releases = |id: &'static str, says: String| {
            leads_to(div().id(id).aria_label(says), self.account, Route::Releases(self.repo.clone()))
        };
        let more = (total > 1).then(|| {
            let text = format!("+ {} {}", total - 1, if total == 2 { "release" } else { "releases" });
            to_releases("more-releases", text.clone())
                .text_size(px(12.))
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .child(text)
        });
        let title = hstack(8.).child(subheading("Releases")).children((total > 0).then(|| counter(total, p)));
        Some(
            section
                .child(
                    to_releases("releases", "Releases".into()).hover(|s| s.text_color(color(p.fg_link))).child(title),
                )
                .child(
                    to_releases("sidebar-release", format!("Latest release {name}"))
                        .hover(|s| s.text_color(color(p.fg_link)))
                        .flex()
                        .gap(px(8.))
                        .child(div().pt(px(3.)).child(octicon(Octicon::Tag, p.fg_open)))
                        .child(
                            vstack(2.)
                                .flex_1()
                                .min_w_0()
                                .child(hstack(8.).child(strong(name).flex_initial().min_w_0().truncate()).child(tag(
                                    "Latest",
                                    p.fg_success,
                                    p.border_success_muted,
                                )))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color(p.fg_muted))
                                        .child(time::timestamp(when, time::now())),
                                ),
                        ),
                )
                .children(more),
        )
    }

    fn written_in(&self, section: Div, cx: &App) -> Option<Div> {
        let p = cx.palette();
        let total: u64 = self.languages.values().sum();
        if total == 0 {
            return None;
        }
        let mut languages: Vec<(&String, &u64)> = self.languages.iter().collect();
        languages.sort_by(|a, b| b.1.cmp(a.1));
        let parts = languages.iter().map(|(name, bytes)| {
            let share = (**bytes as f32 / total as f32).max(0.01);
            div().h_full().flex_grow(1.).flex_basis(px(share * WIDTH)).bg(color(language_color(name)))
        });
        let legend = languages.iter().take(6).enumerate().map(|(i, (name, bytes))| {
            let percent = **bytes as f64 * 100.0 / total as f64;
            let route = Route::CodeSearch { repo: Some(self.repo.clone()), query: language_query(name) };
            let item = hstack(8.)
                .id(SharedString::from(format!("lang-{i}")))
                .aria_label(format!("Search {name} files"))
                .text_size(px(12.))
                .hover(|s| s.text_color(color(p.fg_link)))
                .child(div().size(px(8.)).rounded_full().bg(color(language_color(name))))
                .child(strong((*name).clone()))
                .child(div().text_color(color(p.fg_muted)).child(format!("{percent:.1}%")));
            leads_to(item, self.account, route)
        });
        let bar = div().w_full().h(px(8.)).rounded_full().overflow_hidden().flex().gap(px(2.)).children(parts);
        Some(
            section
                .child(subheading("Languages"))
                .child(bar)
                .child(div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(4.)).children(legend)),
        )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use crate::code::testing;

    use super::*;

    #[test]
    fn quotes_language_names_with_spaces() {
        assert_eq!(language_query("Rust"), "language:Rust");
        assert_eq!(language_query("C++"), "language:C++");
        assert_eq!(language_query("Objective-C"), "language:Objective-C");
        assert_eq!(language_query("Jupyter Notebook"), "language:\"Jupyter Notebook\"");
        assert_eq!(language_query("Vim Script"), "language:\"Vim Script\"");
    }

    #[gpui_kit::test]
    fn about_stars_watchers_and_forks_redirect_to_their_pages(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Route>::new()));
        cx.update(|cx| {
            let shared = hub(cx).clone();
            let opened = opened.clone();
            cx.subscribe(&shared, move |_, open: &crate::Open, _| {
                opened.borrow_mut().push(open.place.route.clone());
            })
            .detach();
        });
        cx.update(|cx| {
            hub(cx).read(cx).engine.want(1, sync::profile::repo_head("acme/rocket"), sync::Priority::Now, 0);
        });
        testing::until(cx, "repo head loaded", |cx| {
            cx.read(|cx| hub(cx).read(cx).repo_head(1, "acme/rocket").is_some())
        });
        let handle = cx.open_window(size(px(1240.), px(860.)), |window, cx| {
            CodePage::new(1, "acme/rocket".into(), String::new(), String::new(), None, window, cx)
        });
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        // Wait for repository metadata too so description/topics don't shift the About rows mid-click.
        testing::until(&mut vcx, "about metadata loaded", |cx| {
            handle.read_with(cx, |page, _| page.repo_info.is_some()).unwrap()
        });
        vcx.run_until_parked();

        for (selector, expected) in [
            ("about-stars", Route::Stargazers("acme/rocket".into())),
            ("about-watchers", Route::Watchers("acme/rocket".into())),
            ("about-forks", Route::Forks("acme/rocket".into())),
        ] {
            let bounds = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_click(bounds.center(), Modifiers::none());
            vcx.run_until_parked();
            assert_eq!(opened.borrow().last(), Some(&expected), "clicking {selector}");
        }
    }
}
