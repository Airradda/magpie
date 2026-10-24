use gpui::{
    App, Bounds, Context, Render, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb,
    size,
};

struct MagpieWindow;

impl Render for MagpieWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x202020))
            .text_color(rgb(0xffffff))
            .child("Magpie")
    }
}

fn main() {
    gpui_ce_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(480.0), px(240.0)), cx);
        cx.open_window(
            WindowOptions::new()
                .app_id(Some("dev.airradda.magpie".into()))
                .window_bounds(Some(WindowBounds::Windowed(bounds))),
            |_, cx| cx.new(|_| MagpieWindow),
        )
        .expect("open Magpie window");
        cx.activate(true);
    });
}
