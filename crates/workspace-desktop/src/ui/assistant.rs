use std::{io::Write, sync::Arc, time::Duration};

use nsh_base::{h_resizable, resizable_panel, text_view, text_view::MarkdownOptions, theme};
use nsh_core::{
    LayoutCurve, LayoutTransition,
    element::{
        AdaptiveColor, ImageSrc, ScrollEvent, Spawned, SubmitBehavior, after_render,
        announce_for_accessibility, blocking,
    },
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
    geometry::{Bounds, Points, Size},
    keymap::When,
    prelude::*,
};

use nsh_shadcn::{IconName, icon};

use super::{
    FAST_MS, Zoom, action_button, active_underline, duration, fast_duration, input_selection_menu,
    menu_action, notes::NoteAssistant, selection_menu, styled_menu, text_input,
};
#[cfg(all(target_os = "linux", not(feature = "gpui")))]
use crate::browser::BrowserAssistant;
use crate::{
    account::Account,
    assistant::{self, Action, GeneratedImage, ImageRatio, Message, Pdf, Tab},
    local_db::{self, Conversation},
    session::{Error, network},
};

const MIN_EDITOR: f32 = 216.0;
const MIN_CHAT: f32 = 280.0;
const PANEL_SLIDE_PT: f32 = 16.0;
const COMPOSER_LINE: f32 = 20.0;
const COMPOSER_PAD: f32 = 6.0;
const COMPOSER_MIN_LINES: f32 = 2.0;
const COMPOSER_MAX_LINES: f32 = 6.0;
// shortcut: send the latest 12 completed turns, revisit if longer conversations need a summary.
const CONTEXT_TURNS: usize = workspace_protocol::model::HISTORY_TURNS;

pub(crate) fn split(
    content: impl IntoElement,
    browser: Signal<bool>,
    notes: NoteAssistant,
    account: Account,
    search: ChatSearch,
    #[cfg(all(target_os = "linux", not(feature = "gpui")))] web: BrowserAssistant,
) -> impl IntoElement {
    let scope = computed(move || account.conversation_scope());
    let zoom = Zoom::current();
    let expanded = search.expanded;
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
                                        expanded,
                                        browser,
                                        notes,
                                        account,
                                        scope.get().map(Arc::from),
                                        search,
                                        #[cfg(all(target_os = "linux", not(feature = "gpui")))]
                                        web,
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

#[derive(Clone, PartialEq)]
struct Turn {
    prompt: SharedString,
    reply: SharedString,
    status: Option<&'static str>,
    tab: Tab,
    shared_page: bool,
    pdf_name: Option<SharedString>,
    prompt_image: Option<GeneratedImage>,
    image: Option<GeneratedImage>,
    proposal: Option<(Action, Target)>,
    applied: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TurnText {
    prompt: String,
    reply: String,
    tab: Tab,
    shared_page: bool,
    pdf_name: Option<String>,
}

impl Turn {
    fn archive(self) -> Result<Conversation, Error> {
        let text = TurnText {
            prompt: self.prompt.to_string(),
            reply: self.reply.to_string(),
            tab: self.tab,
            shared_page: self.shared_page,
            pdf_name: self.pdf_name.map(|name| name.to_string()),
        };
        Ok(Conversation {
            text: serde_json::to_string(&text).map_err(|_| Error::LocalNotes)?,
            prompt_png: self.prompt_image.map(|image| image.bytes.to_vec()),
            reply_png: self.image.map(|image| image.bytes.to_vec()),
        })
    }

    fn from_archive(turn: Conversation) -> Result<Self, Error> {
        let text: TurnText = serde_json::from_str(&turn.text).map_err(|_| Error::LocalNotes)?;
        let decode = |bytes: Option<Vec<u8>>| {
            bytes
                .map(GeneratedImage::from_png)
                .transpose()
                .map_err(|_| Error::LocalNotes)
        };
        Ok(Self {
            prompt: text.prompt.into(),
            reply: text.reply.into(),
            status: None,
            tab: text.tab,
            shared_page: text.shared_page,
            pdf_name: text.pdf_name.map(Into::into),
            prompt_image: decode(turn.prompt_png)?,
            image: decode(turn.reply_png)?,
            // Old proposals are not valid for the current note or page.
            proposal: None,
            applied: None,
        })
    }
}

#[test]
fn restored_turn_keeps_content_without_replaying_actions() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let image = GeneratedImage::from_png(png.into_inner()).unwrap();
    let turn = Turn {
        prompt: "请总结".into(),
        reply: "这是摘要。".into(),
        status: None,
        tab: Tab::Notes,
        shared_page: false,
        pdf_name: Some("notes.pdf".into()),
        prompt_image: None,
        image: Some(image.clone()),
        proposal: Some((Action::RenderNote {}, Target::Notes((0, 0)))),
        applied: None,
    };
    let restored = Turn::from_archive(turn.archive().unwrap()).unwrap();
    assert_eq!(restored.prompt.as_ref(), "请总结");
    assert_eq!(restored.reply.as_ref(), "这是摘要。");
    assert_eq!(restored.pdf_name.as_deref(), Some("notes.pdf"));
    assert!(restored.image.as_ref() == Some(&image));
    assert!(restored.proposal.is_none());
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Notes((u64, u64)),
    #[cfg(all(target_os = "linux", not(feature = "gpui")))]
    Browser(Option<u64>),
}

#[derive(Clone, Copy, PartialEq)]
enum SendMode {
    Chat,
    #[cfg(all(target_os = "linux", not(feature = "gpui")))]
    Page,
    Image(ImageRatio),
}

#[derive(Clone, Copy, PartialEq)]
struct History {
    turns: Signal<Vec<Turn>>,
    thread: ElementRef,
    loading: Signal<bool>,
    error: Signal<Option<&'static str>>,
}

#[derive(Clone, Copy)]
pub(crate) struct ChatSearch {
    history: Signal<Option<History>>,
    expanded: Signal<bool>,
}

impl ChatSearch {
    pub(crate) fn new() -> Self {
        Self {
            history: signal(None),
            expanded: signal(true),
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
                    [&turn.prompt, &turn.reply]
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

fn chat(
    expanded: Signal<bool>,
    browser: Signal<bool>,
    notes: NoteAssistant,
    account: Account,
    scope: Option<Arc<str>>,
    search: ChatSearch,
    #[cfg(all(target_os = "linux", not(feature = "gpui")))] web: BrowserAssistant,
) -> impl IntoElement {
    let active_tab = move || match browser.get() {
        #[cfg(any(target_os = "linux", all(target_os = "windows", feature = "gpui")))]
        true => Tab::Browser,
        _ => Tab::Notes,
    };
    let chat_owner = Owner::current();
    let zoom = Zoom::current();
    let toolbar_button_height = move || px((32.0 * zoom.factor()).min(40.0));
    let draft = signal(String::new());
    let pdf = signal(None::<Pdf>);
    let pending_image = signal(None::<GeneratedImage>);
    let picking = signal(false);
    let attachment_error = signal(None::<&'static str>);
    let turns = signal(Vec::<Turn>::new());
    let loading = signal(scope.is_some());
    let scope = stored(scope);
    let history_error = signal(None::<&'static str>);
    let busy = signal(false);
    let request = stored(None::<Spawned<()>>);
    let restore_attachment = move || {
        let Some(turn) = turns.with_untracked(|turns| turns.last().cloned()) else {
            return;
        };
        if let Some(image) = turn.prompt_image {
            pending_image.set(Some(image));
        } else if turn.pdf_name.is_none() {
            return;
        }
        if draft.with_untracked(String::is_empty) {
            draft.set(turn.prompt.to_string());
        }
    };
    let thread = element_ref();
    let history = History {
        turns,
        thread,
        loading,
        error: history_error,
    };
    search.history.set(Some(history));
    cleanup(move || {
        if search.history.try_get().flatten() == Some(history) {
            search.history.try_set(None);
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
    let at_end = signal(true);
    let follow = move || {
        if at_end.get_untracked() {
            after_render(move || thread.scroll_to_end(false));
        }
    };
    if let Some(scope) = scope.get() {
        effect(move || {
            let scope = scope.clone();
            spawn(async move {
                let result = network(async move {
                    local_db::open()
                        .await?
                        .turns(&scope)
                        .await
                        .map_err(|_| Error::LocalNotes)?
                        .into_iter()
                        .map(Turn::from_archive)
                        .collect::<Result<Vec<_>, _>>()
                })
                .await;
                match result {
                    Ok(history) => turns.set(history),
                    Err(_) => {
                        let message = "无法读取本机对话记录。请重开 Workspace 后重试。";
                        history_error.set(Some(message));
                        announce_for_accessibility(message);
                    }
                }
                loading.set(false);
            });
        });
    }
    let finish = move |status: Option<&'static str>| {
        turns.update(|turns| turns.last_mut().unwrap().status = status);
        busy.set(false);
        follow();
        announce_for_accessibility(status.unwrap_or("回复已完成"));
    };
    let apply = move |index: usize| {
        let Some((action, target)) = turns.with_untracked(|turns| turns[index].proposal.clone())
        else {
            return;
        };
        let record = move |message: String| {
            announce_for_accessibility(message.clone());
            turns.update(|turns| turns[index].applied = Some(message));
            follow();
        };
        turns.update(|turns| turns[index].proposal = None);
        match target {
            Target::Notes(target) => record(notes.apply(target, action).into()),
            #[cfg(all(target_os = "linux", not(feature = "gpui")))]
            Target::Browser(page) => chat_owner.run(move || {
                spawn(async move {
                    let result = if let Some(page) = page {
                        web.run(page, Some(action)).await
                    } else {
                        None
                    };
                    record(result.unwrap_or_else(|| "当前网页已更改或无法操作。".into()));
                });
            }),
        }
    };
    let send = move |mode: SendMode| {
        if busy.get_untracked() || loading.get_untracked() || picking.get_untracked() {
            return;
        }
        let tab = active_tab();
        let attachment = pdf.get_untracked();
        let prompt_image = match mode {
            SendMode::Chat | SendMode::Image(_) => pending_image.get_untracked(),
            #[cfg(all(target_os = "linux", not(feature = "gpui")))]
            SendMode::Page => None,
        };
        if attachment.is_some()
            && (mode != SendMode::Chat || tab != Tab::Notes || prompt_image.is_some())
        {
            return;
        }
        let mut prompt = draft.with_untracked(|value| value.trim().to_owned());
        if prompt.is_empty() {
            if matches!(mode, SendMode::Image(_))
                || (attachment.is_none() && prompt_image.is_none())
            {
                return;
            }
            prompt = if prompt_image.is_some() {
                "请查看这张图片。".into()
            } else {
                "请用 Markdown 总结这份 PDF。".into()
            };
        }
        let session = account.assistant_session();
        #[cfg(all(target_os = "linux", not(feature = "gpui")))]
        let share_page = mode == SendMode::Page;
        #[cfg(not(all(target_os = "linux", not(feature = "gpui"))))]
        let share_page = false;
        let target = Target::Notes(notes.target());
        #[cfg(all(target_os = "linux", not(feature = "gpui")))]
        let target = if tab == Tab::Browser {
            Target::Browser(web.page.get_untracked())
        } else {
            target
        };
        let history = turns.with_untracked(|turns| {
            let mut history: Vec<_> = turns
                .iter()
                .rev()
                .filter(|turn| {
                    turn.tab == tab
                        && turn.status.is_none()
                        && !turn.shared_page
                        && turn.pdf_name.is_none()
                        && turn.prompt_image.is_none()
                        && !turn.reply.is_empty()
                })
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
                status: Some(match mode {
                    SendMode::Image(_) if prompt_image.is_some() => "正在修改图片…",
                    SendMode::Image(_) => "正在生成图片…",
                    _ if attachment.is_some() => "正在总结 PDF…",
                    _ if share_page => "正在读取网页…",
                    _ => "正在等待回复…",
                }),
                tab,
                shared_page: false,
                pdf_name: attachment.as_ref().map(|pdf| pdf.name.clone().into()),
                image: None,
                prompt_image: prompt_image.clone(),
                proposal: None,
                applied: None,
            })
        });
        draft.set(String::new());
        if prompt_image.is_some() {
            pending_image.set(None);
        }
        attachment_error.set(None);
        busy.set(true);
        at_end.set(true);
        follow();
        let scope = scope.get();
        let task = async move {
            let complete = async || {
                if let Some(scope) = scope.clone() {
                    let turn = turns.with_untracked(|turns| turns.last().unwrap().clone());
                    let result = network(async move {
                        local_db::open()
                            .await?
                            .append_turn(&scope, turn.archive()?)
                            .await
                            .map_err(|_| Error::LocalNotes)
                    })
                    .await;
                    if result.is_err() {
                        let message =
                            "这条对话未能保存到本机。关闭 Workspace 前请复制需要保留的内容。";
                        history_error.set(Some(message));
                        announce_for_accessibility(message);
                    }
                }
                finish(None);
            };
            let Some((api, token)) = session else {
                restore_attachment();
                if matches!(mode, SendMode::Image(_)) && draft.with_untracked(String::is_empty) {
                    draft.set(prompt);
                }
                finish(Some(assistant::Error::SignIn.message()));
                return;
            };
            if let SendMode::Image(ratio) = mode {
                let request_prompt = prompt.clone();
                let result = crate::session::network(async move {
                    Ok(assistant::generate(
                        (&api, &token),
                        &request_prompt,
                        ratio,
                        prompt_image.as_ref(),
                    )
                    .await)
                })
                .await
                .unwrap_or(Err(assistant::Error::Network));
                match result {
                    Ok(image) => {
                        turns.update(|turns| turns.last_mut().unwrap().image = Some(image));
                        complete().await;
                    }
                    Err(error) => {
                        restore_attachment();
                        if draft.with_untracked(String::is_empty) {
                            draft.set(prompt);
                        }
                        finish(Some(error.message()));
                    }
                }
                return;
            }
            #[cfg(all(target_os = "linux", not(feature = "gpui")))]
            let page_text = if share_page {
                let text = if let Target::Browser(Some(page)) = target {
                    web.run(page, None).await.filter(|text| {
                        !text.trim().is_empty()
                            && browser.get_untracked()
                            && web.page.get_untracked() == Some(page)
                    })
                } else {
                    None
                };
                let Some(text) = text else {
                    if draft.with_untracked(String::is_empty) {
                        draft.set(prompt);
                    }
                    finish(Some("未读取到可见网页文字。请确认当前页已加载后重试。"));
                    return;
                };
                turns.update(|turns| {
                    let turn = turns.last_mut().unwrap();
                    turn.shared_page = true;
                    turn.status = Some("正在等待回复…");
                });
                Some(text)
            } else {
                None
            };
            #[cfg(not(all(target_os = "linux", not(feature = "gpui"))))]
            let page_text: Option<String> = None;
            let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(32);
            let is_pdf = attachment.is_some();
            let request_prompt = prompt.clone();
            let network = crate::session::network(async move {
                let mut messages = Vec::with_capacity(history.len() * 2 + 1);
                for turn in &history {
                    messages.push(Message {
                        role: assistant::Role::User,
                        content: &turn.prompt,
                        image: None,
                    });
                    messages.push(Message {
                        role: assistant::Role::Assistant,
                        content: turn.reply.as_ref(),
                        image: None,
                    });
                }
                messages.push(Message {
                    role: assistant::Role::User,
                    content: &request_prompt,
                    image: prompt_image.as_ref(),
                });
                Ok(assistant::stream(
                    (&api, &token),
                    tab,
                    &messages,
                    page_text.as_deref(),
                    attachment.as_ref(),
                    tx,
                )
                .await)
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
            match result.unwrap_or(Err(assistant::Error::Network)) {
                Ok(action) => {
                    let index = turns.with_untracked(|turns| turns.len() - 1);
                    if is_pdf {
                        pdf.set(None);
                        turns.update(|turns| {
                            let turn = &mut turns[index];
                            turn.proposal = Some((
                                Action::WriteNote {
                                    markdown: turn.reply.to_string(),
                                    replace: false,
                                    preview: false,
                                },
                                target,
                            ));
                        });
                    } else if let Some(action) = action.filter(|_| {
                        tab == Tab::Notes || cfg!(all(target_os = "linux", not(feature = "gpui")))
                    }) {
                        let needs_confirmation = match action {
                            Action::WriteNote { replace, .. } => replace,
                            #[cfg(all(target_os = "linux", not(feature = "gpui")))]
                            Action::OpenPageLink { .. } => true,
                            _ => false,
                        };
                        turns.update(|turns| turns[index].proposal = Some((action, target)));
                        if !needs_confirmation && active_tab() == tab {
                            apply(index);
                        }
                    }
                    complete().await;
                }
                Err(error) => {
                    restore_attachment();
                    finish(Some(error.message()));
                }
            }
        };
        request.replace(Some(chat_owner.run(move || spawn(task))));
    };
    let row = move |at: Position| {
        let turn = computed(move || turns.with(|turns| turns.get(at.index()).cloned()));
        let question_selection = signal(String::new());
        let response_selection = signal(SharedString::default());
        view()
            .gap(zoom.size(6.0))
            .px(zoom.size(8.0))
            .py(zoom.size(6.0))
            .child(
                view().items_end().child(
                    selection_menu(
                        text(move || {
                            turn.with(|turn| {
                                turn.as_ref().map(|t| t.prompt.clone()).unwrap_or_default()
                            })
                        })
                        .test_id("assistant-question")
                        .label("你的消息")
                        .selectable(true)
                        .on_text_selection_change(
                            move |event: &nsh_core::element::TextSelectionEvent| {
                                question_selection.set(event.text.clone())
                            },
                        )
                        .text_size(zoom.size(14.0))
                        .bg(move || theme().muted)
                        .rounded(move || px(theme().radius.0 * zoom.factor()))
                        .px(zoom.size(12.0))
                        .py(zoom.size(8.0)),
                        move || question_selection.get_untracked(),
                        notes,
                    )
                    .max_w(relative(0.9)),
                ),
            )
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| !t.reply.is_empty())),
                move || {
                    selection_menu(
                        text_view()
                            .test_id("assistant-response")
                            .markdown(move || {
                                turn.with(|turn| turn.as_ref().map(|t| t.reply.clone()))
                            })
                            .options(MarkdownOptions {
                                streaming: true,
                                ..Default::default()
                            })
                            .selectable(true)
                            .on_selection_change(
                                move |event: &nsh_base::text_view::TextViewSelectionEvent| {
                                    response_selection.set(event.text.clone())
                                },
                            )
                            .render_image(|_: &_| text("[图片未加载]"))
                            .w_full()
                            .text_size(zoom.size(14.0))
                            .text_color(move || theme().foreground),
                        move || response_selection.get_untracked().to_string(),
                        notes,
                    )
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.status.is_some())),
                move || {
                    view()
                        .flex_row()
                        .items_center()
                        .gap(zoom.size(4.0))
                        .text_color(move || theme().muted_foreground)
                        .child(when(
                            move || busy.get() && turns.with(|turns| at.index() + 1 == turns.len()),
                            move || {
                                icon(IconName::LoaderCircle)
                                    .size(zoom.size(14.0))
                                    .style_when(
                                        move || expanded.get() && !reduce_motion(),
                                        |s| s.animate_spin(),
                                    )
                            },
                        ))
                        .child(
                            text(move || {
                                turn.with(|turn| {
                                    turn.as_ref().and_then(|t| t.status).unwrap_or_default()
                                })
                            })
                            .test_id("assistant-status")
                            .text_size(zoom.size(13.0)),
                        )
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.pdf_name.is_some())),
                move || {
                    text(move || {
                        turn.with(|turn| {
                            turn.as_ref()
                                .and_then(|t| t.pdf_name.clone())
                                .unwrap_or_default()
                        })
                    })
                    .text_size(zoom.size(12.0))
                    .text_color(move || theme().muted_foreground)
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.image.is_some())),
                move || {
                    turn.get_untracked().and_then(|t| t.image).map(|result| {
                        generated_image(
                            result,
                            zoom,
                            chat_owner,
                            notes,
                            pending_image,
                            input,
                            move || busy.get() || picking.get() || pdf.with(Option::is_some),
                        )
                    })
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.shared_page)),
                move || {
                    text("本条附带网页文字")
                        .text_size(zoom.size(12.0))
                        .text_color(move || theme().muted_foreground)
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.proposal.is_some())),
                move || {
                    let proposal = turn.get_untracked().and_then(|t| t.proposal);
                    let Some((action, target)) = proposal else {
                        return view().into_element();
                    };
                    let (label, detail) = match action {
                        Action::WriteNote {
                            markdown, replace, ..
                        } => (
                            if replace {
                                "替换笔记正文"
                            } else {
                                "追加到笔记"
                            },
                            markdown,
                        ),
                        Action::RenderNote {} => ("打开笔记预览", String::new()),
                        #[cfg(all(target_os = "linux", not(feature = "gpui")))]
                        Action::ScrollPage { down } => {
                            (if down { "向下滚动" } else { "向上滚动" }, String::new())
                        }
                        #[cfg(all(target_os = "linux", not(feature = "gpui")))]
                        Action::FindOnPage { text } => ("在网页中查找", text),
                        #[cfg(all(target_os = "linux", not(feature = "gpui")))]
                        Action::OpenPageLink { label } => ("打开同站链接", label),
                    };
                    let show_detail =
                        turn.with_untracked(|t| t.as_ref().is_some_and(|t| t.pdf_name.is_none()));
                    view()
                        .gap(zoom.size(8.0))
                        .p(zoom.size(8.0))
                        .border_1()
                        .border_color(move || theme().border)
                        .rounded(move || px(theme().radius.0 * zoom.factor()))
                        .child(
                            (show_detail && !detail.is_empty())
                                .then(|| text(detail).selectable(true).text_size(zoom.size(13.0))),
                        )
                        .child(view().items_start().child(action_button(
                            "assistant-apply",
                            move || label,
                            false,
                            move || {
                                busy.get()
                                    || match target {
                                        Target::Notes(_) => active_tab() != Tab::Notes,
                                        #[cfg(all(target_os = "linux", not(feature = "gpui")))]
                                        Target::Browser(page) => {
                                            !browser.get()
                                                || page.is_none()
                                                || web.page.get() != page
                                        }
                                    }
                            },
                            move || apply(at.index()),
                        )))
                        .into_element()
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.applied.is_some())),
                move || {
                    text(move || {
                        turn.with(|turn| {
                            turn.as_ref()
                                .and_then(|t| t.applied.clone())
                                .unwrap_or_default()
                        })
                    })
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
        .group()
        .child(
            list(move || turns.with(Vec::len), row)
                .estimated_item_size(px(124.0))
                .follow_end(px(32.0))
                .test_id("assistant-thread")
                .label("助手对话")
                .focusable(true)
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .element_ref(&thread)
                .on_scroll(move |event: &ScrollEvent| {
                    at_end.set(
                        event.content_size.height.0
                            <= event.offset.y.0 + event.size.height.0 + 32.0,
                    );
                })
                .min_h_0()
                .flex_1()
                .style_when(composer_open, |s| s.invisible().flex_grow(0.0)),
        )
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
                                .child(text("已附加生成图片").min_w_0().flex_1().text_size(zoom.size(12.0)))
                                .child(action_button(
                                    "assistant-remove-image",
                                    || "移除图片",
                                    false,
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
                                "assistant-remove-pdf",
                                || "移除 PDF",
                                false,
                                move || busy.get() || picking.get(),
                                move || {
                                    pdf.set(None);
                                    attachment_error.set(None);
                                    input.focus();
                                },
                            ))
                    },
                ))
                .child(when(
                    move || attachment_error.get().is_some() || history_error.get().is_some()
                        || (browser.get() && pdf.with(Option::is_some)),
                    move || {
                        text(move || attachment_error.get().or_else(|| history_error.get()).unwrap_or("请切回笔记后发送 PDF。"))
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
                    input_selection_menu(text_input()
                        .element_ref(&input)
                        .on_selection_change(move |range: &nsh_core::element::Selection| { input_selection.replace(*range); })
                        .test_id("assistant-input")
                        .label("给助手发消息")
                        .placeholder(move || if pdf.with(Option::is_some) { "输入摘要要求，或直接发送…" } else { "给助手发消息…" })
                        .value(draft)
                        .on_change(move |value: &str| draft.set(value.to_owned()))
                        .multiline(true)
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_submit(move |_: &str| send(SendMode::Chat))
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
                                "assistant-attach-pdf",
                                || "添加 PDF",
                                false,
                                move || busy.get() || picking.get() || pending_image.with(Option::is_some),
                                move || {
                                    if picking.get_untracked() { return; }
                                    picking.set(true);
                                    attachment_error.set(None);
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
                                            attachment_error.set(error);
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
                            styled_menu(Align::End)
                                .placement(Placement::Top)
                                .trigger(
                                    action_button("assistant-generate-image", || "生成图片", false, disabled, || {})
                                        .icon(Some(IconName::Image))
                                        .px(zoom.size(6.0))
                                        .h(toolbar_button_height),
                                )
                                .children(ImageRatio::ALL.into_iter().map(|ratio| {
                                    menu_action(image_ratio_id(ratio), move || ratio.label(), disabled, move || {
                                        send(SendMode::Image(ratio));
                                        input.focus();
                                    })
                                }))
                        })
                        .child({
                            #[cfg(all(target_os = "linux", not(feature = "gpui")))]
                            let attach = Some(when(
                                move || browser.get(),
                                move || {
                                    action_button(
                                        "assistant-share-page",
                                        || "共享网页并发送",
                                        false,
                                        move || {
                                            busy.get() || loading.get() || picking.get() || pdf.with(Option::is_some)
                                                || pending_image.with(Option::is_some)
                                                || web.page.get().is_none()
                                                || draft.with(|value| value.trim().is_empty())
                                        },
                                        move || {
                                            send(SendMode::Page);
                                            input.focus();
                                        },
                                    )
                                    .icon(Some(IconName::Share))
                                    .px(zoom.size(6.0))
                                    .h(toolbar_button_height)
                                },
                            ));
                            #[cfg(not(all(target_os = "linux", not(feature = "gpui"))))]
                            let attach = None::<nsh_core::element::View>;
                            attach
                        })
                        .child(action_button(
                            "assistant-send",
                            move || if busy.get() { "停止" } else { "发送" },
                            true,
                            move || !busy.get() && (loading.get() || picking.get() || if pdf.with(Option::is_some) {
                                active_tab() != Tab::Notes || pending_image.with(Option::is_some)
                            } else {
                                draft.with(|value| value.trim().is_empty()) && pending_image.with(Option::is_none)
                            }),
                            move || {
                                if busy.get_untracked() {
                                    if let Some(task) = request.replace(None) {
                                        task.cancel();
                                    }
                                    restore_attachment();
                                    finish(Some("已停止生成。"));
                                } else {
                                    send(SendMode::Chat);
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

fn generated_image(
    result: GeneratedImage,
    zoom: Zoom,
    owner: Owner,
    notes: NoteAssistant,
    pending_image: Signal<Option<GeneratedImage>>,
    input: ElementRef,
    attachment_disabled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let size = Size::new(px(result.width as f32), px(result.height as f32));
    let src = ImageSrc::from(result.data_uri()).size(size);
    let saved = signal(None::<&'static str>);
    let saving = signal(false);
    let note_image = result.clone();
    let chat_image = result.clone();
    let image_for_open = result.clone();
    let open_image = result.clone();
    let actions = view().flex_row().flex_wrap().gap(zoom.size(4.0));
    let preview = image(src)
        .test_id("assistant-generated-image")
        .label("助手生成的图片")
        .w_full()
        .aspect_ratio(size.width.0 / size.height.0)
        .on_press(move |event: &PressEvent| {
            if event.clicks >= 2 {
                open_system_image(image_for_open.clone(), owner, saved);
            }
        });
    let actions = actions
        .child(action_button(
            "assistant-open-image",
            || "打开图片",
            false,
            || false,
            move || open_system_image(open_image.clone(), owner, saved),
        ))
        .child(action_button(
            "assistant-image-to-note",
            || "追加到笔记",
            false,
            || false,
            move || {
                let image = note_image.clone();
                let target = notes.target();
                let budget = notes.append_budget();
                owner.run(move || {
                    spawn(async move {
                        let message = match blocking(move || image.note_markdown(budget)).await {
                            Ok(Some(markdown)) => notes.apply(
                                target,
                                Action::WriteNote {
                                    markdown,
                                    replace: false,
                                    preview: true,
                                },
                            ),
                            _ => "图片无法嵌入笔记。请检查剩余空间，或保存 PNG。",
                        };
                        saved.try_set(Some(message));
                        announce_for_accessibility(message);
                    });
                });
            },
        ))
        .child(action_button(
            "assistant-image-to-chat",
            || "插入到聊天",
            false,
            move || attachment_disabled() || pending_image.with(Option::is_some),
            move || {
                pending_image.set(Some(chat_image.clone()));
                input.focus();
                saved.set(Some(
                    "图片已加到草稿；可发送给助手，也可用「生成图片」修改它。",
                ));
            },
        ))
        .child(action_button(
            "assistant-save-image",
            || "保存 PNG",
            false,
            move || saving.get(),
            move || {
                let bytes = result.bytes.clone();
                saving.set(true);
                owner.run(move || {
                    spawn(async move {
                        let dialog = SaveDialog::new()
                            .file_name("生成图片.png")
                            .filter(FileFilter::new("PNG", ["png"]));
                        let message = match pick_save_path(dialog).await {
                            Ok(Some(path)) => {
                                let result = blocking(move || -> std::io::Result<()> {
                                    let dir =
                                        path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
                                    let mut file = tempfile::NamedTempFile::new_in(dir)?;
                                    file.write_all(&bytes)?;
                                    file.as_file().sync_all()?;
                                    file.persist_noclobber(path).map_err(|error| error.error)?;
                                    Ok(())
                                })
                                .await;
                                match result {
                                    Ok(Ok(())) => Some("已保存 PNG。"),
                                    Ok(Err(error))
                                        if error.kind() == std::io::ErrorKind::AlreadyExists =>
                                    {
                                        Some("文件已存在。请另选文件名。")
                                    }
                                    _ => Some("无法保存 PNG。"),
                                }
                            }
                            Ok(None) => None,
                            Err(_) => Some("无法打开保存对话框。"),
                        };
                        saved.try_set(message);
                        saving.try_set(false);
                        if let Some(message) = message {
                            announce_for_accessibility(message);
                        }
                    });
                });
            },
        ));
    view()
        .items_start()
        .gap(zoom.size(6.0))
        // Cap the parent width so the list measures the image at its displayed aspect ratio.
        .child(
            view()
                .w(zoom.size(480.0))
                .max_w(relative(1.0))
                .child(preview),
        )
        .child(actions)
        .child(when(
            move || saved.get().is_some(),
            move || text(move || saved.get().unwrap_or_default()).text_size(zoom.size(12.0)),
        ))
}

fn open_system_image(image: GeneratedImage, owner: Owner, status: Signal<Option<&'static str>>) {
    owner.run(move || {
        spawn(async move {
            let retained = image.clone();
            let path = blocking(move || image.materialize()).await;
            let message = match path {
                Ok(Ok(path)) => match open_path(path).await {
                    Ok(()) => "已在系统图片查看器中打开。",
                    Err(_) => "无法打开图片查看器。",
                },
                _ => "无法准备图片文件。",
            };
            drop(retained);
            status.try_set(Some(message));
            announce_for_accessibility(message);
        });
    });
}
