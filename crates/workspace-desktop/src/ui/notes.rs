use nsh_base::{text_view, theme};
use nsh_core::{element::Selection, keymap::When, prelude::*};

use super::{
    Feedback, Zoom, action_button, dropdown, field, menu_action, note_files::NoteFiles,
    status_text, vim,
};

pub(crate) fn notes(
    draft: Signal<String>,
    browser: Signal<bool>,
) -> (
    impl IntoElement,
    impl Fn() -> AnyElement + 'static,
    impl Fn() -> Feedback + Copy,
) {
    let zoom = Zoom::current();
    let files = NoteFiles::new(draft);
    let window = nsh_core::element::desktop::current_window();
    window.clone().on_close_press(move |_| {
        let window = window.clone();
        files.run(async move {
            if files.confirm_discard().await {
                window.close();
            }
        });
    });
    let save = move || files.run(files.save(false));
    effect(move || {
        if !browser.get() {
            on_key_with(
                "mod+s",
                KeyOptions {
                    when: When::Always,
                    ..Default::default()
                },
                move |_| save(),
            );
        }
    });

    let rendered = signal(false);
    let mode = signal(vim::Mode::Off);
    let editor = element_ref();
    effect(move || {
        files.revision.get();
        rendered.set(false);
    });
    let actions = move || {
        view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(zoom.size(8.0))
            .child(
                dropdown("notes-menu", || "笔记操作".into(), Align::Start)
                    .child(menu_action(
                        "note-open",
                        || "打开笔记",
                        move || files.busy.get(),
                        move || files.run(files.open()),
                    ))
                    .child(menu_action(
                        "note-save",
                        || "保存",
                        move || files.busy.get(),
                        save,
                    ))
                    .child(menu_action(
                        "note-save-as",
                        || "另存为",
                        move || files.busy.get() || !files.has_path(),
                        move || files.run(files.save(true)),
                    ))
                    .child(menu_action(
                        "vim-mode",
                        move || {
                            if mode.get() == vim::Mode::Off {
                                "启用 Vim"
                            } else {
                                "关闭 Vim"
                            }
                        },
                        move || rendered.get(),
                        move || {
                            mode.set(if mode.get_untracked() == vim::Mode::Off {
                                vim::Mode::Normal
                            } else {
                                vim::Mode::Off
                            });
                            editor.focus();
                        },
                    )),
            )
            .child(action_button(
                "note-render",
                move || {
                    if rendered.get() {
                        "返回源码"
                    } else {
                        "渲染笔记"
                    }
                },
                false,
                || false,
                move || rendered.update(|current| *current = !*current),
            ))
            .child(status_text("note-filename", move || files.filename()).truncate())
            .into_element()
    };

    let page = view()
        .flex_1()
        .min_h_0()
        .gap(zoom.size(8.0))
        .child(when(
            move || !rendered.get() && mode.get() != vim::Mode::Off,
            move || {
                status_text("editor-keys", move || match mode.get() {
                    vim::Mode::Normal => {
                        "Vim · 普通  |  h j k l 移动 · i / a 插入 · 0 / $ 行首尾".into()
                    }
                    vim::Mode::Insert => "Vim · 插入  |  Esc 返回普通模式".into(),
                    vim::Mode::Off => String::new(),
                })
            },
        ))
        .child(each(
            move || vec![files.revision.get()],
            |revision| *revision,
            move |_, _| {
                let selection = stored(Selection::default());
                let focused = signal(false);
                vim::bind(
                    mode,
                    move || focused.get() && !rendered.get() && !browser.get(),
                    selection,
                    draft,
                    editor,
                );
                field()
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
                    .p(zoom.size(8.0))
                    .text_size(zoom.size(15.0))
                    .font_family(nsh_core::element::FONT_MONO)
                    .style_when(move || rendered.get(), |s| s.hidden())
            },
        ))
        .child(when(
            move || rendered.get(),
            move || {
                let markdown = draft.get_untracked();
                scroll()
                    .test_id("markdown-document")
                    .label("Markdown 预览")
                    .focusable(true)
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                    .flex_1()
                    .min_h_0()
                    .p(zoom.size(8.0))
                    .child(preview(markdown))
            },
        ));
    (page, actions, move || files.feedback())
}

fn preview(markdown: String) -> impl IntoElement {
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
    text_view()
        .markdown(markdown)
        .render_image(|_: &nsh_base::text_view::Image| {
            text("[图片预览已关闭]").text_color(move || theme().muted_foreground)
        })
        .w_full()
        .text_color(move || theme().foreground)
}
