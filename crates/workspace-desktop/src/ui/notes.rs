use base64::{Engine, engine::general_purpose::STANDARD};
use mermaid_rs_renderer::{RenderOptions, Theme};
use nsh_base::{
    text_view,
    text_view::{CustomNode, MarkdownExtension, PartStyle, TextViewStyles},
    theme,
};
use nsh_core::{
    element::{ImageSrc, Selection, StyleRefinement, blocking},
    geometry::{Points, Size},
    keymap::When,
    prelude::*,
};

use super::{
    Feedback, Zoom, menu_action, note_field, note_files::NoteFiles, note_picker, status_text,
    title_field, vim,
};
use crate::{account::Account, assistant::Action};

const NOTE_TEXT_SIZE: f32 = 15.0;

#[derive(Clone, Copy)]
pub(crate) struct NoteAssistant {
    files: NoteFiles,
    rendered: Signal<bool>,
}

impl NoteAssistant {
    pub fn target(self) -> (u64, u64) {
        (self.files.revision.get(), self.files.edit_revision.get())
    }

    pub fn apply(self, target: (u64, u64), action: Action) -> &'static str {
        if self.target() != target || self.files.busy.get_untracked() {
            return "笔记已更改或仍在处理。请在当前笔记中重新请求。";
        }
        match action {
            Action::WriteNote {
                markdown,
                replace,
                preview,
            } => {
                if markdown.trim().is_empty() || markdown.contains('\0') {
                    return "助手返回的 Markdown 无法写入笔记。";
                }
                let mut body = if replace {
                    String::new()
                } else {
                    self.files.draft.get_untracked()
                };
                let separator = if body.is_empty() || body.ends_with("\n\n") {
                    ""
                } else if body.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                if body.len() + separator.len() + markdown.len()
                    > workspace_protocol::NOTE_MARKDOWN_LIMIT
                {
                    return "笔记超过大小上限。请缩短这次内容后重试。";
                }
                body.push_str(separator);
                body.push_str(&markdown);
                self.files.change_draft(&body);
                self.rendered.set(preview);
                if preview {
                    "已写入笔记并打开预览。"
                } else {
                    "已写入笔记。"
                }
            }
            Action::RenderNote {} => {
                self.rendered.set(true);
                "已打开笔记预览。"
            }
            #[cfg(target_os = "linux")]
            _ => "此操作只能在浏览页使用。",
        }
    }
}

pub(crate) fn notes(
    draft: Signal<String>,
    browser: Signal<bool>,
    account: Account,
) -> (
    impl IntoElement,
    impl IntoIterator<Item = impl IntoElement>,
    nsh_core::element::Input,
    impl Fn() -> Feedback + Copy,
    NoteAssistant,
) {
    let zoom = Zoom::current();
    let files = NoteFiles::new(draft, account);
    let picker = signal(None);
    let window = nsh_core::element::desktop::current_window();
    let closing = signal(false);
    window.clone().on_close_press(move |_| closing.set(true));
    effect(move || {
        if closing.get() && !files.busy.get() {
            let window = window.clone();
            files.run(async move {
                if files.confirm_discard().await {
                    window.close();
                } else {
                    closing.set(false);
                }
            });
        }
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

    effect(move || {
        if picker.get().is_some_and(|(owner, local)| {
            let current = if local {
                account.local_user()
            } else {
                account.notes_user()
            };
            current != Some(owner) || browser.get()
        }) {
            picker.set(None);
        }
    });
    let rendered = signal(false);
    let mode = signal(vim::Mode::Off);
    let editor = element_ref();
    effect(move || {
        files.revision.get();
        rendered.set(false);
    });
    let actions = [
        menu_action(
            "note-render",
            move || {
                if rendered.get() {
                    "返回编辑原文"
                } else {
                    "渲染笔记"
                }
            },
            || false,
            move || rendered.update(|current| *current = !*current),
        ),
        menu_action(
            "note-new",
            || "新建笔记",
            move || files.busy.get(),
            move || files.run(files.create()),
        ),
        menu_action(
            "note-open-cloud",
            || "打开云端笔记",
            move || files.busy.get() || account.notes_user().is_none(),
            move || picker.set(account.notes_user().map(|user| (user, false))),
        ),
        menu_action(
            "note-open-local",
            || "打开本机笔记",
            move || files.busy.get() || account.local_user().is_none(),
            move || picker.set(account.local_user().map(|user| (user, true))),
        ),
        menu_action(
            "note-recover",
            || "恢复待同步笔记",
            move || files.busy.get() || account.local_user().is_none(),
            move || files.run(files.recover(false)),
        ),
        menu_action(
            "note-open",
            move || {
                if account.local_user().is_some() {
                    "导入 Markdown 文件目录"
                } else {
                    "打开 Markdown 文件"
                }
            },
            move || files.busy.get(),
            move || {
                if account.local_user().is_some() {
                    files.run(files.import_directory());
                } else {
                    files.run(files.open());
                }
            },
        ),
        menu_action("note-save", || "保存", move || files.busy.get(), save),
        menu_action(
            "note-save-as",
            || "另存为 Markdown",
            move || files.busy.get() || !files.can_export(),
            move || files.run(files.save(true)),
        ),
        menu_action(
            "note-save-pdf",
            || "另存为 PDF",
            move || files.busy.get(),
            move || files.run(files.save_pdf()),
        ),
        menu_action(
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
        ),
    ];
    let title = title_field()
        .value(move || files.title.get())
        .on_change(move |value: &str| files.change_title(value));

    let page = view()
        .flex_1()
        .min_h_0()
        .gap(zoom.size(8.0))
        .child(when(
            move || picker.get().is_some() && !browser.get(),
            move || note_picker::picker(account, picker, files),
        ))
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
                note_field()
                    .element_ref(&editor)
                    .value(move || draft.get())
                    .on_change(move |value: &str| files.change_draft(value))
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
                    .text_size(zoom.size(NOTE_TEXT_SIZE))
                    .font_family(nsh_core::element::FONT_MONO)
                    .style_when(
                        move || rendered.get(),
                        |s| s.hidden().pointer_events(PointerEvents::None),
                    )
            },
        ))
        .child(when(
            move || rendered.get(),
            move || {
                scroll()
                    .test_id("markdown-document")
                    .label("Markdown 预览")
                    .focusable(true)
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                    .flex_1()
                    .min_h_0()
                    .p(zoom.size(8.0))
                    .child(dynamic(move || preview(draft.get())))
            },
        ));
    let assistant = NoteAssistant { files, rendered };
    (page, actions, title, move || files.feedback(), assistant)
}

fn preview(markdown: String) -> impl IntoElement {
    let zoom = Zoom::current();
    text_view()
        .styles(move || {
            let part = |size: f32, leading: f32| {
                let scaled = size * zoom.factor();
                Some(PartStyle(
                    StyleRefinement::default()
                        .text_size(px(scaled))
                        .line_height(nsh_core::LineHeight::from(px(scaled * leading)))
                        .into(),
                ))
            };
            TextViewStyles {
                root: part(NOTE_TEXT_SIZE, 1.7),
                heading1: part(27.0, 1.25),
                heading2: part(20.0, 1.35),
                heading3: part(17.0, 1.35),
                heading4: part(NOTE_TEXT_SIZE, 1.35),
                heading5: part(NOTE_TEXT_SIZE, 1.35),
                heading6: part(NOTE_TEXT_SIZE, 1.35),
                code_block_code: part(NOTE_TEXT_SIZE, 1.6),
                code: part(NOTE_TEXT_SIZE, 1.6),
                table: part(NOTE_TEXT_SIZE, 1.55),
                ..Default::default()
            }
        })
        .markdown(markdown)
        .extensions(vec![MarkdownExtension::language("mermaid", "mermaid")])
        .render_custom(|node: &CustomNode| mermaid_preview(node.text.clone()))
        .render_image(|_: &nsh_base::text_view::Image| {
            text("[图片预览已关闭]").text_color(move || theme().muted_foreground)
        })
        .w_full()
        .text_color(move || theme().foreground)
}

fn mermaid_preview(source: String) -> impl IntoElement {
    let zoom = Zoom::current();
    let input = source.clone();
    let diagram = resource(
        move || Some((input.clone(), dark())),
        |(input, dark), _| async move {
            blocking(move || render_mermaid(&input, dark))
                .await
                .ok()
                .flatten()
                .ok_or(())
        },
    );
    dynamic(move || {
        if let Some((src, size)) = diagram.get() {
            image(src)
                .w(zoom.size(size.width.0))
                .max_w(relative(1.0))
                .aspect_ratio(size.width.0 / size.height.0)
                .label("Mermaid 图表")
                .test_id("mermaid-diagram")
                .into_element()
        } else if diagram.error().is_some() {
            view()
                .child(text("无法渲染 Mermaid 图表，请检查源码。"))
                .child(
                    scroll()
                        .horizontal()
                        .child(text(source.clone()).font_family(nsh_core::element::FONT_MONO)),
                )
                .into_element()
        } else {
            text("正在渲染 Mermaid 图表…")
                .text_color(move || theme().muted_foreground)
                .into_element()
        }
    })
}

fn render_mermaid(source: &str, dark: bool) -> Option<(ImageSrc, Size<Points>)> {
    // shortcut: render blocks up to 16 KiB, revisit when the renderer can limit layout work.
    if source.len() > 16 * 1024 {
        return None;
    }
    let options = if dark {
        RenderOptions {
            theme: Theme::dark(),
            ..RenderOptions::default()
        }
    } else {
        RenderOptions::default()
    };
    let svg =
        std::panic::catch_unwind(|| mermaid_rs_renderer::render_with_options(source, options))
            .ok()?
            .ok()?;
    let size = nsh_core::svg::size(svg.as_bytes()).ok()?;
    let uri = format!("data:image/svg+xml;base64,{}", STANDARD.encode(svg));
    Some((ImageSrc::from(uri).size(size), size))
}
