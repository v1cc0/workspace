mod note_files;
mod notes;
mod vim;

use nsh_base::{button, input, menu, menu_item, menu_separator, tab, tabs, theme};
use nsh_core::{element::ElementRef, keymap::When, platform::Appearance, prelude::*};

use crate::config::{self, DEFAULT_WINDOW_SCALE, WINDOW_SCALE_RANGE};

pub(crate) use notes::notes;

const INSTANT_MS: f32 = 120.0;

#[derive(Clone, Copy)]
pub(crate) struct Zoom {
    percent: Signal<i32>,
    save_failed: Signal<bool>,
}

impl Zoom {
    pub(crate) fn install(persist: bool) -> Self {
        let percent = signal(if persist {
            config::window_scale()
        } else {
            DEFAULT_WINDOW_SCALE
        });
        let save_failed = signal(false);
        let set_percent = move |next| {
            if next == percent.get_untracked() && !save_failed.get_untracked() {
                return;
            }
            percent.set(next);
            if persist {
                let result = config::save_window_scale(next);
                save_failed.set(result.is_err());
                if let Err(error) = result {
                    eprintln!("Workspace: could not save window_scale: {error}");
                }
            }
        };
        let options = KeyOptions {
            when: When::Always,
            ..Default::default()
        };
        on_key_with("ctrl+-", options, move |_| {
            set_percent((percent.get_untracked() - 10).max(*WINDOW_SCALE_RANGE.start()));
        });
        on_key_with("ctrl+=", options, move |_| {
            set_percent((percent.get_untracked() + 10).min(*WINDOW_SCALE_RANGE.end()));
        });
        on_key_with("ctrl+0", options, move |_| {
            set_percent(DEFAULT_WINDOW_SCALE)
        });
        let zoom = Self {
            percent,
            save_failed,
        };
        provide_context(zoom);
        zoom
    }

    pub(crate) fn current() -> Self {
        use_context().expect("Workspace zoom context")
    }

    pub(crate) fn factor(self) -> f32 {
        self.percent.get() as f32 / 100.0
    }

    pub(crate) fn size(self, points: f32) -> impl Fn() -> Length + Copy {
        move || px(points * self.factor()).into()
    }

    pub(crate) fn status(self) -> nsh_core::element::Text {
        status_text("workspace-zoom", move || {
            format!("缩放 {}%", self.percent.get())
        })
    }
}

fn duration() -> f32 {
    if reduce_motion() { 0.0 } else { INSTANT_MS }
}

pub(crate) fn navigation_tabs(selected: Signal<bool>) -> impl IntoElement {
    let zoom = Zoom::current();
    tabs()
        .accessibility_label("Workspace 页面")
        .flex_row()
        .gap(zoom.size(4.0))
        .indicator_style(|style| style.bottom_0().h(px(2.0)).bg(move || theme().primary))
        .child(nav_tab(
            "tab-notes",
            "笔记",
            move || !selected.get(),
            move || selected.set(false),
        ))
        .child(nav_tab(
            "tab-browser",
            "远程浏览",
            move || selected.get(),
            move || selected.set(true),
        ))
}

fn nav_tab(
    id: &'static str,
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    let zoom = Zoom::current();
    tab()
        .selected(selected)
        .accessibility_label(label)
        .test_id(id)
        .on_press(move |_: &()| press())
        .px(zoom.size(14.0))
        .min_h(zoom.size(36.0))
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .hover(|style| style.bg(move || theme().muted))
        .active(|style| style.bg(move || theme().accent))
        .focus_visible(|style| style.outline(px(2.0)).outline_color(move || theme().ring))
        .transition_colors()
        .duration(duration)
        .ease_out()
        .child(
            text(label)
                .text_size(zoom.size(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if selected() {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
}

pub(crate) fn action_button(
    id: &'static str,
    label: impl Fn() -> &'static str + Copy + 'static,
    primary: bool,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let zoom = Zoom::current();
    button()
        .accessibility_label(move || Some(label().into()))
        .test_id(id)
        .disabled(disabled)
        .on_press(press)
        .min_h(zoom.size(32.0))
        .flex_shrink_0()
        .justify_center()
        .px(zoom.size(12.0))
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(move |style| {
            style.bg(move || {
                if primary {
                    theme().primary.opacity(0.85)
                } else {
                    theme().accent
                }
            })
        })
        .active(move |style| {
            style.bg(move || {
                if primary {
                    theme().primary.opacity(0.72)
                } else {
                    theme().input
                }
            })
        })
        .disabled_style(|style| style.opacity(0.55))
        .focus_visible(|style| {
            style
                .outline(px(2.0))
                .outline_offset(px(2.0))
                .outline_color(move || theme().ring)
        })
        .transition_colors()
        .duration(duration)
        .ease_out()
        .child(text(label).text_size(zoom.size(13.0)).text_color(move || {
            if primary {
                theme().primary_foreground
            } else {
                theme().foreground
            }
        }))
}

pub(crate) fn browser_address(
    handle: ElementRef,
    value: impl Fn() -> String + 'static,
    change: impl Fn(&str) + 'static,
    submit: impl Fn(&str) + 'static,
) -> impl IntoElement {
    let zoom = Zoom::current();
    field()
        .element_ref(&handle)
        .value(value)
        .on_change(change)
        .on_submit(submit)
        .placeholder("输入网址或域名")
        .label("远程浏览网址")
        .test_id("browser-address")
        .flex_1()
        .min_w_0()
        .min_h(zoom.size(32.0))
        .px(zoom.size(12.0))
        .text_size(zoom.size(14.0))
}

fn field() -> nsh_core::element::Input {
    let zoom = Zoom::current();
    input()
        .text_color(move || theme().foreground)
        .placeholder_color(|| color(theme().muted_foreground))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().selection()))
        .bg(move || theme().muted)
        .border_1()
        .border_color(move || theme().input)
        .rounded(move || Length::from(px(theme().radius.0 * zoom.factor())))
        .transition_colors()
        .duration(duration)
        .ease_out()
        .focus(|s| s.border_color(move || theme().ring))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Feedback {
    pub message: &'static str,
    pub error: &'static str,
}

pub(crate) fn status_bar(
    browser: Signal<bool>,
    account: impl Fn() -> Feedback + Copy + 'static,
    remote: impl Fn() -> Feedback + Copy + 'static,
    notes: impl Fn() -> Feedback + Copy + 'static,
) -> impl IntoElement {
    let zoom = Zoom::current();
    let side = || view().flex_1().min_w_0();
    view()
        .test_id("workspace-status")
        .flex_row()
        .items_center()
        .gap(zoom.size(8.0))
        .px(zoom.size(16.0))
        .py(zoom.size(6.0))
        .border_t_1()
        .border_color(move || theme().border)
        .child(side().child(status_text("workspace-context", move || {
            let context = if browser.get() {
                remote().message
            } else {
                notes().message
            };
            joined(context, account().message)
        })))
        .child(zoom.status().flex_shrink_0())
        .child(
            side().child(
                status_text("workspace-error", move || {
                    let error = joined(
                        account().error,
                        if browser.get() {
                            remote().error
                        } else {
                            notes().error
                        },
                    );
                    if zoom.save_failed.get() {
                        joined("缩放比例未保存", &error)
                    } else {
                        error
                    }
                })
                .text_right()
                .text_color(move || theme().destructive),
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
    id: &'static str,
    message: impl Fn() -> String + 'static,
) -> nsh_core::element::Text {
    text(message)
        .test_id(id)
        .min_w_0()
        .text_size(Zoom::current().size(13.0))
        .text_color(move || theme().muted_foreground)
}

pub(crate) fn account_menu(
    label: impl Fn() -> String + 'static,
    signed_in: impl Fn() -> bool + Copy + 'static,
    logout_label: impl Fn() -> &'static str + Copy + 'static,
    logout: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let zoom = Zoom::current();
    let appearance = signal(Appearance::System);
    let radius = move || Length::from(px(theme().radius.0 * zoom.factor()));
    let open = signal(false);
    menu()
        .align(Align::End)
        .offset(px(4.0))
        .margin(px(8.0))
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(is_open, _) = event {
                open.set(*is_open);
            }
        })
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
        .trigger(
            view()
                .test_id("account-menu")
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
                .child(
                    view()
                        .w(zoom.size(5.0))
                        .h(zoom.size(5.0))
                        .border_b_1()
                        .border_r_1()
                        .border_color(move || theme().foreground)
                        .rotate(Radians(std::f32::consts::FRAC_PI_4)),
                ),
        )
        .child(
            text("主题")
                .px(zoom.size(8.0))
                .py_1()
                .text_size(zoom.size(13.0))
                .text_color(move || theme().muted_foreground),
        )
        .children(
            [
                (Appearance::System, "跟随系统", "theme-system"),
                (Appearance::Light, "浅色", "theme-light"),
                (Appearance::Dark, "深色", "theme-dark"),
            ]
            .map(move |(choice, name, id)| {
                menu_row()
                    .test_id(id)
                    .accessibility_label(name)
                    .role(AccessibilityRole::MenuItemRadio)
                    .checked(move || Some(appearance.get() == choice))
                    .indicator(
                        view()
                            .w(zoom.size(6.0))
                            .h(zoom.size(6.0))
                            .rounded_full()
                            .bg(move || theme().primary)
                            .opacity(move || {
                                if appearance.get() == choice {
                                    1.0_f32
                                } else {
                                    0.0
                                }
                            }),
                    )
                    .indicator_style(|s| s.mr_2())
                    .on_select(move || {
                        appearance.set(choice);
                        nsh_core::element::set_color_scheme(choice);
                    })
                    .child(text(name).text_size(zoom.size(13.0)))
            }),
        )
        .child(when(signed_in, move || {
            view()
                .child(
                    menu_separator()
                        .h(px(1.0))
                        .my_1()
                        .bg(move || theme().border),
                )
                .child(
                    menu_row()
                        .test_id("account-logout")
                        .on_select(logout)
                        .child(
                            text(logout_label)
                                .text_size(zoom.size(13.0))
                                .text_color(move || theme().destructive),
                        ),
                )
        }))
}

fn menu_row() -> nsh_base::MenuItemElement {
    let zoom = Zoom::current();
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
