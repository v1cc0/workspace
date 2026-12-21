pub(crate) mod assistant;
pub(crate) mod documents;
mod menus;
mod note_files;
mod note_picker;
mod notes;
pub(crate) mod search;
mod vim;

use nsh_base::{Slider, SliderApi, SliderValue, button, input, popover, slider, theme};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use nsh_core::element::ElementRef;
use nsh_core::{
    element::{AdaptiveColor, ImageSrc, SharedString},
    geometry::Axis,
    keymap::When,
    platform::Appearance,
    prelude::*,
};

use nsh_shadcn::{ButtonElement, ButtonVariant, IconName, icon};

use crate::config::{self, DEFAULT_WINDOW_SCALE, WINDOW_SCALE_RANGE};

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) use menus::browser_network_action;
use menus::{input_selection_menu, menu_row, styled_menu};
pub(crate) use menus::{
    menu_action, menu_action_icon, navigation_tabs, selection_menu, styled_context_menu,
};
pub(crate) use notes::{NoteAssistant, notes};

const INSTANT_MS: f32 = 120.0;
const FAST_MS: f32 = 180.0;
const ZOOM_STEP: i32 = 10;
const HEADER_TOOL: &str = "h-8 shrink-0 items-center justify-center rounded-md hover:bg-accent active:bg-input focus-visible:outline-2 focus-visible:outline-ring";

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
                .saturating_add(steps.saturating_mul(ZOOM_STEP)),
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

    pub(crate) fn control(self) -> impl IntoElement {
        let control = component_ref::<Slider>();
        popover()
            .placement(Placement::Bottom)
            .align(Align::Center)
            .margin(px(8.0))
            .offset(px(4.0))
            .on_open(move || {
                if let Some(slider) = control.api::<SliderApi>() {
                    slider.focus(None);
                }
            })
            .popup_style(|s| {
                s.px_2()
                    .py_3()
                    .rounded(move || theme().radius)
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
                    .test_id("workspace-zoom")
                    .window_drag(false)
                    .label(move || format!("窗口缩放：{}%", self.percent.get()))
                    .app_class(HEADER_TOOL)
                    .w(px(48.0))
                    .transition_colors()
                    .duration(duration)
                    .ease_out()
                    .child(
                        text(move || format!("{}%", self.percent.get()))
                            .text_size(px(12.0))
                            .tabular_nums(),
                    ),
            )
            .child(
                slider()
                    .component_ref(&control)
                    .test_id("workspace-zoom-slider")
                    .accessibility_label("窗口缩放百分比")
                    .axis(Axis::Vertical)
                    .min(f64::from(*WINDOW_SCALE_RANGE.start()))
                    .max(f64::from(*WINDOW_SCALE_RANGE.end()))
                    .step(f64::from(ZOOM_STEP))
                    .value(move || SliderValue::Single(f64::from(self.percent.get())))
                    .on_change(move |value: &SliderValue| self.percent.set(value.end() as i32))
                    .on_change_end(move |_: &SliderValue| self.save())
                    .track_style(|s| s.w(px(32.0)).h(px(144.0)).items_center())
                    .indicator_class("h-full w-1.5 rounded-full bg-muted")
                    .range_style(|s| s.rounded_full().bg(active_underline))
                    .thumb_class("size-4 rounded-full border border-border bg-background shadow-sm hover:ring-4 focus-visible:ring-4 ring-ring/50")
                    .thumb_style(|s| s.transition_colors().duration(duration).ease_out()),
            )
    }
}

fn duration() -> f32 {
    if reduce_motion() { 0.0 } else { INSTANT_MS }
}

pub(crate) fn fast_duration() -> f32 {
    if reduce_motion() { 0.0 } else { FAST_MS }
}

pub(crate) fn action_button<L: Into<SharedString>>(
    zoom: Zoom,
    id: &'static str,
    label: impl Fn() -> L + Copy + 'static,
    variant: ButtonVariant,
    disabled: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> ButtonElement {
    nsh_shadcn::button("")
        .label(None::<SharedString>)
        .accessibility_label(move || Some(label().into()))
        .variant(variant)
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
    document_error: Signal<Option<Diagnostic>>,
    search: impl IntoElement,
) -> impl IntoElement {
    let side = || view().flex_1().min_w_0();
    let errors = move || {
        let page = if browser.get() { remote() } else { notes() };
        [
            account().error,
            page.error,
            document_error.get(),
            zoom.save_failed.get(),
        ]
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
                            ButtonVariant::Secondary,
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
    // Lucide's Sun and Moon glyphs (ISC).
    const SUN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.93 4.93l1.42 1.42m11.3 11.3 1.42 1.42M2 12h2m16 0h2M4.93 19.07l1.42-1.42m11.3-11.3 1.42-1.42"/></svg>"#;
    const MOON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20.985 12.486a9 9 0 1 1-9.473-9.472c.405-.022.617.46.402.803a6.5 6.5 0 0 0 8.268 8.268c.344-.215.825-.004.803.401"/></svg>"#;
    button()
        .test_id("appearance-toggle")
        .accessibility_label(move || Some(next().into()))
        .on_press(move || {
            nsh_core::element::set_color_scheme(if dark() {
                Appearance::Light
            } else {
                Appearance::Dark
            });
        })
        .app_class(HEADER_TOOL)
        .w_8()
        .transition_colors()
        .duration(duration)
        .ease_out()
        .child(
            svg(move || ImageSrc::svg_markup(if dark() { SUN } else { MOON }))
                .size(px(16.0))
                .accessibility_elements_hidden(true),
        )
}

pub(crate) fn account_menu(
    zoom: Zoom,
    label: impl Fn() -> String + 'static,
    action_label: impl Fn() -> &'static str + Copy + 'static,
    action_disabled: impl Fn() -> bool + 'static,
    action: impl Fn() + 'static,
    signed_in: impl Fn() -> bool + 'static,
    unsaved: impl Fn() -> bool + 'static,
    saving: impl Fn() -> bool + Copy + 'static,
    retry_save: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    styled_menu(zoom, Align::End)
        .trigger(
            view()
                .test_id("account-menu")
                .window_drag(false)
                .label(label)
                .app_class(HEADER_TOOL)
                .w_8()
                .transition_colors()
                .duration(duration)
                .ease_out()
                .child(icon(IconName::User)),
        )
        .child(
            menu_row(zoom)
                .test_id("account-dashboard")
                .accessibility_label("Dashboard")
                .disabled(true)
                .disabled_style(|s| s.opacity(0.55))
                .child(text("Dashboard").text_size(zoom.size(13.0))),
        )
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
            menu_action(
                zoom,
                "account-action",
                action_label,
                action_disabled,
                action,
            )
            .style_when(signed_in, |s| s.text_color(move || theme().destructive)),
        )
}
