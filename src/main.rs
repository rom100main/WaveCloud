#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod api;
mod comment_timeline;
mod login;
mod play_order;
mod player;
mod ui;

use gpui_kit::{
    AppContext, AssetSource, Bounds, Result, SharedString, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions, point, px, rgb, size,
};

gpui_kit::assets::icon_assets!(ExtraIcons, [LogOut, UserRound, Shuffle, Repeat, Repeat1]);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn main() {
    #[cfg(target_os = "windows")]
    // SAFETY: Called at the very start of `main` before any other threads exist,
    // as required by `gpui-webview` so the WebView2 child view renders on Windows.
    unsafe {
        std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "true");
    }

    #[cfg(target_os = "linux")]
    let app = gpui_kit::platform::linux(gpui_kit::WindowingModes::X11);
    #[cfg(not(target_os = "linux"))]
    let app = gpui_kit::application();

    app.with_assets(AppAssets)
        .with_http_client(std::sync::Arc::new(reqwest_client::ReqwestClient::new()))
        .run(|cx| {
            gpui_kit::init(cx);
            ui::init_shortcuts(cx);
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            // SoundCloud's orange is the product accent; the rest uses semantic theme roles.
            let theme = gpui_kit::component::Theme::global_mut(cx);
            theme.primary = rgb(0x00ff_5500).into();
            theme.primary_hover = rgb(0x00e6_4c00).into();
            theme.primary_active = rgb(0x00cc_4400).into();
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
                #[cfg(target_os = "linux")]
                app_id: Some("soundcumulus".into()),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1440.), px(900.)),
                    cx,
                ))),
                window_min_size: Some(size(px(900.), px(600.))),
                window_decorations: Some(WindowDecorations::Client),
                titlebar: Some(TitlebarOptions {
                    // Center the native macOS controls in the 48px toolbar.
                    traffic_light_position: Some(point(px(9.), px(17.))),
                    ..gpui_kit::component::TitleBar::title_bar_options()
                }),
                ..gpui_kit::component::TitleBar::window_options()
            };
            if let Err(error) = gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("SoundCumulus");
                let view = cx.new(|cx| ui::SoundCumulus::new(window, cx));
                view.update(cx, |view, cx| {
                    ui::SoundCumulus::start_clock(window, cx);
                    view.start_login(window, cx);
                });
                view
            }) {
                eprintln!("Could not open SoundCumulus: {error}");
                return;
            }
            cx.activate(true);
        });
}
