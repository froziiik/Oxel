//! What Oxel may do on GitHub: through GitHub's own `gh` command, and with extra permissions.

use github::scopes;
use gpui_kit::{prelude::*, *};
use sync::GhInfo;
use ui::{ActiveLook, Button, Input, InputEvent, InputState, Octicon, Spinner, color, octicon};

use super::rows::{card, group, label, page, set, toggle_row, with_reset};
use crate::{
    SettingsChanged,
    bits::{hstack, vstack},
    hub, refused,
    sign_in::SignInAgain,
};

const GH: &str = if cfg!(target_os = "macos") {
    "/opt/homebrew/bin/gh"
} else if cfg!(windows) {
    r"C:\Program Files\GitHub CLI\gh.exe"
} else {
    "/usr/bin/gh"
};

pub struct Access {
    gh_input: Entity<InputState>,
}

impl Access {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = hub(cx).read(cx).settings.gh.path.clone();
        let gh_input = cx.new(|cx| InputState::new(window, cx).placeholder(GH).default_value(path));
        cx.subscribe_in(&gh_input, window, |_, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let path = input.read(cx).value().trim().to_string();
                if path != hub(cx).read(cx).settings.gh.path {
                    set(&["gh", "path"], path, cx);
                }
            }
        })
        .detach();
        cx.subscribe_in(&hub(cx).clone(), window, |this, _, _: &SettingsChanged, window, cx| {
            let path = hub(cx).read(cx).settings.gh.path.clone();
            if this.gh_input.read(cx).value().as_ref() != path.as_str() {
                this.gh_input.update(cx, |input, cx| input.set_value(path, window, cx));
            }
        })
        .detach();
        Self { gh_input }
    }

    fn gh(&self, gh: &settings::Gh, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let muted = |text: String| div().text_color(color(p.fg_muted)).child(text);
        let look_again = || {
            Button::new("look-for-gh")
                .small()
                .icon(Octicon::Sync)
                .label("Look again")
                .on_click(|_, _, cx| hub(cx).read(cx).engine.look_for_gh())
        };
        let state = match hub(cx).read(cx).engine.gh() {
            GhInfo::Off => None,
            GhInfo::Looking => Some(hstack(8.).child(Spinner::new()).child(muted("Looking for gh…".into()))),
            GhInfo::Trouble(why) => Some(
                hstack(8.)
                    .child(octicon(Octicon::Alert, p.fg_attention).flex_none())
                    .child(div().flex_1().min_w_0().child(format!("Oxel can't use it: {}.", refused::why(&why))))
                    .children(refused::command_for(&why))
                    .child(look_again()),
            ),
            GhInfo::Found { path, version, accounts } => {
                let nobody = accounts.is_empty().then(|| {
                    hstack(8.)
                        .child(div().flex_1().child("Nobody is signed in to it."))
                        .child(refused::copy_command("copy-login", "gh auth login".into()))
                });
                let accounts = accounts.into_iter().map(|account| {
                    let mut about = vec![];
                    about.extend((!account.works).then_some("its sign-in stopped working"));
                    about.extend(account.active.then_some("active"));
                    let scopes = account.scopes.join(", ");
                    about.extend((!scopes.is_empty()).then_some(scopes.as_str()));
                    hstack(8.)
                        .child(octicon(Octicon::Person, p.fg_muted).flex_none())
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(account.login.clone()))
                        .child(muted(about.join(" · ")).flex_1().min_w_0().truncate().text_size(px(12.)))
                });
                let head = hstack(8.)
                    .child(octicon(Octicon::CheckCircle, p.fg_success).flex_none())
                    .child(
                        div().flex_1().min_w_0().truncate().child(format!("Version {version} at {}", path.display())),
                    )
                    .child(look_again());
                Some(vstack(8.).child(head).children(accounts).children(nobody))
            }
        };
        let path = self.render_setting("gh.path", cx).unwrap();
        group("GitHub CLI", cx)
            .children(self.render_setting("gh.enabled", cx))
            .children(state.map(|state| card(12., p.bg_muted, p.border_default, state)))
            .when(gh.enabled, |d| d.children(self.render_setting("gh.events", cx)))
            .when(gh.enabled, |d| d.children(self.gh_owners(cx)).child(path))
    }

    pub(super) fn render_setting(&self, file_key: &str, cx: &mut Context<Self>) -> Option<Div> {
        let gh = hub(cx).read(cx).settings.gh.clone();
        Some(match file_key {
            "gh.enabled" => toggle_row(
                "Use the gh command",
                "For what GitHub only lets its own app do, such as opening an organization that keeps Oxel out. \
                 Oxel asks before it uses gh for one.",
                &["gh", "enabled"],
                gh.enabled,
                false,
                cx,
            ),
            "gh.events" => toggle_row(
                "Live pull requests",
                "Oxel subscribes to events of the pull request on screen through gh, on your GitHub account, and \
                 shows what happens at once. Without this it looks by itself now and then.",
                &["gh", "events"],
                gh.events,
                !gh.enabled,
                cx,
            ),
            "gh.path" => with_reset(
                &["gh", "path"],
                vstack(8.)
                    .child(label("Where gh is", "Leave empty to let Oxel find it.", false, cx))
                    .child(Input::new(&self.gh_input).aria_label("Path to gh command")),
                cx,
            ),
            _ => return None,
        })
    }

    /// The organizations that are asked for through `gh`, each with a way to stop that.
    fn gh_owners(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = cx.palette();
        let hub = hub(cx).read(cx);
        let all: Vec<(u64, String, String)> = hub
            .accounts
            .iter()
            .flat_map(|a| hub.engine.gh_owners(a.id).into_iter().map(|owner| (a.id, a.login.clone(), owner)))
            .collect();
        let rows = all.iter().enumerate().map(|(i, (account, login, owner))| {
            let (account, stop) = (*account, owner.clone());
            hstack(8.)
                .py(px(6.))
                .border_b_1()
                .border_color(color(p.border_muted))
                .child(octicon(Octicon::Organization, p.fg_muted).flex_none())
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(owner.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(color(p.fg_muted)).child(format!("as {login}")))
                .child(Button::new(("stop-gh", i)).small().label("Stop").on_click(move |_, _, cx| {
                    let _ = crate::hub(cx).read(cx).engine.use_gh(account, &stop, false);
                }))
        });
        let help = label("Opened through gh", "Changes you make there come from GitHub CLI.", false, cx);
        (!all.is_empty()).then(|| vstack(8.).child(help).child(vstack(0.).children(rows)))
    }

    /// Permissions that only some features need. Nothing if no account has any.
    fn permissions(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = cx.palette();
        let hub = hub(cx).read(cx);
        let all: Vec<(u64, String, String)> = hub
            .accounts
            .iter()
            .flat_map(|a| hub.engine.extra_scopes(a.id).into_iter().map(|scope| (a.id, a.login.clone(), scope)))
            .collect();
        let rows =
            all.iter().enumerate().map(|(i, (account, login, scope))| {
                let ask = SignInAgain { account: Some(*account), add: vec![], give_up: vec![scope.clone()] };
                let what = format!("Oxel can {}.", scopes::meaning(scope));
                hstack(12.)
                    .py(px(8.))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .child(vstack(2.).flex_1().min_w_0().child(div().child(what)).child(
                        div().text_size(px(12.)).text_color(color(p.fg_muted)).child(format!("{login} · {scope}")),
                    ))
                    .child(
                        Button::new(("give-up", i))
                            .small()
                            .label("Give up")
                            .tooltip("Signs in again without it")
                            .on_click(move |_, window, cx| window.dispatch_action(Box::new(ask.clone()), cx)),
                    )
            });
        let help = "You allowed these for single features. They are asked for again at each sign-in.";
        (!all.is_empty()).then(|| {
            let help = div().text_color(color(p.fg_muted)).child(help);
            group("Extra permissions", cx).child(help).child(vstack(0.).children(rows))
        })
    }
}

impl Render for Access {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let gh = hub(cx).read(cx).settings.gh.clone();
        let groups = [Some(self.gh(&gh, cx)), self.permissions(cx)];
        page("access-settings", groups.into_iter().flatten(), cx)
    }
}
