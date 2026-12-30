//! Leaving Oxel for github.com, and a count of which gaps that was for.
//!
//! The count stays in the cache on this Mac. It holds the name of a gap and a month, never an
//! address, so it knows nothing about repositories or people.

use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::{prelude::*, *};
use serde::{Deserialize, Serialize};
use store::Store;
use ui::{ActiveLook, Button, Octicon, color, time};

use crate::{
    bits::{hstack, vstack},
    hub,
};

/// Where the count is kept.
const KEY: &str = "link_outs";

/// What Oxel couldn't do itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Gap {
    Discussions,
    Wiki,
    Security,
    Insights,
    RepoSettings,
    EditProfile,
    Invitations,
    /// A notification of a kind that has no page.
    Notification,
    /// A file that is too large, or of a type that isn't drawn.
    FileType,
    Attachments,
    SavedReplies,
    Download,
    Import,
    /// An organization, or GitHub itself, asks for something first.
    Access,
    ProjectScope,
    ProjectManagement,
    /// Reporting someone's comment to GitHub.
    Report,
    /// Billing budgets and payment on github.com.
    Billing,
    /// The user's organizations, sponsors and Copilot settings.
    Account,
    /// The user asked for the same page in the browser.
    SamePage,
}

impl Gap {
    const ALL: [Gap; 20] = [
        Gap::Discussions,
        Gap::Wiki,
        Gap::Security,
        Gap::Insights,
        Gap::RepoSettings,
        Gap::EditProfile,
        Gap::Invitations,
        Gap::Notification,
        Gap::FileType,
        Gap::Attachments,
        Gap::SavedReplies,
        Gap::Download,
        Gap::Import,
        Gap::Access,
        Gap::ProjectScope,
        Gap::ProjectManagement,
        Gap::Report,
        Gap::Billing,
        Gap::Account,
        Gap::SamePage,
    ];

    /// Its name for people, and the number of the spec that would fill it, if there is one.
    fn about(self) -> (&'static str, Option<u8>) {
        match self {
            Gap::Discussions => ("Discussions", Some(19)),
            Gap::Wiki => ("Wiki", Some(21)),
            Gap::Security => ("Security", Some(34)),
            Gap::Insights => ("Insights", Some(33)),
            Gap::RepoSettings => ("Settings of a repository", Some(35)),
            Gap::EditProfile => ("Editing your profile", Some(23)),
            Gap::Invitations => ("Invitations", Some(22)),
            Gap::Notification => ("Other notifications", Some(22)),
            Gap::FileType => ("Files that aren't shown", Some(30)),
            Gap::Attachments => ("Adding files to a comment", Some(2)),
            Gap::SavedReplies => ("Changing saved replies", None),
            Gap::Download => ("Downloads", Some(28)),
            Gap::Import => ("A repository that takes long to make", Some(27)),
            Gap::Access => ("Asking for access", None),
            Gap::ProjectManagement => ("Managing projects", Some(6)),
            Gap::ProjectScope => ("Projects without permission", None),
            Gap::Report => ("Reporting a comment", None),
            Gap::Billing => ("Budgets and payment", None),
            Gap::Account => ("Settings of your account", None),
            Gap::SamePage => ("The same page, on purpose", None),
        }
    }
}

/// By month, such as "2026-12", then by gap. Text, so that a gap that is filled later and
/// taken out of `Gap` doesn't make the rest unreadable.
type Counts = BTreeMap<String, BTreeMap<String, u64>>;

fn name(gap: Gap) -> String {
    format!("{gap:?}")
}

fn month() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (year, month) = time::month_of(now);
    format!("{year}-{month:02}")
}

fn read(store: &Store) -> Counts {
    store.setting(KEY).ok().flatten().unwrap_or_default()
}

fn count(store: &Store, gap: Gap, month: String) {
    let mut counts = read(store);
    *counts.entry(month).or_default().entry(name(gap)).or_default() += 1;
    let _ = store.set_setting(KEY, &counts);
}

/// Every gap that was hit: how often in all, and in `month`. The most hit first.
fn totals(counts: &Counts, month: &str) -> Vec<(Gap, u64, u64)> {
    let of = |gap: Gap, months: &BTreeMap<String, u64>| months.get(&name(gap)).copied().unwrap_or(0);
    let mut all: Vec<_> = Gap::ALL
        .into_iter()
        .map(|gap| (gap, counts.values().map(|m| of(gap, m)).sum(), counts.get(month).map_or(0, |m| of(gap, m))))
        .filter(|(_, sum, _)| *sum > 0)
        .collect();
    all.sort_by_key(|(gap, sum, _)| (std::cmp::Reverse(*sum), *gap));
    all
}

/// The list as text, by month.
fn as_text(counts: &Counts) -> String {
    let mut out = String::from("What Oxel opened in the browser\n");
    for (month, _) in counts.iter().rev() {
        out += &format!("\n{month}\n");
        let only = BTreeMap::from([(month.clone(), counts[month].clone())]);
        for (gap, times, _) in totals(&only, month) {
            let (what, spec) = gap.about();
            let spec = spec.map(|n| format!(" (spec {n:02})")).unwrap_or_default();
            out += &format!("{times}\t{what}{spec}\n");
        }
    }
    out
}

/// Whether an address may go to the browser. Other people write many of them, and macOS would open
/// a file or start an app for some.
pub fn is_web(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme))
}

/// Opens a page in the browser because of `gap`, and counts it.
pub fn leave(url: &str, gap: Gap, cx: &mut App) {
    count(&hub(cx).read(cx).store.clone(), gap, month());
    if is_web(url) {
        cx.open_url(url);
    }
}

/// The button for everything that opens in the browser.
pub fn outside(id: impl Into<ElementId>, label: impl Into<SharedString>, gap: Gap, url: impl Into<String>) -> Button {
    let (label, url) = (label.into(), url.into());
    Button::new(id)
        .icon(Octicon::LinkExternal)
        .accessibility_label(format!("{label}, opens github.com"))
        .label(label)
        .on_click(move |_, _, cx| leave(&url, gap, cx))
}

/// What the settings page says about it.
pub fn settings_section(view: EntityId, cx: &App) -> Div {
    let p = cx.palette();
    let store = hub(cx).read(cx).store.clone();
    let counts = read(&store);
    let rows = totals(&counts, &month());
    let empty = rows.is_empty();
    let line = |what: String, spec: String, sum: String, now: String| {
        let number = |text| div().w(px(88.)).flex_none().text_right().child(text);
        hstack(12.)
            .child(div().flex_1().min_w_0().truncate().child(what))
            .child(div().w(px(72.)).flex_none().text_color(color(p.fg_muted)).child(spec))
            .child(number(now))
            .child(number(sum))
    };
    let head = line("What for".into(), "Planned in".into(), "In all".into(), "This month".into())
        .pb(px(6.))
        .text_size(px(12.))
        .text_color(color(p.fg_muted));
    let list = rows.into_iter().map(|(gap, sum, now)| {
        let (what, spec) = gap.about();
        let spec = spec.map(|n| format!("Spec {n:02}")).unwrap_or_default();
        line(what.into(), spec, sum.to_string(), now.to_string())
            .py(px(8.))
            .border_t_1()
            .border_color(color(p.border_muted))
    });
    let copy = Button::new("copy-link-outs").small().icon(Octicon::Copy).label("Copy as text").on_click({
        let store = store.clone();
        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(as_text(&read(&store))))
    });
    let reset = Button::new("reset-link-outs").small().label("Reset").on_click(move |_, _, cx| {
        let _ = store.set_setting(KEY, &Counts::new());
        cx.notify(view);
    });
    let help = "How often Oxel sent you to the browser, and what for. It's only counted on this computer and says \
                nothing about which repository it was.";
    vstack(16.).child(div().text_color(color(p.fg_muted)).child(help)).map(|d| match empty {
        true => d.child("Nothing yet."),
        false => d.child(vstack(0.).child(head).children(list)).child(hstack(8.).child(copy).child(reset)),
    })
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::path::Path;

    use super::*;

    #[test]
    fn only_web_addresses_leave() {
        for url in ["https://github.com/advisories", "HTTP://example.com", "mailto:mona@example.com"] {
            assert!(is_web(url), "{url}");
        }
        for url in ["file:///Applications/Calculator.app", "javascript:alert(1)", "ssh://host", "/etc/hosts", ""] {
            assert!(!is_web(url), "{url}");
        }
    }

    #[test]
    fn counts_by_gap_and_month_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("oxel.db")).unwrap();
        for (gap, month) in [(Gap::Wiki, "2026-11"), (Gap::Security, "2026-12"), (Gap::Wiki, "2026-12")] {
            count(&store, gap, month.into());
        }
        let saved: serde_json::Value = store.setting(KEY).unwrap().unwrap();
        assert_eq!(saved, serde_json::json!({"2026-11": {"Wiki": 1}, "2026-12": {"Security": 1, "Wiki": 1}}));
        let counts = read(&store);
        assert_eq!(totals(&counts, "2026-12"), [(Gap::Wiki, 2, 1), (Gap::Security, 1, 1)]);
        let text = "What Oxel opened in the browser\n\n2026-12\n1\tWiki (spec 21)\n1\tSecurity (spec 34)\n\n\
                    2026-11\n1\tWiki (spec 21)\n";
        assert_eq!(as_text(&counts), text);
    }

    #[test]
    fn gaps_of_another_version_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("oxel.db")).unwrap();
        store.set_setting(KEY, &serde_json::json!({"2026-12": {"Stage": 3}})).unwrap();
        count(&store, Gap::Wiki, "2026-12".into());
        assert_eq!(read(&store)["2026-12"], BTreeMap::from([("Stage".into(), 3), ("Wiki".into(), 1)]));
        assert_eq!(totals(&read(&store), "2026-12"), [(Gap::Wiki, 1, 1)]);
    }

    /// Files that may open the browser without counting, and why.
    const MAY: [&str; 6] = [
        // Here it is counted.
        "views/src/leave.rs",
        // A link that a person wrote in a comment.
        "views/src/hub.rs",
        // The website that a repository names.
        "views/src/code/about.rs",
        // The website of a library in Oxel. Nothing on github.com is missing here.
        "views/src/help.rs",
        // VS Code, which is no website.
        "views/src/codespaces/work.rs",
        // Signing in happens in the browser.
        "views/src/sign_in.rs",
    ];

    fn search(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                search(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs")
                && std::fs::read_to_string(&path).unwrap().contains("open_url(")
            {
                found.push(path.to_string_lossy().replace('\\', "/"));
            }
        }
    }

    #[test]
    fn every_way_out_is_counted() {
        // Cargo runs tests from the crate directory, even when the binary was built elsewhere.
        let here = std::env::current_dir().unwrap();
        let crates = here.parent().unwrap();
        let mut found = vec![];
        for name in ["views", "app"] {
            search(&crates.join(name).join("src"), &mut found);
        }
        assert!(found.iter().any(|file| file.ends_with(MAY[0])));
        found.retain(|file| !MAY.iter().any(|may| file.ends_with(may)));
        assert!(found.is_empty(), "These call `open_url`. Use `leave` or `outside`, which count it: {found:#?}");
    }
}
