//! Buttons in GitHub's sizes.
//!
//! The kit supplies colors, focus, tooltips and events. Its own sizes are not GitHub's, and
//! its small button writes 14 px text into 24 px, so the measures come from here:
//!
//! | Size | Height | Text | Used for |
//! | --- | --- | --- | --- |
//! | default | 32 | 14 | a page's own controls, next to fields |
//! | `small` | 28 | 12 | actions on one thing: a title, a card, a row |
//! | `xsmall` | 24 | 12 | inside dense rows |

use gpui_kit::{
    component::{
        Disableable, Icon, Selectable, Sizable as _, Size,
        button::{self as kit, ButtonVariant, ButtonVariants},
        menu::DropdownMenu,
    },
    prelude::*,
    *,
};

use crate::{ActiveLook, color};

#[derive(Clone, Copy, PartialEq)]
enum Measure {
    XSmall,
    Small,
    Medium,
}

impl Measure {
    /// Height, and the room left and right of the words. In points at the usual text size.
    fn points(self) -> (f32, f32) {
        match self {
            Measure::XSmall => (24., 7.),
            Measure::Small => (28., 9.),
            Measure::Medium => (32., 11.),
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    kit: kit::Button,
    measure: Measure,
    variant: ButtonVariant,
    icon: Option<Icon>,
    label: Option<SharedString>,
    name: Option<SharedString>,
    children: Vec<AnyElement>,
    caret: bool,
    loading: bool,
    disabled: bool,
}

pub fn copy_branch_button(id: &'static str, name: String) -> impl IntoElement {
    gpui_kit::component::clipboard::Clipboard::new(id)
        .with_size(Size::Small)
        .value(name)
        .accessibility_label("Copy branch name")
        .tooltip("Copy branch name")
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Button {
            kit: kit::Button::new(id),
            measure: Measure::Medium,
            variant: ButtonVariant::Default,
            icon: None,
            label: None,
            name: None,
            children: Vec::new(),
            caret: false,
            loading: false,
            disabled: false,
        }
    }

    pub fn small(mut self) -> Self {
        self.measure = Measure::Small;
        self
    }

    pub fn xsmall(mut self) -> Self {
        self.measure = Measure::XSmall;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// What a screen reader says, when it isn't the label.
    pub fn accessibility_label(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.kit = self.kit.tooltip(text);
        self
    }

    /// Shows a spinner in place of the icon, and ignores clicks.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn dropdown_caret(mut self, caret: bool) -> Self {
        self.kit = self.kit.dropdown_caret(caret);
        self.caret = caret;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.kit = self.kit.on_click(handler);
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.kit.style()
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.kit.interactivity()
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.kit = self.kit.selected(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.kit.is_selected()
    }

    fn open(mut self, open: bool) -> Self {
        self.kit = self.kit.open(open);
        self
    }

    fn is_open(&self) -> bool {
        self.kit.is_open()
    }
}

impl ButtonVariants for Button {
    fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }
}

impl DropdownMenu for Button {}

impl Button {
    fn into_kit(self, cx: &App) -> kit::Button {
        // An icon with a caret beside it isn't a square either.
        let words = self.label.is_some() || !self.children.is_empty() || self.caret && self.icon.is_some();
        let bare = self.variant.is_link() || self.variant.is_text();
        // GitHub's icons are quieter than the words, unless the button has a color of its own.
        let quiet = matches!(self.variant, ButtonVariant::Default | ButtonVariant::Ghost)
            && !self.disabled
            && !self.kit.is_selected();

        let (height, side) = self.measure.points();
        let text = if self.measure == Measure::Medium { Size::Medium } else { Size::XSmall };
        // With no icon slot the kit would insert one, moving neighboring controls.
        let overlay = self.loading && self.icon.is_none() && self.label.is_some();
        let mut kit = self
            .kit
            .with_variant(self.variant)
            .with_size(text)
            .loading(self.loading && !overlay)
            .disabled(self.disabled || overlay);
        if !self.disabled && !self.loading && kit.style().mouse_cursor.is_none() {
            kit = kit.cursor_pointer();
        }
        if !bare {
            let height = rems(height / 16.);
            // What the caller has set stays.
            let (size, padding) = (kit.style().size.clone(), kit.style().padding.clone());
            if size.height.is_none() {
                kit = kit.h(height);
            }
            if size.width.is_none() && !words {
                kit = kit.w(height);
            }
            if padding.left.is_none() {
                kit = kit.px(if words { rems(side / 16.) } else { rems(0.) });
            }
        }
        if let Some(name) = self.name.or_else(|| self.label.clone()) {
            kit = kit.accessibility_label(name);
        }
        let icon = self.icon.filter(|_| !self.loading).map(|icon| {
            let icon = icon.size(px(16.));
            if quiet { icon.text_color(color(cx.palette().fg_muted)) } else { icon }
        });
        kit.font_weight(FontWeight::MEDIUM)
            .children(icon)
            .children(self.label.map(|label| {
                div()
                    .relative()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .when(overlay, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(crate::Spinner::new()),
                        )
                    })
                    .child(div().when(overlay, |d| d.opacity(0.)).child(label))
            }))
            .children(self.children)
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        self.into_kit(cx)
    }
}

/// The smaller size of a field or a spinner, next to small buttons.
pub trait Small {
    fn small(self) -> Self;
}

impl Small for crate::Input {
    fn small(self) -> Self {
        self.with_size(Size::Small).h(rems(1.75)).text_size(rems(0.75))
    }
}

impl Small for crate::Switch {
    fn small(self) -> Self {
        self.with_size(Size::Small)
    }
}

impl Small for crate::Spinner {
    fn small(self) -> Self {
        self.with_size(Size::Small)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[gpui_kit::test]
    fn interactive_buttons_use_pointer_cursor_and_disabled_or_loading_do_not(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(crate::Look::default(), WindowAppearance::Light, cx);
            assert_eq!(
                Button::new("account").ghost().into_kit(cx).style().mouse_cursor,
                Some(CursorStyle::PointingHand)
            );
            assert_eq!(
                Button::new("save").label("Save").into_kit(cx).style().mouse_cursor,
                Some(CursorStyle::PointingHand)
            );
            assert_eq!(Button::new("off").disabled(true).into_kit(cx).style().mouse_cursor, None);
            assert_eq!(Button::new("busy").label("Save").loading(true).into_kit(cx).style().mouse_cursor, None);
            assert_eq!(
                Button::new("busy-icon").icon(crate::Octicon::Sync).loading(true).into_kit(cx).style().mouse_cursor,
                None
            );
            assert_eq!(
                Button::new("custom").cursor_default().into_kit(cx).style().mouse_cursor,
                Some(CursorStyle::Arrow)
            );
        });
    }
}
