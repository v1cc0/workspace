use std::time::Duration;

use nsh_core::{JsonValue, prelude::*};
use nsh_shadcn::IconName;
use url::Url;

use crate::{
    tunnel::{self, TunnelStatus},
    ui::{Diagnostic, Feedback, Zoom, action_button, browser_address, menu_action_icon},
};

#[derive(Clone, PartialEq)]
enum PageStatus {
    Idle,
    Loading,
    Failed(Diagnostic),
}

pub(crate) fn browser_view(
    selected: Signal<bool>,
    insert_selection: impl Fn(&str) -> &'static str + Copy + 'static,
) -> (
    impl IntoElement,
    impl IntoIterator<Item = impl IntoElement>,
    impl Fn() -> Feedback + Copy,
    super::BrowserAssistant,
) {
    let zoom = Zoom::current();
    let assistant = super::BrowserAssistant::new();
    let field = element_ref();
    effect(move || {
        if selected.get() {
            on_key_with(
                "ctrl+l",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| field.focus(),
            );
        }
    });
    let address = signal(String::new());
    let navigation = signal((String::new(), 0_u64));
    let page = signal(PageStatus::Idle);
    let selection_feedback = signal(None::<&'static str>);
    let generation = signal(tunnel::generation());
    let ready = move || generation.get().is_some();
    let status = signal(tunnel::status());
    let history = signal((false, false));
    let back = signal(0_i64);
    let forward = signal(0_i64);
    let reload = signal(0_i64);

    set_interval(Duration::from_millis(500), move || {
        let current = tunnel::generation();
        if generation.get_untracked() != current {
            address.set(String::new());
            navigation.set((String::new(), 0));
            history.set((false, false));
            page.set(PageStatus::Idle);
            generation.set(current);
            assistant.page.set(None);
        }
        status.set(tunnel::status());
    });
    let feedback = move || {
        let tunnel = status.get();
        let page = page.get();
        let message = match tunnel {
            TunnelStatus::SignedOut => "请先使用 GitHub 登录。",
            TunnelStatus::Connecting => "正在连接服务器…",
            TunnelStatus::Connected if page == PageStatus::Loading => {
                "服务器已连接 · 正在加载网页…"
            }
            TunnelStatus::Connected => selection_feedback.get().unwrap_or("服务器已连接"),
            TunnelStatus::Failed(_) => "",
        };
        let error = match (tunnel, page) {
            (TunnelStatus::Failed(summary), _) => Some(Diagnostic::new(
                "服务器连接异常",
                summary,
                "应用会自动重试。如果仍无法连接，请联系管理员。",
            )),
            (_, PageStatus::Failed(error)) => Some(error),
            _ => None,
        };
        Feedback {
            message: message.into(),
            error,
        }
    };
    effect(move || {
        if selected.get() {
            let Feedback { message, error } = feedback();
            announce_for_accessibility(format!(
                "{message} {}",
                error.map_or("", |error| error.summary)
            ));
        }
    });

    let navigate = move |value: &str| {
        let Some(current) = generation.get_untracked() else {
            return;
        };
        if tunnel::generation() != Some(current) {
            return;
        }
        if let Some(url) = normalize_url(value) {
            address.set(url.clone());
            navigation.update(|entry| *entry = (url, entry.1.wrapping_add(1)));
            page.set(PageStatus::Loading);
        } else {
            page.set(PageStatus::Failed(Diagnostic::new(
                "网址格式无效",
                "地址栏未收到有效的 HTTP 或 HTTPS 地址。",
                "输入完整网址或域名后再打开。",
            )));
        }
    };

    let sites = [
        ("Google", "https://www.google.com/"),
        ("Twitter", "https://twitter.com/"),
        ("Reddit", "https://www.reddit.com/"),
        ("YouTube", "https://www.youtube.com/"),
        ("Facebook", "https://www.facebook.com/"),
    ]
    .map(move |(site, url)| {
        menu_action_icon(
            site,
            move || site,
            IconName::Bookmark,
            move || !ready(),
            move || navigate(url),
        )
    });
    let content = view()
        .flex_1()
        .min_h_0()
        .gap(zoom.size(12.0))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(zoom.size(6.0))
                .child(
                    action_button(
                        "browser-back",
                        || "后退",
                        false,
                        move || !ready() || !history.get().0,
                        move || back.update(|value| *value += 1),
                    )
                    .icon(Some(IconName::ArrowLeft)),
                )
                .child(
                    action_button(
                        "browser-forward",
                        || "前进",
                        false,
                        move || !ready() || !history.get().1,
                        move || forward.update(|value| *value += 1),
                    )
                    .icon(Some(IconName::ArrowRight)),
                )
                .child(
                    action_button(
                        "browser-reload",
                        || "刷新",
                        false,
                        move || !ready() || navigation.get().0.is_empty(),
                        move || reload.update(|value| *value += 1),
                    )
                    .icon(Some(IconName::RefreshCw)),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(zoom.size(6.0))
                        .flex_1()
                        .basis(zoom.size(120.0))
                        .min_w_0()
                        .child(browser_address(
                            field,
                            move || address.get(),
                            move |value| address.set(value.to_owned()),
                            navigate,
                        ))
                        .child(action_button(
                            "browser-open",
                            || "打开",
                            true,
                            move || !ready(),
                            move || navigate(&address.get_untracked()),
                        )),
                ),
        )
        .child(each(
            move || {
                generation
                    .get()
                    .filter(|_| !navigation.get().0.is_empty())
                    .into_iter()
                    .collect::<Vec<_>>()
            },
            |generation| *generation,
            move |id, _| {
                let id = id.get_untracked();
                native("workspace.browser")
                    .flex_1()
                    .min_h_0()
                    .prop("src", move || {
                        let (url, revision) = navigation.get();
                        if url.is_empty() {
                            JsonValue::Null
                        } else {
                            serde_json::json!([url, revision, id])
                        }
                    })
                    .prop("zoom", move || JsonValue::from(f64::from(zoom.factor())))
                    .prop("back", move || JsonValue::from(back.get()))
                    .prop("forward", move || JsonValue::from(forward.get()))
                    .prop("reload", move || JsonValue::from(reload.get()))
                    .prop("assistant", move || assistant.props())
                    .on_native_event(move |event: &NativeEvent| {
                        if generation.get_untracked() != Some(id) {
                            return;
                        }
                        match event.name.as_ref() {
                            "assistantPage" => assistant.page.set(event.data.as_u64()),
                            "assistantResult" => assistant.result(&event.data),
                            "selectionForNote" => {
                                if selected.get_untracked()
                                    && let Some(text) = event.data.as_str()
                                {
                                    selection_feedback.set(Some(insert_selection(text)));
                                }
                            }
                            "historyChanged" => {
                                history.set((
                                    event.data["back"].as_bool().unwrap_or(false),
                                    event.data["forward"].as_bool().unwrap_or(false),
                                ));
                            }
                            "loaded" => {
                                page.set(PageStatus::Idle);
                                if let Some(uri) = event.data.as_str() {
                                    address.set(uri.to_owned());
                                }
                            }
                            "loading" => {
                                selection_feedback.set(None);
                                page.set(PageStatus::Loading);
                            }
                            "interrupted" if page.get_untracked() == PageStatus::Loading => {
                                page.set(PageStatus::Idle);
                            }
                            "httpError" => {
                                if let Some(status) = event.data.as_u64() {
                                    page.set(PageStatus::Failed(http_diagnostic(status)));
                                }
                            }
                            "error" => page.set(PageStatus::Failed(Diagnostic::new(
                                "网页加载失败",
                                event
                                    .data
                                    .as_str()
                                    .unwrap_or("WebKit 未提供错误码")
                                    .to_owned(),
                                "检查网址后刷新。如果其他网站也打不开，请检查服务器连接。",
                            ))),
                            _ => {}
                        }
                    })
            },
        ));
    (content, sites, feedback, assistant)
}

fn normalize_url(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let value = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let url = Url::parse(&value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url.into())
}

#[cfg(test)]
#[test]
fn normalizes_browser_address() {
    assert_eq!(
        normalize_url("example.com"),
        Some("https://example.com/".into())
    );
    assert_eq!(
        normalize_url("http://example.com/a?b=1"),
        Some("http://example.com/a?b=1".into())
    );
    for value in [
        "",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "ftp://example.com",
        "user:secret@example.com",
        "https://",
        "https://example.com\\@evil.com",
    ] {
        assert!(normalize_url(value).is_none());
    }
}

fn http_diagnostic(status: u64) -> Diagnostic {
    let (summary, suggestion) = match status {
        429 => (
            "网站限制了访问频率",
            "如果页面要求验证，请按页面提示手动完成。否则等一会儿再刷新。",
        ),
        403 => (
            "网站拒绝访问",
            "如果页面要求验证，请按页面提示手动完成。否则请检查是否已登录该网站或具备访问权限。",
        ),
        404 => ("网站找不到此页面", "检查网址，或从网站首页重新打开。"),
        500..=599 => (
            "服务器暂时无法加载网页",
            "稍后刷新。如果其他网站也打不开，请检查服务器连接。",
        ),
        _ => ("网站返回错误", "按页面提示操作，或检查网址后重试。"),
    };
    Diagnostic::new(summary, format!("页面响应 HTTP {status}"), suggestion)
}
