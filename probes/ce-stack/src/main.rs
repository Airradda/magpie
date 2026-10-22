use gpui::{
    App, Bounds, Context, Render, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb,
    size,
};

struct ProbeWindow;

impl Render for ProbeWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x202020))
            .text_color(rgb(0xffffff))
            .child("Magpie GPUI CE build probe")
    }
}

fn main() {
    gpui_ce_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(480.0), px(240.0)), cx);
        cx.open_window(
            WindowOptions::new()
                .app_id(Some("dev.airradda.magpie.ce-stack-probe".into()))
                .window_bounds(Some(WindowBounds::Windowed(bounds))),
            |_, cx| cx.new(|_| ProbeWindow),
        )
        .expect("open GPUI CE probe window");
        cx.activate(true);
    });
}
