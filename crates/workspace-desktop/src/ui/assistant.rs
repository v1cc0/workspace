use nsh_base::{h_resizable, resizable_panel, text_view, text_view::MarkdownOptions, theme};
use nsh_core::{
    element::{ScrollEvent, Spawned, SubmitBehavior, after_render, announce_for_accessibility},
    geometry::{Bounds, Points},
    keymap::When,
    prelude::*,
};

use super::{Zoom, action_button, duration, text_input};
use crate::assistant::{self, Message};

const MIN_EDITOR: f32 = 216.0;
const MIN_CHAT: f32 = 280.0;
// shortcut: send the latest 12 completed turns, revisit if longer conversations need a summary.
const CONTEXT_TURNS: usize = 12;

pub(crate) fn split(editor: impl IntoElement, browser: Signal<bool>) -> impl IntoElement {
    let available = signal(0.0_f32);
    let fraction = signal(0.48_f32);
    let right_width = |width: f32, fraction: f32| {
        if width >= MIN_CHAT + MIN_EDITOR {
            (width * fraction).clamp(MIN_CHAT, width - MIN_EDITOR)
        } else {
            width * MIN_CHAT / (MIN_CHAT + MIN_EDITOR)
        }
    };
    effect(move || {
        if !browser.get() {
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
    h_resizable()
        .handle_accessibility_label("调整笔记和助手的宽度")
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
                    (width > 0.0).then(|| px(width - right_width(width, fraction.get())))
                })
                .child(editor),
        )
        .child(
            resizable_panel()
                .min_size(px(MIN_CHAT))
                .size(move || {
                    let width = available.get();
                    (width > 0.0).then(|| px(right_width(width, fraction.get())))
                })
                .child(chat()),
        )
}

#[derive(Clone, PartialEq)]
struct Turn {
    prompt: SharedString,
    reply: SharedString,
    status: Option<&'static str>,
}

fn chat() -> impl IntoElement {
    let zoom = Zoom::current();
    let draft = signal(String::new());
    let turns = signal(Vec::<Turn>::new());
    let busy = signal(false);
    let request = stored(None::<Spawned<()>>);
    let list = element_ref();
    let input = element_ref();
    let at_end = signal(true);
    let follow = move || {
        if at_end.get_untracked() {
            after_render(move || list.scroll_to_end(false));
        }
    };
    let finish = move |status: Option<&'static str>| {
        turns.update(|turns| turns.last_mut().unwrap().status = status);
        busy.set(false);
        follow();
        announce_for_accessibility(status.unwrap_or("回复已完成"));
    };
    let send = move || {
        if busy.get_untracked() {
            return;
        }
        let prompt = draft.with_untracked(|value| value.trim().to_owned());
        if prompt.is_empty() {
            return;
        }
        let history = turns.with_untracked(|turns| {
            let mut history: Vec<_> = turns
                .iter()
                .rev()
                .filter(|turn| turn.status.is_none())
                .take(CONTEXT_TURNS)
                .cloned()
                .collect();
            history.reverse();
            history
        });
        turns.update(|turns| {
            turns.push(Turn {
                prompt: prompt.clone().into(),
                reply: SharedString::default(),
                status: Some("正在等待回复…"),
            })
        });
        draft.set(String::new());
        busy.set(true);
        at_end.set(true);
        follow();
        let task = spawn(async move {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(32);
            let network = crate::session::network(async move {
                let mut messages = Vec::with_capacity(history.len() * 2 + 1);
                for turn in &history {
                    messages.push(Message {
                        role: "user",
                        content: &turn.prompt,
                    });
                    messages.push(Message {
                        role: "assistant",
                        content: turn.reply.as_ref(),
                    });
                }
                messages.push(Message {
                    role: "user",
                    content: &prompt,
                });
                Ok(assistant::stream(&messages, tx).await)
            });
            let receive = async {
                let mut reply = String::new();
                while let Some(delta) = rx.recv().await {
                    reply.push_str(&delta);
                    while let Ok(delta) = rx.try_recv() {
                        reply.push_str(&delta);
                    }
                    turns.update(|turns| {
                        let turn = turns.last_mut().unwrap();
                        turn.reply = SharedString::from(reply.clone());
                        turn.status = None;
                    });
                    follow();
                }
            };
            let (result, ()) = tokio::join!(network, receive);
            let status = result
                .unwrap_or(Err(assistant::Error::Network))
                .err()
                .map(assistant::Error::message);
            finish(status);
        });
        request.replace(Some(task));
    };
    let row = move |at: Position| {
        let turn = computed(move || turns.with(|turns| turns.get(at.index()).cloned()));
        view()
            .gap(zoom.size(12.0))
            .p(zoom.size(12.0))
            .child(
                view().items_end().child(
                    text(move || {
                        turn.with(|turn| {
                            turn.as_ref().map(|t| t.prompt.clone()).unwrap_or_default()
                        })
                    })
                    .test_id("assistant-question")
                    .label("你的消息")
                    .selectable(true)
                    .text_size(zoom.size(14.0))
                    .max_w(relative(0.9))
                    .bg(move || theme().muted)
                    .rounded(move || px(theme().radius.0 * zoom.factor()))
                    .px(zoom.size(12.0))
                    .py(zoom.size(8.0)),
                ),
            )
            .child(
                text_view()
                    .test_id("assistant-response")
                    .markdown(move || turn.with(|turn| turn.as_ref().map(|t| t.reply.clone())))
                    .options(MarkdownOptions {
                        streaming: true,
                        ..Default::default()
                    })
                    .selectable(true)
                    .render_image(|_: &nsh_base::text_view::Image| text("[图片未加载]"))
                    .w_full()
                    .text_size(zoom.size(14.0))
                    .text_color(move || theme().foreground),
            )
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.status.is_some())),
                move || {
                    text(move || {
                        turn.with(|turn| turn.as_ref().and_then(|t| t.status).unwrap_or_default())
                    })
                    .test_id("assistant-status")
                    .text_size(zoom.size(13.0))
                    .text_color(move || theme().muted_foreground)
                },
            ))
    };
    view()
        .test_id("assistant-panel")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .pl(zoom.size(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .min_h(zoom.size(32.0))
                .child(
                    text("GPT-6.2 Sol")
                        .text_size(zoom.size(14.0))
                        .font_weight(FontWeight::SEMIBOLD),
                ),
        )
        .child(
            virtual_list(move || turns.with(Vec::len), row)
                .estimated_item_size(px(124.0))
                .test_id("assistant-thread")
                .label("助手对话")
                .focusable(true)
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .element_ref(&list)
                .on_scroll(move |event: &ScrollEvent| {
                    at_end.set(
                        event.content_size.height.0
                            <= event.offset.y.0 + event.size.height.0 + 32.0,
                    );
                })
                .min_h_0()
                .flex_1(),
        )
        .child(
            view()
                .test_id("assistant-composer")
                .flex_shrink_0()
                .border_1()
                .border_color(move || theme().input)
                .rounded(move || px(theme().radius.0 * zoom.factor()))
                .focus_within(|s| s.border_color(move || theme().ring))
                .transition_colors()
                .duration(duration)
                .ease_out()
                .p(zoom.size(4.0))
                .child(
                    text_input()
                        .element_ref(&input)
                        .test_id("assistant-input")
                        .label("给助手发消息")
                        .placeholder("给助手发消息…")
                        .value(draft)
                        .on_change(move |value: &str| draft.set(value.to_owned()))
                        .multiline(true)
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_submit(move |_: &str| send())
                        .max_length(assistant::PROMPT_LIMIT)
                        .bg(move || theme().background)
                        .p(zoom.size(8.0))
                        .h(zoom.size(56.0))
                        .text_size(zoom.size(14.0)),
                )
                .child(view().items_end().child(action_button(
                    "assistant-send",
                    move || if busy.get() { "停止" } else { "发送" },
                    true,
                    move || !busy.get() && draft.with(|value| value.trim().is_empty()),
                    move || {
                        if busy.get_untracked() {
                            if let Some(task) = request.replace(None) {
                                task.cancel();
                            }
                            finish(Some("已停止生成。"));
                        } else {
                            send();
                        }
                        input.focus();
                    },
                ))),
        )
}
