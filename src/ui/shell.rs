use super::components::{icon_button, keyboard_left_button, user_avatar};
use super::keyboard::SIDEBAR_NAV;
use super::{KeyboardRegion, Page, SoundCumulus};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable, StyledExt};
use gpui_kit::component::{ActiveTheme, TitleBar, button::Button, h_flex, input::Input, v_flex};
use gpui_kit::{
    AnyElement, Context, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, SharedString, Stateful, Styled, Window, div, px, uniform_list,
};

impl SoundCumulus {
    fn is_region_cursor(&self, region: KeyboardRegion, index: usize) -> bool {
        self.keyboard_selection_visible
            && self.keyboard_region == region
            && match region {
                KeyboardRegion::Sidebar => self.sidebar_cursor == Some(index),
                KeyboardRegion::Content => self.content_cursor == Some(index),
                KeyboardRegion::Queue => self.queue_cursor == Some(index),
            }
    }

    fn nav_button(
        &self,
        label: &'static str,
        page: Page,
        index: usize,
        cx: &Context<Self>,
    ) -> Button {
        let focused = self.is_region_cursor(KeyboardRegion::Sidebar, index);
        keyboard_left_button(label, label, focused, cx)
            .selected(self.browse.page == page || focused)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.keyboard_region = KeyboardRegion::Content;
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
        if self.session.user.is_none() {
            side = side.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Connect to see your playlists"),
            );
        }
        if !self.session.playlists.is_empty() {
            side = side.child(
                uniform_list(
                    "sidebar-playlists",
                    self.session.playlists.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| {
                                let playlist = this.session.playlists.get(ix)?.clone();
                                let focused = this.is_region_cursor(
                                    KeyboardRegion::Sidebar,
                                    ix.saturating_add(SIDEBAR_NAV.len()),
                                );
                                Some(
                                    div().pb_2().child(
                                        keyboard_left_button(
                                            SharedString::from(format!(
                                                "playlist-{}",
                                                playlist.key()
                                            )),
                                            playlist.title.clone(),
                                            focused,
                                            cx,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.keyboard_region = KeyboardRegion::Content;
                                                this.open_playlist(playlist.clone(), cx);
                                            }),
                                        ),
                                    ),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.sidebar_scroll)
                .flex_1()
                .min_h_0(),
            );
        }
        side
    }

    fn render_queue(&self, cx: &Context<Self>) -> AnyElement {
        if self.session.queue.is_empty() {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Your queue is empty")
                .into_any_element();
        }
        uniform_list(
            "queue",
            self.session.queue.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let track = this.session.queue.get(index)?.clone();
                        let focused = this.is_region_cursor(KeyboardRegion::Queue, index);
                        Some(
                            div().pb_1().child(
                                keyboard_left_button(
                                    SharedString::from(format!("queue-{index}-{}", track.key())),
                                    track.title.clone(),
                                    focused,
                                    cx,
                                )
                                .selected(index == this.session.queue_index || focused)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.select_queue_track(index, track.clone(), false, cx);
                                    },
                                )),
                            ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.queue_scroll)
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    fn account_controls(&self, cx: &Context<Self>) -> AnyElement {
        let mut account = h_flex()
            .id("account-controls")
            .occlude()
            .w_56()
            .flex_shrink_0()
            .gap_2();
        if let Some(user) = &self.session.user {
            account = account
                .child(user_avatar(user.avatar_url.as_deref(), px(32.), cx))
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
                        |this, _, window, cx| {
                            this.sign_out(window, cx);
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
                                        .disabled(self.session.back_stack.is_empty())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.history_step(true, window, cx);
                                        })),
                                )
                                .child(
                                    icon_button("go-forward", IconName::ChevronRight, "Forward")
                                        .disabled(self.session.forward_stack.is_empty())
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
                    .child(self.account_controls(cx)),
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
                this.keyboard_region = region;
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

impl Render for SoundCumulus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .id("keyboard-root")
            .size_full()
            .key_context(if self.keyboard_focus.is_focused(window) {
                "SoundCumulus ListNavigation"
            } else {
                "SoundCumulus"
            })
            .track_focus(&self.keyboard_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.keyboard_selection_visible {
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
            .child(self.player_bar(window, cx))
    }
}
