use std::ops::Range;

use nsh_base::{button, text_view, theme};
use nsh_core::{element::Selection, keymap::When, prelude::*, text_edit::utf16_to_byte};

use super::{
    Feedback, Zoom, action_button, duration, field, note_files::NoteFiles, status_text, vim,
};

type Blocks = Vec<(usize, String)>;

pub(crate) fn notes(
    draft: Signal<String>,
    browser: Signal<bool>,
) -> (impl IntoElement, impl Fn() -> Feedback + Copy) {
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
    let toolbar = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(zoom.size(8.0))
        .child(action_button(
            "note-open",
            || "打开笔记",
            false,
            move || files.busy.get(),
            move || files.run(files.open()),
        ))
        .child(action_button(
            "note-save",
            || "保存",
            false,
            move || files.busy.get(),
            save,
        ))
        .child(action_button(
            "note-save-as",
            || "另存为",
            false,
            move || files.busy.get() || !files.has_path(),
            move || files.run(files.save(true)),
        ))
        .child(status_text("note-filename", move || files.filename()));
    let page = view()
        .flex_1()
        .min_h_0()
        .gap(zoom.size(8.0))
        .child(toolbar)
        .child(each(
            move || vec![files.revision.get()],
            |revision| *revision,
            move |_, _| notes_editor(draft, browser),
        ));
    (page, move || files.feedback())
}

fn notes_editor(draft: Signal<String>, browser: Signal<bool>) -> impl IntoElement {
    let zoom = Zoom::current();
    let mode = signal(vim::Mode::Off);
    let source = signal(false);
    let editor = element_ref();
    let selection = stored(Selection::default());
    let focused = signal(false);
    let document = draft.get_untracked();
    let ranges = block_ranges(&document);
    let first = ranges.first().cloned().unwrap_or(0..document.len());
    let start = stored(first.start);
    let active = signal(document[first.clone()].to_owned());
    let before = signal(Vec::<(usize, String)>::new());
    let after = signal(rendered(&document, &ranges, &first).1);
    vim::bind(mode, focused, selection, active, editor);

    let open = move |document: &str, ranges: &[Range<usize>], range: Range<usize>, caret| {
        let (leading, trailing) = rendered(document, ranges, &range);
        let text = &document[range.clone()];
        start.replace(range.start);
        before.set(leading);
        after.set(trailing);
        active.set(text.to_owned());
        let offset = nsh_core::text_edit::byte_to_utf16(text, caret - range.start);
        selection.replace(Selection {
            start: offset,
            end: offset,
        });
        editor.focus();
        editor.set_selection(offset, offset);
    };
    let caret = move |text: &str| start.get() + utf16_to_byte(text, selection.get().start);
    let toggle_source = move || {
        let document = draft.get_untracked();
        let at = caret(&active.get_untracked());
        let whole = !source.get_untracked();
        source.set(whole);
        if whole {
            open(&document, &[], 0..document.len(), at);
        } else {
            let ranges = block_ranges(&document);
            let range = at_block(&ranges, at, document.len());
            open(
                &document,
                &ranges,
                range.clone(),
                at.clamp(range.start, range.end),
            );
        }
    };
    effect(move || {
        if browser.get() {
            return;
        }
        let options = KeyOptions {
            when: When::Always,
            ..Default::default()
        };
        on_key_with("ctrl+shift+m", options, move |_| toggle_source());
        if source.get() || !focused.get() {
            return;
        }
        for (key, forward) in [("alt+up", false), ("alt+down", true)] {
            on_key_with(key, options, move |_| {
                let document = draft.get_untracked();
                let at = caret(&active.get_untracked());
                let ranges = block_ranges(&document);
                let next = if forward {
                    ranges.iter().find(|range| range.start > at)
                } else {
                    ranges.iter().rev().find(|range| range.end < at)
                };
                if let Some(range) = next {
                    open(&document, &ranges, range.clone(), range.start);
                }
            });
        }
    });
    let rows = move |blocks: Signal<Blocks>, trailing: bool| {
        each(
            move || blocks.get(),
            |(offset, _)| *offset,
            move |item, _| {
                button()
                    .accessibility_label(move || {
                        Some(
                            format!(
                                "编辑段落 · {}",
                                item.with(|(_, text)| text
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                                    .chars()
                                    .take(40)
                                    .collect::<String>())
                            )
                            .into(),
                        )
                    })
                    .min_w_0()
                    .px(zoom.size(8.0))
                    .py(zoom.size(4.0))
                    .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
                    .hover(|s| s.bg(move || theme().muted))
                    .active(|s| s.bg(move || theme().accent))
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                    .transition_colors()
                    .duration(duration)
                    .ease_out()
                    .on_press(move || {
                        let base = if trailing {
                            start.get() + active.get_untracked().len()
                        } else {
                            0
                        };
                        let at = base + item.get_untracked().0;
                        let document = draft.get_untracked();
                        let ranges = block_ranges(&document);
                        let range = at_block(&ranges, at, document.len());
                        open(&document, &ranges, range.clone(), range.start);
                    })
                    .child(preview(move || item.get().1))
            },
        )
    };
    let edit = field()
        .element_ref(&editor)
        .value(move || active.get())
        .on_change(move |value: &str| {
            let offset = start.get();
            let end = offset + active.with_untracked(String::len);
            draft.update(|text| text.replace_range(offset..end, value));
            active.set(value.to_owned());
        })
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
        .h(move || {
            if source.get() {
                return px((window().height.0 - 202.0 * zoom.factor()).max(100.0));
            }
            let lines = active.with(|text| text.split('\n').count()).clamp(1, 12);
            px((20.0 + 24.0 * lines as f32) * zoom.factor())
        })
        .p(zoom.size(8.0))
        .text_size(zoom.size(15.0))
        .font_family(nsh_core::element::FONT_MONO);

    view()
        .flex_1()
        .min_h_0()
        .gap(zoom.size(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(zoom.size(8.0))
                .child(action_button(
                    "source-mode",
                    move || {
                        if source.get() {
                            "分段编辑"
                        } else {
                            "全文源码"
                        }
                    },
                    false,
                    || false,
                    toggle_source,
                ))
                .child(action_button(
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
                ))
                .child(status_text("editor-keys", move || match mode.get() {
                    vim::Mode::Normal => "h j k l 移动 · i / a 插入 · 0 / $ 行首尾".into(),
                    vim::Mode::Insert => "Esc 返回普通模式".into(),
                    vim::Mode::Off if !source.get() => "Alt+↑ / ↓ 切换段落".into(),
                    vim::Mode::Off => String::new(),
                })),
        )
        .child(
            scroll()
                .test_id("markdown-document")
                .label("Markdown 文档")
                .flex_1()
                .min_h_0()
                .child(
                    view()
                        .gap(zoom.size(8.0))
                        .p_1()
                        .child(rows(before, false))
                        .child(edit)
                        .child(rows(after, true)),
                ),
        )
}

fn block_ranges(text: &str) -> Vec<Range<usize>> {
    let Ok(markdown::mdast::Node::Root(root)) =
        markdown::to_mdast(text, &markdown::ParseOptions::gfm())
    else {
        return Vec::new();
    };
    root.children
        .iter()
        .filter_map(|node| node.position())
        .map(|position| {
            let start = text[..position.start.offset]
                .rfind('\n')
                .map_or(0, |i| i + 1);
            let content_end = text[..position.end.offset]
                .trim_end_matches(['\r', '\n'])
                .len();
            let end = text[content_end..]
                .find('\n')
                .map_or(text.len(), |i| content_end + i);
            start..end
        })
        .collect()
}

fn at_block(ranges: &[Range<usize>], offset: usize, len: usize) -> Range<usize> {
    ranges
        .iter()
        .find(|range| range.end >= offset)
        .or(ranges.last())
        .cloned()
        .unwrap_or(0..len)
}

fn rendered(text: &str, ranges: &[Range<usize>], active: &Range<usize>) -> (Blocks, Blocks) {
    let mut before = Vec::new();
    let mut after = Vec::new();
    for range in ranges {
        if range.start < active.start && range.end <= active.start {
            before.push((range.start, text[range.clone()].to_owned()));
        } else if range.start > active.start && range.start >= active.end {
            after.push((range.start - active.end, text[range.clone()].to_owned()));
        }
    }
    (before, after)
}

fn preview(markdown: impl Fn() -> String + 'static) -> impl IntoElement {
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
        .markdown(move || Some(SharedString::from(markdown())))
        .render_image(|_: &nsh_base::text_view::Image| {
            text("[图片预览已关闭]").text_color(move || theme().muted_foreground)
        })
        .w_full()
        .text_color(move || theme().foreground)
}

#[cfg(test)]
#[test]
fn markdown_blocks_keep_unicode_whitespace_and_nested_content() {
    let text =
        "  # 标题  \n\n- 列表\n\n  下一段\n\n```text\n甲\n\n乙\n```\n\n| 一 |\n| - |\n| 二 |\n";
    let ranges = block_ranges(text);
    assert_eq!(
        ranges
            .iter()
            .map(|range| &text[range.clone()])
            .collect::<Vec<_>>(),
        [
            "  # 标题  ",
            "- 列表\n\n  下一段",
            "```text\n甲\n\n乙\n```",
            "| 一 |\n| - |\n| 二 |",
        ]
    );
    let range = &ranges[2];
    let (before, after) = rendered(text, &ranges, range);
    assert_eq!(before[0].1, "  # 标题  ");
    assert_eq!(after[0].0 + range.end, ranges[3].start);
}
