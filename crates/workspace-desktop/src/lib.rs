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
    nsh_core::element::set_tokens(
        nsh_base::tokens_of(Some(include_str!("../theme.json"))).expect("valid Workspace theme"),
    );
    let zoom = ui::Zoom::install();
    // shortcut: drafts stay in memory until notes storage is connected.
    let draft = signal(SAMPLE.to_owned());
    #[cfg(target_os = "linux")]
    let browser_mode = signal(false);
    #[cfg(target_os = "linux")]
    {
        let options = KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        };
        on_key_with("alt+1", options, move |_| browser_mode.set(false));
        on_key_with("alt+2", options, move |_| browser_mode.set(true));
    }
    let shell = view()
        .flex_1()
        .min_h_0()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .p_safe_area()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(zoom.size(12.0))
                .px(zoom.size(24.0))
                .py(zoom.size(16.0))
                .border_b_1()
                .border_color(move || theme().border)
                .child(ui::title("Workspace", 20.0))
                .child(account::account_control()),
        )
        .child(
            view()
                .flex_row()
                .justify_between()
                .items_center()
                .gap(zoom.size(12.0))
                .px(zoom.size(24.0))
                .py(zoom.size(8.0))
                .child({
                    #[cfg(target_os = "linux")]
                    {
                        ui::navigation_tabs(browser_mode)
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        view()
                    }
                })
                .child(zoom.status()),
        );
    let notes = view()
        .flex_1()
        .min_h_0()
        .px(zoom.size(24.0))
        .pt(zoom.size(8.0))
        .pb(zoom.size(16.0))
        .child(ui::notes(draft));
    #[cfg(target_os = "linux")]
    let shell = shell
        .child(notes.style_when(move || browser_mode.get(), |style| style.hidden()))
        .child(
            view()
                .flex_1()
                .min_h_0()
                .px(zoom.size(24.0))
                .pt(zoom.size(8.0))
                .pb(zoom.size(16.0))
                .child(browser::browser_view(browser_mode))
                .style_when(move || !browser_mode.get(), |style| style.hidden()),
        );
    #[cfg(not(target_os = "linux"))]
    let shell = shell.child(notes);
    shell
}
