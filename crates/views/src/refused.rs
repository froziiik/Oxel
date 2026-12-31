//! What to do when an organization keeps Oxel out, in words that help.

use gpui_kit::{prelude::*, *};
use store::OutboxEntry;
use ui::{ActiveLook, Button, ButtonVariants, Octicon, color, octicon};

use crate::{
    bits::{hstack, vstack},
    hub,
};

#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub text: String,
    pub way_out: WayOut,
}

#[derive(Debug, PartialEq)]
pub enum WayOut {
    /// A page on github.com.
    Open { label: &'static str, url: String },
    /// Something to run in a terminal. Oxel doesn't do that itself.
    Run(String),
}

/// Where someone sees what Oxel may do, organization by organization.
fn app_settings() -> String {
    format!("https://github.com/settings/connections/applications/{}", github::auth::CLIENT_ID)
}

/// GitHub's answers when an organization hasn't approved Oxel, or wants its own sign-in.
pub fn explain(error: &str) -> Option<Refusal> {
    if error.contains("OAuth App access restrictions") {
        // "… credentials, the `acme` organization has enabled …"
        let name = error.split('`').nth(1).filter(|name| !name.is_empty());
        let who = name.map_or("This organization".into(), |name| format!("The organization {name}"));
        return Some(Refusal {
            text: format!("{who} only lets in apps it approved. You can ask its owners to approve Oxel."),
            way_out: WayOut::Open { label: "Request access on GitHub", url: app_settings() },
        });
    }
    if error.contains("needs single sign-on") {
        // Only a link to GitHub itself, whatever the answer said.
        let link = error.rsplit(": ").next().filter(|url| url.starts_with("https://github.com/")).map(String::from);
        return Some(Refusal {
            text:
                "This organization uses its own sign-in. Sign in to it on GitHub and allow Oxel there, then try again."
                    .into(),
            way_out: WayOut::Open { label: "Sign in on GitHub", url: link.unwrap_or_else(app_settings) },
        });
    }
    let (text, command) = advice(error)?;
    Some(Refusal { text: sentence(text), way_out: WayOut::Run(command.into()) })
}

/// The end of what Oxel says about the `gh` command: "gh isn't installed. Run `brew install gh`".
fn advice(error: &str) -> Option<(&str, &str)> {
    let (text, command) = error.split_once(". Run `")?;
    let command = command.strip_suffix('`')?;
    ["gh auth ", "brew ", "winget "].iter().any(|start| command.starts_with(start)).then_some((text, command))
}

/// The organization that keeps Oxel out, if this is what the error says.
fn blocked(error: &str) -> Option<&str> {
    github::http::blocking_owner(error)
}

/// Offers to ask through the user's `gh`, where it can stand in for this account. A change that was
/// refused is then sent again.
pub fn use_gh(account: u64, error: &str, again: Option<&OutboxEntry>, cx: &App) -> Option<Button> {
    let owner = blocked(error)?.to_string();
    if hub(cx).read(cx).engine.gh_for(account)? != Ok(()) {
        return None;
    }
    let again = again.cloned();
    let id = again.as_ref().map_or(0, |entry| entry.id as u64);
    let label = format!("Use my gh login for {owner}");
    Some(Button::new(("use-gh", id)).small().label(label).tooltip(meaning(&owner)).on_click(move |_, _, cx| {
        let engine = hub(cx).read(cx).engine.clone();
        if engine.use_gh(account, &owner, true).is_ok()
            && let Some(entry) = &again
        {
            let _ = engine.retry(entry);
        }
    }))
}

fn meaning(owner: &str) -> String {
    format!(
        "Oxel then opens {owner} through GitHub CLI, GitHub's own app, which the block doesn't apply to. What you \
         change there comes from that app."
    )
}

/// A button for the command that would help, if the error names one.
pub fn command_for(error: &str) -> Option<Button> {
    advice(error).map(|(_, command)| copy_command("copy-command", command.into()))
}

pub fn copy_command(id: impl Into<ElementId>, command: String) -> Button {
    Button::new(id).small().icon(Octicon::Copy).label(format!("Copy {command}")).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
    })
}

/// Why something was refused, to go inside a sentence.
pub fn why(error: &str) -> String {
    explain(error)
        .map_or_else(|| error.trim_end_matches('.').into(), |refusal| refusal.text.trim_end_matches('.').into())
}

/// `not found` → `Not found.`
pub(crate) fn sentence(error: &str) -> String {
    // A command keeps its name.
    if error.starts_with("gh ") {
        return format!("{}.", error.trim_end_matches('.'));
    }
    let mut letters = error.trim_end_matches('.').chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).chain(['.']).collect()).unwrap_or_default()
}

/// A failed page: the reason, and the ways out if there are any.
pub fn failed(account: u64, error: &str, icon: Octicon, cx: &App) -> Div {
    let p = cx.palette();
    let refusal = explain(error);
    let text = refusal.as_ref().map_or_else(|| sentence(error), |refusal| refusal.text.clone());
    let way_out = refusal.map(|refusal| match refusal.way_out {
        WayOut::Open { label, url } => crate::outside("refused", label, crate::Gap::Access, url).small(),
        WayOut::Run(command) => copy_command("copy-command", command),
    });
    let small = |text: String| {
        let words = div().max_w(px(520.)).text_center().text_size(px(12.)).line_height(px(18.));
        words.text_color(color(p.fg_muted)).child(text)
    };
    let owner = blocked(error).map(String::from);
    let helper = owner.as_ref().and_then(|_| hub(cx).read(cx).engine.gh_for(account));
    let through_gh = use_gh(account, error, None, cx).map(|button| button.primary());
    let page = vstack(10.)
        .items_center()
        .child(octicon(icon, p.fg_muted).size(px(24.)))
        .child(div().max_w(px(520.)).text_center().text_color(color(p.fg_muted)).child(text))
        .child(hstack(8.).flex_wrap().justify_center().children(through_gh).children(way_out));
    match (owner, helper) {
        (Some(owner), Some(Ok(()))) => page.child(small(meaning(&owner))),
        // It would help, so say what is missing.
        (Some(_), Some(Err(why))) => {
            let (why, command) = match advice(&why) {
                Some((why, command)) => (why.to_string(), Some(command.to_string())),
                None => (why, None),
            };
            page.child(small(format!("GitHub's own gh command could open this, but {why}.")))
                .children(command.map(|command| copy_command("copy-gh-command", command)))
        }
        _ => page,
    }
}

/// Refused outbox changes as a stack of danger banners with "Try again" and "Dismiss".
pub fn banners(list: &[(OutboxEntry, String)], cx: &App) -> Option<Div> {
    let p = cx.palette();
    let banner = |(entry, label): &(OutboxEntry, String)| {
        let why = why(entry.error.as_deref().unwrap_or_default());
        let (again, away) = (entry.clone(), entry.clone());
        hstack(12.)
            .px(px(12.))
            .py(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.border_danger_muted))
            .bg(color(p.bg_danger_muted))
            .child(octicon(Octicon::Alert, p.fg_danger))
            .child(div().flex_1().min_w_0().child(format!("{label}: {why}.")))
            .children(use_gh(entry.account, entry.error.as_deref().unwrap_or_default(), Some(entry), cx))
            .child(Button::new(("retry", entry.id as u64)).small().label("Try again").on_click(move |_, _, cx| {
                let _ = hub(cx).read(cx).engine.retry(&again);
            }))
            .child(Button::new(("discard", entry.id as u64)).small().label("Dismiss").on_click(move |_, _, cx| {
                let _ = hub(cx).read(cx).engine.discard(&away);
            }))
    };
    (!list.is_empty()).then(|| vstack(8.).children(list.iter().map(banner)))
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_blocked_app_is_explained() {
        let answer = "GitHub answered 403: Although you appear to have the correct authorization credentials, the \
                      `acme` organization has enabled OAuth App access restrictions, meaning that data access to \
                      third-parties is limited.";
        let refusal = explain(answer).unwrap();
        assert!(refusal.text.starts_with("The organization acme only"), "{}", refusal.text);
        let link = "https://github.com/orgs/acme/sso?authorization_request=abc";
        let url = |error: &str| match explain(error).unwrap().way_out {
            WayOut::Open { url, .. } => url,
            WayOut::Run(command) => panic!("{command}"),
        };
        assert_eq!(url(&format!("this organization needs single sign-on: {link}")), link);
        let elsewhere = url("this organization needs single sign-on: https://example.com/sso");
        assert!(elsewhere.starts_with("https://github.com/settings/"));
        assert_eq!(explain("GitHub answered 404: Not Found"), None);
        assert_eq!(sentence("not found, or you have no access"), "Not found, or you have no access.");
        assert_eq!(sentence("You're offline."), "You're offline.");
    }

    #[test]
    fn what_gh_lacks_comes_with_a_command() {
        let refusal = explain("gh isn't signed in as ada. Run `gh auth login`").unwrap();
        assert_eq!(refusal.text, "gh isn't signed in as ada.");
        assert_eq!(refusal.way_out, WayOut::Run("gh auth login".into()));
        // Not whatever GitHub's answer says.
        assert_eq!(explain("Something broke. Run `rm -rf x`"), None);
    }
}
