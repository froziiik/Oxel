//! The squares: one for every day of a year, stronger where more happened. How they look is up to
//! the style from the settings, see `graph.rs`.

use std::{cell::Cell, rc::Rc};

use github::profile::{Calendar, Person};
use gpui_kit::{prelude::*, *};
use settings::Graph;
use ui::{ActiveLook, Button, ButtonVariants, DropdownMenu, PopupMenuItem, Selectable, Tooltip, color, time};

use super::graph::{self, GraphStyle, Squares, square};
use crate::{bits::hstack, hub, picture};

/// Room for "Mon", "Wed" and "Fri".
const DAYS_WIDTH: f32 = 32.;
const PAD: f32 = 16.;

/// Emitted when the user clicks a day square (or clicks the selected day again to clear it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySelected(pub Option<String>);

/// Emitted when the user chooses an organization, or the chosen one again to see everything.
pub struct OrganizationSelected(pub Option<Person>);

/// Emitted when the user shows or hides the activity overview.
pub struct OverviewShown(pub bool);

#[derive(Default)]
pub struct CalendarView {
    days: Option<Calendar>,
    pub(super) overview: Option<super::overview::Overview>,
    /// Those contributed to, most first.
    pub(super) orgs: Vec<Person>,
    /// The `id` of the one chosen.
    pub(super) organization: Option<String>,
    pub(super) account: u64,
    pub(super) hide_overview: bool,
    /// `None` is the last twelve months.
    year: Option<i32>,
    /// Room for the whole box, which the page knows.
    pub width: f32,
    /// Where the squares were drawn last.
    drawn: Rc<Cell<Bounds<Pixels>>>,
    /// Week and weekday under the pointer.
    over: Option<(usize, usize)>,
    /// Selected UTC date (`YYYY-MM-DD`), if filtering activity to a single day.
    selected: Option<String>,
    scroll: ScrollHandle,
    /// The style and the year that were scrolled to the end.
    placed: Option<(Graph, Option<i32>)>,
}

impl EventEmitter<DaySelected> for CalendarView {}
impl EventEmitter<OrganizationSelected> for CalendarView {}
impl EventEmitter<OverviewShown> for CalendarView {}

/// `12,345`
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Which weeks get the name of a month above them. The first one is left out when the next
/// month starts right after it, as the two would overlap.
fn months(weeks: &[github::profile::Week]) -> Vec<(usize, &'static str)> {
    let mut names: Vec<(usize, &'static str)> = vec![];
    for (i, week) in weeks.iter().enumerate() {
        let Some(day) = week.contribution_days.first() else { continue };
        let name = time::short_month(&day.date);
        if names.last().is_none_or(|(_, last)| *last != name) {
            names.push((i, name));
        }
    }
    if names.len() > 1 && names[1].0 - names[0].0 < 3 {
        names.remove(0);
    }
    // A month that has only just begun has no room for its name.
    names.retain(|(i, _)| i + 2 <= weeks.len());
    names
}

impl CalendarView {
    pub fn set(&mut self, days: Option<Calendar>, year: Option<i32>, cx: &mut Context<Self>) {
        (self.days, self.year) = (days, year);
        self.over = None;
        cx.notify();
    }

    pub fn set_selected(&mut self, day: Option<String>, cx: &mut Context<Self>) {
        if self.selected != day {
            self.selected = day;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(super) fn drawn_bounds(&self) -> Bounds<Pixels> {
        self.drawn.get()
    }

    /// The side of a square, and the first week there is room for.
    fn fit(&self, style: &GraphStyle, weeks: usize) -> (f32, usize) {
        let room = self.room();
        let step = (room / weeks.max(1) as f32).floor().clamp(style.smallest + style.gap, style.largest + style.gap);
        let shown = if style.scrolls { weeks } else { ((room / step) as usize).min(weeks) };
        (step - style.gap, weeks - shown)
    }

    /// Buttons for the first three organizations, and a menu with the others.
    fn organizations(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.orgs.is_empty() {
            return None;
        }
        let chosen = |org: &Person| self.organization.as_ref() == Some(&org.id);
        let buttons: Vec<_> = self
            .orgs
            .iter()
            .take(3)
            .enumerate()
            .map(|(i, org)| {
                let (active, org) = (chosen(org), org.clone());
                Button::new(("org-filter", i))
                    .accessibility_label(format!("@{}", org.login))
                    .selected(active)
                    .child(picture(self.account, &org.avatar_url, 20., 4., cx))
                    .child(format!("@{}", org.login))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OrganizationSelected((!active).then(|| org.clone())));
                    }))
            })
            .collect();
        let others: Vec<_> = self.orgs.iter().skip(3).map(|org| (org.clone(), chosen(org))).collect();
        let row = hstack(8.).flex_wrap().children(buttons);
        if others.is_empty() {
            return Some(row);
        }
        let active = others.iter().find(|(_, active)| *active).map(|(org, _)| format!("@{}", org.login));
        let view = cx.weak_entity();
        let more = Button::new("more-organizations")
            .selected(active.is_some())
            .label(active.unwrap_or_else(|| "More".into()))
            .dropdown_menu(move |menu, _, _| {
                others.iter().fold(menu, |menu, (org, active)| {
                    let (view, org, active) = (view.clone(), org.clone(), *active);
                    let name = format!("@{}", org.login);
                    menu.item(PopupMenuItem::new(name).checked(active).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |_, cx| {
                            cx.emit(OrganizationSelected((!active).then(|| org.clone())));
                        });
                    }))
                })
            });
        Some(row.child(more))
    }

    fn room(&self) -> f32 {
        self.width - 2. * PAD - DAYS_WIDTH - 2.
    }
}

impl Render for CalendarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let style = graph::style(hub(cx).read(cx).settings.theme.graph);
        let shades = (style.shades)(&p, cx.look().accent);
        let empty = Calendar::default();
        let calendar = self.days.as_ref().unwrap_or(&empty);
        let (size, first) = self.fit(style, calendar.weeks.len().max(53));
        let first = first.min(calendar.weeks.len());
        let step = size + style.gap;
        let weeks = &calendar.weeks[first..];
        let total = calendar.total_contributions;
        let when = self.year.map_or("the last year".to_string(), |y| y.to_string());
        let heading = match (&self.days, total) {
            (None, _) => "Contributions".to_string(),
            (_, 1) => format!("1 contribution in {when}"),
            _ => format!("{} contributions in {when}", grouped(total)),
        };

        let small = || div().text_size(px(12.)).line_height(px(15.));
        let names = months(weeks).into_iter().map(|(i, name)| small().absolute().left(px(i as f32 * step)).child(name));
        let weekdays = [(1, "Mon"), (3, "Wed"), (5, "Fri")];
        let weekdays = weekdays
            .map(|(day, name)| small().absolute().left_0().top(px(day as f32 * step + size / 2. - 7.5)).child(name));

        let cells: Vec<_> = weeks
            .iter()
            .enumerate()
            .flat_map(|(w, week)| {
                week.contribution_days
                    .iter()
                    .map(move |d| (w, d.weekday as usize, (style.level)(d.contribution_count, d.level())))
            })
            .collect();
        // The newest weeks first, as those are left without scrolling too.
        let wide = weeks.len() as f32 * step;
        // Only whole weeks, so none is cut in half at the edge.
        let shown = wide.min((self.room() / step).floor() * step);
        let place = (style.id, self.year);
        if self.days.is_some() && self.placed != Some(place) {
            self.placed = Some(place);
            self.scroll.set_offset(point(px(shown - wide), px(0.)));
        }
        let scrolled = if style.scrolls { f32::from(self.scroll.offset().x) } else { 0. };
        let selected_cell = self.selected.as_deref().and_then(|date| {
            weeks.iter().enumerate().find_map(|(w, week)| {
                week.contribution_days.iter().find(|d| d.date == date).map(|d| (w, d.weekday as usize))
            })
        });
        let painted = Squares {
            style,
            shades,
            size,
            over: self.over,
            ring: color(p.fg_muted),
            selected: selected_cell,
            selected_ring: color(p.border_accent_emphasis),
            dark: p.dark,
        };
        let drawn = self.drawn.clone();
        let squares = canvas(
            move |bounds, _, _| drawn.set(bounds),
            move |bounds, (), window, _| painted.paint(bounds.origin, &cells, window),
        )
        .size_full();

        let tip = self.over.and_then(|(week, day)| {
            let found = weeks.get(week)?.contribution_days.iter().find(|d| d.weekday as usize == day)?;
            let middle = week as f32 * step + size / 2. + scrolled;
            // Kept inside the box at both ends.
            let left = (middle - 130.).clamp(-DAYS_WIDTH, (shown - 260.).max(-DAYS_WIDTH));
            let (what, when) = (style.says)(found);
            let lines = if when.is_some() { 2. } else { 1. };
            let tip = div().w(px(260.)).flex().justify_center().child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(color(p.bg_emphasis))
                    .text_color(color(p.fg_on_emphasis))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(what)
                    .children(when.map(|when| div().opacity(0.75).child(when))),
            );
            // Over everything, or the edge of the page cuts it off.
            let place = anchored().snap_to_window_with_margin(px(8.)).child(tip);
            let top = day as f32 * step - 16. - 18. * lines;
            Some(div().absolute().left(px(left)).top(px(top)).child(deferred(place).with_priority(1)))
        });

        let legend = shades.into_iter().enumerate().map(|(level, shade)| {
            let one = square(style, shade, size.min(11.), p.dark).id(("level", level));
            match style.ranges {
                Some(ranges) => one
                    .role(Role::Image)
                    .aria_label(ranges[level])
                    .tooltip(move |window, cx| Tooltip::new(ranges[level]).build(window, cx)),
                None => one,
            }
        });
        let grid = div()
            .id("contributions")
            .role(Role::Button)
            .aria_label(heading.clone())
            .relative()
            .h(px(7. * step))
            .w(px(wide))
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let at = e.position - this.drawn.get().origin;
                let index = |v: Pixels| (f32::from(v) / step).floor().max(0.) as usize;
                let inside = this.drawn.get().contains(&e.position);
                let over = inside.then(|| (index(at.x), index(at.y).min(6)));
                if over != this.over {
                    this.over = over;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                let bounds = this.drawn.get();
                if !bounds.contains(&e.position()) {
                    return;
                }
                let at = e.position() - bounds.origin;
                let week = (f32::from(at.x) / step).floor().max(0.) as usize;
                let weekday = ((f32::from(at.y) / step).floor().max(0.) as usize).min(6);
                let clicked = this
                    .days
                    .as_ref()
                    .and_then(|cal| cal.weeks.get(first + week))
                    .and_then(|w| w.contribution_days.iter().find(|d| d.weekday as usize == weekday))
                    .map(|d| d.date.clone());
                let Some(date) = clicked else { return };
                this.selected = if this.selected.as_deref() == Some(date.as_str()) { None } else { Some(date) };
                cx.emit(DaySelected(this.selected.clone()));
                cx.notify();
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside {
                    this.over = None;
                    cx.notify();
                }
            }))
            .child(squares);
        let weeks = div().w(px(wide)).child(div().relative().h(px(20.)).children(names)).child(grid);
        let weeks = match style.scrolls {
            // A wheel that turns down is meant for the page.
            true => ui::guards_horizontal_scroll(
                div().id("weeks").w(px(shown)).overflow_x_scroll().restrict_scroll_to_axis(),
            )
            .track_scroll(&self.scroll)
            // Another day is under the pointer then.
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.over.take().is_some() {
                    cx.notify();
                }
            }))
            .child(weeks)
            .into_any_element(),
            false => weeks.into_any_element(),
        };
        let (hidden, view) = (self.hide_overview, cx.weak_entity());
        let settings = Button::new("contribution-settings")
            .small()
            .ghost()
            .label("Contribution settings")
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let view = view.clone();
                menu.item(PopupMenuItem::new("Activity overview").checked(!hidden).on_click(move |_, _, cx| {
                    let _ = view.update(cx, |_, cx| cx.emit(OverviewShown(hidden)));
                }))
            });
        let head = hstack(8.)
            .justify_between()
            .child(div().min_w_0().truncate().text_size(px(16.)).child(heading))
            .child(div().flex_none().child(settings));
        let days = div()
            .p(px(PAD))
            .child(
                div()
                    .flex()
                    .child(
                        div().relative().mt(px(20.)).w(px(DAYS_WIDTH)).h(px(7. * step)).flex_none().children(weekdays),
                    )
                    .child(div().relative().child(weeks).child(div().absolute().top(px(20.)).left_0().children(tip))),
            )
            .child(
                hstack(4.)
                    .pt(px(8.))
                    .when(!style.legend_left, |d| d.justify_end())
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .when(self.days.is_none(), |d| {
                        d.children(graph::loading(&p)).when(!style.legend_left, |d| d.child(div().flex_1()))
                    })
                    .child(div().pr(px(2.)).child("Less"))
                    .children(legend)
                    .child(div().pl(px(2.)).child("More")),
            );
        // As strong as the squares: the most is lightest in the dark.
        let tint = shades[if p.dark { 4 } else { 3 }];
        let overview = self.overview.as_ref().filter(|_| !self.hide_overview).map(|overview| {
            div()
                .p(px(PAD))
                .border_t_1()
                .border_color(color(p.border_default))
                .flex()
                .flex_col()
                .gap(px(16.))
                .children(self.organizations(cx))
                .child(overview.draw(self.account, self.width - 2. * PAD - 2., tint, cx))
        });
        div().flex().flex_col().gap(px(8.)).child(head).child(
            div()
                .w_full()
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_default))
                .child(days)
                .children(overview),
        )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::profile::{Day, Week};

    use super::*;

    fn week(date: &str) -> Week {
        Week { contribution_days: vec![Day { date: date.into(), ..Default::default() }] }
    }

    #[test]
    fn groups_digits() {
        assert_eq!([0, 999, 1000, 1_234_567].map(grouped), ["0", "999", "1,000", "1,234,567"]);
    }

    #[test]
    fn names_months_where_there_is_room() {
        let weeks = ["2025-12-28", "2026-01-04", "2026-01-11", "2026-01-18", "2026-02-01", "2026-02-08", "2026-03-01"];
        assert_eq!(months(&weeks.map(week)), [(1, "Jan"), (4, "Feb")]);
        assert_eq!(months(&[]), []);
    }
}
