use nsh_base::{context_menu, menu, menu_item, theme};
use nsh_core::{
    LayoutTransition,
    element::{ClipboardWrite, ElementRef, Selection, Spring},
    geometry::Axis,
    prelude::*,
};
use nsh_shadcn::{IconName, icon};

use super::{NoteAssistant, Zoom, active_underline, duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainTab {
    Notes,
    Browser,
}

pub(crate) fn navigation_tabs(
    zoom: Zoom,
    selected: Signal<bool>,
    notes: impl IntoIterator<Item = impl IntoElement>,
    #[cfg(any(target_os = "linux", target_os = "windows"))] sites: impl IntoIterator<
        Item = impl IntoElement,
    >,
) -> impl IntoElement {
    let refs = [element_ref(), element_ref()];
    let navigation = view()
        .role(AccessibilityRole::Tablist)
        .accessibility_orientation(Some(Axis::Horizontal))
        .label("Workspace 页面")
        .flex_shrink_0()
        .flex_row()
        .gap(zoom.size(4.0))
        .pb(px(4.0))
        .child(nav_tab(zoom, MainTab::Notes, selected, refs, notes));
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let navigation = navigation.child(nav_tab(zoom, MainTab::Browser, selected, refs, sites));
    navigation.child(
        view()
            .absolute()
            .bottom_0()
            .h(px(2.0))
            .test_id("tab-underline")
            .bg(active_underline)
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .follow(move || Some(refs[usize::from(selected.get())]))
            .follow_transition(move || {
                (!reduce_motion()).then_some(LayoutTransition::spring(
                    Spring::new(280.0).damping_ratio(0.85),
                ))
            }),
    )
}

fn nav_tab(
    zoom: Zoom,
    tab: MainTab,
    selected: Signal<bool>,
    refs: [ElementRef; 2],
    items: impl IntoIterator<Item = impl IntoElement>,
) -> impl IntoElement {
    let (id, label, other) = match tab {
        MainTab::Notes => ("tab-notes", "笔记", MainTab::Browser),
        MainTab::Browser => ("tab-browser", "浏览", MainTab::Notes),
    };
    let browser = tab == MainTab::Browser;
    let open = signal(false);
    let focused = signal(false);
    let current = move || selected.get() == browser;
    effect(move || {
        if !current() {
            open.set(false);
        }
    });
    // A Tab in a Menu trigger slot does not join NSH's Tabs focus group.
    if cfg!(any(target_os = "linux", target_os = "windows")) {
        effect(move || {
            if !focused.get() || open.get() {
                return;
            }
            let options = KeyOptions {
                for_focus: true,
                ..Default::default()
            };
            for (key, target) in [
                ("left", other),
                ("right", other),
                ("home", MainTab::Notes),
                ("end", MainTab::Browser),
            ] {
                on_key_with(key, options, move |_| {
                    let browser = target == MainTab::Browser;
                    selected.set(browser);
                    refs[usize::from(browser)].focus();
                });
            }
        });
    }
    styled_menu(zoom, Align::Center)
        // Keep the menu shadow below the underline.
        .offset(px(6.0))
        .open(move || Some(current() && open.get()))
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(next, _) = event {
                if *next && selected.get_untracked() != browser {
                    selected.set(browser);
                } else {
                    open.set(*next);
                }
            }
        })
        .trigger(
            view()
                .role(AccessibilityRole::Tab)
                .label(label)
                .accessibility_state(move || AccessibilityState {
                    selected: current(),
                    ..AccessibilityState::default()
                })
                .accessibility_description("再次按下可打开此页菜单")
                .test_id(id)
                .focusable(current)
                .element_ref(&refs[usize::from(browser)])
                .on_focus(move || focused.set(true))
                .on_blur(move || focused.set(false))
                .px(zoom.size(12.0))
                .min_h(zoom.size(32.0))
                .justify_center()
                .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
                .hover(|style| style.bg(move || theme().muted))
                .active(|style| style.bg(move || theme().accent))
                .style_when(move || open.get(), |style| style.bg(move || theme().accent))
                .focus_visible(|style| style.outline(px(2.0)).outline_color(move || theme().ring))
                .transition_colors()
                .duration(duration)
                .ease_out()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(zoom.size(8.0))
                        .child(
                            text(label)
                                .text_size(zoom.size(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || {
                                    if current() {
                                        theme().foreground
                                    } else {
                                        theme().muted_foreground
                                    }
                                }),
                        )
                        .child(
                            menu_chevron(zoom)
                                .opacity(move || if current() { 1.0_f32 } else { 0.0 }),
                        ),
                ),
        )
        .children(items)
}

pub(crate) fn dropdown(
    zoom: Zoom,
    id: &'static str,
    label: impl Fn() -> String + 'static,
    align: Align,
) -> nsh_base::MenuElement {
    let radius = move || Length::from(px(theme().radius.0 * zoom.factor()));
    let open = signal(false);
    styled_menu(zoom, align)
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(is_open, _) = event {
                open.set(*is_open);
            }
        })
        .trigger(
            view()
                .test_id(id)
                .flex_row()
                .items_center()
                .gap(zoom.size(8.0))
                .min_h(zoom.size(32.0))
                .px(zoom.size(12.0))
                .rounded(radius)
                .bg(move || {
                    if open.get() {
                        theme().accent
                    } else {
                        theme().secondary
                    }
                })
                .hover(|s| s.bg(move || theme().accent))
                .active(|s| s.bg(move || theme().input))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .transition_colors()
                .duration(duration)
                .ease_out()
                .child(text(label).text_size(zoom.size(13.0)))
                .child(menu_chevron(zoom)),
        )
}

fn menu_chevron(zoom: Zoom) -> nsh_core::element::Svg {
    icon(IconName::ChevronDown).size(zoom.size(12.0))
}

pub(crate) fn styled_context_menu() -> nsh_base::ContextMenuElement {
    context_menu().margin(px(8.0)).popup_style(|s| {
        s.p_1()
            .rounded(px(8.0))
            .bg(move || theme().popover)
            .border_1()
            .border_color(move || theme().border)
            .shadow_md()
    })
}

pub(crate) fn selection_menu(
    zoom: Zoom,
    trigger: impl IntoElement + 'static,
    selected: impl Fn() -> String + Copy + 'static,
    notes: NoteAssistant,
) -> nsh_base::ContextMenuElement {
    let snapshot = signal(String::new());
    let owner = Owner::current();
    styled_context_menu()
        .trigger(trigger)
        .on_open_change(move |event: &nsh_base::ContextMenuEvents| {
            if let nsh_base::ContextMenuEvents::OpenChange(true, _) = event {
                snapshot.set(selected());
            }
        })
        .child(menu_action(
            zoom,
            "copy-selection",
            || "复制",
            move || snapshot.with(|s| s.is_empty()),
            move || {
                let text = snapshot.get_untracked();
                owner.run(move || {
                    spawn(async move {
                        let _ = set_clipboard_text(text).await;
                    })
                });
            },
        ))
        .child(menu_action(
            zoom,
            "selection-to-note",
            || "加入当前笔记",
            move || snapshot.with(|s| s.trim().is_empty()),
            move || {
                notes.append_selection(&snapshot.get_untracked());
            },
        ))
}

fn selection_range(value: &str, selection: Selection) -> std::ops::Range<usize> {
    use nsh_core::text_edit::utf16_to_byte;
    let start = utf16_to_byte(value, selection.start.min(selection.end));
    let end = utf16_to_byte(value, selection.start.max(selection.end));
    start..end
}

pub(super) fn input_selection_menu(
    zoom: Zoom,
    input: nsh_core::element::Input,
    handle: ElementRef,
    value: impl Fn() -> String + Copy + 'static,
    selection: Stored<Selection>,
    readonly: impl Fn() -> bool + Copy + 'static,
    notes: NoteAssistant,
) -> nsh_base::ContextMenuElement {
    let owner = Owner::current();
    let selected = move || {
        let value = value();
        value[selection_range(&value, selection.get())].to_owned()
    };
    selection_menu(zoom, input, selected, notes)
        .child(menu_action(
            zoom,
            "cut-selection",
            || "剪切",
            move || readonly() || selected().is_empty(),
            move || {
                let original = value();
                let range = selection.get();
                let text = original[selection_range(&original, range)].to_owned();
                let write = set_clipboard_text(text);
                owner.run(move || {
                    spawn(async move {
                        if write.await != ClipboardWrite::Failed
                            && value() == original
                            && !readonly()
                        {
                            handle.focus();
                            handle.set_selection(range.start, range.end);
                            handle.insert_text("");
                        }
                    })
                });
            },
        ))
        .child(menu_action(
            zoom,
            "paste-selection",
            || "粘贴",
            readonly,
            move || {
                let original = value();
                let range = selection.get();
                owner.run(move || {
                    spawn(async move {
                        let pasted = clipboard_text().await;
                        if !pasted.is_empty() && value() == original && !readonly() {
                            handle.focus();
                            handle.set_selection(range.start, range.end);
                            handle.insert_text(pasted);
                        }
                    })
                });
            },
        ))
        .child(menu_action(
            zoom,
            "select-all-text",
            || "全选",
            move || value().is_empty(),
            move || {
                let end = value().encode_utf16().count() as u32;
                handle.focus();
                handle.set_selection(0, end);
                selection.replace(Selection { start: 0, end });
            },
        ))
}

pub(super) fn styled_menu(zoom: Zoom, align: Align) -> nsh_base::MenuElement {
    let radius = move || Length::from(px(theme().radius.0 * zoom.factor()));
    menu()
        .align(align)
        .offset(px(4.0))
        .margin(px(8.0))
        .popup_style(move |s| {
            s.min_w(zoom.size(164.0))
                .p_1()
                .rounded(radius)
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
                .shadow_md()
                .transition_opacity()
                .duration(duration)
                .ease_out()
        })
        .popup_starting_style(|s| s.opacity(0.0))
        .popup_ending_style(|s| s.opacity(0.0))
}

pub(crate) fn menu_action(
    zoom: Zoom,
    id: &'static str,
    label: impl Fn() -> &'static str + Copy + 'static,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> nsh_base::MenuItemElement {
    menu_action_row(zoom, id, label, disabled, press).child(text(label).text_size(zoom.size(13.0)))
}

pub(crate) fn menu_action_icon(
    zoom: Zoom,
    id: &'static str,
    label: impl Fn() -> &'static str + Copy + 'static,
    glyph: IconName,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> nsh_base::MenuItemElement {
    menu_action_row(zoom, id, label, disabled, press)
        .gap(zoom.size(8.0))
        .child(icon(glyph).size(zoom.size(16.0)))
        .child(text(label).text_size(zoom.size(13.0)))
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn browser_network_action(
    zoom: Zoom,
    local: Signal<bool>,
    press: impl Fn() + 'static,
) -> nsh_base::MenuItemElement {
    use nsh_core::element::ImageSrc;

    const GLOBE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/></svg>"#;
    const CLOUD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M2 17a4 4 0 0 1 4-4h1a6 6 0 0 1 11.7-.6L16 17H2Zm15.5 0 2.3-4a4 4 0 0 1 2.7 4h-5Z"/><path d="M2 18.5h20v1H2z"/></svg>"#;
    let label = move || {
        if local.get() {
            "使用云端网络浏览"
        } else {
            "使用本机网络浏览"
        }
    };
    let ink = move || {
        let theme = theme();
        theme
            .color(if local.get() {
                "browser-cloud"
            } else {
                "browser-local"
            })
            .unwrap_or(theme.foreground)
    };
    menu_action_row(zoom, "browser-network", label, || false, press)
        .gap(zoom.size(8.0))
        .child(
            svg(move || ImageSrc::svg_markup(if local.get() { CLOUD } else { GLOBE }))
                .size(zoom.size(16.0))
                .flex_shrink_0()
                .text_color(ink)
                .accessibility_elements_hidden(true),
        )
        .child(text(label).text_size(zoom.size(13.0)).text_color(ink))
}

fn menu_action_row(
    zoom: Zoom,
    id: &'static str,
    label: impl Fn() -> &'static str + 'static,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> nsh_base::MenuItemElement {
    menu_row(zoom)
        .test_id(id)
        .accessibility_label(move || Some(label().into()))
        .disabled(disabled)
        .disabled_style(|style| style.opacity(0.55))
        .on_select(press)
}

pub(super) fn menu_row(zoom: Zoom) -> nsh_base::MenuItemElement {
    menu_item()
        .flex_row()
        .items_center()
        .min_h(zoom.size(32.0))
        .px(zoom.size(8.0))
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .hover(|s| s.bg(move || theme().accent))
        .active(|s| s.bg(move || theme().input))
        .focus(|s| s.bg(move || theme().accent))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .transition_colors()
        .duration(duration)
        .ease_out()
}
