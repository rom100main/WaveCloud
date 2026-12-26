//! Root desktop shell:
//! top `TitleBar`, sidebar, queue pane, and `Render` for [`WorkspaceView`].
use conv::{ConvUtil as _, UnwrapOrInf as _};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, TitleBar,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader},
    h_flex,
    input::Input,
    progress::ProgressCircle,
    scroll::Scrollbar,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px, rems, uniform_list,
};

use super::buttons::{icon_button, keyboard_left_button, user_avatar};
use super::keyboard::{KeyboardRegion, SIDEBAR_NAV};
use super::{Page, WorkspaceView};
use crate::update::{UpdatePresentation, Updater};

/// Renders update progress and actions in the title bar, observing [`Updater`].
pub(super) struct UpdateControl {
    updater: Entity<Updater>,
    _subscription: Subscription,
}

impl UpdateControl {
    pub(super) fn new(updater: Entity<Updater>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&updater, |_, _, cx| cx.notify());
        Self {
            updater,
            _subscription: subscription,
        }
    }
}

impl Render for UpdateControl {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const COMPACT_WIDTH_REM: f32 = 68.;

        let compact =
            window.viewport_size().width.as_f32() < window.rem_size().as_f32() * COMPACT_WIDTH_REM;
        let button = Button::new("update-control")
            .ghost()
            .small()
            .icon(Icon::new(IconName::Download));
        let (button, label) = match self.updater.read(cx).presentation() {
            UpdatePresentation::Hidden => return div().into_any_element(),
            UpdatePresentation::Downloading { received, total } => {
                let total = total.filter(|total| *total > 0);
                let progress = total.map_or(0., |total| {
                    received.approx_as::<f32>().unwrap_or_inf()
                        / total.approx_as::<f32>().unwrap_or_inf()
                        * 100.
                });
                (
                    button.disabled(true).tooltip("Downloading update").icon(
                        ProgressCircle::new("update-progress")
                            .size_5()
                            .value(progress)
                            .loading(total.is_none())
                            .accessibility_label("Downloading update")
                            .child(Icon::new(IconName::Download).size_3()),
                    ),
                    "Downloading update",
                )
            }
            UpdatePresentation::Ready { version } => (
                button.tooltip(format!("Restart to update to {version}")),
                "Restart to update",
            ),
            UpdatePresentation::External { version } => (
                button.tooltip(format!("Download WaveCloud {version}")),
                "Download update",
            ),
            UpdatePresentation::Applying => (
                button.tooltip("Installing update").disabled(true),
                "Installing\u{2026}",
            ),
        };
        let button = button
            .accessibility_label(label)
            .when(!compact, |button| button.label(label));
        div()
            .id("title-bar-update")
            .flex_shrink_0()
            .mr_2()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(button.on_click(cx.listener(|this, _, _, cx| {
                this.updater.update(cx, Updater::activate);
            })))
            .into_any_element()
    }
}

impl WorkspaceView {
    fn nav_button(
        &self,
        label: &'static str,
        page: Page,
        index: usize,
        cx: &Context<Self>,
    ) -> Button {
        let focused = self.keyboard.is_focused(KeyboardRegion::Sidebar, index);
        keyboard_left_button(label, label, focused, cx)
            .selected(self.browse.page == page || focused)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.keyboard.set_region(KeyboardRegion::Content);
                this.navigate_to(page.clone(), cx);
            }))
    }

    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut side = v_flex()
            .w_56()
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .id("sidebar")
            .gap_2()
            .p_4()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border);
        for (index, (label, page)) in SIDEBAR_NAV.iter().enumerate() {
            side = side.child(self.nav_button(label, page.clone(), index, cx));
        }
        side = side.child(
            div()
                .pt_6()
                .pb_2()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child("YOUR PLAYLISTS"),
        );
        if self.auth.user.is_none() {
            side = side.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Connect to see your playlists"),
            );
        }
        if !self.auth.playlists.is_empty() {
            side = side.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "sidebar-playlists",
                            self.auth.playlists.len(),
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .filter_map(|ix| {
                                        let playlist = this.auth.playlists.get(ix)?.clone();
                                        let focused = this.keyboard.is_focused(
                                            KeyboardRegion::Sidebar,
                                            ix.saturating_add(SIDEBAR_NAV.len()),
                                        );
                                        Some(
                                            div().pb_2().child(
                                                keyboard_left_button(
                                                    SharedString::from(format!(
                                                        "playlist-{}",
                                                        playlist.id
                                                    )),
                                                    playlist.title.clone(),
                                                    focused,
                                                    cx,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.keyboard
                                                        .set_region(KeyboardRegion::Content);
                                                    this.open_playlist(playlist.clone(), cx);
                                                })),
                                            ),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.sidebar_scroll)
                        .size_full(),
                    )
                    .child(Scrollbar::vertical(&self.sidebar_scroll)),
            );
        }
        side
    }

    fn render_queue(&self, cx: &Context<Self>) -> AnyElement {
        let queue_len = self.playback.read(cx).queue().len();
        if queue_len == 0 {
            return Empty::new()
                .p_2()
                .header(
                    EmptyHeader::new()
                        .description(EmptyDescription::new().child("Your queue is empty.")),
                )
                .into_any_element();
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list(
                    "queue",
                    queue_len,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let playback = this.playback.read(cx);
                        let queue_index = playback.queue_index();
                        let slice: Vec<_> = range
                            .filter_map(|index| {
                                let entry = playback.queue().get(index)?;
                                Some((index, entry.id, entry.track.title.clone()))
                            })
                            .collect();
                        slice
                            .into_iter()
                            .map(|(index, entry_id, title)| {
                                let focused =
                                    this.keyboard.is_focused(KeyboardRegion::Queue, index);
                                div().pb_1().child(
                                    keyboard_left_button(
                                        SharedString::from(format!("queue-entry-{}", entry_id.0)),
                                        title,
                                        focused,
                                        cx,
                                    )
                                    .selected(index == queue_index || focused)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.playback.update(cx, |playback, cx| {
                                                playback.select_queue_entry(index, false, cx);
                                            });
                                        },
                                    )),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.queue_scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&self.queue_scroll))
            .into_any_element()
    }

    fn account_controls(&self, cx: &Context<Self>) -> AnyElement {
        let mut account = h_flex()
            .id("account-controls")
            .occlude()
            .w_56()
            .flex_shrink_0()
            .gap_2();
        if let Some(user) = &self.auth.user {
            account = account
                .child(user_avatar(
                    user.avatar_url.as_deref(),
                    &user.username,
                    rems(2.),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(user.username.clone()),
                )
                .child(
                    icon_button("sign-out", IconName::LogOut, "Sign out").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.sign_out(cx);
                        },
                    )),
                );
        } else {
            account = account.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("Not signed in"),
            );
        }
        account.into_any_element()
    }

    fn top_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        // Documented platform exception: macOS native traffic light buttons occupy
        // a fixed OS inset in non-fullscreen client-decorated windows.
        let traffic_light_inset = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            px(80.)
        } else {
            px(0.)
        };
        TitleBar::new()
            .h_12()
            .pl_0()
            .bg(cx.theme().background)
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .px_4()
                    .gap_4()
                    .child(
                        div().w_56().pl(traffic_light_inset).flex_shrink_0().child(
                            h_flex()
                                .id("history-controls")
                                .occlude()
                                .gap_2()
                                .child(
                                    icon_button("go-back", IconName::ChevronLeft, "Back")
                                        .disabled(!self.history.can_go_back())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.history_step(true, window, cx);
                                        })),
                                )
                                .child(
                                    icon_button("go-forward", IconName::ChevronRight, "Forward")
                                        .disabled(!self.history.can_go_forward())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.history_step(false, window, cx);
                                        })),
                                ),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().flex().justify_center().child(
                            div()
                                .id("global-search")
                                .occlude()
                                .w_96()
                                .max_w_full()
                                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                                    if this
                                        .search_input
                                        .read(cx)
                                        .focus_handle(cx)
                                        .is_focused(window)
                                    {
                                        this.keyboard_focus.focus(window, cx);
                                    }
                                }))
                                .child(Input::new(&self.search_input)),
                        ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .children(self.update_control.clone())
                            .child(self.account_controls(cx)),
                    ),
            )
    }

    fn region_pane(
        id: &'static str,
        region: KeyboardRegion,
        cx: &Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        div().id(id).h_full().on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.hide_keyboard_selection();
                this.keyboard.set_region(region);
                cx.notify();
            }),
        )
    }

    fn workspace_body(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                Self::region_pane("keyboard-sidebar", KeyboardRegion::Sidebar, cx)
                    .child(self.sidebar(cx)),
            )
            .child(
                Self::region_pane("keyboard-content", KeyboardRegion::Content, cx)
                    .flex_1()
                    .min_w_0()
                    .child(self.content(cx)),
            )
            .child(
                Self::region_pane("keyboard-queue", KeyboardRegion::Queue, cx)
                    .w_64()
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_lg().font_semibold().child("Current playlist"))
                    .child(self.render_queue(cx)),
            )
            .into_any_element()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_projection(window.rem_size());
        let root = div()
            .id("keyboard-root")
            .size_full()
            .key_context(if self.keyboard_focus.is_focused(window) {
                "WaveCloud ListNavigation"
            } else {
                "WaveCloud"
            })
            .track_focus(&self.keyboard_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.keyboard.is_visible() {
                        this.hide_keyboard_selection();
                        cx.notify();
                    }
                }),
            );
        Self::bind_keyboard_actions(root, cx)
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.top_bar(window, cx))
            .child(self.workspace_body(cx))
            .child(self.player_bar.clone())
    }
}
