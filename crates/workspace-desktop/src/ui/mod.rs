use nsh_base::{button, input, tab, tabs, text_view, theme};
use nsh_core::prelude::*;

const INSTANT_MS: f32 = 120.0;

pub fn navigation_tabs(
    notes_selected: impl Fn() -> bool + Copy + 'static,
    notes: impl Fn() + 'static,
    browser_selected: impl Fn() -> bool + Copy + 'static,
    browser: impl Fn() + 'static,
) -> impl IntoElement {
    tabs()
        .accessibility_label("Workspace 页面")
        .flex_row()
        .gap_1()
        .p_1()
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .indicator_style(|style| {
            style
                .top_1()
                .bottom_1()
                .rounded_md()
                .bg(move || theme().background)
        })
        .child(nav_tab("tab-notes", "笔记", notes_selected, notes))
        .child(nav_tab(
            "tab-browser",
            "远程浏览",
            browser_selected,
            browser,
        ))
}

fn nav_tab(
    id: &'static str,
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    tab()
        .selected(selected)
        .accessibility_label(label)
        .test_id(id)
        .on_press(move |_: &()| press())
        .px_3()
        .min_h_8()
        .rounded(move || theme().radius)
        .selected_style(|style| style.bg(move || theme().background))
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.bg(move || theme().border))
        .focus_visible(|style| style.outline(px(2.0)).outline_color(move || theme().ring))
        .transition_colors()
        .duration(move || if reduce_motion() { 0.0 } else { INSTANT_MS })
        .ease_out()
        .child(text(label).text_sm().text_color(move || {
            if selected() {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        }))
}

pub fn action_button(
    id: &'static str,
    label: impl Fn() -> &'static str + Copy + 'static,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .accessibility_label(move || Some(label().into()))
        .test_id(id)
        .disabled(disabled)
        .on_press(press)
        .min_h_8()
        .flex_shrink_0()
        .justify_center()
        .px_3()
        .rounded(move || theme().radius)
        .bg(move || theme().secondary)
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.bg(move || theme().border))
        .disabled_style(|style| style.opacity(0.6))
        .focus_visible(|style| style.outline(px(2.0)).outline_color(move || theme().ring))
        .transition_colors()
        .duration(move || if reduce_motion() { 0.0 } else { INSTANT_MS })
        .ease_out()
        .child(text(label).text_sm().text_color(move || theme().foreground))
}

pub fn browser_address(
    value: impl Fn() -> String + 'static,
    change: impl Fn(&str) + 'static,
    submit: impl Fn(&str) + 'static,
) -> impl IntoElement {
    input()
        .value(value)
        .on_change(change)
        .on_submit(submit)
        .placeholder("输入网址或域名")
        .label("远程浏览网址")
        .test_id("browser-address")
        .flex_1()
        .min_w_0()
        .min_h_8()
        .px_3()
        .text_sm()
        .text_color(move || theme().foreground)
        .placeholder_color(|| color(theme().muted_foreground))
        .caret_color(|| color(theme().primary))
        .bg(move || theme().background)
        .border_1()
        .border_color(move || theme().input)
        .rounded(move || theme().radius)
        .transition_colors()
        .duration(move || if reduce_motion() { 0.0 } else { INSTANT_MS })
        .ease_out()
        .focus(|s| s.border_color(move || theme().ring))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().primary))
}

pub fn status_text(id: &'static str, message: impl Fn() -> String + 'static) -> impl IntoElement {
    text(message)
        .test_id(id)
        .min_w_0()
        .text_sm()
        .text_color(move || theme().muted_foreground)
}

pub fn editor(draft: Signal<String>) -> impl IntoElement {
    input()
        .value(move || draft.get())
        .on_change(move |value: &str| draft.set(value.to_owned()))
        .multiline(true)
        .placeholder("写下第一行 Markdown…")
        .label("Markdown 编辑器")
        .test_id("markdown-editor")
        .flex_1()
        .min_h_0()
        .p_3()
        .text_base()
        .font_family(nsh_core::element::FONT_MONO)
        .text_color(move || theme().foreground)
        .placeholder_color(|| color(theme().muted_foreground))
        .caret_color(|| color(theme().primary))
        .bg(move || theme().background)
        .border_1()
        .border_color(move || theme().input)
        .rounded(move || theme().radius)
        .transition_colors()
        .duration(move || if reduce_motion() { 0.0 } else { INSTANT_MS })
        .ease_out()
        .focus(|s| s.border_color(move || theme().ring))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().primary))
}

pub fn preview(draft: Signal<String>) -> impl IntoElement {
    scroll()
        .test_id("markdown-preview")
        .focusable(true)
        .label("Markdown 预览")
        .flex_1()
        .min_h_0()
        .border_1()
        .border_color(move || theme().border)
        .rounded(move || theme().radius)
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().primary))
        .child(
            text_view()
                .markdown(move || Some(SharedString::from(draft.get())))
                .selectable(true)
                .render_image(|_: &nsh_base::text_view::Image| {
                    text("[图片预览已关闭]").text_color(move || theme().muted_foreground)
                })
                .p_3()
                .text_base()
                .text_color(move || theme().foreground),
        )
}
