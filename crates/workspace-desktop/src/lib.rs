//! Workspace's Rust NSH desktop entry.

mod account;
mod assistant;
mod atomic_file;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod browser;
mod config;
pub mod document;
mod local_db;
#[cfg(target_os = "linux")]
mod login_tunnel;
mod note_file;
mod note_image;
mod note_outbox;
mod note_pdf;
mod proxy;
mod session;
mod tunnel;
mod ui;

use nsh_base::theme;
use nsh_core::{element::StyleRefinement, prelude::*};

pub use config::write_example as write_config_example;
#[cfg(target_os = "linux")]
pub use login_tunnel::run_browser_supervisor;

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

impl AppProps {
    fn zoom_persistence(&self) -> ui::ZoomPersistence {
        if self.persist_scale {
            ui::ZoomPersistence::DesktopConfig
        } else {
            ui::ZoomPersistence::WindowOnly
        }
    }
}

fn workspace_window_attributes() -> nsh_core::desktop::WindowAttributes {
    let mut attributes = nsh_core::desktop::WindowAttributes::default();
    attributes.close_on_press = Some(false);
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        use nsh_core::desktop::{TitleBarOptions, TitleBarStyle};

        let mut title_bar = TitleBarOptions::default();
        title_bar.style = TitleBarStyle::Hidden;
        title_bar.height = Some(px(48.0));
        attributes.title_bar = Some(title_bar);
    }
    attributes
}

#[cfg(target_os = "linux")]
#[doc(hidden)]
pub fn hosted_window_options() -> nsh_core::desktop::MainWindowOptions {
    let mut window = nsh_core::desktop::MainWindowOptions::default();
    window.default_size = Some(size(px(1100.0), px(760.0)));
    window.attributes = workspace_window_attributes();
    window.attributes.title = Some("Workspace".to_owned());
    window
}

/// The Workspace window hosts notes, the assistant, and the browser on Linux and Windows.
#[component]
pub fn App(props: AppProps) -> impl IntoElement {
    let persistence = props.zoom_persistence();
    nsh_core::element::desktop::window()
        .id("main")
        .title("Workspace")
        .default_size(size(px(1100.0), px(760.0)))
        .attributes(workspace_window_attributes())
        .content(move || workspace(persistence))
}

/// Mounts Workspace content in the visible GPUI host window on Linux.
#[cfg(target_os = "linux")]
#[component]
pub fn HostedApp(props: AppProps) -> impl IntoElement {
    workspace(props.zoom_persistence())
}

fn workspace(persistence: ui::ZoomPersistence) -> impl IntoElement {
    let zoom = ui::Zoom::install(persistence);
    let draft = signal(SAMPLE.to_owned());
    let browser_mode = signal(false);
    let documents = ui::documents::Documents::new(browser_mode);
    let (account, account_status, account_state) = account::account_control(zoom);
    let assistant_panel = ui::assistant::AssistantPanel::new();
    let (editor, note_actions, title, notes_status, note_assistant) =
        ui::notes(zoom, draft, browser_mode, account_state, documents);
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let (browser, sites_menu, browser_status) = browser::browser_view(
        zoom,
        browser_mode,
        note_assistant,
        assistant_panel,
        documents,
    );
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let browser_status = ui::Feedback::default;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        let options = KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        };
        on_key_with("alt+1", options, move |_| browser_mode.set(false));
        on_key_with("alt+2", options, move |_| browser_mode.set(true));
    }

    let hide = |style: StyleRefinement| style.hidden().pointer_events(PointerEvents::None);
    let left = view().flex_1().min_w_0().child(
        view()
            .style_when(
                move || browser_mode.get() || documents.preview_visible(),
                hide,
            )
            .child(title),
    );
    let navigation = ui::navigation_tabs(
        zoom,
        browser_mode,
        note_actions,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        sites_menu,
    );
    let tools = view().min_w_0();
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let tools = tools.flex_auto();
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let tools = tools.flex_1();
    let header = view()
        .flex_row()
        .items_center()
        .gap(zoom.size(8.0))
        .pl(zoom.size(16.0))
        .py(zoom.size(6.0))
        .child(left)
        .child(navigation)
        .child(
            tools
                .flex_row()
                .flex_wrap()
                .justify_end()
                .items_center()
                .gap(px(6.0))
                .child(account)
                .child(zoom.control())
                .child(ui::appearance_toggle()),
        );
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let header = nsh_base::title_bar().child(header.flex_1().min_w_0().pr(px(6.0)));
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let header = header.pr(zoom.size(16.0));
    let shell = view()
        .flex_1()
        .min_h_0()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .p_safe_area()
        .child(header.border_b_1().border_color(move || theme().border));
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
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let content = content.child(page(true).child(browser));
    shell
        .child(ui::assistant::split(
            zoom,
            content,
            browser_mode,
            note_assistant,
            account_state,
            assistant_panel,
        ))
        .child(ui::status_bar(
            zoom,
            browser_mode,
            account_status,
            browser_status,
            move || documents.notes_feedback(notes_status()),
            documents.error,
            ui::search::workspace_search(
                zoom,
                browser_mode,
                note_assistant,
                assistant_panel,
                account_state,
            ),
        ))
}
