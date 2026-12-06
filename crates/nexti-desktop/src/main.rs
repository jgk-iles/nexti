//! Nexti desktop (GPUI). Main MVP client: study, browse, edit, and pair with
//! your own agent over ACP. Works fully local with no account.

use gpui::{
    App, Bounds, Context, SharedString, Window, WindowBounds, WindowOptions, div, prelude::*, px,
    rgb, size,
};
use gpui_platform::application;

struct Home {
    title: SharedString,
}

impl Render for Home {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .justify_center()
            .items_center()
            .gap_2()
            .bg(rgb(0x111318))
            .text_color(rgb(0xe8e8ea))
            .child(div().text_xl().child(self.title.clone()))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(0x9a9aa2))
                    .child("Nothing due. Import a deck to begin."),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Home {
                    title: "Nexti".into(),
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
