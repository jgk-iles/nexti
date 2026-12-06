//! Small building blocks shared by every screen: buttons, key hints and
//! badges, all drawn from the theme so screens stay consistent.

use gpui::{Div, Rgba, SharedString, Stateful, div, prelude::*, px};

use crate::theme::{MONO_FONT, RADIUS_MD, RADIUS_SM, Theme};

/// A key hint such as `Space` or `Ctrl K`.
pub fn kbd(t: &Theme, key: impl Into<SharedString>) -> Div {
    div()
        .font_family(MONO_FONT)
        .text_size(px(11.))
        .px(px(6.))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(t.line)
        .bg(t.raised)
        .text_color(t.muted)
        .child(key.into())
}

/// A key hint that sits on an accent fill.
fn kbd_on_accent(t: &Theme, key: impl Into<SharedString>) -> Div {
    let mut fill = t.on_accent;
    fill.a = 0.18;
    div()
        .font_family(MONO_FONT)
        .text_size(px(11.))
        .px(px(6.))
        .rounded(px(RADIUS_SM))
        .bg(fill)
        .text_color(t.on_accent)
        .child(key.into())
}

fn base(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_2()
        .h(px(36.))
        .px(px(14.))
        .rounded(px(RADIUS_MD))
        .text_sm()
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .child(label.into())
}

/// Secondary action: a raised button with a hairline border.
pub fn button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    key: Option<&'static str>,
) -> Stateful<Div> {
    let hover = t.raised;
    base(id, label)
        .border_1()
        .border_color(t.line)
        .bg(t.surface)
        .text_color(t.text)
        .hover(move |s| s.bg(hover))
        .when_some(key, |el, k| el.child(kbd(t, k)))
}

/// The one obvious next action on a screen.
pub fn primary_button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    key: Option<&'static str>,
) -> Stateful<Div> {
    let mut hover = t.accent;
    hover.a = 0.88;
    base(id, label)
        .bg(t.accent)
        .text_color(t.on_accent)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .hover(move |s| s.bg(hover))
        .when_some(key, |el, k| el.child(kbd_on_accent(t, k)))
}

/// A borderless button for toolbars.
#[allow(dead_code)] // used by the study screen
pub fn ghost_button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    key: Option<&'static str>,
) -> Stateful<Div> {
    let hover = t.raised;
    base(id, label)
        .h(px(32.))
        .px(px(10.))
        .text_color(t.muted)
        .hover(move |s| s.bg(hover))
        .when_some(key, |el, k| el.child(kbd(t, k)))
}

/// A small pill, such as a count or a "proposed" marker.
pub fn badge(text: impl Into<SharedString>, fg: Rgba, bg: Rgba) -> Div {
    div()
        .flex_none()
        .px(px(7.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text.into())
}

/// A row of key hints along the bottom of a screen, with an optional note
/// (the latest notice, or where the collection lives) on the right.
pub fn hint_bar(t: &Theme, hints: &[(&'static str, &'static str)], note: SharedString) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(18.))
        .text_xs()
        .text_color(t.subtle)
        .children(hints.iter().map(|(key, what)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(kbd(t, *key))
                .child(*what)
        }))
        .child(div().flex_1())
        .child(div().max_w(px(520.)).truncate().child(note))
}
