use nsh_base::{dialog, theme};
use nsh_core::prelude::*;
use nsh_shadcn::ButtonVariant;
use workspace_protocol::NotePage;

use super::{Zoom, action_button, field, note_files::NoteFiles, status_text};
use crate::{
    account::Account,
    session::{Error, network},
};

pub(super) fn picker(
    zoom: Zoom,
    account: Account,
    open: Signal<Option<(i64, bool)>>,
    (owner, local): (i64, bool),
    files: NoteFiles,
) -> impl IntoElement {
    let label = if local {
        "打开本机笔记"
    } else {
        "打开云端笔记"
    };
    let page = signal(0_u32);
    let query = signal(String::new());
    let search = signal(String::new());
    let apply_search = move || {
        page.set(0);
        search.set(query.get_untracked());
    };
    let search_field = element_ref();
    let result = signal(None::<Result<NotePage, Error>>);
    effect(move || {
        let page = page.get();
        let search = search.get();
        result.set(None);
        if local {
            let task = spawn(async move {
                result.set(Some(files.local_notes(owner, page, search).await));
            });
            cleanup(move || task.cancel());
        } else if let Some((_, api, token)) = account
            .notes_session()
            .filter(|(user, _, _)| *user == owner)
        {
            let task = spawn(async move {
                result.set(Some(
                    network(async move { api.notes(&token, page, &search).await }).await,
                ));
            });
            cleanup(move || task.cancel());
        }
    });
    dialog()
        .label(label)
        .on_open(move || search_field.focus())
        .on_cancel(move || open.set(None))
        .child(
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .bg(move || theme().foreground.opacity(0.2))
                .child(
                    view()
                        .test_id("note-picker")
                        .w(move || px((400.0 * zoom.factor()).min((window().width.0 - 32.0).max(1.0))))
                        .max_h(move || px((window().height.0 - 32.0).max(1.0)))
                        .p(zoom.size(16.0))
                        .gap(zoom.size(12.0))
                        .bg(move || theme().popover)
                        .rounded(move || theme().radius)
                        .border_1()
                        .border_color(move || theme().border)
                        .shadow_md()
                        .child(text(label).text_size(zoom.size(16.0)).font_weight(FontWeight::SEMIBOLD))
                        .child(view().flex_row().gap(zoom.size(6.0)).child(
                            field(zoom).test_id("note-search").label("搜索标题和正文").placeholder("搜索标题和正文")
                                .element_ref(&search_field).value(move || query.get())
                                .on_change(move |value: &str| query.set(value.to_owned()))
                                .on_submit(move |_: &str| apply_search())
                                .max_length(workspace_protocol::NOTE_SEARCH_LIMIT)
                                .min_h(zoom.size(32.0)).px(zoom.size(8.0)).text_size(zoom.size(14.0)).flex_1().min_w_0(),
                        ).child(action_button(
                            zoom,
                            "note-search-submit",
                            || "搜索",
                            ButtonVariant::Secondary,
                            || false,
                            apply_search,
                        )))
                        .child(when(
                            move || result.with(|result| !matches!(result, Some(Ok(page)) if !page.notes.is_empty() && page.total.is_none())),
                            move || status_text(zoom, "note-picker-status", move || result.with(|result| match result {
                                None => "正在读取笔记…".into(),
                                Some(Ok(page)) if page.notes.is_empty() && !search.with(|text| text.trim().is_empty()) => "没有匹配的笔记".into(),
                                Some(Ok(page)) if page.notes.is_empty() => "暂无笔记".into(),
                                Some(Ok(page)) => format!("共 {} 篇笔记", page.total.unwrap_or_default()),
                                Some(Err(error)) => error.message().into(),
                            })),
                        ))
                        .child(
                            scroll()
                                .label(if local { "本机笔记列表" } else { "云端笔记列表" })
                                .min_h_0()
                                .child(view().gap(zoom.size(4.0)).p(zoom.size(4.0)).child(each(
                                    move || result.with(|result| match result {
                                        Some(Ok(page)) => page.notes.clone(),
                                        _ => Vec::new(),
                                    }),
                                    |note| note.id.clone(),
                                    move |note, _| action_button(
                                        zoom,
                                        if local { "local-note-row" } else { "cloud-note-row" },
                                        move || note.with(|note| if note.title.trim().is_empty() {
                                            "未命名笔记".to_owned()
                                        } else {
                                            note.title.clone()
                                        }),
                                        ButtonVariant::Secondary,
                                        move || files.busy.get(),
                                        move || {
                                            let id = note.with(|note| note.id.clone());
                                            open.set(None);
                                            if local {
                                                files.run(files.open_local(owner, id));
                                            } else {
                                                files.run(files.open_cloud(owner, id));
                                            }
                                        },
                                    ).min_w_0(),
                                ))),
                        )
                        .child(
                            view().flex_row().flex_wrap().gap(zoom.size(8.0))
                                .child(action_button(
                                    zoom,
                                    "cloud-notes-prev",
                                    || "上一页",
                                    ButtonVariant::Secondary,
                                    move || page.get() == 0 || result.with(Option::is_none),
                                    move || page.update(|page| *page = page.saturating_sub(1)),
                                ))
                                .child(action_button(
                                    zoom,
                                    "cloud-notes-next",
                                    || "下一页",
                                    ButtonVariant::Secondary,
                                    move || !result.with(|result| matches!(result, Some(Ok(page)) if page.more)),
                                    move || page.update(|page| *page = page.saturating_add(1)),
                                ))
                                .child(action_button(
                                    zoom,
                                    "cloud-notes-close",
                                    || "关闭",
                                    ButtonVariant::Secondary,
                                    || false,
                                    move || open.set(None),
                                )),
                        ),
                ),
        )
}
