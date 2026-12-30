//! How Oxel looks. Every choice shows in the preview, also one that is only pointed at.

use std::mem::take;

use gpui_kit::{prelude::*, *};
use settings::{Dates, Density, Font, Mode, PageWidth, ProfileDefaultTab, ReadmeDisplay, Theme, TimeFormat};
use ui::{Accent, ActiveLook, Button, Input, InputEvent, InputState, Octicon, Tooltip, color, fonts, octicon, theme};

use super::{
    fonts::{FontEvent, FontMenu},
    preview::{self, Shape, Trying},
    rows::{
        EDGE, HasMenus, OpenMenu, card, group, menu_row, page, remove, row, segmented, set, setting_row, stepper,
        toggle_row, with_reset,
    },
    themes::{ThemeEvent, ThemeMenu, swatch},
};
use crate::{
    SettingsChanged,
    bits::{hstack, vstack},
    hub,
    profile::graph,
};

const MODES: &[(&str, &str, Mode)] =
    &[("System", "system", Mode::System), ("Light", "light", Mode::Light), ("Dark", "dark", Mode::Dark)];
const DENSITIES: &[(&str, &str, Density)] =
    &[("Comfortable", "comfortable", Density::Comfortable), ("Compact", "compact", Density::Compact)];
const WIDTHS: &[(&str, &str, PageWidth)] =
    &[("Default", "default", PageWidth::Default), ("Wide", "wide", PageWidth::Wide), ("Full", "full", PageWidth::Full)];
const DATES: &[(&str, &str, Dates)] = &[("Relative", "relative", Dates::Relative), ("Full", "full", Dates::Full)];
const TIME_FORMATS: &[(&str, &str, TimeFormat)] =
    &[("24-hour", "24h", TimeFormat::TwentyFour), ("12-hour", "12h", TimeFormat::Twelve)];
const README_DISPLAYS: &[(&str, &str, ReadmeDisplay)] = &[
    ("Show", "show", ReadmeDisplay::Show),
    ("Collapsed", "collapsed", ReadmeDisplay::Collapsed),
    ("Hide", "hide", ReadmeDisplay::Hide),
];
const PROFILE_TABS: &[(&str, &str, ProfileDefaultTab)] = &[
    ("Overview", "overview", ProfileDefaultTab::Overview),
    ("Repositories", "repositories", ProfileDefaultTab::Repositories),
];

/// Light or dark and how close together things are, for the welcome.
pub fn looks(cx: &App) -> [Div; 2] {
    let s = &hub(cx).read(cx).settings;
    [
        setting_row(
            &["theme", "mode"],
            "Light or dark",
            "System follows the rest of your computer.",
            false,
            segmented(&["theme", "mode"], s.theme.mode, MODES, cx),
            cx,
        ),
        setting_row(
            &["density"],
            "Density",
            "Compact fits more rows on the screen.",
            false,
            segmented(&["density"], s.density, DENSITIES, cx),
            cx,
        ),
    ]
}

const GAP: f32 = 32.;
/// From this width of the window on, the rows keep enough room with the preview next to them.
const BESIDE: f32 = 1220.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    LightTheme,
    DarkTheme,
    UiFont,
    CodeFont,
}

pub struct Appearance {
    accent_input: Entity<InputState>,
    /// What was typed there last is not a color.
    accent_wrong: bool,
    menu: OpenMenu<Menu>,
    /// What the preview shows in place of the settings.
    pub(super) trying: Trying,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

/// What the user typed as a color. The `#` can be left out.
fn typed(text: &str) -> Option<Accent> {
    Accent::parse(text).or_else(|| Accent::parse(&format!("#{text}")))
}

/// What the field for a color of one's own has in it.
fn own_color(cx: &App) -> String {
    match Accent::parse(&hub(cx).read(cx).settings.theme.accent) {
        Some(own @ Accent::Own(_)) => own.id(),
        _ => String::new(),
    }
}

/// The field for an accent color of one's own.
fn accent_input(window: &mut Window, cx: &mut Context<Appearance>) -> Entity<InputState> {
    let now = own_color(cx);
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("#8957e5").default_value(now));
    cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| match event {
        InputEvent::Change => {
            if take(&mut this.accent_wrong) {
                cx.notify();
            }
        }
        InputEvent::Blur | InputEvent::PressEnter { .. } => {
            let text = input.read(cx).value().trim().to_string();
            let now = own_color(cx);
            match typed(&text) {
                _ if text == now => {}
                // Emptied: back to the usual one.
                _ if text.is_empty() => set(&["theme", "accent"], Accent::Theme.id(), cx),
                Some(accent) => set(&["theme", "accent"], accent.id(), cx),
                None => this.accent_wrong = true,
            }
            cx.notify();
        }
        _ => {}
    })
    .detach();
    input
}

impl Appearance {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.subscribe_in(&hub(cx).clone(), window, |this, _, _: &SettingsChanged, window, cx| {
            this.refresh_accent(window, cx);
            this.trying.follow(cx);
            cx.notify();
        })
        .detach();
        let weak = cx.weak_entity();
        fonts::load(cx, move |cx| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
        Self {
            accent_input: accent_input(window, cx),
            accent_wrong: false,
            menu: OpenMenu::none(),
            trying: Trying::new(cx),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// The settings changed, here or in the file.
    fn refresh_accent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = own_color(cx);
        if self.accent_input.read(cx).value().as_ref() != now.as_str() && !self.accent_wrong {
            self.accent_input.update(cx, |input, cx| input.set_value(now, window, cx));
        }
    }

    fn accent_row(&self, chosen: &str, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let chosen = Accent::parse(chosen).unwrap_or_default();
        // The colors as they are without an accent, or the first one would be whatever is chosen.
        let plain = theme::palette(p.id).unwrap_or(p);
        let own = matches!(chosen, Accent::Own(_)).then_some(chosen);
        let circles = Accent::ALL.into_iter().chain(own).enumerate().map(|(i, accent)| {
            let (selected, hex) = (accent == chosen, accent.color(plain));
            div()
                .id(("accent", i))
                .role(Role::Button)
                .aria_label(accent.name())
                .aria_selected(selected)
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(if selected { color(p.fg_default) } else { transparent_black() })
                .cursor_pointer()
                .when(!selected, |d| d.hover(|s| s.border_color(color(p.border_default))))
                .tooltip(move |window, cx| Tooltip::new(accent.name()).build(window, cx))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| this.trying.point_accent(accent, *over, cx)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.accent_wrong = false;
                    set(&["theme", "accent"], accent.id(), cx);
                }))
                .child(div().size(px(20.)).rounded_full().bg(color(hex)))
        });
        let circles: Vec<_> = circles.collect();
        let help = match self.accent_wrong {
            true => "That is not a color. Write it like #8957e5.",
            false => "Main buttons and the contribution graph.",
        };
        let own = div().w(px(92.)).child(Input::new(&self.accent_input).aria_label("Accent color of your own"));
        // Below its words: next to the preview there is no room for all of it in one row.
        with_reset(
            &["theme", "accent"],
            vstack(8.)
                .child(row("Accent color", help, false, own, cx))
                // The ring around the chosen one stands out, so that the colors are in line with the words.
                .child(hstack(2.).flex_wrap().ml(px(-EDGE)).children(circles)),
            cx,
        )
    }

    /// Without an accent there is nothing that links could take.
    fn accent_links_row(&self, theme: &Theme, cx: &App) -> Div {
        let none = Accent::parse(&theme.accent).unwrap_or_default() == Accent::Theme;
        let help = match none {
            true => "Pick an accent color first.",
            false => "Also on unread dots, selection and the focus ring.",
        };
        toggle_row("Accent on links too", help, &["theme", "accent_links"], theme.accent_links && !none, none, cx)
    }

    /// The styles of the contribution graph, each with its squares.
    fn graph_row(&self, theme: &Theme, cx: &App) -> Div {
        let p = cx.palette();
        let accent = cx.look().accent;
        let styles = graph::STYLES.iter().map(|style| {
            let on = style.id == theme.graph;
            let shades = (style.shades)(p, accent);
            div()
                .id(style.key)
                .role(Role::Button)
                .aria_label(format!("{} style", style.name))
                .aria_selected(on)
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(if on { p.border_accent_emphasis } else { p.border_default }))
                .bg(color(if on { p.bg_accent_muted } else { p.bg_default }))
                .cursor_pointer()
                .when(!on, |d| d.hover(|s| s.bg(color(p.control_transparent_bg_hover))))
                .on_click(|_, _, cx| set(&["theme", "graph"], style.key, cx))
                .child(hstack(style.gap).children(shades.map(|shade| graph::square(style, shade, 11., p.dark))))
                .child(style.name)
        });
        setting_row(
            &["theme", "graph"],
            "Contribution graph",
            "How it looks on profiles.",
            false,
            hstack(8.).children(styles),
            cx,
        )
    }

    fn theme_row(&self, dark: bool, chosen: &str, cx: &mut Context<Self>) -> Div {
        let chosen = theme::choose(chosen, dark);
        let (title, help, setting, key): (&'static str, &'static str, Menu, &'static [&'static str]) = match dark {
            false => ("Light theme", "Used in light mode.", Menu::LightTheme, &["theme", "light"]),
            true => ("Dark theme", "Used in dark mode.", Menu::DarkTheme, &["theme", "dark"]),
        };
        let button = Button::new(title)
            .accessibility_label(format!("{title}: {}", chosen.name))
            .child(swatch(chosen))
            .child(chosen.name);
        with_reset(key, menu_row(&self.menu, setting, title, help, button, cx), cx)
    }

    fn missing_font_notice(code: bool, chosen: Option<&str>, cx: &App) -> Option<String> {
        let missing = fonts::missing(chosen, cx)?;
        let fallback = if code { fonts::default_code_label() } else { fonts::default_ui_label() };
        Some(format!("Not installed: {missing}. Using {fallback}."))
    }

    fn font_row(&self, code: bool, font_cfg: &Font, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let default_look = ui::Look { code_ligatures: font_cfg.ligatures, ..ui::Look::default() };
        let (title, help, setting, chosen, default_label, default_family, sample_text, size) = match code {
            false => (
                "Interface font",
                "Menus, lists, headings and comments.",
                Menu::UiFont,
                font_cfg.ui.as_deref(),
                fonts::default_ui_label(),
                default_look.ui_font.clone(),
                "The quick brown fox jumps over the lazy dog — 0123456789",
                font_cfg.size,
            ),
            true => (
                "Code font",
                "Files, diffs, code blocks and the editor.",
                Menu::CodeFont,
                font_cfg.code.as_deref(),
                fonts::default_code_label(),
                default_look.code_font.clone(),
                "fn launch(n: usize) -> bool { n != 0 && n <= 42 }",
                font_cfg.code_size,
            ),
        };
        let chosen_non_empty = chosen.filter(|s| !s.is_empty());
        let button_text = match chosen_non_empty {
            Some(name) => name.to_string(),
            None => format!("Default ({default_label})"),
        };
        let button = Button::new(title)
            .accessibility_label(format!("{title}: {button_text}"))
            .child(div().max_w(px(200.)).truncate().child(button_text));
        let missing = Self::missing_font_notice(code, chosen, cx);
        let preview_family = match if code { &self.trying.code_font } else { &self.trying.ui_font } {
            Some(Some(name)) => name.clone(),
            Some(None) => default_family,
            None => fonts::resolve(chosen, default_family, cx),
        };
        let sample = card(10., p.bg_muted, p.border_default, div())
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .truncate()
            .font_family(preview_family)
            .when(code, |d| d.font_features(default_look.code_features()))
            .text_size(px(size))
            .text_color(color(p.fg_default))
            .child(sample_text);
        let notice = missing.map(|msg| {
            hstack(6.)
                .text_size(px(12.))
                .text_color(color(p.fg_attention))
                .child(octicon(Octicon::Alert, p.fg_attention).size(px(14.)))
                .child(msg)
        });
        let key: &'static [&'static str] = if code { &["font", "code"] } else { &["font", "ui"] };
        with_reset(
            key,
            vstack(8.).child(menu_row(&self.menu, setting, title, help, button, cx)).children(notice).child(sample),
            cx,
        )
    }

    pub(super) fn render_setting(&self, file_key: &str, cx: &mut Context<Self>) -> Option<Div> {
        let s = hub(cx).read(cx).settings.clone();
        Some(match file_key {
            "theme.mode" => setting_row(
                &["theme", "mode"],
                "Theme mode",
                ui::mac!("Match macOS or pick light or dark."),
                false,
                segmented(&["theme", "mode"], s.theme.mode, MODES, cx),
                cx,
            ),
            "theme.light" => self.theme_row(false, &s.theme.light, cx),
            "theme.dark" => self.theme_row(true, &s.theme.dark, cx),
            "theme.accent" => self.accent_row(&s.theme.accent, cx),
            "theme.accent_links" => self.accent_links_row(&s.theme, cx),
            "font.ui" => self.font_row(false, &s.font, cx),
            "font.size" => setting_row(
                &["font", "size"],
                "Interface size",
                "Menus, lists and comments.",
                false,
                stepper("interface size", &["font", "size"], s.font.size, 10, 24),
                cx,
            ),
            "font.code" => self.font_row(true, &s.font, cx),
            "font.code_size" => setting_row(
                &["font", "code_size"],
                "Code size",
                "Diffs and code blocks.",
                false,
                stepper("code size", &["font", "code_size"], s.font.code_size, 9, 24),
                cx,
            ),
            "font.ligatures" => toggle_row(
                "Code ligatures",
                "Join pairs such as -> and != in files, diffs and the editor.",
                &["font", "ligatures"],
                s.font.ligatures,
                false,
                cx,
            ),
            "density" => setting_row(
                &["density"],
                "Density",
                "Adjust spacing in lists and toolbars.",
                false,
                segmented(&["density"], s.density, DENSITIES, cx),
                cx,
            ),
            "view.width" => setting_row(
                &["view", "width"],
                "Page width",
                "Maximum width of page content on wide displays.",
                false,
                segmented(&["view", "width"], s.view.width, WIDTHS, cx),
                cx,
            ),
            "dates" => setting_row(
                &["dates"],
                "Dates",
                "Show \"3 days ago\" or the full local date and time.",
                false,
                segmented(&["dates"], s.dates, DATES, cx),
                cx,
            ),
            "time_format" => setting_row(
                &["time_format"],
                "Clock format",
                "Show times with a 24-hour or 12-hour clock.",
                false,
                segmented(&["time_format"], s.time_format, TIME_FORMATS, cx),
                cx,
            ),
            "view.animate_images" => toggle_row(
                "Play animated images",
                "Animate GIF and WebP images. When off, only the first frame is shown.",
                &["view", "animate_images"],
                s.view.animate_images,
                false,
                cx,
            ),
            "theme.graph" => self.graph_row(&s.theme, cx),
            "profile.readme" => setting_row(
                &["profile", "readme"],
                "Profile README",
                "Show, collapse or hide READMEs on user and organization profiles.",
                false,
                segmented(&["profile", "readme"], s.profile.readme, README_DISPLAYS, cx),
                cx,
            ),
            "profile.show_graph" => toggle_row(
                "Show contribution graph",
                "Show the contribution graph and activity timeline on profiles.",
                &["profile", "show_graph"],
                s.profile.show_graph,
                false,
                cx,
            ),
            "profile.show_overview" => toggle_row(
                "Show activity overview",
                "Show the activity breakdown chart below the contribution graph.",
                &["profile", "show_overview"],
                s.profile.show_overview && s.profile.show_graph,
                !s.profile.show_graph,
                cx,
            ),
            "profile.default_tab" => setting_row(
                &["profile", "default_tab"],
                "Default profile tab",
                "Which tab opens first when visiting a user or organization profile.",
                false,
                segmented(&["profile", "default_tab"], s.profile.default_tab, PROFILE_TABS, cx),
                cx,
            ),
            _ => return None,
        })
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu.close();
        self.trying.theme = None;
        self.trying.ui_font = None;
        self.trying.code_font = None;
        self.focus.focus(window, cx);
        cx.notify();
    }
}

impl HasMenus for Appearance {
    type Setting = Menu;

    fn menu(&mut self) -> &mut OpenMenu<Menu> {
        &mut self.menu
    }

    fn open_menu(&mut self, setting: Menu, window: &mut Window, cx: &mut Context<Self>) {
        match setting {
            Menu::LightTheme | Menu::DarkTheme => {
                let dark = setting == Menu::DarkTheme;
                let themes = &hub(cx).read(cx).settings.theme;
                let (key, chosen) = if dark { ("dark", &themes.dark) } else { ("light", &themes.light) };
                let chosen = theme::choose(chosen, dark);
                let menu = cx.new(|cx| ThemeMenu::new(chosen, dark, cx));
                cx.subscribe_in(&menu, window, move |this, _, event: &ThemeEvent, window, cx| {
                    match event {
                        ThemeEvent::Pointed(theme) => {
                            this.trying.theme = Some(*theme);
                            return cx.notify();
                        }
                        ThemeEvent::Chosen(id) => {
                            this.trying.side = Some(dark);
                            set(&["theme", key], *id, cx);
                        }
                        ThemeEvent::Closed => {}
                    }
                    this.close_menu(window, cx);
                })
                .detach();
                self.trying.theme = Some(chosen);
                menu.focus_handle(cx).focus(window, cx);
                self.menu.show(setting, menu.into());
            }
            Menu::UiFont | Menu::CodeFont => {
                let code = setting == Menu::CodeFont;
                let font = &hub(cx).read(cx).settings.font;
                let (key, chosen) = if code { ("code", font.code.clone()) } else { ("ui", font.ui.clone()) };
                let menu = cx.new(|cx| FontMenu::new(code, chosen, window, cx));
                cx.subscribe_in(&menu, window, move |this, _, event: &FontEvent, window, cx| {
                    match event {
                        FontEvent::Pointed(family) => {
                            if code {
                                this.trying.code_font = Some(family.clone());
                            } else {
                                this.trying.ui_font = Some(family.clone());
                            }
                            return cx.notify();
                        }
                        FontEvent::Chosen(Some(family)) => set(&["font", key], family.as_ref(), cx),
                        FontEvent::Chosen(None) => remove(&["font", key], cx),
                        FontEvent::Closed => {}
                    }
                    this.close_menu(window, cx);
                })
                .detach();
                self.menu.show(setting, menu.into());
            }
        }
        cx.notify();
    }
}

impl Render for Appearance {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = hub(cx).read(cx).settings.clone();
        // Next to the settings where both have room, and there it stays while they scroll.
        let beside = window.viewport_size().width >= px(BESIDE);
        let preview = self.preview(&s, if beside { Shape::Tall } else { Shape::Flat }, cx);
        let (above, aside) = if beside { (None, Some(preview)) } else { (Some(preview), None) };

        let theme_keys = ["theme.mode", "theme.light", "theme.dark", "theme.accent", "theme.accent_links"];
        let theme = group("Theme", cx).children(theme_keys.into_iter().filter_map(|k| self.render_setting(k, cx)));

        let size_keys = [
            "font.ui",
            "font.size",
            "font.code",
            "font.code_size",
            "font.ligatures",
            "density",
            "view.width",
            "dates",
            "time_format",
            "view.animate_images",
        ];
        let sizes =
            group("Text and spacing", cx).children(size_keys.into_iter().filter_map(|k| self.render_setting(k, cx)));

        let profile_keys =
            ["theme.graph", "profile.show_graph", "profile.show_overview", "profile.readme", "profile.default_tab"];
        let profiles =
            group("Profiles", cx).children(profile_keys.into_iter().filter_map(|k| self.render_setting(k, cx)));

        let groups = above.into_iter().chain([theme, sizes, profiles]);
        let page = page("appearance-settings", groups, cx)
            .track_scroll(&self.scroll)
            .when(beside, |d| d.pr(px(preview::WIDTH + GAP)));
        // The preview lies over the page, so the wheel scrolls the settings from there too.
        let aside = aside.map(|preview| div().absolute().top_0().right_0().w(px(preview::WIDTH)).child(preview));
        div().track_focus(&self.focus).relative().size_full().child(page).children(aside)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_color_can_be_typed_without_its_sign() {
        assert_eq!(typed("8957e5"), Some(Accent::Own(0x8957_e5ff)));
        assert_eq!((typed("#85e"), typed("teal")), (Some(Accent::Own(0x8855_eeff)), Some(Accent::Teal)));
        assert_eq!((typed("mauve"), typed("")), (None, None));
    }

    #[gpui_kit::test]
    fn a_theme_is_seen_before_it_is_chosen(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        cx.update(crate::bind_keys);
        let page = cx.add_window(Appearance::new);
        let seen = |cx: &mut TestAppContext| {
            let shown = |page: &mut Appearance, _: &mut Window, cx: &mut Context<Appearance>| {
                let theme = hub(cx).read(cx).settings.theme.clone();
                page.trying.palette(&theme, cx)
            };
            page.update(cx, shown).unwrap()
        };
        let open = |cx: &mut TestAppContext| {
            page.update(cx, |page, window, cx| page.open_menu(Menu::DarkTheme, window, cx)).unwrap();
            cx.run_until_parked();
        };
        let file = dir.path().join("settings.toml");
        assert_eq!(seen(cx).id, "light");

        // Opening the menu for the dark theme shows that one.
        open(cx);
        assert_eq!(seen(cx).id, "dark");
        cx.simulate_keystrokes(page.into(), "down");
        let pointed = seen(cx);
        assert!(pointed.dark && pointed.id != "dark", "{}", pointed.id);
        cx.simulate_keystrokes(page.into(), "escape");
        assert_eq!(seen(cx).id, "light");
        assert!(!file.exists(), "pointing at a theme wrote the settings");

        // The same for an accent, which goes on top of the theme.
        let green = seen(cx).button_primary_bg_rest;
        let point = |over, cx: &mut TestAppContext| {
            page.update(cx, |page, _, cx| page.trying.point_accent(ui::Accent::Purple, over, cx)).unwrap();
        };
        point(true, cx);
        assert_ne!(seen(cx).button_primary_bg_rest, green);
        point(false, cx);
        assert_eq!(seen(cx).button_primary_bg_rest, green);
        assert!(!file.exists());

        // The chosen one stays, and the preview stays dark with it.
        open(cx);
        cx.simulate_keystrokes(page.into(), "down enter");
        assert_eq!(seen(cx).id, pointed.id);
        assert!(std::fs::read_to_string(&file).unwrap().contains(pointed.id));
    }

    #[gpui_kit::test]
    fn missing_font_shows_notice_uses_default_and_leaves_file_untouched(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let original = "# keep me\n[font]\nui = \"GhostSans\"\ncode = \"NoSuchMono\"\n";
        std::fs::write(&file, original).unwrap();
        crate::code::testing::install(dir.path(), cx);
        cx.update(|cx| {
            fonts::set_installed(
                vec![
                    fonts::FontFamily { name: "Georgia".into(), fixed_width: false },
                    fonts::FontFamily { name: "Menlo".into(), fixed_width: true },
                ],
                cx,
            );
        });
        let page = cx.add_window(Appearance::new);
        cx.run_until_parked();

        page.update(cx, |_, _, cx| {
            let font = &hub(cx).read(cx).settings.font;
            let ui_msg = Appearance::missing_font_notice(false, font.ui.as_deref(), cx);
            let code_msg = Appearance::missing_font_notice(true, font.code.as_deref(), cx);
            assert_eq!(
                ui_msg.as_deref(),
                Some(format!("Not installed: GhostSans. Using {}.", fonts::default_ui_label()).as_str())
            );
            assert_eq!(
                code_msg.as_deref(),
                Some(format!("Not installed: NoSuchMono. Using {}.", fonts::default_code_label()).as_str()),
            );
            let default = ui::Look::default();
            assert_eq!(fonts::resolve(font.ui.as_deref(), default.ui_font.clone(), cx), default.ui_font);
            assert_eq!(fonts::resolve(font.code.as_deref(), default.code_font.clone(), cx), default.code_font);
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    }

    #[gpui_kit::test]
    fn code_font_menu_lists_fixed_width_first_searches_and_keeps_comments(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        std::fs::write(&file, "# user comment\n[font]\nsize = 14\n").unwrap();
        crate::code::testing::install(dir.path(), cx);
        cx.update(crate::bind_keys);
        cx.update(|cx| {
            fonts::set_installed(
                vec![
                    fonts::FontFamily { name: "Fira Code".into(), fixed_width: true },
                    fonts::FontFamily { name: "Georgia".into(), fixed_width: false },
                    fonts::FontFamily { name: "Helvetica".into(), fixed_width: false },
                    fonts::FontFamily { name: "Menlo".into(), fixed_width: true },
                ],
                cx,
            );
        });

        let menu_win = cx.add_window(|window, cx| FontMenu::new(true, None, window, cx));
        cx.run_until_parked();
        // Fixed-width only until "Show all" is switched on.
        let initial = menu_win.update(cx, |m, _, _| m.visible_names()).unwrap();
        assert_eq!(initial, vec![None, Some("Fira Code".into()), Some("Menlo".into())]);

        // Switching "Show all" keeps fixed-width families first, then proportional ones.
        let all = menu_win
            .update(cx, |m, _, cx| {
                m.set_show_all(true, cx);
                m.visible_names()
            })
            .unwrap();
        assert_eq!(
            all,
            vec![
                None,
                Some("Fira Code".into()),
                Some("Menlo".into()),
                Some("Georgia".into()),
                Some("Helvetica".into()),
            ]
        );

        // Search filters across matching families.
        let filtered = menu_win
            .update(cx, |m, window, cx| {
                m.set_query("geo", window, cx);
                m.visible_names()
            })
            .unwrap();
        assert_eq!(filtered, vec![Some("Georgia".into())]);

        // Choosing a font in Appearance writes it and keeps comments; choosing Default removes it.
        let page = cx.add_window(Appearance::new);
        page.update(cx, |page, window, cx| page.open_menu(Menu::CodeFont, window, cx)).unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(page.into(), "down enter");
        cx.run_until_parked();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# user comment"), "{text}");
        assert!(text.contains("Fira Code"), "{text}");

        page.update(cx, |page, window, cx| page.open_menu(Menu::CodeFont, window, cx)).unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(page.into(), "up enter");
        cx.run_until_parked();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# user comment"), "{text}");
        assert!(!text.contains("Fira Code"), "{text}");
    }

    #[gpui_kit::test]
    fn changing_font_size_keeps_scroll_position(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let page = cx.add_window(Appearance::new);
        cx.run_until_parked();

        page.update(cx, |page, _, _| {
            page.scroll.set_offset(point(px(0.), px(-120.)));
        })
        .unwrap();
        cx.run_until_parked();
        let before = page.update(cx, |page, _, _| page.scroll.offset().y).unwrap();
        assert!(before < px(0.), "expected scrolled offset, got {before:?}");

        page.update(cx, |_, _, cx| set(&["font", "size"], 18.0, cx)).unwrap();
        cx.run_until_parked();
        let after = page.update(cx, |page, _, _| page.scroll.offset().y).unwrap();
        assert_eq!(after, before);
    }
}
