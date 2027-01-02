//! Settings, written to the settings file.
//!
//! A section is one module here and one entry in [`AppSettings`]. Its rows come from `rows`. To
//! add one, start with the entry: the compiler then asks for the rest.

mod access;
mod account;
mod advanced;
mod alerts;
mod appearance;
mod catalog;
mod dependencies;
mod diagnostics;
mod fonts;
mod general;
mod git;
mod inbox;
mod kept;
mod portable;
mod preview;
mod pulls;
mod rows;
mod shortcuts;
mod storage;
mod themes;
mod usage;

pub use appearance::looks;
pub use kept::USUAL;

use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Button, Input, InputEvent, InputState, Octicon, Switch, color, octicon};

use crate::{
    Page, Route, SettingsChanged,
    bits::{heading, hstack, leads_to, page_column, vstack},
    hub,
    route::AppSettings,
};

gpui_kit::actions!(settings_page, [FocusSearch, ClearSearch]);

pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    let mut keys = themes::keys();
    keys.extend(fonts::keys());
    keys.push(key("cmd-f", FocusSearch, Some("SettingsPage"), "Find in settings", "Settings"));
    keys.push(key("escape", ClearSearch, Some("SettingsSearch > Input"), "Clear settings search", "Settings"));
    keys
}

const NARROW_AT: f32 = 860.;
const SIDEBAR_WIDTH: f32 = 224.;

fn icon(section: AppSettings) -> Octicon {
    match section {
        AppSettings::General => Octicon::Gear,
        AppSettings::Account => Octicon::Person,
        AppSettings::Usage => Octicon::Meter,
        AppSettings::Appearance => Octicon::Paintbrush,
        AppSettings::Shortcuts => Octicon::CommandPalette,
        AppSettings::Inbox => Octicon::Inbox,
        AppSettings::Alerts => Octicon::Bell,
        AppSettings::PullRequests => Octicon::GitPullRequest,
        AppSettings::Git => Octicon::GitBranch,
        AppSettings::Access => Octicon::Key,
        AppSettings::Dependencies => Octicon::PackageDependencies,
        AppSettings::Advanced => Octicon::Sliders,
        AppSettings::Storage => Octicon::Server,
        AppSettings::Diagnostics => Octicon::Pulse,
    }
}

fn make(section: AppSettings, window: &mut Window, cx: &mut App) -> AnyView {
    match section {
        AppSettings::General => cx.new(general::General::new).into(),
        AppSettings::Account => cx.new(|cx| account::Account::new(window, cx)).into(),
        AppSettings::Usage => cx.new(usage::Usage::new).into(),
        AppSettings::Appearance => cx.new(|cx| appearance::Appearance::new(window, cx)).into(),
        AppSettings::Shortcuts => cx.new(|cx| shortcuts::Shortcuts::new(window, cx)).into(),
        AppSettings::Inbox => cx.new(|_| inbox::Inbox).into(),
        AppSettings::Alerts => cx.new(|_| alerts::Alerts).into(),
        AppSettings::PullRequests => cx.new(|_| pulls::PullRequests).into(),
        AppSettings::Git => cx.new(|cx| git::Git::new(window, cx)).into(),
        AppSettings::Access => cx.new(|cx| access::Access::new(window, cx)).into(),
        AppSettings::Dependencies => cx.new(dependencies::Dependencies::new).into(),
        AppSettings::Advanced => cx.new(|_| advanced::Advanced).into(),
        AppSettings::Storage => cx.new(storage::Storage::new).into(),
        AppSettings::Diagnostics => cx.new(diagnostics::Diagnostics::new).into(),
    }
}

pub struct SettingsPage {
    section: AppSettings,
    /// The sections that were opened so far. They stay, because a field saves what was typed when
    /// it loses the keyboard, and that can be because of going to another section.
    made: Vec<(AppSettings, AnyView)>,
    search: Entity<InputState>,
    changed_only: bool,
    focus: FocusHandle,
}

impl SettingsPage {
    pub fn new(section: AppSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // For every section: drawing this draws the one that's open too. It takes a moment to find
        // gh, to hear who is signed in to it, and whether there is a newer version.
        cx.observe(&hub(cx).clone(), |_, _, cx| cx.notify()).detach();
        cx.subscribe(&hub(cx).clone(), |_, _, _: &SettingsChanged, cx| cx.notify()).detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings…"));
        cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            section,
            made: vec![(section, make(section, window, cx))],
            search,
            changed_only: false,
            focus: cx.focus_handle(),
        }
    }

    fn ensure_made(&mut self, section: AppSettings, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some((_, view)) = self.made.iter().find(|(made, _)| *made == section) {
            return view.clone();
        }
        let view = make(section, window, cx);
        self.made.push((section, view.clone()));
        view
    }

    fn show(&mut self, section: AppSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_made(section, window, cx);
        // Only fields need to stay alive. Ask for fresh limits on the next visit.
        if section != AppSettings::Storage {
            self.made.retain(|(made, _)| *made != AppSettings::Storage);
        }
        if section != AppSettings::Diagnostics {
            self.made.retain(|(made, _)| *made != AppSettings::Diagnostics);
        }
        if section != AppSettings::Usage {
            self.made.retain(|(made, _)| *made != AppSettings::Usage);
        }
        self.section = section;
        self.changed_only = false;
        if !self.search.read(cx).value().is_empty() {
            self.search.update(cx, |input, cx| input.set_value(String::new(), window, cx));
        }
        // What had the keyboard isn't drawn any more.
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn render_setting(
        &mut self,
        section: AppSettings,
        file_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        match section {
            AppSettings::Inbox => inbox::render_setting(file_key, cx),
            AppSettings::Alerts => alerts::render_setting(file_key, cx),
            AppSettings::PullRequests => pulls::render_setting(file_key, cx),
            AppSettings::General => {
                let view = self.ensure_made(section, window, cx).downcast::<general::General>().ok()?;
                view.update(cx, |s, cx| s.render_setting(file_key, cx))
            }
            AppSettings::Appearance => {
                let view = self.ensure_made(section, window, cx).downcast::<appearance::Appearance>().ok()?;
                view.update(cx, |s, cx| s.render_setting(file_key, cx))
            }
            AppSettings::Git => {
                let view = self.ensure_made(section, window, cx).downcast::<git::Git>().ok()?;
                view.update(cx, |s, cx| s.render_setting(file_key, cx))
            }
            AppSettings::Access => {
                let view = self.ensure_made(section, window, cx).downcast::<access::Access>().ok()?;
                view.update(cx, |s, cx| s.render_setting(file_key, cx))
            }
            AppSettings::Shortcuts => {
                let view = self.ensure_made(section, window, cx).downcast::<shortcuts::Shortcuts>().ok()?;
                view.update(cx, |s, cx| s.render_setting(file_key, cx))
            }
            _ => None,
        }
    }

    fn render_filtered(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let settings = hub(cx).read(cx).settings.clone();
        let mut groups: Vec<Div> = Vec::new();

        for section in AppSettings::ALL {
            let matching: Vec<&catalog::SettingMeta> = catalog::CATALOG
                .iter()
                .filter(|m| m.section == section)
                .filter(|m| !self.changed_only || (m.is_changed)(&settings))
                .filter(|m| catalog::matches_setting(m, query))
                .collect();
            if matching.is_empty() {
                continue;
            }
            let rendered: Vec<Div> =
                matching.into_iter().filter_map(|m| self.render_setting(section, m.file_key, window, cx)).collect();
            if rendered.is_empty() {
                continue;
            }
            let open_link = Button::new(SharedString::from(format!("open-section-{}", section.name())))
                .xsmall()
                .accessibility_label(format!("Open {} settings", section.name()))
                .label(format!("Open {}", section.name()))
                .on_click(cx.listener(move |this, _, window, cx| this.show(section, window, cx)));
            let header = hstack(12.)
                .pb(px(8.))
                .border_b_1()
                .border_color(color(p.border_muted))
                .justify_between()
                .child(hstack(8.).child(octicon(icon(section), p.fg_muted)).child(heading(section.name())))
                .child(open_link);
            groups.push(vstack(16.).child(header).children(rendered));
        }

        if !self.changed_only && !query.trim().is_empty() {
            for meta in catalog::NON_ROW_SECTIONS.iter().filter(|m| catalog::matches_section(m, query)) {
                let section = meta.section;
                let open = Button::new(SharedString::from(format!("open-nonrow-{}", section.name())))
                    .small()
                    .accessibility_label(format!("Open {} settings", section.name()))
                    .label("Open")
                    .on_click(cx.listener(move |this, _, window, cx| this.show(section, window, cx)));
                let item = rows::card(12., p.bg_muted, p.border_default, hstack(12.).justify_between())
                    .child(
                        vstack(4.)
                            .flex_1()
                            .min_w_0()
                            .child(
                                hstack(8.)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(octicon(icon(section), p.fg_muted))
                                    .child(section.name()),
                            )
                            .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(meta.description)),
                    )
                    .child(open);
                groups.push(item);
            }
        }

        if groups.is_empty() {
            let msg = if self.changed_only && query.trim().is_empty() {
                "No settings have been changed from their defaults."
            } else {
                "No matching settings."
            };
            groups.push(div().py(px(16.)).text_color(color(p.fg_muted)).child(msg));
        }
        rows::page("settings-filtered", groups, cx).into_any_element()
    }
}

impl Focusable for SettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for SettingsPage {
    fn title(&self, _: &App) -> SharedString {
        "Settings".into()
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("Settings · {}", self.section.name()).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Gear, cx.palette().fg_muted)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::Settings(self.section))
    }

    fn go(&mut self, route: &Route, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Route::Settings(section) = route else { return false };
        self.show(*section, window, cx);
        true
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let query = self.search.read(cx).value().to_string();
        let filtering = !query.trim().is_empty() || self.changed_only;
        let changed = catalog::changed_count(&hub(cx).read(cx).settings);
        let narrow = window.viewport_size().width < px(NARROW_AT);

        let search_box = div()
            .key_context("SettingsSearch")
            .on_action(cx.listener(|this, _: &ClearSearch, window, cx| {
                if !this.search.read(cx).value().is_empty() {
                    this.search.update(cx, |input, cx| input.set_value(String::new(), window, cx));
                }
                this.focus.focus(window, cx);
                cx.notify();
            }))
            .child(Input::new(&self.search).aria_label("Search settings"));

        let changed_label = if changed > 0 { format!("Changed only ({changed})") } else { "Changed only".into() };
        let changed_toggle = hstack(8.)
            .justify_between()
            .px(px(4.))
            .py(px(4.))
            .text_size(px(12.))
            .text_color(color(p.fg_muted))
            .child(changed_label)
            .child(
                Switch::new("settings-changed-only")
                    .accessibility_label("Show changed settings only")
                    .checked(self.changed_only)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.changed_only = *on;
                        cx.notify();
                    })),
            );

        let current_section = self.section;
        let entries: Vec<_> = AppSettings::ALL
            .into_iter()
            .map(|section| {
                let active = !filtering && section == current_section;
                let row = hstack(8.)
                    .id(section.name())
                    .aria_label(section.name())
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .when(!narrow, |d| d.w_full())
                    .when(active, |d| d.bg(color(p.control_transparent_bg_selected)).font_weight(FontWeight::SEMIBOLD))
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .child(octicon(icon(section), p.fg_muted).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(section.name()));
                leads_to(row, 0, Route::Settings(section))
            })
            .collect();

        let body = if filtering {
            self.render_filtered(&query, window, cx)
        } else {
            let open = self.made.iter().find(|(made, _)| *made == self.section).map(|(_, view)| view.clone());
            div().size_full().children(open).into_any_element()
        };

        let column = page_column(window).flex_1().min_h_0().flex();
        let body_wrap = div().flex_1().min_w_0().min_h_0().child(body);
        let content = if narrow {
            let controls =
                hstack(12.).pb(px(8.)).child(div().flex_1().min_w_0().child(search_box)).child(changed_toggle);
            let nav = div().flex().flex_wrap().flex_none().gap(px(4.)).pb(px(12.)).children(entries);
            column.flex_col().child(controls).child(nav).child(body_wrap)
        } else {
            let sidebar = vstack(8.)
                .flex_none()
                .w(px(SIDEBAR_WIDTH))
                .child(search_box)
                .child(changed_toggle)
                .child(vstack(2.).children(entries));
            column.gap(px(24.)).child(sidebar).child(body_wrap.h_full())
        };

        vstack(0.)
            .id("settings-page")
            .key_context("SettingsPage")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search.update(cx, |input, cx| input.focus(window, cx));
            }))
            .size_full()
            .pt(px(24.))
            .bg(color(p.bg_default))
            .child(content)
    }
}

#[cfg(test)]
#[path = "settings_page/search_checks.rs"]
mod search_checks;
