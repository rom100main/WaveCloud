use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::{ActiveTheme, button::Button, button::ButtonVariants};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Styled,
    black, div, img,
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
    let label = label.into();
    Button::new(id)
        .ghost()
        .accessibility_label(label.clone())
        .child(
            div()
                .w_full()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
}

pub(super) fn artwork_button(
    id: impl Into<ElementId>,
    url: Option<&str>,
    label: String,
    cx: &App,
) -> Button {
    let image = url.map_or_else(
        || {
            div()
                .size_12()
                .rounded_md()
                .bg(cx.theme().muted)
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child("♫")
                .into_any_element()
        },
        |url| {
            img(SharedString::from(url.to_owned()))
                .size_12()
                .rounded_md()
                .into_any_element()
        },
    );
    Button::new(id)
        .ghost()
        .p_0()
        .size_12()
        .flex_shrink_0()
        .accessibility_label(label)
        .child(image)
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
    let image = url.map_or_else(
        || {
            div()
                .size(size)
                .rounded_md()
                .bg(cx.theme().muted)
                .flex()
                .items_center()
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
    );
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
                .child(image)
                .child(
                    div()
                        .id("play-overlay")
                        .absolute()
                        .inset_0()
                        .rounded_md()
                        .bg(black().opacity(0.45))
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(
                            div()
                                .size_8()
                                .rounded_full()
                                .bg(cx.theme().primary)
                                .text_color(cx.theme().primary_foreground)
                                .flex()
                                .items_center()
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
