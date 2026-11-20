use nsh_core::{
    element::{ElementRef, Selection},
    keymap::When,
    prelude::*,
    text_edit::{byte_to_utf16, utf16_to_byte},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Off,
    Normal,
    Insert,
}

impl Mode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "启用 Vim",
            Self::Normal => "Vim · 普通",
            Self::Insert => "Vim · 插入",
        }
    }
}

pub(crate) fn bind(
    mode: Signal<Mode>,
    focused: Signal<bool>,
    selection: Stored<Selection>,
    draft: Signal<String>,
    editor: ElementRef,
) {
    effect(move || {
        if !focused.get() {
            return;
        }
        let options = KeyOptions {
            when: When::Always,
            ..Default::default()
        };
        match mode.get() {
            Mode::Off => {}
            Mode::Insert => on_key_with("escape", options, move |_| {
                mode.set(Mode::Normal);
                let text = draft.get_untracked();
                let at = utf16_to_byte(&text, selection.get().start);
                select(&text, at, true, selection, editor);
            }),
            Mode::Normal => {
                for key in ["h", "j", "k", "l", "0", "shift+4", "i", "a"] {
                    on_key_with(
                        key,
                        KeyOptions {
                            repeat: matches!(key, "h" | "j" | "k" | "l"),
                            ..options
                        },
                        move |_| {
                            normal_key(key, mode, selection, draft, editor);
                        },
                    );
                }
            }
        }
    });
}

fn normal_key(
    key: &str,
    mode: Signal<Mode>,
    selection: Stored<Selection>,
    draft: Signal<String>,
    editor: ElementRef,
) {
    let text = draft.get_untracked();
    let at = utf16_to_byte(&text, selection.get().start);
    if matches!(key, "i" | "a") {
        mode.set(Mode::Insert);
        select(
            &text,
            if key == "a" {
                cursor(&text, at, "l")
            } else {
                at
            },
            false,
            selection,
            editor,
        );
    } else {
        let movement = if key == "shift+4" { "$" } else { key };
        select(&text, cursor(&text, at, movement), true, selection, editor);
    }
}

fn select(text: &str, at: usize, block: bool, selection: Stored<Selection>, editor: ElementRef) {
    let start = byte_to_utf16(text, at);
    let end = if block {
        byte_to_utf16(text, cursor(text, at, "l"))
    } else {
        start
    };
    selection.replace(Selection { start, end });
    editor.set_selection(start, end);
}

fn cursor(text: &str, at: usize, key: &str) -> usize {
    let start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let end = text[at..].find('\n').map_or(text.len(), |index| at + index);
    let column = || text[start..at].chars().count();
    let on_line = |start: usize, end: usize| {
        text[start..end]
            .char_indices()
            .nth(column())
            .map_or(end, |(i, _)| start + i)
    };
    match key {
        "0" => start,
        "$" => end,
        "h" => text[start..at]
            .char_indices()
            .next_back()
            .map_or(start, |(i, _)| start + i),
        "l" => at + text[at..end].chars().next().map_or(0, char::len_utf8),
        "j" if end < text.len() => {
            let next = end + 1;
            on_line(
                next,
                text[next..]
                    .find('\n')
                    .map_or(text.len(), |index| next + index),
            )
        }
        "k" if start > 0 => {
            let previous = start - 1;
            on_line(
                text[..previous].rfind('\n').map_or(0, |index| index + 1),
                previous,
            )
        }
        _ => at,
    }
}

#[cfg(test)]
#[test]
fn vim_moves_across_unicode_lines_without_splitting_characters() {
    let text = "中🙂文\n甲乙\n";
    assert_eq!(cursor(text, 3, "l"), 7);
    assert_eq!(cursor(text, 7, "h"), 3);
    assert_eq!(cursor(text, 3, "j"), text.find('乙').unwrap());
    assert_eq!(cursor(text, text.find('乙').unwrap(), "k"), 3);
    assert_eq!(cursor(text, 3, "$"), 10);
    assert_eq!(cursor(text, 3, "0"), 0);
    assert_eq!(cursor(text, text.len(), "l"), text.len());
}
