use super::components::left_button;
use super::keyboard::{
    ActivateSelection, FocusContent, FocusQueue, FocusSearch, FocusSidebar, MoveSelectionDown,
    MoveSelectionUp, NavigateBack, NavigateForward, NextTab, NextTrack, PlaySelection, PreviousTab,
    PreviousTrack, TogglePlayback,
};
use super::{KeyboardRegion, Page, SoundCumulus};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, TitleBar, button::Button, button::ButtonVariants, input::Input,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, ScrollStrategy, SharedString, Stateful, Styled, Window, div, img, px, uniform_list,
};

impl SoundCumulus {
    fn nav_button(
        &self,
        label: &'static str,
        page: Page,
        index: usize,
        cx: &Context<Self>,
    ) -> Button {
        let selected = self.page == page;
        left_button(label, label)
            .selected(
                selected
                    || (self.keyboard_selection_visible
                        && self.keyboard_region == KeyboardRegion::Sidebar
                        && self.sidebar_cursor == Some(index)),
            )
            .when(
                self.keyboard_selection_visible
                    && self.keyboard_region == KeyboardRegion::Sidebar
                    && self.sidebar_cursor == Some(index),
                |button| button.border_1().border_color(cx.theme().ring),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.keyboard_region = KeyboardRegion::Content;
                this.navigate_to(page.clone(), cx);
            }))
    }

    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut side = div()
            .w_56()
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .id("sidebar")
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(self.nav_button("Home", Page::Home, 0, cx))
            .child(self.nav_button("Feed", Page::Feed, 1, cx))
            .child(self.nav_button("Search", Page::Search, 2, cx))
            .child(self.nav_button("Library", Page::Library, 3, cx))
            .child(
                div()
                    .pt_6()
                    .pb_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child("YOUR PLAYLISTS"),
            );
        if self.user.is_none() {
            side = side.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Connect to see your playlists"),
            );
        }
        if !self.playlists.is_empty() {
            side = side.child(
                uniform_list(
                    "sidebar-playlists",
                    self.playlists.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| {
                                let playlist = this.playlists.get(ix)?.clone();
                                let sidebar_index = ix.saturating_add(4);
                                let focused = this.keyboard_selection_visible
                                    && this.keyboard_region == KeyboardRegion::Sidebar
                                    && this.sidebar_cursor == Some(sidebar_index);
                                Some(
                                    div().pb_2().child(
                                        left_button(
                                            SharedString::from(format!(
                                                "playlist-{}",
                                                playlist.key()
                                            )),
                                            playlist.title.clone(),
                                        )
                                        .selected(focused)
                                        .when(focused, |button| {
                                            button.border_1().border_color(cx.theme().ring)
                                        })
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
        if self.queue.is_empty() {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Your queue is empty")
                .into_any_element();
        }
        uniform_list(
            "queue",
            self.queue.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let track = this.queue.get(index)?.clone();
                        let focused = this.keyboard_selection_visible
                            && this.keyboard_region == KeyboardRegion::Queue
                            && this.queue_cursor == Some(index);
                        Some(
                            div().pb_1().child(
                                left_button(
                                    SharedString::from(format!("queue-{}", track.key())),
                                    track.title.clone(),
                                )
                                .selected(index == this.queue_index || focused)
                                .when(focused, |button| {
                                    button.border_1().border_color(cx.theme().ring)
                                })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.bump_collection_generation();
                                        this.pending_collection = None;
                                        this.queue_index = index;
                                        this.play_order.reset(this.queue.len(), index);
                                        this.play_track(track.clone(), cx);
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
        let mut account = div()
            .id("account-controls")
            .occlude()
            .w_56()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2();
        if let Some(user) = &self.user {
            let avatar = user.avatar_url.as_ref().map_or_else(
                || {
                    div()
                        .size_8()
                        .rounded_full()
                        .bg(cx.theme().muted)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(IconName::UserRound)
                        .into_any_element()
                },
                |url| {
                    img(SharedString::from(url.clone()))
                        .size_8()
                        .rounded_full()
                        .into_any_element()
                },
            );
            account = account
                .child(avatar)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(user.username.clone()),
                )
                .child(
                    Button::new("sign-out")
                        .ghost()
                        .icon(IconName::LogOut)
                        .tooltip("Sign out")
                        .accessibility_label("Sign out")
                        .on_click(cx.listener(|this, _, _, cx| {
                            #[cfg(target_os = "macos")]
                            this.sign_out(cx);
                            #[cfg(not(target_os = "macos"))]
                            let _ = (this, cx);
                        })),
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
                div()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div().w_56().pl(traffic_light_inset).flex_shrink_0().child(
                            div()
                                .id("history-controls")
                                .occlude()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("go-back")
                                        .ghost()
                                        .icon(IconName::ChevronLeft)
                                        .tooltip("Back")
                                        .accessibility_label("Back")
                                        .disabled(self.back_stack.is_empty())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.history_step(true, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("go-forward")
                                        .ghost()
                                        .icon(IconName::ChevronRight)
                                        .tooltip("Forward")
                                        .accessibility_label("Forward")
                                        .disabled(self.forward_stack.is_empty())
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

    fn bind_keyboard_actions(
        root: Stateful<gpui_kit::Div>,
        cx: &Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        root.on_action(cx.listener(|this, _: &TogglePlayback, _, cx| this.toggle_playback(cx)))
            .on_action(cx.listener(|this, _: &MoveSelectionUp, window, cx| {
                this.move_keyboard_selection(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveSelectionDown, window, cx| {
                this.move_keyboard_selection(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateSelection, window, cx| {
                this.activate_keyboard_selection(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PlaySelection, window, cx| {
                this.activate_keyboard_selection(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousTrack, _, cx| {
                this.shift_queue(false, false, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTrack, _, cx| {
                this.shift_queue(true, false, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| {
                this.change_tab_from_keyboard(false, cx);
            }))
            .on_action(
                cx.listener(|this, _: &NextTab, _, cx| this.change_tab_from_keyboard(true, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                this.keyboard_region = KeyboardRegion::Content;
                this.history_step(true, window, cx);
                this.keyboard_focus.focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
                this.keyboard_region = KeyboardRegion::Content;
                this.history_step(false, window, cx);
                this.keyboard_focus.focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSidebar, window, cx| {
                this.hide_keyboard_selection();
                this.keyboard_region = KeyboardRegion::Sidebar;
                this.keyboard_selection_visible = true;
                this.sidebar_cursor = Some(
                    this.sidebar_cursor
                        .unwrap_or(0)
                        .min(this.playlists.len().saturating_add(3)),
                );
                this.keyboard_focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusContent, window, cx| {
                this.hide_keyboard_selection();
                this.keyboard_region = KeyboardRegion::Content;
                this.keyboard_selection_visible = true;
                if this.page != Page::Track && !this.content_rows.is_empty() {
                    let index = this
                        .content_cursor
                        .unwrap_or(0)
                        .min(this.content_rows.len().saturating_sub(1));
                    this.content_cursor = Some(index);
                    this.content_scroll
                        .scroll_to_reveal_item(index.saturating_add(1));
                }
                this.invalidate_content_selection();
                this.keyboard_focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusQueue, window, cx| {
                this.hide_keyboard_selection();
                this.keyboard_region = KeyboardRegion::Queue;
                this.keyboard_selection_visible = true;
                this.queue_cursor = (!this.queue.is_empty())
                    .then_some(this.queue_index.min(this.queue.len().saturating_sub(1)));
                if let Some(index) = this.queue_cursor {
                    this.queue_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
                this.keyboard_focus.focus(window, cx);
                cx.notify();
            }))
    }

    fn workspace_body(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("keyboard-sidebar")
                    .h_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.hide_keyboard_selection();
                            this.keyboard_region = KeyboardRegion::Sidebar;
                            cx.notify();
                        }),
                    )
                    .child(self.sidebar(cx)),
            )
            .child(
                div()
                    .id("keyboard-content")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.hide_keyboard_selection();
                            this.keyboard_region = KeyboardRegion::Content;
                            cx.notify();
                        }),
                    )
                    .child(self.content(cx)),
            )
            .child(
                div()
                    .id("keyboard-queue")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.hide_keyboard_selection();
                            this.keyboard_region = KeyboardRegion::Queue;
                            cx.notify();
                        }),
                    )
                    .w_64()
                    .h_full()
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
