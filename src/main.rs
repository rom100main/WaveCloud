#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod audio;
mod auth;
mod soundcloud;
mod ui;
mod update;

use gpui_kit::{
    AppContext, AssetSource, Bounds, Result, SharedString, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions, point, px, rgb, size,
};
use soundcloud::SoundCloudClient;

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Download,
        LogOut,
        Music,
        Repeat,
        Repeat1,
        Shuffle,
        SkipBack,
        SkipForward,
        UserRound,
        Volume2
    ]
);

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
            update::init(cx);
            ui::init_shortcuts(cx);
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            // SoundCloud's orange is the product accent; the rest uses semantic theme roles.
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.primary = rgb(0x00ff_5500).into();
                theme.primary_hover = rgb(0x00e6_4c00).into();
                theme.primary_active = rgb(0x00cc_4400).into();
                theme.button_primary = theme.primary;
                theme.button_primary_hover = theme.primary_hover;
                theme.button_primary_active = theme.primary_active;
            });
            let options = WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some("wavecloud".into()),
                window_bounds: Some(WindowBounds::Maximized(Bounds::centered(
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
            let client = match SoundCloudClient::new() {
                Ok(client) => client,
                Err(error) => {
                    eprintln!("Could not initialize WaveCloud network client: {error}");
                    return;
                }
            };
            let open = gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("WaveCloud");
                let view = cx.new(|cx| ui::WorkspaceView::new(client, window, cx));
                view.update(cx, |view, cx| {
                    if !view.restore_saved_session(cx) {
                        view.start_login(window, cx);
                    }
                });
                view
            });
            cx.spawn(async move |cx| {
                if let Err(error) = open.await {
                    eprintln!("Could not open WaveCloud: {error}");
                    return;
                }
                cx.update(|cx| cx.activate(true));
            })
            .detach();
        });
}
