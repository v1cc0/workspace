pub(crate) mod assistant;
mod note_files;
mod note_picker;
mod notes;
pub(crate) mod search;
mod vim;

use nsh_base::{SliderValue, button, context_menu, input, menu, menu_item, popover, slider, theme};
use nsh_core::{
    LayoutTransition,
    element::{AdaptiveColor, ClipboardWrite, ElementRef, Selection, SharedString, Spring},
    geometry::Axis,
    keymap::When,
    platform::Appearance,
    prelude::*,
};

use nsh_shadcn::{ButtonElement, ButtonVariant, IconName, icon};

use crate::config::{self, DEFAULT_WINDOW_SCALE, WINDOW_SCALE_RANGE};

pub(crate) use notes::{NoteAssistant, notes};

const INSTANT_MS: f32 = 120.0;
const FAST_MS: f32 = 180.0;

#[derive(Clone, Copy)]
pub(crate) enum ZoomPersistence {
    WindowOnly,
    DesktopConfig,
}

#[derive(Clone, Copy)]
pub(crate) struct Zoom {
    percent: Signal<i32>,
    save_failed: Signal<Option<Diagnostic>>,
    persistence: ZoomPersistence,
}

impl Zoom {
    pub(crate) fn install(persistence: ZoomPersistence) -> Self {
        let zoom = Self {
            percent: signal(match persistence {
                ZoomPersistence::WindowOnly => DEFAULT_WINDOW_SCALE,
                ZoomPersistence::DesktopConfig => config::window_scale(),
            }),
            save_failed: signal(None),
            persistence,
        };
        let options = KeyOptions {
            when: When::Always,
            ..Default::default()
        };
        on_key_with("ctrl+-", options, move |_| zoom.step(-1));
        on_key_with("ctrl+=", options, move |_| zoom.step(1));
        on_key_with("ctrl+0", options, move |_| zoom.set(DEFAULT_WINDOW_SCALE));
        zoom
    }

    pub(crate) fn factor(self) -> f32 {
        self.percent.get() as f32 / 100.0
    }

    pub(crate) fn size(self, points: f32) -> impl Fn() -> Length + Copy {
        move || px(points * self.factor()).into()
    }

    fn step(self, steps: i32) {
        self.set(
            self.percent
                .get_untracked()
                .saturating_add(steps.saturating_mul(10)),
        );
    }

    fn set(self, percent: i32) {
        let percent = percent.clamp(*WINDOW_SCALE_RANGE.start(), *WINDOW_SCALE_RANGE.end());
        if percent != self.percent.get_untracked()
            || self.save_failed.with_untracked(Option::is_some)
        {
            self.percent.set(percent);
            self.save();
        }
    }

    fn save(self) {
        if matches!(self.persistence, ZoomPersistence::DesktopConfig) {
            self.save_failed.set(
                config::save_window_scale(self.percent.get_untracked())
                    .err()
                    .map(|error| {
                        eprintln!("Workspace: could not save window_scale: {error}");
                        Diagnostic::new(
                            "缩放比例未保存",
                            format!("写入 window_scale 失败（{:?}）", error.kind()),
                            "检查 config.toml 和所在目录的写入权限，再调整缩放比例。",
                        )
                    }),
            );
        }
    }

    pub(crate) fn ruler(self) -> impl IntoElement {
        let min = *WINDOW_SCALE_RANGE.start();
        let max = *WINDOW_SCALE_RANGE.end();
        let wheel_active = signal(false);
        let wheel_remainder = stored(0.0_f32);
        view()
            .flex_row()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .border_b(px(2.0))
            .border_b_color(move || if wheel_active.get() { active_underline() } else { AdaptiveColor::TRANSPARENT })
            .on_mouse_up(move |event: &MouseEvent| {
                if matches!(event.button, Some(MouseButton::Left | MouseButton::Middle)) {
                    wheel_active.set(true);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                wheel_active.set(false);
                wheel_remainder.replace(0.0);
            })
            .on_wheel(move |event: &WheelEvent| {
                if wheel_active.get_untracked() {
                    // Accumulate smooth scroll until it is equivalent to a detent.
                    let distance = wheel_remainder.get() - event.delta.points(px(40.0)).y.0;
                    let steps = (distance / 40.0) as i32;
                    wheel_remainder.replace(distance % 40.0);
                    if steps != 0 {
                        self.step(steps);
                    }
                }
            })
            .child(
                view()
                    .relative()
                    .w(px(142.0))
                    .child(
                        view()
                            .absolute()
                            .inset_0()
                            .px(px(5.5))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .pointer_events(PointerEvents::None)
                            .accessibility_elements_hidden(true)
                            .children((min..=max).step_by(10).map(|tick| {
                                view()
                                    .w(px(1.0))
                                    .h(px(if matches!(tick, 50 | 100 | 150 | 200) {
                                        12.0
                                    } else {
                                        6.0
                                    }))
                                    .bg(move || theme().muted_foreground)
                            })),
                    )
                    .child(
                        slider()
                            .test_id("workspace-zoom-ruler")
                            .accessibility_label("窗口缩放百分比")
                            .min(f64::from(min))
                            .max(f64::from(max))
                            .step(10.0)
                            .value(move || SliderValue::Single(f64::from(self.percent.get())))
                            .on_change(move |value: &SliderValue| {
                                self.percent.set(value.end() as i32)
                            })
                            .on_change_end(move |_: &SliderValue| self.save())
                            .track_style(|s| s.h(px(32.0)).px(px(6.0)).justify_center())
                            .indicator_style(|s| s.h(px(16.0)))
                            .thumb_class("hover:bg-foreground active:bg-foreground focus-visible:outline-2 focus-visible:outline-ring")
                            .thumb_style(|s| {
                                s.w(px(4.0)).h_full().rounded_full().bg(active_underline)
                                    .transition_colors().duration(duration).ease_out()
                            }),
                    ),
            )
            .child(
                text(move || format!("{}%", self.percent.get()))
                    .test_id("workspace-zoom")
                    .w(px(36.0))
                    .text_size(px(12.0))
                    .text_right()
                    .tabular_nums()
                    .text_color(move || theme().muted_foreground),
            )
    }
}

fn duration() -> f32 {
    if reduce_motion() { 0.0 } else { INSTANT_MS }
}

pub(crate) fn fast_duration() -> f32 {
    if reduce_motion() { 0.0 } else { FAST_MS }
}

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

pub(crate) fn action_button<L: Into<SharedString>>(
    zoom: Zoom,
    id: &'static str,
    label: impl Fn() -> L + Copy + 'static,
    primary: bool,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> ButtonElement {
    nsh_shadcn::button("")
        .label(None::<SharedString>)
        .accessibility_label(move || Some(label().into()))
        .variant(if primary {
            ButtonVariant::Default
        } else {
            ButtonVariant::Secondary
        })
        .sm()
        .test_id(id)
        .disabled(disabled)
        .on_press(press)
        .h(zoom.size(32.0))
        .px(zoom.size(12.0))
        .text_size(zoom.size(13.0))
        .active(|style| style.opacity(0.8))
        .transition_colors()
        .duration(duration)
        .ease_out()
        .child(text(move || label().into()).truncate())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn browser_address(
    zoom: Zoom,
    handle: ElementRef,
    value: impl Fn() -> String + 'static,
    change: impl Fn(&str) + 'static,
    submit: impl Fn(&str) + 'static,
) -> impl IntoElement {
    field(zoom)
        .element_ref(&handle)
        .value(value)
        .on_change(change)
        .on_submit(submit)
        .placeholder("输入网址或域名")
        .label("浏览网址")
        .test_id("browser-address")
        .flex_1()
        .min_w_0()
        .min_h(zoom.size(32.0))
        .px(zoom.size(12.0))
        .text_size(zoom.size(14.0))
}

fn title_field(zoom: Zoom) -> nsh_core::element::Input {
    note_field()
        .bg(move || theme().background)
        .hover(|s| s.bg(move || theme().muted))
        .font_weight(nsh_core::element::FontWeight::BOLD)
        .italic()
        .w_full()
        .min_w_0()
        .max_w(zoom.size(220.0))
        .min_h(zoom.size(32.0))
        .px(zoom.size(6.0))
        .text_size(zoom.size(14.0))
        .max_length(workspace_protocol::NOTE_TITLE_LIMIT)
        .label("笔记标题")
        .placeholder("未命名笔记")
        .test_id("note-title")
}

fn active_underline() -> AdaptiveColor {
    theme()
        .color("active-underline")
        .unwrap_or(AdaptiveColor::rgb(0xF511B6, 0xF511B6))
}

fn text_input() -> nsh_core::element::Input {
    input()
        .text_color(move || theme().foreground)
        .placeholder_color(|| color(theme().muted_foreground))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().selection()))
        .bg(move || theme().muted)
}

fn note_field() -> nsh_core::element::Input {
    text_input()
        .border_b(px(2.0))
        .border_b_color(AdaptiveColor::TRANSPARENT)
        .focus(|s| s.border_b_color(active_underline))
}

fn field(zoom: Zoom) -> nsh_core::element::Input {
    text_input()
        .border_1()
        .border_color(move || theme().input)
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .transition_colors()
        .duration(duration)
        .ease_out()
        .focus(|s| s.border_color(move || theme().ring))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Diagnostic {
    pub summary: &'static str,
    detail: std::borrow::Cow<'static, str>,
    suggestion: &'static str,
}

impl Diagnostic {
    pub(crate) fn new(
        summary: &'static str,
        detail: impl Into<std::borrow::Cow<'static, str>>,
        suggestion: &'static str,
    ) -> Self {
        Self {
            summary,
            detail: detail.into(),
            suggestion,
        }
    }
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Feedback {
    pub message: std::borrow::Cow<'static, str>,
    pub error: Option<Diagnostic>,
}

pub(crate) fn status_bar(
    zoom: Zoom,
    browser: Signal<bool>,
    account: impl Fn() -> Feedback + Copy + 'static,
    remote: impl Fn() -> Feedback + Copy + 'static,
    notes: impl Fn() -> Feedback + Copy + 'static,
    search: impl IntoElement,
) -> impl IntoElement {
    let side = || view().flex_1().min_w_0();
    let errors = move || {
        let page = if browser.get() { remote() } else { notes() };
        [account().error, page.error, zoom.save_failed.get()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
    };
    view()
        .test_id("workspace-status")
        .flex_row()
        .items_center()
        .gap(zoom.size(8.0))
        .px(zoom.size(16.0))
        .py(zoom.size(6.0))
        .border_t_1()
        .border_color(move || theme().border)
        .child(
            side().child(status_text(zoom, "workspace-context", move || {
                let context = if browser.get() {
                    remote().message
                } else {
                    notes().message
                };
                joined(&context, &account().message)
            })),
        )
        .child(search)
        .child(side().items_end().child(when(
            move || !errors().is_empty(),
            move || error_details(zoom, errors),
        )))
}

fn error_details(
    zoom: Zoom,
    errors: impl Fn() -> Vec<Diagnostic> + Copy + 'static,
) -> impl IntoElement {
    let close = element_ref();
    let open = signal(false);
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &nsh_base::PopoverEvent| {
            if let nsh_base::PopoverEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .on_open(move || close.focus())
        .placement(Placement::Top)
        .align(Align::End)
        .offset(px(8.0))
        .margin(px(8.0))
        .popup_style(move |s| {
            s.w(move || px((400.0 * zoom.factor()).min((window().width.0 - 16.0).max(1.0))))
                .p(zoom.size(16.0))
                .bg(move || theme().popover)
                .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
                .border_1()
                .border_color(move || theme().border)
                .shadow_md()
                .transition_opacity()
                .duration(duration)
                .ease_out()
        })
        .popup_starting_style(|s| s.opacity(0.0))
        .popup_ending_style(|s| s.opacity(0.0))
        .trigger(
            button()
                .test_id("workspace-error")
                .accessibility_label("错误详情")
                .min_w_0()
                .px_2()
                .py_1()
                .rounded(move || theme().radius)
                .hover(|s| s.bg(move || theme().accent))
                .active(|s| s.bg(move || theme().input))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .transition_colors()
                .duration(duration)
                .ease_out()
                .child(
                    text(move || {
                        let errors = errors();
                        match errors.as_slice() {
                            [] => String::new(),
                            [error] => error.summary.to_owned(),
                            _ => format!("错误详情（{}）", errors.len()),
                        }
                    })
                    .text_right()
                    .text_size(zoom.size(13.0))
                    .text_color(move || theme().destructive),
                ),
        )
        .child(
            view()
                .gap(zoom.size(12.0))
                .child(
                    text("错误详情")
                        .text_size(zoom.size(16.0))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    scroll()
                        .label("错误日志和处理建议")
                        .focusable(true)
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                        .max_h(move || px(window().height.0 * 0.48))
                        .child(view().gap(zoom.size(12.0)).child(each(
                            errors,
                            |error| error.summary,
                            move |error, _| {
                                view()
                                    .gap(zoom.size(4.0))
                                    .child(
                                        text(move || error.with(|e| e.summary))
                                            .text_size(zoom.size(14.0))
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .child(status_text(zoom, "error-log", move || {
                                        error.with(|e| e.detail.to_string())
                                    }))
                                    .child(
                                        text(move || error.with(|e| e.suggestion))
                                            .text_size(zoom.size(13.0)),
                                    )
                            },
                        ))),
                )
                .child(
                    view().items_end().child(
                        action_button(
                            zoom,
                            "error-close",
                            || "关闭",
                            false,
                            || false,
                            move || open.set(false),
                        )
                        .element_ref(&close),
                    ),
                ),
        )
}

fn joined(left: &str, right: &str) -> String {
    match (left, right) {
        ("", value) | (value, "") => value.into(),
        _ => format!("{left} · {right}"),
    }
}

fn status_text(
    zoom: Zoom,
    id: &'static str,
    message: impl Fn() -> String + 'static,
) -> nsh_core::element::Text {
    text(message)
        .test_id(id)
        .min_w_0()
        .text_size(zoom.size(13.0))
        .text_color(move || theme().muted_foreground)
}

pub(crate) fn appearance_toggle() -> impl IntoElement {
    let next = move || {
        if dark() {
            "切换浅色"
        } else {
            "切换深色"
        }
    };
    // Lucide's Eclipse glyph (ISC); this release of nsh-shadcn does not bundle it.
    let eclipse = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="10"/><path d="M12 2a7 7 0 1 0 10 10"/></svg>"#;
    button()
        .test_id("appearance-toggle")
        .accessibility_label(move || Some(next().into()))
        .on_press(move || {
            nsh_core::element::set_color_scheme(if dark() { Appearance::Light } else { Appearance::Dark });
        })
        .app_class("size-8 items-center justify-center rounded-md hover:bg-accent active:bg-input focus-visible:outline-2 focus-visible:outline-ring")
        .transition_colors().duration(duration).ease_out()
        .child(svg(nsh_core::element::ImageSrc::svg_markup(eclipse)).size(px(16.0)).accessibility_elements_hidden(true))
}

pub(crate) fn account_menu(
    zoom: Zoom,
    label: impl Fn() -> String + 'static,
    logout_label: impl Fn() -> &'static str + Copy + 'static,
    logout: impl Fn() + Copy + 'static,
    unsaved: impl Fn() -> bool + Copy + 'static,
    saving: impl Fn() -> bool + Copy + 'static,
    retry_save: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    dropdown(zoom, "account-menu", label, Align::End)
        .child(when(unsaved, move || {
            menu_action(
                zoom,
                "account-retry-save",
                move || {
                    if saving() {
                        "正在保存登录…"
                    } else {
                        "重试保存登录"
                    }
                },
                saving,
                retry_save,
            )
        }))
        .child(
            menu_row(zoom)
                .test_id("account-logout")
                .disabled(saving)
                .disabled_style(|style| style.opacity(0.55))
                .on_select(logout)
                .child(
                    text(logout_label)
                        .text_size(zoom.size(13.0))
                        .text_color(move || theme().destructive),
                ),
        )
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
    notes: notes::NoteAssistant,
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

fn input_selection_menu(
    zoom: Zoom,
    input: nsh_core::element::Input,
    handle: ElementRef,
    value: impl Fn() -> String + Copy + 'static,
    selection: Stored<Selection>,
    readonly: impl Fn() -> bool + Copy + 'static,
    notes: notes::NoteAssistant,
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

fn styled_menu(zoom: Zoom, align: Align) -> nsh_base::MenuElement {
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
pub(crate) async fn external_browser_error() {
    let _ = nsh_base::alert_dialog()
        .title("无法启动默认浏览器")
        .description("请在系统设置中检查默认浏览器，或复制地址栏中的网址手动打开。")
        .action("ok", "知道了")
        .close_on_escape(true)
        .show()
        .await;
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

fn menu_row(zoom: Zoom) -> nsh_base::MenuItemElement {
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
