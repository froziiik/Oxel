//! What a page in a tab has to offer.

use std::rc::Rc;

use gpui_kit::*;
use ui::{ButtonVariant, Octicon, WindowExt};

use crate::{Route, route::Mark};

/// Closes a tab, whatever is in it.
pub type CloseTab = Rc<dyn Fn(&mut Window, &mut App)>;

pub trait Page: Render + Focusable {
    fn tab_hint(&self, cx: &App) -> SharedString {
        self.title(cx)
    }

    fn pull_branch(&self) -> Option<&str> {
        None
    }
    /// Raw issue or pull request subject without a trailing number.
    fn thread_subject(&self, _: &App) -> Option<SharedString> {
        None
    }

    fn window_title(&self, cx: &App) -> SharedString {
        let _ = cx;
        "Oxel".into()
    }

    fn title(&self, cx: &App) -> SharedString;
    /// The tab's icon and its color.
    fn icon(&self, cx: &App) -> (Octicon, u32);
    /// Where this is, in the bar above the page.
    fn heading(&self, cx: &App) -> SharedString {
        self.title(cx)
    }
    /// The account, address and shape of a picture to show instead of the icon. Organizations
    /// and repositories have square ones.
    fn picture(&self, _: &App) -> Option<(u64, String, bool)> {
        None
    }
    /// How far this page is currently scrolled vertically, if it scrolls as a whole page.
    fn scroll_top(&self, _: &App) -> Option<Pixels> {
        None
    }
    /// How much is new here. Only the inbox counts something.
    fn count(&self, _: &App) -> usize {
        0
    }
    /// Asks before the tab closes, if something would be lost. Returns whether it asks: then `close`
    /// closes the tab later, or never.
    fn ask_before_closing(&self, _: &mut Window, _: &mut Context<Self>, _close: CloseTab) -> bool
    where
        Self: Sized,
    {
        false
    }
    /// Where the page went since it was opened, if it moves in place.
    fn route(&self) -> Option<Route> {
        None
    }
    /// Goes to another part of the same page, for Back and Forward. False if `route` is none.
    fn go(&mut self, _route: &Route, _: &mut Window, _: &mut Context<Self>) -> bool
    where
        Self: Sized,
    {
        false
    }
    /// What can be done here right now, for the palette.
    fn actions(&self, _: &mut Context<Self>) -> Vec<PageAction>
    where
        Self: Sized,
    {
        vec![]
    }
    /// Goes to a part of the page that a link points to, once it is there.
    fn point(&mut self, _mark: Mark, _: &mut Window, _: &mut Context<Self>)
    where
        Self: Sized,
    {
    }
}

/// Something that can be done on a page. `run` looks again whether it still can.
#[derive(Clone)]
pub struct PageAction {
    /// Stays the same, however it is called right now.
    pub id: &'static str,
    pub name: SharedString,
    pub icon: Octicon,
    pub keys: Option<&'static str>,
    pub run: Run,
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

impl PageAction {
    pub fn new(
        id: &'static str,
        name: impl Into<SharedString>,
        icon: Octicon,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id, name: name.into(), icon, keys: None, run: Rc::new(run) }
    }

    pub fn keys(self, keys: Option<&'static str>) -> Self {
        Self { keys, ..self }
    }
}

/// An action that changes the page it belongs to.
pub(crate) fn action<V: 'static>(
    id: &'static str,
    name: impl Into<SharedString>,
    icon: Octicon,
    cx: &Context<V>,
    run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> PageAction {
    let view = cx.weak_entity();
    PageAction::new(id, name, icon, move |window, cx| {
        let _ = view.update(cx, |this, cx| run(this, window, cx));
    })
}

/// What the palette asks before something with consequences whose button asks nothing: there, loose
/// spelling and one Return are enough.
pub(crate) struct Question {
    pub title: String,
    pub about: String,
    pub danger: bool,
}

impl Question {
    /// The focus starts on Cancel, so the Return that chose the entry can't confirm it.
    pub fn ask(
        self,
        ok: &'static str,
        window: &mut Window,
        cx: &mut App,
        yes: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        let yes = Rc::new(yes);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let yes = yes.clone();
            dialog
                .title(self.title.clone())
                .description(self.about.clone())
                .show_cancel(true)
                .ok_text(ok)
                .ok_variant(if self.danger { ButtonVariant::Danger } else { ButtonVariant::Primary })
                .on_ok(move |_, window, cx| {
                    yes(window, cx);
                    true
                })
        });
    }
}

/// Any page, for a list of tabs.
pub trait AnyPage {
    fn tab_hint(&self, cx: &App) -> SharedString;
    fn pull_branch(&self, cx: &App) -> Option<String>;
    fn thread_subject(&self, cx: &App) -> Option<SharedString>;
    fn window_title(&self, cx: &App) -> SharedString;
    fn view(&self) -> AnyView;
    fn title(&self, cx: &App) -> SharedString;
    fn icon(&self, cx: &App) -> (Octicon, u32);
    fn heading(&self, cx: &App) -> SharedString;
    fn picture(&self, cx: &App) -> Option<(u64, String, bool)>;
    fn scroll_top(&self, cx: &App) -> Option<Pixels>;
    fn count(&self, cx: &App) -> usize;
    fn route(&self, cx: &App) -> Option<Route>;
    fn go(&self, route: &Route, window: &mut Window, cx: &mut App) -> bool;
    fn point(&self, mark: Mark, window: &mut Window, cx: &mut App);
    fn actions(&self, cx: &mut App) -> Vec<PageAction>;
    fn focus(&self, window: &mut Window, cx: &mut App);
    fn ask_before_closing(&self, window: &mut Window, cx: &mut App, close: CloseTab) -> bool;
}

impl<V: Page> AnyPage for Entity<V> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn window_title(&self, cx: &App) -> SharedString {
        self.read(cx).window_title(cx)
    }
    fn tab_hint(&self, cx: &App) -> SharedString {
        self.read(cx).tab_hint(cx)
    }
    fn pull_branch(&self, cx: &App) -> Option<String> {
        self.read(cx).pull_branch().map(str::to_owned)
    }
    fn thread_subject(&self, cx: &App) -> Option<SharedString> {
        self.read(cx).thread_subject(cx)
    }
    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).title(cx)
    }
    fn icon(&self, cx: &App) -> (Octicon, u32) {
        self.read(cx).icon(cx)
    }
    fn heading(&self, cx: &App) -> SharedString {
        self.read(cx).heading(cx)
    }
    fn picture(&self, cx: &App) -> Option<(u64, String, bool)> {
        self.read(cx).picture(cx)
    }
    fn scroll_top(&self, cx: &App) -> Option<Pixels> {
        self.read(cx).scroll_top(cx)
    }
    fn count(&self, cx: &App) -> usize {
        self.read(cx).count(cx)
    }
    fn route(&self, cx: &App) -> Option<Route> {
        self.read(cx).route()
    }
    fn go(&self, route: &Route, window: &mut Window, cx: &mut App) -> bool {
        self.update(cx, |page, cx| page.go(route, window, cx))
    }
    fn point(&self, mark: Mark, window: &mut Window, cx: &mut App) {
        self.update(cx, |page, cx| page.point(mark, window, cx));
    }
    fn actions(&self, cx: &mut App) -> Vec<PageAction> {
        self.update(cx, |page, cx| page.actions(cx))
    }
    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus_handle(cx).focus(window, cx);
    }
    fn ask_before_closing(&self, window: &mut Window, cx: &mut App, close: CloseTab) -> bool {
        self.update(cx, |page, cx| page.ask_before_closing(window, cx, close))
    }
}
