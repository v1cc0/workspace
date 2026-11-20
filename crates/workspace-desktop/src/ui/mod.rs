mod vim;

use nsh_base::{button, input, tab, tabs, text_view, theme};
use nsh_core::{
    element::{ElementRef, Selection},
    keymap::When,
    prelude::*,
};

const INSTANT_MS: f32 = 120.0;
const DEFAULT_ZOOM: i32 = 100;
const MIN_ZOOM: i32 = 80;
const MAX_ZOOM: i32 = 160;

#[derive(Clone, Copy)]
pub(crate) struct Zoom(Signal<i32>);

impl Zoom {
    pub(crate) fn install() -> Self {
        let percent = signal(DEFAULT_ZOOM);
        let options = KeyOptions {
            when: When::Always,
            ..Default::default()
        };
        on_key_with("ctrl+-", options, move |_| {
            percent.update(|v| *v = (*v - 10).max(MIN_ZOOM))
        });
        on_key_with("ctrl+=", options, move |_| {
            percent.update(|v| *v = (*v + 10).min(MAX_ZOOM))
        });
        on_key_with("ctrl+0", options, move |_| percent.set(DEFAULT_ZOOM));
        let zoom = Self(percent);
        provide_context(zoom);
        zoom
    }

    pub(crate) fn current() -> Self {
        use_context().expect("Workspace zoom context")
    }

    pub(crate) fn factor(self) -> f32 {
        self.0.get() as f32 / 100.0
    }

    pub(crate) fn size(self, points: f32) -> impl Fn() -> Length + Copy {
        move || px(points * self.factor()).into()
    }

    pub(crate) fn status(self) -> impl IntoElement {
        status_text("workspace-zoom", move || format!("缩放 {}%", self.0.get()))
    }
}

fn duration() -> f32 {
    if reduce_motion() { 0.0 } else { INSTANT_MS }
}

pub(crate) fn title(label: &'static str, size: f32) -> impl IntoElement {
    text(label)
        .text_size(Zoom::current().size(size))
        .font_weight(FontWeight::SEMIBOLD)
}

pub(crate) fn navigation_tabs(selected: Signal<bool>) -> impl IntoElement {
    let zoom = Zoom::current();
    tabs()
        .accessibility_label("Workspace 页面")
        .flex_row()
        .gap(zoom.size(4.0))
        .indicator_style(|style| style.bottom_0().h(px(2.0)).bg(move || theme().primary))
        .child(nav_tab(
            "tab-notes",
            "笔记",
            move || !selected.get(),
            move || selected.set(false),
        ))
        .child(nav_tab(
            "tab-browser",
            "远程浏览",
            move || selected.get(),
            move || selected.set(true),
        ))
}

fn nav_tab(
    id: &'static str,
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    let zoom = Zoom::current();
    tab()
        .selected(selected)
        .accessibility_label(label)
        .test_id(id)
        .on_press(move |_: &()| press())
        .px(zoom.size(14.0))
        .min_h(zoom.size(36.0))
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .hover(|style| style.bg(move || theme().muted))
        .active(|style| style.bg(move || theme().accent))
        .focus_visible(|style| style.outline(px(2.0)).outline_color(move || theme().ring))
        .transition_colors()
        .duration(duration)
        .ease_out()
        .child(
            text(label)
                .text_size(zoom.size(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if selected() {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
}

pub(crate) fn action_button(
    id: &'static str,
    label: impl Fn() -> &'static str + Copy + 'static,
    primary: bool,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    let zoom = Zoom::current();
    button()
        .accessibility_label(move || Some(label().into()))
        .test_id(id)
        .disabled(disabled)
        .on_press(press)
        .min_h(zoom.size(32.0))
        .flex_shrink_0()
        .justify_center()
        .px(zoom.size(12.0))
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(move |style| {
            style.bg(move || {
                if primary {
                    theme().primary.opacity(0.85)
                } else {
                    theme().accent
                }
            })
        })
        .active(move |style| {
            style.bg(move || {
                if primary {
                    theme().primary.opacity(0.72)
                } else {
                    theme().input
                }
            })
        })
        .disabled_style(|style| style.opacity(0.55))
        .focus_visible(|style| {
            style
                .outline(px(2.0))
                .outline_offset(px(2.0))
                .outline_color(move || theme().ring)
        })
        .transition_colors()
        .duration(duration)
        .ease_out()
        .child(text(label).text_size(zoom.size(13.0)).text_color(move || {
            if primary {
                theme().primary_foreground
            } else {
                theme().foreground
            }
        }))
}

pub(crate) fn browser_address(
    handle: ElementRef,
    value: impl Fn() -> String + 'static,
    change: impl Fn(&str) + 'static,
    submit: impl Fn(&str) + 'static,
) -> impl IntoElement {
    let zoom = Zoom::current();
    field()
        .element_ref(&handle)
        .value(value)
        .on_change(change)
        .on_submit(submit)
        .placeholder("输入网址或域名")
        .label("远程浏览网址")
        .test_id("browser-address")
        .flex_1()
        .min_w_0()
        .min_h(zoom.size(32.0))
        .px(zoom.size(12.0))
        .text_size(zoom.size(14.0))
}

fn field() -> nsh_core::element::Input {
    let zoom = Zoom::current();
    input()
        .text_color(move || theme().foreground)
        .placeholder_color(|| color(theme().muted_foreground))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().selection()))
        .bg(move || theme().muted)
        .border_1()
        .border_color(move || theme().input)
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .transition_colors()
        .duration(duration)
        .ease_out()
        .focus(|s| s.border_color(move || theme().ring))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
}

pub(crate) fn status_text(
    id: &'static str,
    message: impl Fn() -> String + 'static,
) -> nsh_core::element::Text {
    text(message)
        .test_id(id)
        .min_w_0()
        .text_size(Zoom::current().size(13.0))
        .text_color(move || theme().muted_foreground)
}

pub(crate) fn notes(draft: Signal<String>) -> impl IntoElement {
    let zoom = Zoom::current();
    let mode = signal(vim::Mode::Off);
    let editor = element_ref();
    let selection = stored(Selection::default());
    let focused = signal(false);
    vim::bind(mode, focused, selection, draft, editor);
    let narrow = move || window().width.0 / zoom.factor() < 640.0;
    let edit = field()
        .element_ref(&editor)
        .value(move || draft.get())
        .on_change(move |value: &str| draft.set(value.to_owned()))
        .readonly(move || mode.get() == vim::Mode::Normal)
        .on_focus(move || focused.set(true))
        .on_blur(move || focused.set(false))
        .on_selection_change(move |value: &Selection| {
            selection.replace(*value);
        })
        .multiline(true)
        .placeholder("写下第一行 Markdown…")
        .label("Markdown 编辑器")
        .test_id("markdown-editor")
        .flex_1()
        .min_h_0()
        .p(zoom.size(16.0))
        .text_size(zoom.size(15.0))
        .font_family(nsh_core::element::FONT_MONO);
    let header = || {
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .min_h(zoom.size(32.0))
            .gap(zoom.size(8.0))
    };
    let vim_toggle = action_button(
        "vim-mode",
        move || mode.get().label(),
        false,
        || false,
        move || {
            if mode.get_untracked() == vim::Mode::Off {
                mode.set(vim::Mode::Normal);
                editor.focus();
            } else {
                mode.set(vim::Mode::Off);
            }
        },
    );
    view()
        .flex_1()
        .min_h_0()
        .gap(zoom.size(12.0))
        .child(
            view()
                .flex_1()
                .min_h_0()
                .flex_row()
                .style_when(narrow, |s| s.flex_col())
                .gap(zoom.size(20.0))
                .child(pane(
                    header().child(title("Markdown", 14.0)).child(vim_toggle),
                    edit,
                ))
                .child(pane(header().child(title("预览", 14.0)), preview(draft))),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(zoom.size(12.0))
                .child(status_text("draft-status", || "草稿仅保留在此窗口".into()))
                .child(
                    status_text("vim-keys", move || match mode.get() {
                        vim::Mode::Off => String::new(),
                        vim::Mode::Normal => "h j k l 移动 · i / a 插入 · 0 / $ 行首尾".into(),
                        vim::Mode::Insert => "Esc 返回普通模式".into(),
                    })
                    .style_when(move || mode.get() == vim::Mode::Off, |s| s.hidden()),
                ),
        )
}

fn pane(header: impl IntoElement, content: impl IntoElement) -> impl IntoElement {
    let zoom = Zoom::current();
    view()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .gap(zoom.size(8.0))
        .child(header)
        .child(content)
}

fn preview(draft: Signal<String>) -> impl IntoElement {
    let zoom = Zoom::current();
    use nsh_base::text_view::{TextViewPart as Part, TextViewParts};
    let mut parts = TextViewParts::new();
    for (part, size, leading) in [
        (Part::Root, 15.0, 1.7),
        (Part::Heading1, 27.0, 1.25),
        (Part::Heading2, 20.0, 1.35),
        (Part::Heading3, 17.0, 1.35),
        (Part::Heading4, 15.0, 1.35),
        (Part::Heading5, 15.0, 1.35),
        (Part::Heading6, 15.0, 1.35),
        (Part::CodeBlockCode, 13.0, 1.6),
        (Part::Table, 14.0, 1.55),
    ] {
        parts = parts.part(part, move |s| {
            s.text_size(zoom.size(size))
                .line_height(move || nsh_core::LineHeight::from(px(size * leading * zoom.factor())))
        });
    }
    provide_context(parts);
    scroll()
        .test_id("markdown-preview")
        .focusable(true)
        .label("Markdown 预览")
        .flex_1()
        .min_h_0()
        .border_1()
        .border_color(move || theme().border)
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(
            text_view()
                .markdown(move || Some(SharedString::from(draft.get())))
                .selectable(true)
                .render_image(|_: &nsh_base::text_view::Image| {
                    text("[图片预览已关闭]").text_color(move || theme().muted_foreground)
                })
                .p(zoom.size(16.0))
                .text_color(move || theme().foreground),
        )
}
