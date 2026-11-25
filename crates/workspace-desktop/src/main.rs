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
        log::error!("Remote browser could not start: {error}");
    }
    // The standalone app owns the user's zoom setting. NSH test roots use temporary UI state.
    let root = platform::Root::new::<nsh_app_workspace::App>(|| nsh_app_workspace::AppProps {
        persist_scale: true,
    });
    platform::run_app(platform::AppSource::Rust(root), options)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!(
    "Run this binary on macOS, Windows or Linux; use the TSX entry with nsh run for iOS and Android."
);
