//! Workspace's Rust NSH desktop entry.

mod account;
#[cfg(target_os = "linux")]
pub mod browser;
mod config;
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub mod proxy;
mod session;
mod ui;

use nsh_base::theme;
use nsh_core::prelude::*;

pub use config::write_example as write_config_example;

#[native_module("workspace/native")]
fn workspace_module(registry: &mut Registry) {
    registry.register::<App>();
}

const SAMPLE: &str = "# 中文笔记\n\n在左侧编辑，右侧实时预览。\n\n**加粗**、~~删除线~~与 [链接](https://example.com)。\n\n| 功能 | 状态 |\n| --- | --- |\n| 中文编辑 | 验证中 |\n| 原生预览 | 验证中 |\n\n```rust\nfn main() {\n    println!(\"你好，Workspace\");\n}\n```\n";

/// The Workspace window hosts local notes and the Linux remote browser.
#[component]
pub fn App() -> impl IntoElement {
    let draft = signal(SAMPLE.to_owned());
    #[cfg(target_os = "linux")]
    let browser_mode = signal(false);
    let shell = view()
        .flex_1()
        .min_h_0()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .p_safe_area()
        .child(
            view()
                .px_5()
                .py_4()
                .gap_2()
                .child(
                    text("Workspace")
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(account::account_control())
                .child({
                    #[cfg(target_os = "linux")]
                    {
                        ui::navigation_tabs(
                            move || !browser_mode.get(),
                            move || browser_mode.set(false),
                            move || browser_mode.get(),
                            move || browser_mode.set(true),
                        )
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        view()
                    }
                }),
        );
    #[cfg(target_os = "linux")]
    let shell = shell
        .child(
            view()
                .flex_1()
                .min_h_0()
                .child(notes_view(draft))
                .style_when(move || browser_mode.get(), |style| style.hidden()),
        )
        .child(
            view()
                .flex_1()
                .min_h_0()
                .child(browser::browser_view())
                .style_when(move || !browser_mode.get(), |style| style.hidden()),
        );
    #[cfg(not(target_os = "linux"))]
    let shell = shell.child(notes_view(draft));
    shell
}

fn notes_view(draft: Signal<String>) -> impl IntoElement {
    // shortcut: drafts stay in memory until notes storage is connected.
    view()
        .flex_1()
        .min_h_0()
        .gap_2()
        .px_5()
        .pb_5()
        .child(ui::status_text("draft-status", || {
            "草稿仅保存在本窗口，关闭后不保留".into()
        }))
        .child(
            view()
                .flex_row()
                .flex_1()
                .min_h_0()
                .gap_4()
                .child(pane("Markdown", ui::editor(draft)))
                .child(pane("预览", ui::preview(draft))),
        )
}

fn pane(title: &'static str, content: impl IntoElement) -> impl IntoElement {
    view()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .gap_2()
        .child(text(title).text_sm().font_weight(FontWeight::SEMIBOLD))
        .child(content)
}
