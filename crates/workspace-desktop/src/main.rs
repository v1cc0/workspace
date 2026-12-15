//! Runs Workspace on GPUI on Linux and Windows, and on the native macOS frontend.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(not(target_os = "linux"))]
use nsh_app_workspace::App as RootComponent;
#[cfg(target_os = "linux")]
use nsh_app_workspace::HostedApp as RootComponent;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use nsh_platform_gpui as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::init();
    if let Err(err) = nsh_app_workspace::write_config_example() {
        eprintln!("Workspace: could not create config.toml.example: {err}");
    }
    let options = platform::AppOptions {
        app_id: "com.v1cc0.workspace".to_owned(),
        ..Default::default()
    };
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    nsh_app_workspace::browser::initialize(&options.components);
    platform::run_app(platform::AppSource::Rust(workspace_root()), options)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn workspace_root() -> platform::Root {
    // The run command has no nsh.json host to install the theme before the first frame.
    let tokens = nsh_base::tokens_of(Some(include_str!("../theme.json")))
        .expect("valid bundled Workspace theme");
    let root = platform::Root::new::<RootComponent>(|| nsh_app_workspace::AppProps {
        persist_scale: true,
    })
    .tokens(tokens);
    // GPUI for Linux shows its host window. Windows uses the window declared by App.
    #[cfg(target_os = "linux")]
    let root = {
        let mut window = nsh_core::desktop::MainWindowOptions::default();
        window.default_size = Some(nsh_core::geometry::size(
            nsh_core::Points(1100.0),
            nsh_core::Points(760.0),
        ));
        window.attributes.title = Some("Workspace".to_owned());
        window.attributes.close_on_press = Some(false);
        root.main_window(window)
    };
    root
}

#[cfg(test)]
#[test]
fn standalone_root_starts_with_the_pink_tab_underline() {
    use nsh_core::element::AdaptiveColor;

    assert_eq!(
        workspace_root()
            .tokens_ref()
            .and_then(|tokens| tokens.color("active-underline")),
        Some(AdaptiveColor::rgb(0xF511B6, 0xF511B6)),
    );
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn gpui_root_keeps_the_window_open_until_the_draft_check_finishes() {
    let root = workspace_root();
    let window = root
        .main_window_ref()
        .expect("GPUI owns the Workspace window");
    assert_eq!(window.attributes.close_on_press, Some(false));
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!(
    "Run this binary on macOS, Windows or Linux; use the TSX entry with nsh run for iOS and Android."
);
