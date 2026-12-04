use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::{ActiveTheme, button::Button, button::ButtonVariants, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, Styled, black, div, img, px,
};

pub(super) fn count(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |number| number.to_string())
}

pub(super) fn time(value: Option<u64>) -> String {
    value.map_or_else(
        || "—".into(),
        |ms| format!("{}:{:02}", ms / 60_000, ms / 1000 % 60),
    )
}

pub(super) fn left_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .accessibility_label(label.clone())
        .child(
            div()
                .w_full()
                .overflow_hidden()
                .text_ellipsis()
                .child(label),
        )
}

pub(super) fn keyboard_left_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focused: bool,
    cx: &App,
) -> Button {
    left_button(id, label)
        .selected(focused)
        .when(focused, |button| {
            button.border_1().border_color(cx.theme().ring)
        })
}

pub(super) fn muted_left_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    left_button(id, label).text_color(cx.theme().muted_foreground)
}

pub(super) fn icon_button(id: impl Into<ElementId>, icon: IconName, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
}

pub(super) fn user_avatar(url: Option<&str>, size: Pixels, cx: &App) -> AnyElement {
    url.map_or_else(
        || {
            h_flex()
                .size(size)
                .flex_shrink_0()
                .rounded_full()
                .bg(cx.theme().muted)
                .justify_center()
                .child(IconName::UserRound)
                .into_any_element()
        },
        |url| {
            img(SharedString::from(url.to_owned()))
                .size(size)
                .flex_shrink_0()
                .rounded_full()
                .into_any_element()
        },
    )
}

fn artwork_image(url: Option<&str>, size: Pixels, cx: &App) -> AnyElement {
    url.map_or_else(
        || {
            h_flex()
                .size(size)
                .rounded_md()
                .bg(cx.theme().muted)
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child("♫")
                .into_any_element()
        },
        |url| {
            img(SharedString::from(url.to_owned()))
                .size(size)
                .rounded_md()
                .into_any_element()
        },
    )
}

pub(super) fn artwork_button(
    id: impl Into<ElementId>,
    url: Option<&str>,
    label: String,
    cx: &App,
) -> Button {
    Button::new(id)
        .ghost()
        .p_0()
        .size_12()
        .flex_shrink_0()
        .accessibility_label(label)
        .child(artwork_image(url, px(48.), cx))
}

pub(super) fn playback_artwork(
    id: impl Into<ElementId>,
    url: Option<&str>,
    title: &str,
    size: Pixels,
    active: bool,
    cx: &App,
) -> Button {
    let id = id.into();
    let group = SharedString::from(format!("artwork-{id:?}"));
    Button::new(id)
        .ghost()
        .p_0()
        .size(size)
        .flex_shrink_0()
        .accessibility_label(format!("{} {title}", if active { "Pause" } else { "Play" }))
        .child(
            div()
                .relative()
                .size_full()
                .group(group.clone())
                .child(artwork_image(url, size, cx))
                .child(
                    h_flex()
                        .id("play-overlay")
                        .absolute()
                        .inset_0()
                        .rounded_md()
                        .bg(black().opacity(0.45))
                        .justify_center()
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(
                            h_flex()
                                .size_8()
                                .rounded_full()
                                .bg(cx.theme().primary)
                                .text_color(cx.theme().primary_foreground)
                                .justify_center()
                                .child(if active {
                                    IconName::Pause
                                } else {
                                    IconName::Play
                                }),
                        ),
                ),
        )
}

pub(super) fn media_row(
    leading: impl IntoElement,
    middle: impl IntoElement,
    trailing: String,
    cx: &App,
) -> AnyElement {
    h_flex()
        .gap_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(leading)
        .child(div().flex_1().min_w_0().child(middle))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(trailing),
        )
        .into_any_element()
}
