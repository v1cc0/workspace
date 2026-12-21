use nsh_base::{PopoverEvent, button, popover, theme};
use nsh_core::{element::AdaptiveColor, prelude::*};
use nsh_shadcn::{ButtonVariant, IconName, icon};
use workspace_protocol::{NOTE_PAGE_SIZE, NOTE_SEARCH_LIMIT, NotePage};

use super::{
    Zoom, action_button, active_underline, assistant::AssistantPanel, duration, note_field,
    notes::NoteAssistant, status_text,
};
use crate::{
    account::Account,
    session::{Error, network},
};

pub(crate) fn workspace_search(
    zoom: Zoom,
    browser: Signal<bool>,
    notes: NoteAssistant,
    chat: AssistantPanel,
    account: Account,
) -> impl IntoElement {
    let open = signal(false);
    let input = element_ref();
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .on_open(move || input.focus())
        .placement(Placement::Top)
        .align(Align::Center)
        .margin(px(8.0))
        .offset(px(6.0))
        .popup_style(move |s| {
            s.w(move || {
                px((380.0 * zoom.factor())
                    .max(300.0)
                    .min((window().width.0 - 16.0).max(1.0)))
            })
            .max_h(move || px((window().height.0 - 80.0).max(80.0)))
            .rounded(move || theme().radius)
            .bg(move || theme().popover)
            .shadow_md()
            .p_3()
            .transition_opacity()
            .duration(duration)
            .ease_out()
        })
        .popup_starting_style(|s| s.opacity(0.0))
        .popup_ending_style(|s| s.opacity(0.0))
        .trigger(
            button()
                .test_id("workspace-search")
                .accessibility_label("搜索笔记和对话")
                .flex_row()
                .items_center()
                .justify_center()
                .gap_1()
                .h(move || px((26.0 * zoom.factor()).clamp(26.0, 40.0)))
                .w(move || px((166.0 * zoom.factor()).min(window().width.0 * 0.56)))
                .border_b(px(2.0))
                .border_b_color(AdaptiveColor::TRANSPARENT)
                .focus(|s| s.border_b_color(active_underline))
                .active(|s| s.opacity(0.8))
                .child(
                    icon(IconName::Search)
                        .size(zoom.size(14.0))
                        .accessibility_elements_hidden(true),
                )
                .child(text("搜索笔记和对话").text_size(zoom.size(13.0)).truncate()),
        )
        .child(dynamic(move || {
            search_panel(zoom, open, input, browser, notes, chat, account)
        }))
}

fn search_panel(
    zoom: Zoom,
    open: Signal<bool>,
    input: ElementRef,
    browser: Signal<bool>,
    notes: NoteAssistant,
    chat: AssistantPanel,
    account: Account,
) -> impl IntoElement {
    let files = notes.files;
    let owner = untracked(|| account.local_user());
    let query = signal(String::new());
    let submitted = signal(String::new());
    let page = signal(0_u32);
    let local = signal(None::<Result<NotePage, Error>>);
    let cloud = signal(None::<Result<NotePage, Error>>);
    let submit = move || {
        page.set(0);
        submitted.set(query.with_untracked(|query| query.trim().to_owned()));
    };
    effect(move || {
        let user = account.local_user();
        if user != owner {
            open.set(false);
            return;
        }
        let q = submitted.get();
        let page = page.get();
        let session = account.notes_user().and_then(|_| account.notes_session());
        local.set(None);
        cloud.set(None);
        if q.is_empty() || !open.get() {
            return;
        }
        if let Some(user) = user {
            let q = q.clone();
            let task = spawn(async move {
                local.set(Some(files.local_notes(user, page, q).await));
            });
            cleanup(move || task.cancel());
        }
        if let Some((_, api, token)) = session {
            let task = spawn(async move {
                cloud.set(Some(
                    network(async move { api.notes(&token, page, &q).await }).await,
                ));
            });
            cleanup(move || task.cancel());
        }
    });
    let current = computed(move || {
        let needle = submitted.get().to_lowercase();
        !files.local_only.get()
            && !needle.is_empty()
            && page.get() == 0
            && (files
                .title
                .with(|title| title.to_lowercase().contains(&needle))
                || files.draft.with(|draft| {
                    draft.lines().any(|line| {
                        line.split("data:image/png;base64,")
                            .next()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(&needle)
                    })
                }))
    });
    let note_rows = computed(move || {
        let mut rows = Vec::new();
        for (state, is_local) in [(local, true), (cloud, false)] {
            state.with(|state| {
                if let Some(Ok(page)) = state {
                    rows.extend(page.notes.iter().cloned().map(|note| (note, is_local)));
                }
            });
        }
        let mut seen = std::collections::HashSet::new();
        rows.retain(|(note, _)| seen.insert(note.id.clone()));
        rows
    });
    let matches = computed(move || {
        let query = submitted.get().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        chat.matches(
            &query,
            (page.get() as usize).saturating_mul(NOTE_PAGE_SIZE as usize),
            NOTE_PAGE_SIZE as usize + 1,
        )
    });
    let more = move || {
        matches.with(|hits| hits.len() > NOTE_PAGE_SIZE as usize)
            || [local, cloud]
                .iter()
                .any(|state| state.with(|state| matches!(state, Some(Ok(page)) if page.more)))
    };
    view()
        .test_id("workspace-search-panel")
        .gap_2()
        .min_h_0()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    note_field()
                        .bg(move || theme().popover)
                        .test_id("workspace-search-input")
                        .element_ref(&input)
                        .label("搜索笔记和助手对话")
                        .placeholder("搜索笔记和助手对话")
                        .value(move || query.get())
                        .on_change(move |value: &str| query.set(value.to_owned()))
                        .on_submit(move |_: &str| submit())
                        .max_length(NOTE_SEARCH_LIMIT)
                        .min_h(zoom.size(32.0))
                        .px(zoom.size(8.0))
                        .text_size(zoom.size(14.0))
                        .flex_1()
                        .min_w_0(),
                )
                .child(action_button(
                    zoom,
                    "workspace-search-submit",
                    || "搜索",
                    ButtonVariant::Default,
                    move || query.with(|q| q.trim().is_empty()),
                    submit,
                )),
        )
        .child(when(
            move || !submitted.with(String::is_empty),
            move || {
                scroll()
                    .label("搜索结果")
                    .min_h_0()
                    .max_h(move || px(window().height.0 * 0.5))
                    .child(
                        view()
                            .gap_2()
                            .p_1()
                            .child(status_text(zoom, "workspace-search-notes", move || {
                                if owner.is_some() && local.with(Option::is_none)
                                    || account.notes_user().is_some() && cloud.with(Option::is_none)
                                {
                                    "笔记 · 正在搜索…".into()
                                } else if local.with(|s| matches!(s, Some(Err(_))))
                                    || cloud.with(|s| matches!(s, Some(Err(_))))
                                {
                                    "部分笔记无法读取，请检查账户连接或钥匙串。".into()
                                } else if !current.get() && note_rows.with(Vec::is_empty) {
                                    "没有匹配的笔记".into()
                                } else {
                                    "笔记".into()
                                }
                            }))
                            .child(when(
                                move || current.get(),
                                move || {
                                    action_button(
                                        zoom,
                                        "workspace-search-current-note",
                                        || "当前笔记",
                                        ButtonVariant::Secondary,
                                        || false,
                                        move || {
                                            open.set(false);
                                            notes.documents.show_editor();
                                        },
                                    )
                                    .icon(Some(IconName::FileText))
                                    .justify_start()
                                },
                            ))
                            .child(each(
                                move || note_rows.get(),
                                |(note, _)| note.id.clone(),
                                move |hit, _| {
                                    action_button(
                                        zoom,
                                        "workspace-search-note-result",
                                        move || {
                                            hit.with(|(note, _)| {
                                                if note.title.trim().is_empty() {
                                                    "未命名笔记".into()
                                                } else {
                                                    note.title.clone()
                                                }
                                            })
                                        },
                                        ButtonVariant::Secondary,
                                        move || files.busy.get(),
                                        move || {
                                            let (note, is_local) = hit.get_untracked();
                                            let Some(owner) = owner.filter(|owner| {
                                                account.local_user() == Some(*owner)
                                            }) else {
                                                return;
                                            };
                                            open.set(false);
                                            browser.set(false);
                                            files.run(async move {
                                                let revision = files.revision.get_untracked();
                                                if is_local {
                                                    files.open_local(owner, note.id).await;
                                                } else {
                                                    files.open_cloud(owner, note.id).await;
                                                }
                                                if files.revision.get_untracked() != revision {
                                                    notes.documents.show_editor();
                                                }
                                            });
                                        },
                                    )
                                    .icon(Some(IconName::FileText))
                                    .justify_start()
                                    .min_w_0()
                                },
                            ))
                            .child(status_text(zoom, "workspace-search-chat", move || {
                                chat.status()
                                    .unwrap_or_else(|| {
                                        if matches.with(Vec::is_empty) {
                                            "没有匹配的助手对话"
                                        } else {
                                            "助手对话"
                                        }
                                    })
                                    .into()
                            }))
                            .child(each(
                                move || {
                                    matches.with(|hits| {
                                        hits.iter()
                                            .take(NOTE_PAGE_SIZE as usize)
                                            .cloned()
                                            .collect::<Vec<_>>()
                                    })
                                },
                                |(index, _)| *index,
                                move |hit, _| {
                                    action_button(
                                        zoom,
                                        "workspace-search-chat-result",
                                        move || hit.with(|(_, snippet)| snippet.clone()),
                                        ButtonVariant::Secondary,
                                        || false,
                                        move || {
                                            if account.local_user() == owner {
                                                open.set(false);
                                                chat.reveal(
                                                    hit.with_untracked(|(index, _)| *index),
                                                );
                                            }
                                        },
                                    )
                                    .icon(Some(IconName::MessageSquare))
                                    .justify_start()
                                    .min_w_0()
                                },
                            )),
                    )
            },
        ))
        .child(when(
            move || page.get() > 0 || more(),
            move || {
                view()
                    .flex_row()
                    .gap_2()
                    .child(action_button(
                        zoom,
                        "workspace-search-prev",
                        || "上一页",
                        ButtonVariant::Secondary,
                        move || page.get() == 0,
                        move || page.update(|page| *page = page.saturating_sub(1)),
                    ))
                    .child(action_button(
                        zoom,
                        "workspace-search-next",
                        || "下一页",
                        ButtonVariant::Secondary,
                        move || !more(),
                        move || page.update(|page| *page = page.saturating_add(1)),
                    ))
            },
        ))
}

pub(super) fn excerpt(text: &str, lower_query: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower[..lower.find(lower_query)?].chars().count();
    let start = at.saturating_sub(16);
    let mut chars = text.chars().skip(start);
    let mut snippet: String = chars
        .by_ref()
        .take(72)
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    if start > 0 {
        snippet.insert(0, '…');
    }
    if chars.next().is_some() {
        snippet.push('…');
    }
    Some(snippet)
}

#[test]
fn chat_search_matches_body_text_and_shows_the_match() {
    let text = format!("{}\n讨论 QuIc 延迟", "前文".repeat(90));
    let snippet = excerpt(&text, "quic").unwrap();
    assert!(snippet.starts_with('…') && snippet.ends_with("讨论 QuIc 延迟"));
    assert!(excerpt(&text, "未匹配").is_none());
}
