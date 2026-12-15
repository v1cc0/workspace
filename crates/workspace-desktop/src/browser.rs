mod cloud;
#[cfg(test)]
mod cloud_test;
#[cfg(target_os = "linux")]
mod isolation;
#[cfg(windows)]
#[path = "browser/windows.rs"]
mod isolation;
mod menu;
mod servo;
mod view;

pub use servo::initialize;
pub(crate) use view::browser_view;
