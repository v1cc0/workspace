//! Runs the Rust application directly on the machine's native backend.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    #[cfg(target_os = "linux")]
    if std::env::var_os("GSK_RENDERER").is_none() {
        // Set the renderer before GTK or any worker thread starts.
        unsafe { std::env::set_var("GSK_RENDERER", "gl") };
    }
    env_logger::init();
    if let Err(err) = nsh_app_workspace::write_config_example() {
        eprintln!("Workspace: could not create config.toml.example: {err}");
    }
    let options = platform::AppOptions {
        app_id: "com.v1cc0.workspace".to_owned(),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    if let Err(error) = nsh_app_workspace::browser::initialize(&options.components) {
        log::error!("Browser tunnel proxy could not start: {error}");
    }
    platform::run_app(platform::AppSource::Rust(workspace_root()), options)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn workspace_root() -> platform::Root {
    // The run command has no nsh.json host to install the theme before the first frame.
    let tokens = nsh_base::tokens_of(Some(include_str!("../theme.json")))
        .expect("valid bundled Workspace theme");
    platform::Root::new::<nsh_app_workspace::App>(|| nsh_app_workspace::AppProps {
        persist_scale: true,
    })
    .tokens(tokens)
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

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!(
    "Run this binary on macOS, Windows or Linux; use the TSX entry with nsh run for iOS and Android."
);
