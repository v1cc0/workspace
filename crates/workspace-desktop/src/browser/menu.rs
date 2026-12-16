use nsh_base::ContextMenuEvents;
use nsh_core::prelude::*;
use workspace_protocol::servo::ContextMenu;

use crate::ui::{NoteAssistant, Zoom, assistant::AssistantPanel, menu_action, styled_context_menu};

#[derive(Clone, PartialEq, serde::Deserialize)]
pub(super) struct MenuAt(pub u64, pub f32, pub f32, pub ContextMenu);

impl MenuAt {
    pub(super) fn has_actions(&self) -> bool {
        let Self(_, _, _, menu) = self;
        menu.selection.is_some() || menu.link.is_some() || menu.image.is_some()
    }
}

#[derive(Clone, Copy)]
enum Destination {
    Clipboard,
    Note,
    Composer(&'static str),
    Image,
}

pub(super) fn browser_context_menu(
    zoom: Zoom,
    context: Signal<Option<MenuAt>>,
    notes: NoteAssistant,
    assistant: AssistantPanel,
    read_image: impl Fn(u64, String) + Copy + 'static,
) -> impl IntoElement {
    let owner = Owner::current();
    let action = |id, label, value: fn(&ContextMenu) -> Option<&str>, destination| {
        when(
            move || context.with(|at| at.as_ref().and_then(|at| value(&at.3)).is_some()),
            move || {
                menu_action(
                    zoom,
                    id,
                    move || label,
                    || false,
                    move || {
                        let Some((request, text)) = context.with_untracked(|at| {
                            let at = at.as_ref()?;
                            Some((at.0, value(&at.3)?.to_owned()))
                        }) else {
                            return;
                        };
                        match destination {
                            Destination::Clipboard => owner.run(move || {
                                spawn(async move {
                                    let _ = set_clipboard_text(text).await;
                                });
                            }),
                            Destination::Note => {
                                notes.append_selection(&text);
                            }
                            Destination::Composer(prefix) => {
                                assistant.append_to_composer(&format!("{prefix}{text}"))
                            }
                            Destination::Image => read_image(request, text),
                        }
                    },
                )
            },
        )
    };
    use Destination::{Clipboard, Composer, Note};
    let selection: fn(&ContextMenu) -> Option<&str> = |menu| menu.selection.as_deref();
    let link: fn(&ContextMenu) -> Option<&str> = |menu| menu.link.as_deref();
    let image: fn(&ContextMenu) -> Option<&str> = |menu| menu.image.as_deref();
    styled_context_menu()
        .absolute()
        .left(move || px(context.with(|at| at.as_ref().map_or(0.0, |at| at.1))))
        .top(move || px(context.with(|at| at.as_ref().map_or(0.0, |at| at.2))))
        .trigger(view().size(px(1.0)).pointer_events(PointerEvents::None))
        .open(move || Some(context.with(Option::is_some)))
        .on_open_change(move |event: &ContextMenuEvents| {
            if let ContextMenuEvents::OpenChange(false, _) = event {
                context.set(None);
            }
        })
        .child(action(
            "browser-copy-selection",
            "复制选中文本",
            selection,
            Clipboard,
        ))
        .child(action(
            "browser-selection-to-note",
            "将选中文本加入当前笔记",
            selection,
            Note,
        ))
        .child(action(
            "browser-selection-to-assistant",
            "将选中文本加入助手输入框",
            selection,
            Composer(""),
        ))
        .child(action("browser-copy-link", "复制链接地址", link, Clipboard))
        .child(action(
            "browser-link-to-note",
            "将链接地址加入当前笔记",
            link,
            Note,
        ))
        .child(action(
            "browser-link-to-assistant",
            "将链接地址加入助手输入框",
            link,
            Composer("链接地址："),
        ))
        .child(action(
            "browser-copy-image-address",
            "复制图片地址",
            image,
            Clipboard,
        ))
        .child(action(
            "browser-image-to-assistant",
            "将图片加入助手输入框",
            image,
            Destination::Image,
        ))
}
