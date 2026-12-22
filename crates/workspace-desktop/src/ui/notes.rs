use std::{rc::Rc, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use mermaid_rs_renderer::{RenderOptions, Theme};
use nsh_base::{
    text_view,
    text_view::{
        Block, CodeBlock, CustomNode, Document, Image, Inline, MarkdownExtension, MarkdownOptions,
        MarkdownPlugin, MarkdownPlugins, ParseContext, Parser, PartStyle, TextView, TextViewApi,
        TextViewImageContext, TextViewLinkPressEvent, TextViewRange, TextViewStyles, mdast::Node,
    },
    theme,
};
use nsh_core::{
    element::{
        ImageSrc, InContext, ScrollEvent, Selection, StyleRefinement, after_render, blocking,
    },
    geometry::{Bounds, Points, Size},
    keymap::When,
    prelude::*,
};
use nsh_shadcn::{ButtonVariant, IconName};
use workspace_protocol::{
    NOTE_TITLE_LIMIT, NoteFormat,
    model::{CURRENT_NOTE_BYTES, CurrentNote},
};

use super::{
    Feedback, Zoom, action_button,
    documents::{Documents, LinkBase, NoteLanding, ReadOnlyDocument},
    input_selection_menu, menu_action_icon, note_field,
    note_files::{NoteFiles, RecoveryMode, SaveMode},
    note_picker, selection_menu, status_text, title_field, vim,
};
use crate::{account::Account, assistant::Action, note_image, tunnel};

const NOTE_TEXT_SIZE: f32 = 15.0;

#[derive(Clone, Copy)]
pub(crate) struct NoteAssistant {
    pub(super) files: NoteFiles,
    rendered: Signal<bool>,
    pub(super) documents: Documents,
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::ui) struct NoteTarget {
    revision: u64,
    edit_revision: u64,
    user: Option<i64>,
    read_only: bool,
}

#[cfg(test)]
impl NoteTarget {
    pub(in crate::ui) fn for_test() -> Self {
        Self {
            revision: 0,
            edit_revision: 0,
            user: None,
            read_only: false,
        }
    }
}

impl NoteAssistant {
    pub(super) fn target(self) -> NoteTarget {
        NoteTarget {
            revision: self.files.revision.get_untracked(),
            edit_revision: self.files.edit_revision.get_untracked(),
            user: self.files.account_user(),
            read_only: untracked(|| self.documents.preview_visible()),
        }
    }

    pub(super) fn current_note(self, target: NoteTarget) -> Option<CurrentNote> {
        target.user?;
        if self.target() != target || !self.files.available_to(target.user) || target.read_only {
            return None;
        }
        let title = self.files.title.with_untracked(|title| {
            title
                .chars()
                .take(NOTE_TITLE_LIMIT as usize)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        });
        let (markdown, truncated) = self.files.draft.with_untracked(|draft| {
            let end = draft.floor_char_boundary(CURRENT_NOTE_BYTES);
            let markdown = draft[..end]
                .chars()
                .map(|c| {
                    if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            (markdown, end < draft.len())
        });
        Some(CurrentNote {
            title,
            markdown,
            truncated,
        })
    }

    pub fn append_selection(self, selected: &str) -> &'static str {
        let result = match selection_markdown(selected) {
            Some(markdown) => self.apply(
                self.target(),
                Action::WriteNote {
                    markdown,
                    replace: false,
                    preview: self.rendered.get_untracked(),
                },
            ),
            None => "无法加入选中文本。请选择 12000 字符以内的非空文本。",
        };
        self.files.report_notice(result);
        result
    }

    pub fn append_budget(self) -> usize {
        workspace_protocol::NOTE_MARKDOWN_LIMIT
            .saturating_sub(self.files.draft.with_untracked(String::len) + 2)
    }

    pub(super) fn apply(self, target: NoteTarget, action: Action) -> &'static str {
        if self.target() != target
            || !self.files.available_to(target.user)
            || self.files.busy.get_untracked()
            || target.read_only
        {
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
        }
    }
}

#[cfg(test)]
thread_local! {
    static NOTE_ASSISTANT_FIXTURE_PASSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
#[component]
fn NoteAssistantFixture() -> impl IntoElement {
    let browser = signal(false);
    let account = Account::signed_out_for_test();
    let documents = Documents::new(browser);
    let files = NoteFiles::for_test(signal(String::new()), account);
    let notes = NoteAssistant {
        files,
        rendered: files.rendered,
        documents,
    };
    let append = || Action::WriteNote {
        markdown: "助手建议".into(),
        replace: false,
        preview: false,
    };

    assert!(notes.current_note(notes.target()).is_none());
    account.set_user_for_test(10);
    files.switch_to_account_note_for_test(10);
    files.format.set(NoteFormat::Mdx);
    files.change_title("未保存标题🙂");
    files.change_draft("# 草稿\n\n<Card />");
    let target = notes.target();
    let first = notes.current_note(target).unwrap();
    assert_eq!(first.title, "未保存标题🙂");
    assert_eq!(first.markdown, "# 草稿\n\n<Card />");
    assert!(!first.truncated);

    assert_eq!(notes.apply(target, append()), "已写入笔记。");
    assert_eq!(
        notes.apply(target, append()),
        "笔记已更改或仍在处理。请在当前笔记中重新请求。"
    );
    notes.rendered.set(true);
    let updated = notes.current_note(notes.target()).unwrap();
    assert_eq!(updated.markdown, "# 草稿\n\n<Card />\n\n助手建议");
    assert_eq!(first.markdown, "# 草稿\n\n<Card />");

    files.change_title("标题\u{7}结尾");
    files.change_draft("甲\t乙\r\n丙\u{7}丁");
    let normalized = notes.current_note(notes.target()).unwrap();
    assert_eq!(normalized.title, "标题 结尾");
    assert_eq!(normalized.markdown, "甲\t乙\r\n丙 丁");
    assert_eq!(files.title.get_untracked(), "标题\u{7}结尾");
    assert_eq!(files.draft.get_untracked(), "甲\t乙\r\n丙\u{7}丁");

    let before_rename = notes.target();
    files.change_title(&"🙂".repeat(NOTE_TITLE_LIMIT as usize + 1));
    assert!(notes.current_note(before_rename).is_none());
    assert_ne!(notes.apply(before_rename, append()), "已写入笔记。");
    let prefix = "x".repeat(CURRENT_NOTE_BYTES - 1);
    files.change_draft(&format!("{prefix}界"));
    let before_switch = notes.target();
    let bounded = notes.current_note(before_switch).unwrap();
    assert_eq!(bounded.markdown, prefix);
    assert_eq!(bounded.title, "🙂".repeat(NOTE_TITLE_LIMIT as usize));
    assert!(bounded.truncated);
    account.set_user_for_test(11);
    assert!(notes.current_note(notes.target()).is_none());
    assert_ne!(notes.apply(before_switch, append()), "已写入笔记。");
    assert_ne!(notes.apply(notes.target(), append()), "已写入笔记。");
    account.set_user_for_test(10);

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        browser.set(true);
        documents.open_remote(
            "https://fixture.invalid/read-only.md".parse().unwrap(),
            NoteFormat::Markdown,
            "Read-only fixture",
            None,
            None,
        );
        assert!(documents.preview_visible());
        let preview_target = notes.target();
        assert!(notes.current_note(preview_target).is_none());
        assert_ne!(notes.apply(preview_target, append()), "已写入笔记。");
        documents.show_editor();
        assert_ne!(notes.apply(preview_target, append()), "已写入笔记。");
    }

    files.switch_to_account_note_for_test(10);
    assert_ne!(notes.apply(before_switch, append()), "已写入笔记。");
    assert!(files.draft.get_untracked().is_empty());
    NOTE_ASSISTANT_FIXTURE_PASSED.set(true);
    view()
}

#[test]
fn current_note_captures_live_edits_and_blocks_stale_writes() {
    use nsh_core::{ApproxTextEngine, Core, element::Root};

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::of::<NoteAssistantFixture>());
    core.commit();
    assert!(
        NOTE_ASSISTANT_FIXTURE_PASSED.get(),
        "note fixture did not finish"
    );
}

fn selection_markdown(selected: &str) -> Option<String> {
    if selected.trim().is_empty() || selected.contains('\0') || selected.chars().count() > 12_000 {
        return None;
    }
    let markdown = selected
        .lines()
        .map(|line| {
            let mut quoted = String::from("> ");
            for c in line.chars() {
                if c.is_ascii_punctuation() {
                    quoted.push('\\');
                }
                quoted.push(c);
            }
            quoted
        })
        .collect::<Vec<_>>()
        .join("\n");
    (markdown.len() <= workspace_protocol::NOTE_MARKDOWN_LIMIT).then_some(markdown)
}

pub(crate) fn notes(
    zoom: Zoom,
    draft: Signal<String>,
    browser: Signal<bool>,
    account: Account,
    documents: Documents,
) -> (
    impl IntoElement,
    impl IntoIterator<Item = impl IntoElement>,
    impl IntoElement,
    impl Fn() -> Feedback + Copy,
    NoteAssistant,
) {
    let files = NoteFiles::new(draft, account);
    let picker = signal(None);
    let window = nsh_core::element::desktop::current_window();
    let closing = signal(false);
    window.on_close_press(move |_| closing.set(true));
    effect(move || {
        if closing.get() && !files.busy.get() {
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            let window = window.clone();
            files.run(async move {
                if files.confirm_discard().await {
                    #[cfg(any(target_os = "linux", target_os = "windows"))]
                    nsh_core::element::desktop::quit();
                    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                    window.close();
                } else {
                    closing.set(false);
                }
            });
        }
    });
    let save = move || files.run(files.save(SaveMode::Current));
    effect(move || {
        if !browser.get() && !documents.preview_visible() {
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
    let rendered = files.rendered;
    let note_preview = element_ref();
    let assistant = NoteAssistant {
        files,
        rendered,
        documents,
    };
    let mode = signal(vim::Mode::Off);
    let editor = documents.editor;
    let actions = [
        menu_action_icon(
            zoom,
            "note-render",
            move || {
                if rendered.get() {
                    "返回编辑原文"
                } else {
                    "渲染笔记"
                }
            },
            IconName::Eye,
            move || documents.preview_visible(),
            move || rendered.update(|current| *current = !*current),
        ),
        menu_action_icon(
            zoom,
            "note-new",
            || "新建笔记",
            IconName::Plus,
            move || files.busy.get() || documents.preview_visible(),
            move || files.run(files.create()),
        ),
        menu_action_icon(
            zoom,
            "note-open-cloud",
            || "打开云端笔记",
            IconName::Cloud,
            move || {
                files.busy.get() || account.notes_user().is_none() || documents.preview_visible()
            },
            move || picker.set(account.notes_user().map(|user| (user, false))),
        ),
        menu_action_icon(
            zoom,
            "note-open-local",
            || "打开本机笔记",
            IconName::Folder,
            move || {
                files.busy.get() || account.local_user().is_none() || documents.preview_visible()
            },
            move || picker.set(account.local_user().map(|user| (user, true))),
        ),
        menu_action_icon(
            zoom,
            "note-recover",
            || "恢复待同步笔记",
            IconName::RotateCcw,
            move || {
                files.busy.get() || account.local_user().is_none() || documents.preview_visible()
            },
            move || files.run(files.recover(RecoveryMode::Manual)),
        ),
        menu_action_icon(
            zoom,
            "note-open",
            || "打开本机文档",
            IconName::FileCode,
            move || files.busy.get() || documents.preview_visible(),
            move || files.run(files.open(documents)),
        ),
        menu_action_icon(
            zoom,
            "note-import-directory",
            || "导入笔记源文件目录",
            IconName::FolderCode,
            move || {
                files.busy.get() || account.local_user().is_none() || documents.preview_visible()
            },
            move || files.run(files.import_directory()),
        ),
        menu_action_icon(
            zoom,
            "note-save",
            || "保存",
            IconName::Download,
            move || files.busy.get() || documents.preview_visible(),
            save,
        ),
        menu_action_icon(
            zoom,
            "note-save-as",
            || "另存源文件",
            IconName::FileCode,
            move || files.busy.get() || !files.can_export() || documents.preview_visible(),
            move || files.run(files.save(SaveMode::Copy)),
        ),
        menu_action_icon(
            zoom,
            "note-save-pdf",
            || "另存为 PDF",
            IconName::FileText,
            move || files.busy.get() || documents.preview_visible(),
            move || files.run(files.save_pdf()),
        ),
        menu_action_icon(
            zoom,
            "vim-mode",
            move || {
                if mode.get() == vim::Mode::Off {
                    "启用 Vim"
                } else {
                    "关闭 Vim"
                }
            },
            IconName::Keyboard,
            move || rendered.get() || documents.preview_visible(),
            move || {
                mode.set(if mode.get_untracked() == vim::Mode::Off {
                    vim::Mode::Normal
                } else {
                    vim::Mode::Off
                });
                editor.focus();
            },
        ),
        menu_action_icon(
            zoom,
            "note-delete",
            || "删除笔记",
            IconName::Trash2,
            move || !files.can_delete() || documents.preview_visible(),
            move || files.run(files.delete()),
        ),
    ];
    let title_ref = element_ref();
    let title_selection = stored(Selection::default());
    let title = input_selection_menu(
        zoom,
        title_field(zoom)
            .element_ref(&title_ref)
            .value(move || files.title.get())
            .readonly(files.deleting)
            .on_change(move |value: &str| files.change_title(value))
            .on_selection_change(move |range: &Selection| {
                title_selection.replace(*range);
            }),
        title_ref,
        move || files.title.get_untracked(),
        title_selection,
        move || files.deleting.get(),
        assistant,
    );

    let page = view()
        .style_when(
            move || documents.preview_visible(),
            |s| s.hidden().pointer_events(PointerEvents::None),
        )
        .flex_1()
        .min_h_0()
        .gap(zoom.size(8.0))
        .child(dynamic(move || {
            let selection = picker.get()?;
            (!browser.get()).then(|| note_picker::picker(zoom, account, picker, selection, files))
        }))
        .child(when(
            move || files.has_local_back(),
            move || {
                view().items_start().child(
                    action_button(
                        zoom,
                        "local-document-back",
                        || "返回来源",
                        ButtonVariant::Secondary,
                        move || files.busy.get(),
                        move || documents.back_local(files),
                    )
                    .icon(Some(IconName::ArrowLeft)),
                )
            },
        ))
        .child(when(
            move || !rendered.get() && mode.get() != vim::Mode::Off,
            move || {
                status_text(zoom, "editor-keys", move || match mode.get() {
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
                let anchor = documents.note_landing.with(|landing| {
                    if matches!(landing, Some(NoteLanding::Anchor(_))) {
                        landing.take()
                    } else {
                        None
                    }
                });
                let focused = signal(false);
                vim::bind(
                    mode,
                    move || {
                        focused.get()
                            && !rendered.get()
                            && !browser.get()
                            && !files.deleting.get()
                            && !documents.preview_visible()
                    },
                    selection,
                    draft,
                    editor,
                );
                let field = note_field()
                    .element_ref(&editor)
                    .value(move || draft.get())
                    .on_change(move |value: &str| files.change_draft(value))
                    .readonly(move || files.deleting.get() || mode.get() == vim::Mode::Normal)
                    .on_focus(move || focused.set(true))
                    .on_blur(move || focused.set(false))
                    .on_selection_change(move |value: &Selection| {
                        selection.replace(*value);
                    })
                    .multiline(true)
                    .placeholder("写下第一行笔记…")
                    .label("笔记源文件编辑器")
                    .test_id("markdown-editor")
                    .flex_1()
                    .min_h_0()
                    .p(zoom.size(8.0))
                    .text_size(zoom.size(NOTE_TEXT_SIZE))
                    .font_family(nsh_core::element::FONT_MONO);
                let field = if let Some(NoteLanding::Anchor(fragment)) = anchor {
                    let target = draft.with_untracked(|source| {
                        source_anchor(source, files.format.get_untracked(), &fragment)
                    });
                    let landing = stored(Some(target));
                    field.on_layout(move |bounds: &Bounds<Points>| {
                        if bounds.size.height.0 > 0.0
                            && let Some(target) = landing.replace(None)
                        {
                            editor.focus();
                            editor.set_accessibility_focus();
                            if let Some((start, end)) = target {
                                editor.set_selection(start, end);
                            } else {
                                documents.report("没有找到链接指向的标题。");
                            }
                        }
                    })
                } else {
                    field
                };
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                let field = nsh_platform_gpui::fold_base64(field);
                input_selection_menu(
                    zoom,
                    field,
                    editor,
                    move || draft.get_untracked(),
                    selection,
                    move || files.deleting.get() || mode.get() == vim::Mode::Normal,
                    assistant,
                )
                .flex_1()
                .min_h_0()
                .style_when(
                    move || rendered.get(),
                    |s| s.hidden().pointer_events(PointerEvents::None),
                )
            },
        ))
        .child(each(
            move || {
                if rendered.get() {
                    vec![files.revision.get()]
                } else {
                    vec![]
                }
            },
            |revision| *revision,
            move |_, _| {
                let revision = files.revision.get_untracked();
                let landing = stored(documents.note_landing.with(|landing| {
                    if matches!(landing, Some(NoteLanding::Scroll(_))) {
                        landing.take()
                    } else {
                        None
                    }
                }));
                documents.note_scroll.replace(Default::default());
                let generation = signal(tunnel::generation());
                set_interval(Duration::from_millis(500), move || {
                    generation.set(tunnel::generation());
                });
                scroll()
                    .element_ref(&note_preview)
                    .on_layout(move |bounds: &Bounds<Points>| {
                        if bounds.size.height.0 > 0.0
                            && let Some(NoteLanding::Scroll(offset)) = landing.replace(None)
                        {
                            note_preview.focus();
                            note_preview.set_accessibility_focus();
                            note_preview.scroll_to(offset, false);
                        }
                    })
                    .on_scroll(move |event: &ScrollEvent| {
                        if files.revision.get_untracked() == revision {
                            documents.note_scroll.replace(event.offset);
                        }
                    })
                    .test_id("markdown-document")
                    .label("笔记预览")
                    .focusable(true)
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                    .flex_1()
                    .min_h_0()
                    .p(zoom.size(8.0))
                    .child(dynamic(move || {
                        preview(
                            zoom,
                            draft.get(),
                            files.format.get(),
                            assistant,
                            generation,
                            note_preview,
                        )
                    }))
            },
        ));
    let page = view()
        .flex_1()
        .min_h_0()
        .child(page)
        .child(dynamic(move || {
            let linked = documents.preview.get()?;
            Some(linked_document(zoom, documents, files, linked))
        }));
    (page, actions, title, move || files.feedback(), assistant)
}

// Shorten large PNG destinations only while parsing. Accept the result only if
// every temporary URL resolves to a paragraph image, in source order.
fn inline_png_document(markdown: &str, parser: impl FnOnce() -> Parser) -> Option<Document> {
    const PREFIX: &str = "](data:image/png;base64,";
    const MIN_SIZE: usize = 4096;
    if markdown.len() < MIN_SIZE || !markdown.contains(PREFIX) {
        return None;
    }
    let nonce = getrandom::u64().ok()?;
    let mut compact = String::new();
    let mut images = Vec::new();
    let mut from = 0;
    for (at, _) in markdown.match_indices(PREFIX) {
        let start = at + PREFIX.len();
        let len = markdown[start..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || b"+/=".contains(b))
            .count();
        let end = start + len;
        if len < MIN_SIZE || !markdown[end..].starts_with(')') {
            continue;
        }
        let placeholder = format!("data:image/png;base64,{nonce}-{at}");
        compact.push_str(&markdown[from..at + 2]);
        compact.push_str(&placeholder);
        images.push((placeholder, &markdown[at + 2..end]));
        from = end;
    }
    if images.is_empty() {
        return None;
    }
    compact.push_str(&markdown[from..]);
    let mut document = parser().markdown(&compact);
    let mut remaining = images.into_iter().peekable();
    for block in &mut document.blocks {
        if let Block::Paragraph { content, .. } = block {
            for node in content {
                if let Inline::Image(image) = node
                    && let Some((_, original)) = remaining.next_if(|(url, _)| *url == image.src)
                {
                    image.src = original.to_owned();
                }
            }
        }
    }
    remaining.peek().is_none().then_some(document)
}

struct InertMdx;

impl MarkdownPlugin for InertMdx {
    fn name(&self) -> &str {
        "inert-mdx"
    }

    fn configure(&self, options: &mut markdown::ParseOptions) {
        // Keep MDX syntax on for NSH's retry too: malformed MDX falls back to plain text.
        let mdx = markdown::Constructs::mdx();
        let c = &mut options.constructs;
        c.autolink = mdx.autolink;
        c.code_indented = mdx.code_indented;
        c.html_flow = mdx.html_flow;
        c.html_text = mdx.html_text;
        c.gfm_autolink_literal = false;
        c.mdx_esm = mdx.mdx_esm;
        c.mdx_expression_flow = mdx.mdx_expression_flow;
        c.mdx_expression_text = mdx.mdx_expression_text;
        c.mdx_jsx_flow = mdx.mdx_jsx_flow;
        c.mdx_jsx_text = mdx.mdx_jsx_text;
        // shortcut: recognize ESM up to a blank line; use a syntax-only JS parser if statements with internal blank lines need preview support.
        options.mdx_esm_parse = Some(Box::new(|_| markdown::MdxSignal::Ok));
    }

    fn block(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Block> {
        match node {
            Node::MdxJsxFlowElement(_) | Node::MdxFlowExpression(_) | Node::MdxjsEsm(_) => Some(
                Block::CodeBlock(CodeBlock::new(None, cx.node_source(node)?)),
            ),
            // NSH's plain-text fallback for an incomplete document has no source positions.
            Node::Paragraph(p) if p.position.is_none() => match p.children.as_slice() {
                [Node::Text(text)] if text.position.is_none() => {
                    Some(Block::CodeBlock(CodeBlock::new(None, text.value.clone())))
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn inline(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Inline> {
        match node {
            Node::MdxJsxTextElement(_) | Node::MdxTextExpression(_) => Some(Inline::Code {
                code: cx.node_source(node)?.to_owned(),
            }),
            _ => None,
        }
    }
}

fn note_preview_parser(format: NoteFormat, plugins: &MarkdownPlugins) -> Parser {
    let parser = Parser::new().extension(MarkdownExtension::language("mermaid", "mermaid"));
    let parser = if format == NoteFormat::Mdx {
        parser
            .options(MarkdownOptions {
                mdx: true,
                html: false,
                ..MarkdownOptions::default()
            })
            .plugin(InertMdx)
    } else {
        parser
    };
    parser.plugins(plugins)
}

fn preview(
    zoom: Zoom,
    markdown: String,
    format: NoteFormat,
    notes: NoteAssistant,
    generation: Signal<Option<u64>>,
    focus: ElementRef,
) -> impl IntoElement {
    let documents = notes.documents;
    let selection = signal(SharedString::default());
    let from_web = matches!(notes.files.link_base.get(), Some(LinkBase::Web(_)));
    let parser = || {
        if from_web {
            return inert_preview_parser(format);
        }
        note_preview_parser(
            format,
            &use_context::<MarkdownPlugins>().unwrap_or_default(),
        )
    };
    let parsed =
        inline_png_document(&markdown, parser).unwrap_or_else(|| parser().markdown(&markdown));
    let anchors = document_anchors(&parsed);
    let text_ref = component_ref::<TextView>();
    let document = text_view()
        .document(parsed)
        .component_ref(&text_ref)
        .selectable(true)
        .on_link_press(move |event: &TextViewLinkPressEvent| {
            let base = notes.files.link_base.get();
            documents.follow(event.url.as_str(), base, focus, notes.files, |fragment| {
                reveal_anchor(documents, &anchors, text_ref, fragment);
            });
        })
        .on_selection_change(move |event: &nsh_base::text_view::TextViewSelectionEvent| {
            selection.set(event.text.clone())
        })
        .styles(move || preview_styles(zoom))
        .render_custom(move |node: &CustomNode| mermaid_preview(zoom, &node.text))
        .render_image(
            move |InContext(source, _): &InContext<Image, TextViewImageContext>| {
                if from_web {
                    image_status("[图片未加载]")
                } else {
                    render_note_image(zoom, source, generation)
                }
            },
        )
        .w_full()
        .text_color(move || theme().foreground);
    selection_menu(
        zoom,
        document,
        move || selection.get_untracked().to_string(),
        notes,
    )
}

fn source_anchor(source: &str, format: NoteFormat, fragment: &str) -> Option<(u32, u32)> {
    let name = percent_encoding::percent_decode_str(fragment)
        .decode_utf8()
        .ok()?;
    if name.is_empty() {
        return Some((0, 0));
    }
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    options.gfm_strikethrough_single_tilde = false;
    if format == NoteFormat::Mdx {
        InertMdx.configure(&mut options);
    }
    let ast = markdown::to_mdast(source, &options).ok()?;
    let positions: Vec<_> = ast
        .children()?
        .iter()
        .filter_map(|node| match node {
            Node::Heading(heading) => Some((heading.depth, heading.position.as_ref()?)),
            _ => None,
        })
        .collect();
    let parsed = note_preview_parser(format, &MarkdownPlugins::default()).markdown(source);
    let anchors: Vec<_> = parsed
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Heading { level, anchor, .. } => Some((*level, anchor.as_deref())),
            _ => None,
        })
        .collect();
    // Use preview slugs and original source offsets; reject mismatched heading sequences.
    if !positions
        .iter()
        .map(|(depth, _)| depth)
        .eq(anchors.iter().map(|(level, _)| level))
    {
        return None;
    }
    let index = anchors
        .iter()
        .position(|(_, anchor)| *anchor == Some(name.as_ref()))?;
    let position = positions[index].1;
    let start = source.get(..position.start.offset)?.encode_utf16().count() as u32;
    let end = start
        + source
            .get(position.start.offset..position.end.offset)?
            .encode_utf16()
            .count() as u32;
    Some((start, end))
}

fn linked_document(
    zoom: Zoom,
    documents: Documents,
    files: NoteFiles,
    linked: Rc<ReadOnlyDocument>,
) -> impl IntoElement {
    let show_source = signal(linked.web.is_none());
    let preview = element_ref();
    let landing = stored(linked.preview_scroll.get());
    let title = linked.title.clone();
    let source = linked.source.clone();
    let content = Rc::clone(&linked);
    let position = Rc::clone(&linked);
    let copy = Rc::clone(&linked);
    let web = linked.web.is_some();
    view()
        .style_when(
            move || !documents.preview_visible(),
            |s| s.hidden().pointer_events(PointerEvents::None),
        )
        .flex_1()
        .min_h_0()
        .gap(zoom.size(8.0))
        .child(
            text(title)
                .element_ref(&documents.preview_heading)
                .role(AccessibilityRole::Header)
                .focusable(true)
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .test_id("linked-document-title")
                .truncate()
                .text_size(zoom.size(16.0)),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(zoom.size(6.0))
                .child(
                    action_button(
                        zoom,
                        "linked-document-back",
                        || "返回来源",
                        ButtonVariant::Secondary,
                        || false,
                        move || documents.back(),
                    )
                    .icon(Some(IconName::ArrowLeft)),
                )
                .child(when(
                    move || web,
                    move || {
                        action_button(
                            zoom,
                            "linked-document-source",
                            move || {
                                if show_source.get() {
                                    "阅读预览"
                                } else {
                                    "查看原文"
                                }
                            },
                            ButtonVariant::Secondary,
                            || false,
                            move || show_source.update(|value| *value = !*value),
                        )
                    },
                ))
                .child(when(
                    move || web,
                    move || {
                        let copy = Rc::clone(&copy);
                        action_button(
                            zoom,
                            "linked-document-edit-copy",
                            || "编辑副本",
                            ButtonVariant::Secondary,
                            move || files.busy.get(),
                            move || {
                                let copy = Rc::clone(&copy);
                                files.run(async move {
                                    if let Some((url, format)) = &copy.web
                                        && files.confirm_discard().await
                                        && untracked(|| documents.preview_visible())
                                        && documents.preview.with_untracked(|current| {
                                            current
                                                .as_ref()
                                                .is_some_and(|current| Rc::ptr_eq(current, &copy))
                                        })
                                    {
                                        files.open_remote_copy(url, *format, copy.source.as_str());
                                        documents.show_editor();
                                    }
                                });
                            },
                        )
                    },
                )),
        )
        .child(
            scroll()
                .element_ref(&preview)
                .on_layout(move |bounds: &Bounds<Points>| {
                    if bounds.size.height.0 > 0.0
                        && !show_source.get_untracked()
                        && untracked(|| documents.preview_visible())
                    {
                        if let Some(offset) = landing.replace(None) {
                            preview.scroll_to(offset, false);
                        } else if position.preview_scroll.get().is_none() {
                            position.preview_scroll.set(Some(Default::default()));
                        }
                    }
                })
                .on_scroll(move |event: &ScrollEvent| {
                    if !show_source.get_untracked() && untracked(|| documents.preview_visible()) {
                        linked.preview_scroll.set(Some(event.offset));
                    }
                })
                .flex_1()
                .min_h_0()
                .p(zoom.size(8.0))
                .test_id("linked-document-body")
                .child(dynamic(move || {
                    if show_source.get() {
                        return text(source.clone())
                            .selectable(true)
                            .font_family(nsh_core::element::FONT_MONO)
                            .text_size(zoom.size(NOTE_TEXT_SIZE))
                            .into_element();
                    }
                    let Some((url, format)) = &content.web else {
                        return text("").into_element();
                    };
                    let base = LinkBase::Web(url.clone());
                    let parsed = inert_preview_parser(*format).markdown(content.source.as_str());
                    let anchors = document_anchors(&parsed);
                    let text_ref = component_ref::<TextView>();
                    if let Some(fragment) = url.fragment()
                        && landing.get().is_none()
                    {
                        let range = anchor_range(&anchors, fragment);
                        after_render(move || {
                            if let (Some(range), Some(api)) = (range, text_ref.api::<TextViewApi>())
                            {
                                api.reveal_range(range);
                            }
                        });
                    }
                    text_view()
                        .document(parsed)
                        .component_ref(&text_ref)
                        .selectable(true)
                        .styles(move || preview_styles(zoom))
                        .render_image(|_: &_| text("[图片未加载]"))
                        .on_link_press(move |event: &TextViewLinkPressEvent| {
                            documents.follow(
                                event.url.as_str(),
                                Some(base.clone()),
                                documents.preview_heading,
                                files,
                                |fragment| {
                                    reveal_anchor(documents, &anchors, text_ref, fragment);
                                },
                            );
                        })
                        .into_element()
                })),
        )
}

fn inert_preview_parser(format: NoteFormat) -> Parser {
    let parser = Parser::new().options(MarkdownOptions {
        html: false,
        mdx: format == NoteFormat::Mdx,
        ..Default::default()
    });
    if format == NoteFormat::Mdx {
        parser.plugin(InertMdx)
    } else {
        parser
    }
}

fn document_anchors(document: &Document) -> Vec<(String, u32)> {
    let mut offset = 0;
    let mut anchors = Vec::new();
    for block in &document.blocks {
        if offset > 0 {
            offset += 2;
        }
        if let Block::Heading {
            anchor: Some(anchor),
            ..
        } = block
        {
            anchors.push((anchor.clone(), offset));
        }
        offset += block.plain_text().encode_utf16().count() as u32;
    }
    anchors
}

fn anchor_range(anchors: &[(String, u32)], fragment: &str) -> Option<TextViewRange> {
    let name = percent_encoding::percent_decode_str(fragment)
        .decode_utf8()
        .ok()?;
    let start = if name.is_empty() {
        0
    } else {
        anchors
            .iter()
            .find(|(anchor, _)| anchor == name.as_ref())?
            .1
    };
    Some(TextViewRange::new(start, start + 1))
}

fn reveal_anchor(
    documents: Documents,
    anchors: &[(String, u32)],
    text_ref: ComponentRef<TextView>,
    fragment: &str,
) {
    reveal_anchor_range(documents, anchor_range(anchors, fragment), text_ref);
}

fn reveal_anchor_range(
    documents: Documents,
    range: Option<TextViewRange>,
    text_ref: ComponentRef<TextView>,
) {
    if let (Some(range), Some(api)) = (range, text_ref.api::<TextViewApi>()) {
        api.reveal_range(range);
    } else {
        documents.report("没有找到链接指向的标题。");
    }
}

fn preview_styles(zoom: Zoom) -> TextViewStyles {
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
}

fn render_note_image(zoom: Zoom, source: &Image, generation: Signal<Option<u64>>) -> AnyElement {
    let label: SharedString = if source.alt.is_empty() {
        "笔记图片".into()
    } else {
        Arc::<str>::from(source.alt.as_str()).into()
    };
    if let Some(url) = note_image::remote_url(&source.src) {
        let loaded = resource(
            move || generation.get().map(|g| (url.clone(), g)),
            |(url, g), _| async move {
                note_image::load(url, g)
                    .await
                    .map(|(src, size)| (g, ImageSrc::from(src), size))
            },
        );
        let decode_failed = signal(None::<u64>);
        return dynamic(move || {
            let Some(current) = generation.get() else {
                return image_status("[需连接隧道才能加载外链图片]");
            };
            if !loaded.loading()
                && (loaded.with_error(|error| error.is_some())
                    || decode_failed.get() == Some(current))
            {
                return image_status("[无法加载外链图片]");
            }
            if let Some((g, src, size)) =
                loaded.with(|value| value.filter(|(g, ..)| *g == current).cloned())
            {
                return note_picture(zoom, src, size, label.clone())
                    .test_id("note-remote-image")
                    .on_error(move |_: &str| decode_failed.set(Some(g)))
                    .into_element();
            }
            image_status("[正在加载外链图片…]")
        })
        .into_element();
    }
    let Some(encoded) = source.src.strip_prefix("data:image/png;base64,") else {
        return image_status("[不支持此图片地址]");
    };
    if encoded.len() > workspace_protocol::NOTE_MARKDOWN_LIMIT * 4 / 3 + 4 {
        return image_status("[图片超过笔记预览上限]");
    }
    let Some(size) = STANDARD
        .decode(encoded)
        .ok()
        .filter(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        .and_then(|bytes| note_image::dimensions(&bytes))
    else {
        return image_status("[PNG 无法预览]");
    };
    let src = Arc::<str>::from(source.src.as_str());
    note_picture(zoom, src.into(), size, label)
        .test_id("note-inline-png")
        .into_element()
}

fn image_status(message: &'static str) -> AnyElement {
    text(message)
        .text_color(move || theme().muted_foreground)
        .into_element()
}

fn note_picture(
    zoom: Zoom,
    src: ImageSrc,
    (width, height): (f32, f32),
    label: SharedString,
) -> nsh_core::element::Image {
    let ratio = width / height;
    image(src.size(Size::new(px(width), px(height))))
        .label(label)
        .w(move || px((600.0 * zoom.factor()).min(window().height.0 * 0.82 * ratio)))
        .max_w(relative(1.0))
        .self_center()
        .aspect_ratio(ratio)
        .object_fit(nsh_core::ResizeMode::Contain)
}

fn mermaid_preview(zoom: Zoom, source: &str) -> impl IntoElement + use<> {
    let source = SharedString::from(Arc::<str>::from(source));
    let input = source.clone();
    let diagram = resource(
        move || Some((input.clone(), dark())),
        |(input, dark), _| async move {
            blocking(move || {
                let theme = if dark { Theme::dark() } else { Theme::modern() };
                render_mermaid(&input, theme)
            })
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

fn render_mermaid(source: &str, theme: Theme) -> Option<(ImageSrc, Size<Points>)> {
    // shortcut: render blocks up to 16 KiB, revisit when the renderer can limit layout work.
    if source.len() > 16 * 1024 {
        return None;
    }
    let options = RenderOptions {
        theme,
        layout: Default::default(),
    };
    let svg =
        std::panic::catch_unwind(|| mermaid_rs_renderer::render_with_options(source, options))
            .ok()?
            .ok()?;
    let size = nsh_core::svg::size(svg.as_bytes()).ok()?;
    let uri = format!("data:image/svg+xml;base64,{}", STANDARD.encode(svg));
    Some((ImageSrc::from(uri).size(size), size))
}

#[cfg(test)]
mod selection_tests {
    use super::{MarkdownExtension, Parser, inline_png_document, selection_markdown};

    #[test]
    fn mdx_preview_shows_inert_source_and_native_markdown() {
        use super::{Block, Inline, MarkdownPlugins, NoteFormat, note_preview_parser};

        let source = "import Card from '组件'\nexport const hello = '🙂'\n\n# 标题🙂\n\nBefore <Badge label={1 + 2}>你好</Badge> and {count} after.\n\n<Card onClick={() => run()}>\n\n![not loaded](https://example.test/hidden.png)\n\n</Card>\n\n![图片](https://example.test/visible.png)\n\n```mermaid\nflowchart LR\n A --> B\n```";
        let document =
            note_preview_parser(NoteFormat::Mdx, &MarkdownPlugins::default()).markdown(source);
        assert!(
            matches!(document.blocks.as_slice(), [
            Block::CodeBlock(esm), Block::Heading { level: 1, .. },
            Block::Paragraph { content, .. }, Block::CodeBlock(jsx),
            Block::Paragraph { content: image, .. }, Block::Custom(mermaid),
        ] if esm.code == "import Card from '组件'\nexport const hello = '🙂'"
            && matches!(content.as_slice(), [_, Inline::Code { code: badge }, _, Inline::Code { code: expr }, _]
                if badge == "<Badge label={1 + 2}>你好</Badge>" && expr == "{count}")
            && jsx.code.contains("![not loaded]")
            && matches!(image.as_slice(), [Inline::Image(img)] if img.src.ends_with("/visible.png"))
            && mermaid.text.contains("A --> B")),
            "{document:#?}"
        );
        assert!(document.plain_text().contains("标题🙂"));
    }

    #[test]
    fn malformed_mdx_preview_falls_back_to_literal_source() {
        use super::{Block, MarkdownPlugins, NoteFormat, note_preview_parser};

        let source = "# 标题🙂\n\n<Image src=\"https://example.test/hidden.png\">\n\n![not loaded](https://example.test/another.png)";
        let document =
            note_preview_parser(NoteFormat::Mdx, &MarkdownPlugins::default()).markdown(source);
        assert!(
            matches!(document.blocks.as_slice(), [Block::CodeBlock(block)] if block.code == source)
        );
    }

    #[test]
    fn large_png_preview_matches_the_full_parser_and_preserves_literals() {
        let parser = || Parser::new().extension(MarkdownExtension::language("mermaid", "mermaid"));
        let url = format!("data:image/png;base64,{}", "aB+/".repeat(1024));
        let image = format!("![图🙂]({url})");
        let note = format!(
            "# Test\n\n{image} ![second]({url}AA==)\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\nAfter"
        );
        assert_eq!(
            inline_png_document(&note, parser).unwrap(),
            parser().markdown(&note)
        );
        for literal in [
            format!("`{image}`"),
            format!("```\n{image}\n```"),
            format!("[link]({url})"),
            format!("{image}\n\n> {image}"),
        ] {
            assert!(inline_png_document(&literal, parser).is_none());
        }
        assert!(inline_png_document("# Short note", || unreachable!()).is_none());
    }

    #[test]
    fn selected_text_is_appended_as_a_bounded_quote() {
        assert_eq!(
            selection_markdown("first\n\nthird").as_deref(),
            Some("> first\n> \n> third")
        );
        assert!(selection_markdown("  \n").is_none());
        assert!(selection_markdown(&"x".repeat(12_001)).is_none());
        assert!(selection_markdown("not\0text").is_none());
    }
}

#[cfg(test)]
#[test]
fn document_anchors_use_text_view_utf16_offsets() {
    let document = inert_preview_parser(NoteFormat::Markdown)
        .markdown("🙂\n\n# 标题\n\n# 标题\n\n[跳转](#标题-1)");
    let anchors = document_anchors(&document);
    assert_eq!(
        anchor_range(&anchors, "%E6%A0%87%E9%A2%98"),
        Some(TextViewRange::new(4, 5))
    );
    assert_eq!(
        anchor_range(&anchors, "标题-1"),
        Some(TextViewRange::new(8, 9))
    );
    assert_eq!(anchor_range(&anchors, "missing"), None);
}

#[cfg(test)]
#[test]
fn local_document_fragment_selects_the_mdx_source_heading() -> std::io::Result<()> {
    use crate::document::{LocalDocumentRoot, LocalNavigation};

    let directory = tempfile::tempdir()?;
    let picked = directory.path().join("source.md");
    std::fs::write(&picked, "# Source")?;
    let prefix = "🙂\r\n\r\n<Card />\r\n\r\n# 标题\r\n\r\n";
    let heading = "  # **标题**";
    let mdx = format!("{prefix}{heading}\r\n\r\nMore text.");
    std::fs::write(directory.path().join("sibling.mdx"), &mdx)?;
    let source = LocalDocumentRoot::from_picked_file(&picked)?;
    let LocalNavigation::Document(target) =
        source.open_link("sibling.mdx?q=old#%E6%A0%87%E9%A2%98-1")?
    else {
        panic!("expected a linked document");
    };
    assert_eq!(target.source, mdx);
    let start = prefix.encode_utf16().count() as u32;
    let end = start + heading.encode_utf16().count() as u32;
    assert_eq!(
        source_anchor(
            &target.source,
            NoteFormat::Mdx,
            target.fragment.as_deref().unwrap()
        ),
        Some((start, end)),
    );
    assert_eq!(
        source_anchor(&target.source, NoteFormat::Mdx, "missing"),
        None
    );
    assert_eq!(
        source_anchor(&target.source, NoteFormat::Mdx, ""),
        Some((0, 0))
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn inert_preview_disables_html_links_but_keeps_markdown_links() {
    let document = inert_preview_parser(NoteFormat::Markdown).markdown(
        "[normal](https://example.test/guide.md) <a href=\"https://example.test/html\">html</a>",
    );
    let [Block::Paragraph { content, .. }] = document.blocks.as_slice() else {
        panic!("expected a paragraph");
    };
    let links: Vec<_> = content
        .iter()
        .filter_map(|inline| match inline {
            Inline::Link { url, .. } => Some(url.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(links, ["https://example.test/guide.md"]);
}
