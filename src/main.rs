#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod api;
mod comment_timeline;
#[cfg(target_os = "macos")]
mod login;
mod play_order;
#[cfg(target_os = "macos")]
mod player;
mod ui;

use gpui_kit::*;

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
    gpui_kit::application()
        .with_assets(AppAssets)
        .with_http_client(std::sync::Arc::new(reqwest_client::ReqwestClient::new()))
        .run(|cx| {
            gpui_kit::init(cx);
            ui::init_shortcuts(cx);
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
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
            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("SoundCumulus");
                let view = cx.new(|cx| ui::SoundCumulus::new(window, cx));
                view.update(cx, |view, cx| {
                    view.start_clock(window, cx);
                    #[cfg(target_os = "macos")]
                    view.start_login(window, cx);
                });
                view
            })
            .expect("Could not open SoundCumulus");
            cx.activate(true);
        });
}
