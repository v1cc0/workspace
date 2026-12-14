//! Workspace's Rust NSH desktop entry.

mod account;
mod assistant;
mod atomic_file;
#[cfg(all(target_os = "linux", not(feature = "gpui")))]
pub mod browser;
#[cfg(all(feature = "gpui", any(target_os = "linux", target_os = "windows")))]
#[path = "browser/servo.rs"]
pub mod browser;
mod config;
mod local_db;
mod note_file;
mod note_image;
mod note_outbox;
mod note_pdf;
#[doc(hidden)]
pub mod proxy;
mod session;
mod tunnel;
mod ui;

use nsh_base::theme;
use nsh_core::{element::StyleRefinement, prelude::*};

pub use config::write_example as write_config_example;

#[native_module("workspace/native")]
fn workspace_module(registry: &mut Registry) {
    registry.register::<App>();
}

const SAMPLE: &str = "# 中文笔记\n\n在此编辑 Markdown。在「笔记」菜单选择「渲染笔记」查看预览。\n\n**加粗**、~~删除线~~与 [链接](https://example.com)。\n\n| 功能 | 状态 |\n| --- | --- |\n| 中文编辑 | 验证中 |\n| 原生预览 | 验证中 |\n\n```rust\nfn main() {\n    println!(\"你好，Workspace\");\n}\n```\n";

#[derive(Clone, PartialEq, Props)]
pub struct AppProps {
    /// Read and save the window scale in the desktop configuration.
    #[prop(default)]
    pub persist_scale: bool,
}

/// The Workspace window hosts notes, the assistant and the Linux remote browser.
#[component]
pub fn App(props: AppProps) -> impl IntoElement {
    let persist_scale = props.persist_scale;
    let mut attributes = nsh_core::desktop::WindowAttributes::default();
    attributes.close_on_press = Some(false);
    nsh_core::element::desktop::window()
        .id("main")
        .title("Workspace")
        .default_size(size(px(1100.0), px(760.0)))
        .attributes(attributes)
        .content(move || workspace(persist_scale))
}

/// Mounts Workspace content in the visible GPUI host window on Linux.
#[cfg(all(feature = "gpui", target_os = "linux"))]
#[component]
pub fn HostedApp(props: AppProps) -> impl IntoElement {
    workspace(props.persist_scale)
}

fn workspace(persist_scale: bool) -> impl IntoElement {
    let zoom = ui::Zoom::install(persist_scale);
    let draft = signal(SAMPLE.to_owned());
    let browser_mode = signal(false);
    let (account, account_status, account_state) = account::account_control();
    let chat_search = ui::assistant::ChatSearch::new();
    let (editor, note_actions, title, notes_status, note_assistant) =
        ui::notes(draft, browser_mode, account_state);
    #[cfg(all(target_os = "linux", not(feature = "gpui")))]
    let (browser, sites_menu, browser_status, browser_assistant) =
        browser::browser_view(browser_mode, move |selected| {
            note_assistant.append_selection(selected)
        });
    #[cfg(all(feature = "gpui", any(target_os = "linux", target_os = "windows")))]
    let (browser, sites_menu, browser_status, ()) = browser::browser_view(browser_mode);
    #[cfg(not(any(target_os = "linux", all(target_os = "windows", feature = "gpui"))))]
    let browser_status = ui::Feedback::default;
    #[cfg(any(target_os = "linux", all(target_os = "windows", feature = "gpui")))]
    {
        let options = KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        };
        on_key_with("alt+1", options, move |_| browser_mode.set(false));
        on_key_with("alt+2", options, move |_| browser_mode.set(true));
    }

    // Hidden GTK inputs can still receive clicks at their last size.
    let hide = |style: StyleRefinement| style.hidden().pointer_events(PointerEvents::None);
    let left = view().flex_1().min_w_0().child(
        view()
            .style_when(move || browser_mode.get(), hide)
            .child(title),
    );
    let navigation = ui::navigation_tabs(
        browser_mode,
        note_actions,
        #[cfg(any(target_os = "linux", all(target_os = "windows", feature = "gpui")))]
        sites_menu,
    );
    let shell = view()
        .flex_1()
        .min_h_0()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .p_safe_area()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(zoom.size(8.0))
                .px(zoom.size(16.0))
                .py(zoom.size(6.0))
                .border_b_1()
                .border_color(move || theme().border)
                .child(left)
                .child(navigation)
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .flex_row()
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .gap(px(6.0))
                        .child(zoom.ruler())
                        .child(ui::appearance_toggle())
                        .child(account),
                ),
        );
    let page = |browser| {
        let inactive = move || browser_mode.get() != browser;
        view()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(zoom.size(16.0))
            .opacity(move || if inactive() { 0.0_f32 } else { 1.0 })
            .transition_opacity()
            .duration(ui::fast_duration)
            .ease_out()
            .style_when(inactive, hide)
    };
    let content = view()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(page(false).child(editor));
    #[cfg(any(target_os = "linux", all(target_os = "windows", feature = "gpui")))]
    let content = content.child(page(true).child(browser));
    shell
        .child(ui::assistant::split(
            content,
            browser_mode,
            note_assistant,
            account_state,
            chat_search,
            #[cfg(all(target_os = "linux", not(feature = "gpui")))]
            browser_assistant,
        ))
        .child(ui::status_bar(
            browser_mode,
            account_status,
            browser_status,
            notes_status,
            ui::search::workspace_search(browser_mode, note_assistant, chat_search, account_state),
        ))
}
