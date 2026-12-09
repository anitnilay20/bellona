use bellona_core::HierarchyBus;
use gpui_kit::prelude::*;

struct BellonaApp {
    _bus: HierarchyBus,
}

impl Render for BellonaApp {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child("Bellona Command Center")
            .child("Dictator → Commanders → Soldiers (GPUI Shell Ready)")
    }
}

fn main() {
    let bus = HierarchyBus::new(256);
    gpui_platform::application().run(move |cx| {
        gpui_kit::install(cx);
        cx.spawn(async move |cx| {
            cx.open_window(WindowOptions::default(), |_window, cx| {
                cx.new(|_| BellonaApp { _bus: bus })
            })
            .ok();
        })
        .detach();
    });
}
