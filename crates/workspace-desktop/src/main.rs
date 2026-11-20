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
    env_logger::init();
    if let Err(err) = nsh_app_workspace::write_config_example() {
        eprintln!("Workspace: could not create config.toml.example: {err}");
    }
    let options = platform::AppOptions {
        title: "Workspace · NSH".to_owned(),
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        app_id: "com.example.workspace".to_owned(),
        size: (1100, 760),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    if let Err(error) = nsh_app_workspace::browser::initialize(&options.components) {
        log::error!("Remote browser could not start: {error}");
    }
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<nsh_app_workspace::App>()),
        options,
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!(
    "Run this binary on macOS, Windows or Linux; use the TSX entry with nsh run for iOS and Android."
);
