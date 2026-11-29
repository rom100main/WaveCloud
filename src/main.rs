mod api;
mod ui;

use gpui_kit::*;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            // SoundCloud's orange is the product accent; the rest uses semantic theme roles.
            let theme = gpui_kit::component::Theme::global_mut(cx);
            theme.primary = rgb(0xff5500).into();
            theme.primary_hover = rgb(0xe64c00).into();
            theme.primary_active = rgb(0xcc4400).into();
            let orange = theme.primary;
            let hover = theme.primary_hover;
            let active = theme.primary_active;
            theme.button_primary = orange;
            theme.button_primary_hover = hover;
            theme.button_primary_active = active;
            theme.tokens.button_primary = orange.into();
            theme.tokens.button_primary_hover = hover.into();
            theme.tokens.button_primary_active = active.into();
            gpui_kit::component::Theme::sync_base(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1440.), px(900.)),
                    cx,
                ))),
                window_min_size: Some(size(px(900.), px(600.))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("SoundCumulus");
                cx.new(|cx| ui::SoundCumulus::new(window, cx))
            })
            .expect("Could not open SoundCumulus");
            cx.activate(true);
        });
}
