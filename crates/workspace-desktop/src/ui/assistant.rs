use std::{sync::Arc, time::Duration};

use nsh_base::{h_resizable, resizable_panel, theme};
use nsh_core::{
    LayoutCurve, LayoutTransition,
    element::{
        AdaptiveColor, ImageSrc, SubmitBehavior, after_render, announce_for_accessibility, blocking,
    },
    file_dialog::{FileFilter, OpenDialog},
    geometry::{Bounds, Points, Size},
    keymap::When,
    prelude::*,
};

use nsh_shadcn::{ButtonVariant, IconName, icon};

use super::{
    FAST_MS, Zoom, action_button, active_underline, duration, fast_duration, input_selection_menu,
    menu_action, notes::NoteAssistant, styled_menu, text_input,
};
use crate::{
    account::Account,
    assistant::{self, GeneratedImage, ImageRatio, Pdf, Tab},
};

mod request;
mod transcript;

use self::{
    request::{Requests, SendMode, Turn},
    transcript::transcript,
};

const MIN_EDITOR: f32 = 216.0;
const MIN_CHAT: f32 = 280.0;
const PANEL_SLIDE_PT: f32 = 16.0;
const COMPOSER_LINE: f32 = 20.0;
const COMPOSER_PAD: f32 = 6.0;
const COMPOSER_MIN_LINES: f32 = 2.0;
const COMPOSER_MAX_LINES: f32 = 6.0;

pub(crate) fn split(
    zoom: Zoom,
    content: impl IntoElement,
    browser: Signal<bool>,
    notes: NoteAssistant,
    account: Account,
    panel: AssistantPanel,
) -> impl IntoElement {
    let scope = computed(move || account.conversation_scope());
    let expanded = panel.expanded;
    let panel_visible = signal(true);
    let split_frame = element_ref();
    let available = signal(0.0_f32);
    let panel_width = signal(0.0_f32);
    let fraction = signal(0.48_f32);
    let right_width = |width: f32, fraction: f32| {
        if width >= MIN_CHAT + MIN_EDITOR {
            (width * fraction).clamp(MIN_CHAT, width - MIN_EDITOR)
        } else {
            width * MIN_CHAT / (MIN_CHAT + MIN_EDITOR)
        }
    };
    effect(move || {
        if expanded.get() {
            let options = KeyOptions {
                when: When::Always,
                ..Default::default()
            };
            for (key, step) in [("alt+shift+left", 32.0), ("alt+shift+right", -32.0)] {
                on_key_with(key, options, move |_| {
                    let width = available.get_untracked();
                    if width > MIN_CHAT + MIN_EDITOR {
                        let next = right_width(width, fraction.get_untracked()) + step;
                        fraction.set(next.clamp(MIN_CHAT, width - MIN_EDITOR) / width);
                    }
                });
            }
        }
    });
    effect(move || {
        let open = expanded.get();
        let reduced = reduce_motion();
        if panel_visible.get_untracked() == open {
            return;
        }
        let update = move || {
            if !reduced {
                split_frame
                    .animate_layout(LayoutTransition::new(LayoutCurve::EaseInEaseOut, FAST_MS));
            }
            panel_visible.set(open);
        };
        if open || reduced {
            update();
        } else {
            // Keep the chat mounted and visible until the exit transition has played.
            let close = set_timeout(Duration::from_millis(super::INSTANT_MS as u64), update);
            cleanup(move || close.cancel());
        }
    });
    let split = h_resizable()
        .handle_accessibility_label("调整工作区和助手的宽度")
        .handle_class("bg-border group-hover:bg-ring group-active:bg-primary")
        .handle_thumb_class("h-5 w-1 rounded-sm bg-muted-foreground")
        .on_resize(move |sizes: &Vec<Points>| {
            if let [left, right] = sizes.as_slice() {
                let total = left.0 + right.0;
                if total > 0.0 {
                    fraction.set(right.0 / total);
                }
            }
        })
        .on_layout(move |bounds: &Bounds<Points>| available.set(bounds.size.width.0))
        .child(
            resizable_panel()
                .min_size(px(MIN_EDITOR))
                .size(move || {
                    let width = available.get();
                    let open = panel_visible.get();
                    (open && width > 0.0).then(|| px(width - right_width(width, fraction.get())))
                })
                .child(content),
        )
        .child(
            resizable_panel()
                .visible(panel_visible)
                .min_size(px(MIN_CHAT))
                .size(move || {
                    let width = available.get();
                    (width > 0.0).then(|| px(right_width(width, fraction.get())))
                })
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .on_layout(move |bounds: &Bounds<Points>| {
                            panel_width.set(bounds.size.width.0)
                        })
                        .style_when(move || !panel_visible.get(), |s| s.hidden())
                        .accessibility_elements_hidden(move || !expanded.get())
                        .style_when(
                            move || !expanded.get(),
                            |s| s.pointer_events(PointerEvents::None),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .px(zoom.size(16.0))
                                .py(px(16.0))
                                .opacity(move || if expanded.get() { 1.0_f32 } else { 0.0 })
                                .translate_x(move || {
                                    px(if expanded.get() || reduce_motion() {
                                        0.0
                                    } else {
                                        PANEL_SLIDE_PT * zoom.factor()
                                    })
                                })
                                .transition()
                                .duration(move || {
                                    if expanded.get() {
                                        fast_duration()
                                    } else {
                                        duration()
                                    }
                                })
                                .ease_out()
                                .child(dynamic(move || {
                                    chat(
                                        zoom,
                                        expanded,
                                        browser,
                                        notes,
                                        account,
                                        scope.get().map(Arc::from),
                                        panel,
                                    )
                                })),
                        ),
                ),
        );
    view()
        .element_ref(&split_frame)
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(split)
        .child(
            nsh_base::button()
                .test_id("assistant-toggle")
                .accessibility_label(move || {
                    Some(
                        if expanded.get() {
                            "收起助手"
                        } else {
                            "展开助手"
                        }
                        .into(),
                    )
                })
                .on_press(move || expanded.update(|value| *value = !*value))
                .absolute()
                .right(move || {
                    if panel_visible.get() {
                        let measured = panel_width.get();
                        // Reopening has a target width before the panel reports its layout.
                        let width = if measured > 0.0 {
                            measured
                        } else {
                            right_width(available.get(), fraction.get())
                        };
                        px((width - 28.0 * zoom.factor() - 5.0).max(0.0))
                    } else {
                        px(0.0)
                    }
                })
                .top(relative(0.5))
                .mt(move || px(-16.0 * zoom.factor()))
                .w(zoom.size(28.0))
                .h(zoom.size(32.0))
                .items_center()
                .justify_center()
                .rounded(move || px(theme().radius.0 * zoom.factor()))
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().secondary)
                .hover(|s| s.bg(move || theme().accent))
                .active(|s| s.bg(move || theme().input))
                .transition_colors()
                .duration(duration)
                .ease_out()
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(
                    icon(IconName::ChevronRight)
                        .size(zoom.size(16.0))
                        .transition_transform()
                        .duration(fast_duration)
                        .ease_in_out()
                        .rotate(move || {
                            Radians(if expanded.get() {
                                0.0
                            } else {
                                std::f32::consts::PI
                            })
                        }),
                ),
        )
}

#[derive(Clone, Copy, PartialEq)]
struct History {
    turns: Signal<Vec<Turn>>,
    thread: ElementRef,
    loading: Signal<bool>,
    error: Signal<Option<&'static str>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Composer {
    draft: Signal<String>,
    browser_context: Signal<bool>,
    pdf: Signal<Option<Pdf>>,
    image: Signal<Option<GeneratedImage>>,
    picking: Signal<bool>,
    error: Signal<Option<&'static str>>,
}

#[derive(Clone, Copy)]
pub(crate) struct AssistantPanel {
    history: Signal<Option<History>>,
    expanded: Signal<bool>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    composer: Signal<Option<Composer>>,
}

impl AssistantPanel {
    pub(crate) fn new() -> Self {
        Self {
            history: signal(None),
            expanded: signal(true),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            composer: signal(None),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) fn append_to_composer(self, text: &str) {
        let Some(composer) = self.composer.get_untracked() else {
            return;
        };
        self.expanded.set(true);
        let mut draft = composer.draft.get_untracked();
        if append_composer_text(&mut draft, text) {
            composer.error.set(None);
            composer.browser_context.set(true);
            composer.draft.set(draft);
            announce_for_accessibility("已加入助手输入框，尚未发送。");
        } else {
            let message = "内容未加入助手输入框。请先缩短草稿后重试。";
            composer.error.set(Some(message));
            announce_for_accessibility(message);
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) fn composer_target(self) -> Option<Signal<String>> {
        self.composer.get_untracked().map(|composer| composer.draft)
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) fn add_browser_image(self, target: Signal<String>, url: &str, png: Option<String>) {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use workspace_protocol::servo::{MAX_CONTEXT_PNG_BASE64, MAX_CONTEXT_PNG_EDGE};

        let Some(composer) = self
            .composer
            .get_untracked()
            .filter(|composer| composer.draft == target)
        else {
            return;
        };
        let image = png
            .filter(|png| png.len() <= MAX_CONTEXT_PNG_BASE64)
            .and_then(|png| STANDARD.decode(png).ok())
            .and_then(|png| GeneratedImage::from_png(png).ok())
            .filter(|image| {
                image.width <= MAX_CONTEXT_PNG_EDGE as i32
                    && image.height <= MAX_CONTEXT_PNG_EDGE as i32
            });
        if let Some(image) = image
            && composer.pdf.with_untracked(Option::is_none)
            && composer.image.with_untracked(Option::is_none)
        {
            composer.error.set(None);
            composer.image.set(Some(image));
            self.expanded.set(true);
            announce_for_accessibility("已附加图片，尚未发送。");
        } else {
            self.append_to_composer(&format!("图片地址：{url}"));
        }
    }

    pub(super) fn status(self) -> Option<&'static str> {
        let history = self.history.get()?;
        if history.loading.get() {
            Some("正在读取助手对话…")
        } else {
            history.error.get()
        }
    }

    pub(super) fn matches(self, query: &str, skip: usize, limit: usize) -> Vec<(usize, String)> {
        let Some(history) = self.history.get() else {
            return Vec::new();
        };
        history.turns.with(|turns| {
            turns
                .iter()
                .enumerate()
                .rev()
                .filter_map(|(index, turn)| {
                    [&turn.content.prompt, &turn.content.reply]
                        .into_iter()
                        .find_map(|message| super::search::excerpt(message, query))
                        .map(|snippet| (index, snippet))
                })
                .skip(skip)
                .take(limit)
                .collect()
        })
    }

    pub(super) fn reveal(self, index: usize) {
        let Some(history) = self.history.get_untracked() else {
            return;
        };
        self.expanded.set(true);
        after_render(move || {
            history
                .thread
                .scroll_to_index(index as u32, Percentage(0.0), px(0.0), false)
        });
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn append_composer_text(draft: &mut String, text: &str) -> bool {
    let separator = if draft.is_empty() || draft.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    if text.trim().is_empty()
        || draft.encode_utf16().count() + separator.len() + text.encode_utf16().count()
            > assistant::PROMPT_LIMIT as usize
    {
        return false;
    }
    draft.push_str(separator);
    draft.push_str(text);
    true
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
#[test]
fn append_composer_text_preserves_draft_and_rejects_overflow() {
    let mut draft = String::from("已有草稿\n");
    assert!(append_composer_text(
        &mut draft,
        "图片地址：https://example.com/image.png"
    ));
    assert!(append_composer_text(&mut draft, "选中的文字"));
    assert_eq!(
        draft,
        "已有草稿\n图片地址：https://example.com/image.png\n选中的文字"
    );
    let original = draft.clone();
    assert!(!append_composer_text(
        &mut draft,
        &"🙂".repeat(assistant::PROMPT_LIMIT as usize / 2)
    ));
    assert_eq!(draft, original);
}

fn chat(
    zoom: Zoom,
    expanded: Signal<bool>,
    browser: Signal<bool>,
    notes: NoteAssistant,
    account: Account,
    scope: Option<Arc<str>>,
    panel: AssistantPanel,
) -> impl IntoElement {
    let chat_owner = Owner::current();
    let toolbar_button_height = move || px((32.0 * zoom.factor()).min(40.0));
    let draft = signal(String::new());
    let pdf = signal(None::<Pdf>);
    let pending_image = signal(None::<GeneratedImage>);
    let picking = signal(false);
    let composer_error = signal(None::<&'static str>);
    let composer = Composer {
        draft,
        browser_context: signal(false),
        pdf,
        image: pending_image,
        picking,
        error: composer_error,
    };
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        panel.composer.set(Some(composer));
        cleanup(move || {
            if panel.composer.try_get().flatten() == Some(composer) {
                panel.composer.try_set(None);
            }
        });
    }
    let turns = signal(Vec::<Turn>::new());
    let loading = signal(scope.is_some());
    let history_error = signal(None::<&'static str>);
    let thread = element_ref();
    let history = History {
        turns,
        thread,
        loading,
        error: history_error,
    };
    panel.history.set(Some(history));
    cleanup(move || {
        if panel.history.try_get().flatten() == Some(history) {
            panel.history.try_set(None);
        }
    });
    let input = element_ref();
    let input_selection = stored(nsh_core::element::Selection::default());
    let content_height = signal(0.0_f32);
    let line_height = move || COMPOSER_LINE * zoom.factor() * font_scale();
    let input_height = move |lines: f32| lines * line_height() + 2.0 * COMPOSER_PAD * zoom.factor();
    let draft_lines = computed(move || {
        if draft.with(String::is_empty) {
            0.0
        } else {
            (content_height.get() / line_height()).round()
        }
    });
    let draft_overflows = move || draft_lines.get() > COMPOSER_MAX_LINES;
    let composer_expanded = signal(false);
    let composer_open = move || composer_expanded.get() && draft_overflows();
    let resize_handle = element_ref();
    let resize_focused = stored(false);
    resize_handle.on_focus_in(move || {
        resize_focused.replace(true);
    });
    resize_handle.on_focus_out(move || {
        resize_focused.replace(false);
    });
    effect(move || {
        if !draft_overflows() {
            if resize_focused.get() {
                input.focus();
            }
            composer_expanded.set(false);
        }
    });
    let requests = Requests::new(
        account, scope, browser, notes, chat_owner, history, composer,
    );
    requests.load_history();
    let busy = requests.busy;
    let active_tab = move || requests.active_tab();
    view()
        .test_id("assistant-panel")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .pl(zoom.size(12.0))
        .group()
        .child(transcript(zoom, expanded, requests, input, composer_open))
        // Release space only when the transcript has no visible rows left.
        .child(
            view()
                .h(move || px(if composer_open() { 2.0 } else { 3.0 } * line_height()))
                .min_h_0()
                .flex_shrink(1.0),
        )
        .child(
            view()
                .test_id("assistant-composer")
                .min_h_0()
                .flex_shrink(1.0)
                .style_when(composer_open, |s| s.flex_1())
                .border_b(px(2.0))
                .border_b_color(AdaptiveColor::TRANSPARENT)
                .group_hover(|s| s.border_b_color(active_underline))
                .focus_within(|s| s.border_b_color(active_underline))
                .p(zoom.size(4.0))
                .child(when(
                    move || pending_image.with(Option::is_some),
                    move || {
                        pending_image.get().map(|pending| {
                            let src = ImageSrc::from(pending.data_uri());
                            view()
                                .test_id("assistant-image-attachment")
                                .flex_row()
                                .items_center()
                                .gap(zoom.size(8.0))
                                .child(image(src).label("待发送图片").w(zoom.size(40.0)).h(zoom.size(40.0)))
                                .child(text("已附加图片").min_w_0().flex_1().text_size(zoom.size(12.0)))
                                .child(action_button(
                                    zoom,
                                    "assistant-remove-image",
                                    || "移除图片",
                                    ButtonVariant::Secondary,
                                    move || busy.get(),
                                    move || { pending_image.set(None); input.focus(); },
                                ))
                        }).unwrap_or_else(view)
                    },
                ))
                .child(when(
                    move || pdf.with(Option::is_some),
                    move || {
                        view().flex_row().items_center().gap(zoom.size(4.0))
                            .child(text(move || pdf.with(|file| {
                                file.as_ref().map(|file| file.name.clone()).unwrap_or_default()
                            })).test_id("assistant-pdf-name").truncate().min_w_0().flex_1().text_size(zoom.size(12.0)))
                            .child(action_button(
                                zoom,
                                "assistant-remove-pdf",
                                || "移除 PDF",
                                ButtonVariant::Secondary,
                                move || busy.get() || picking.get(),
                                move || {
                                    pdf.set(None);
                                    composer_error.set(None);
                                    input.focus();
                                },
                            ))
                    },
                ))
                .child(when(
                    move || composer_error.get().is_some() || history_error.get().is_some()
                        || (browser.get() && pdf.with(Option::is_some)),
                    move || {
                        text(move || composer_error.get().or_else(|| history_error.get()).unwrap_or("请切回笔记后发送 PDF。"))
                            .test_id("assistant-attachment-status")
                            .text_size(zoom.size(12.0))
                            .text_color(move || theme().muted_foreground)
                    },
                ))
                .child(when(draft_overflows, move || {
                    let label = move || if composer_open() { "收起消息输入框" } else { "展开消息输入框" };
                    nsh_base::button()
                        .test_id("assistant-resize-composer")
                        .element_ref(&resize_handle)
                        .accessibility_label(move || Some(label().into()))
                        .expanded(move || Some(composer_open()))
                        .on_press(move || composer_expanded.update(|open| *open = !*open))
                        .self_center()
                        .w(zoom.size(44.0))
                        .h(zoom.size(20.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(move || px(theme().radius.0 * zoom.factor()))
                        .text_color(move || theme().muted_foreground)
                        .hover(|s| s.bg(move || theme().accent))
                        .active(|s| s.bg(move || theme().input))
                        .transition_colors()
                        .duration(duration)
                        .ease_out()
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                        .child(icon(IconName::ChevronUp).size(zoom.size(16.0)).rotate(move || {
                            Radians(if composer_open() { std::f32::consts::PI } else { 0.0 })
                        }))
                }))
                .child(
                    input_selection_menu(zoom, text_input()
                        .element_ref(&input)
                        .on_selection_change(move |range: &nsh_core::element::Selection| { input_selection.replace(*range); })
                        .test_id("assistant-input")
                        .label("给助手发消息")
                        .placeholder(move || if pdf.with(Option::is_some) { "输入摘要要求，或直接发送…" } else { "给助手发消息…" })
                        .value(draft)
                        .on_change(move |value: &str| {
                            if value.is_empty() {
                                composer.browser_context.set(false);
                            }
                            draft.set(value.to_owned());
                        })
                        .multiline(true)
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_submit(move |_: &str| requests.send(SendMode::Chat))
                        .max_length(assistant::PROMPT_LIMIT)
                        .bg(move || theme().background)
                        .p(zoom.size(COMPOSER_PAD))
                        .line_height(move || nsh_core::LineHeight::from(px(COMPOSER_LINE * zoom.factor())))
                        .on_content_size_change(move |size: &Size<Points>| content_height.set(size.height.0))
                        .h(move || {
                            let lines = draft_lines.get().clamp(COMPOSER_MIN_LINES, COMPOSER_MAX_LINES);
                            px(input_height(lines))
                        })
                        .min_h_0()
                        .flex_shrink(1.0)
                        .style_when(composer_open, |s| s.flex_1())
                        .text_size(zoom.size(14.0)),
                        input, move || draft.get_untracked(), input_selection, || false, notes)
                        .min_h_0()
                        .flex_shrink(1.0)
                        .style_when(composer_open, |s| s.flex_1()),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .flex_shrink_0()
                        .justify_end()
                        .gap(px(4.0))
                        .child(when(
                            move || active_tab() == Tab::Notes && pdf.with(Option::is_none),
                            move || action_button(
                                zoom,
                                "assistant-attach-pdf",
                                || "添加 PDF",
                                ButtonVariant::Secondary,
                                move || busy.get() || picking.get() || pending_image.with(Option::is_some),
                                move || {
                                    if picking.get_untracked() { return; }
                                    picking.set(true);
                                    composer_error.set(None);
                                    chat_owner.run(move || {
                                        spawn(async move {
                                            let dialog = OpenDialog::files()
                                                .title("选择 PDF（最多 20 MiB）")
                                                .button_label("添加到消息")
                                                .filter(FileFilter::new("PDF", ["pdf"]));
                                            let error = match pick_paths(dialog).await {
                                                Ok(Some(paths)) => {
                                                    if let Some(path) = paths.into_iter().next() {
                                                        match blocking(move || Pdf::read(&path)).await {
                                                            Ok(Ok(file)) => { pdf.set(Some(file)); None }
                                                            _ => Some("无法读取 PDF。请选择不超过 20 MiB 的 PDF 文件。"),
                                                        }
                                                    } else { None }
                                                }
                                                Ok(None) => None,
                                                Err(_) => Some("无法打开 PDF 文件选择器。"),
                                            };
                                            composer_error.set(error);
                                            picking.set(false);
                                            input.focus();
                                            if let Some(message) = error { announce_for_accessibility(message); }
                                        });
                                    });
                                },
                            ).icon(Some(IconName::Paperclip)).px(zoom.size(6.0)).h(toolbar_button_height),
                        ))
                        .child({
                            let disabled = move || busy.get() || loading.get() || picking.get() || pdf.with(Option::is_some) || draft.with(|value| value.trim().is_empty());
                            styled_menu(zoom, Align::End)
                                .placement(Placement::Top)
                                .trigger(
                                    action_button(
                                        zoom,
                                        "assistant-generate-image",
                                        || "生成图片",
                                        ButtonVariant::Secondary,
                                        disabled,
                                        || {},
                                    )
                                    .icon(Some(IconName::Image))
                                    .px(zoom.size(6.0))
                                    .h(toolbar_button_height),
                                )
                                .children(ImageRatio::ALL.into_iter().map(|ratio| {
                                    menu_action(zoom, image_ratio_id(ratio), move || ratio.label(), disabled, move || {
                                        requests.send(SendMode::Image(ratio));
                                        input.focus();
                                    })
                                }))
                        })
                        .child(action_button(
                            zoom,
                            "assistant-send",
                            move || if busy.get() { "停止" } else { "发送" },
                            ButtonVariant::Default,
                            move || !busy.get() && (loading.get() || picking.get() || if pdf.with(Option::is_some) {
                                active_tab() != Tab::Notes || pending_image.with(Option::is_some)
                            } else {
                                draft.with(|value| value.trim().is_empty()) && pending_image.with(Option::is_none)
                            }),
                            move || {
                                if busy.get_untracked() {
                                    requests.stop();
                                } else {
                                    requests.send(SendMode::Chat);
                                }
                                input.focus();
                            },
                        )
                        .icon(move || Some(if busy.get() { IconName::OctagonX } else { IconName::Send }))
                        .h(toolbar_button_height)
                        .transition_all()
                        .active(|s| s.opacity(0.8).scale(move || if reduce_motion() { 1.0_f32 } else { 0.97 }))),
                ),
        )
}

fn image_ratio_id(ratio: ImageRatio) -> &'static str {
    match ratio {
        ImageRatio::LandscapeFourThree => "assistant-image-ratio-4-3",
        ImageRatio::LandscapeSixteenNine => "assistant-image-ratio-16-9",
        ImageRatio::LandscapeSixteenTen => "assistant-image-ratio-16-10",
        ImageRatio::PortraitThreeFour => "assistant-image-ratio-3-4",
        ImageRatio::PortraitNineSixteen => "assistant-image-ratio-9-16",
        ImageRatio::PortraitTenSixteen => "assistant-image-ratio-10-16",
    }
}
