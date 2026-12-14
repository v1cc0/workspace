use std::time::Duration;

use nsh_core::{JsonValue, prelude::*};
use nsh_shadcn::IconName;
use workspace_protocol::servo::normalize_url;

use crate::{
    tunnel::{self, TunnelStatus},
    ui::{
        Diagnostic, Feedback, Zoom, action_button, browser_address, browser_network_action,
        external_browser_error, menu_action_icon,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NetworkRoute {
    Local,
    Cloud(u64),
}

#[derive(Clone, PartialEq)]
enum PageStatus {
    Idle,
    Loading,
    Failed(Diagnostic),
}

#[cfg(feature = "gpui")]
type BrowserAssistant = ();
#[cfg(not(feature = "gpui"))]
use super::BrowserAssistant;

pub(crate) fn browser_view(
    selected: Signal<bool>,
    #[cfg(not(feature = "gpui"))] insert_selection: impl Fn(&str) -> &'static str + Copy + 'static,
) -> (
    impl IntoElement,
    impl IntoIterator<Item = impl IntoElement>,
    impl Fn() -> Feedback + Copy,
    BrowserAssistant,
) {
    let zoom = Zoom::current();
    #[cfg(not(feature = "gpui"))]
    let assistant = BrowserAssistant::new();
    #[cfg(feature = "gpui")]
    let assistant = ();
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
    let local = signal(false);
    let generation = signal(browser_generation());
    let route = move || {
        if local.get() {
            Some(NetworkRoute::Local)
        } else {
            generation.get().map(NetworkRoute::Cloud)
        }
    };
    let ready = move || route().is_some();
    let status = signal(tunnel::status());
    let history = signal((false, false));
    let back = signal(0_i64);
    let forward = signal(0_i64);
    let reload = signal(0_i64);
    let loaded_url = stored(None::<String>);
    let reset_page = move || {
        history.set((false, false));
        back.set(0);
        forward.set(0);
        reload.set(0);
        page.set(PageStatus::Idle);
        #[cfg(not(feature = "gpui"))]
        assistant.page.set(None);
        selection_feedback.set(None);
        loaded_url.replace(None);
    };

    set_interval(Duration::from_millis(500), move || {
        let current = browser_generation();
        if generation.get_untracked() != current {
            if !local.get_untracked() {
                address.set(String::new());
                navigation.set((String::new(), 0));
                reset_page();
            }
            generation.set(current);
        }
        status.set(tunnel::status());
    });
    let feedback = move || {
        let page = page.get();
        let tunnel = (!local.get()).then(|| status.get());
        let message = match tunnel {
            #[cfg(feature = "gpui")]
            Some(_) => "Servo 云端网络暂不可用。可在「浏览」菜单切换到本机网络。",
            None if page == PageStatus::Loading => "本机网络 · 正在加载网页…",
            None => selection_feedback.get().unwrap_or("正在使用本机网络"),
            #[cfg(not(feature = "gpui"))]
            Some(TunnelStatus::SignedOut) => "请先使用 GitHub 登录。",
            #[cfg(not(feature = "gpui"))]
            Some(TunnelStatus::Connecting) => "正在连接服务器…",
            #[cfg(not(feature = "gpui"))]
            Some(TunnelStatus::Connected) if page == PageStatus::Loading => {
                "服务器已连接 · 正在加载网页…"
            }
            #[cfg(not(feature = "gpui"))]
            Some(TunnelStatus::Connected) => selection_feedback.get().unwrap_or("服务器已连接"),
            #[cfg(not(feature = "gpui"))]
            Some(TunnelStatus::Failed(_)) => "",
        };
        let error = match (tunnel, page) {
            (Some(TunnelStatus::Failed(summary)), _) if !cfg!(feature = "gpui") => {
                Some(Diagnostic::new(
                    "服务器连接异常",
                    summary,
                    "应用会自动重试。如果仍无法连接，请联系管理员。",
                ))
            }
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
        if !local.get_untracked() {
            let current = generation.get_untracked();
            if current.is_none() || browser_generation() != current {
                return;
            }
        }
        if let Some(url) = normalize_url(value) {
            loaded_url.replace(None);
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

    let network_action = browser_network_action(local, move || {
        let use_local = !local.get_untracked();
        let current = browser_generation();
        let url = loaded_url
            .get()
            .unwrap_or_else(|| navigation.get_untracked().0);
        batch(|| {
            reset_page();
            generation.set(current);
            status.set(tunnel::status());
            local.set(use_local);
            if !url.is_empty() {
                address.set(url.clone());
            }
            if !url.is_empty() && (use_local || current.is_some()) {
                navigation.set((url, 0));
                page.set(PageStatus::Loading);
            } else if cfg!(feature = "gpui") {
                // Keep the address for switching back while the cloud route is unavailable.
                navigation.set((url, 0));
            } else {
                navigation.set((String::new(), 0));
            }
        });
    });
    let owner = Owner::current();
    let open_external = menu_action_icon(
        "browser-open-external",
        || "在默认浏览器打开",
        IconName::ExternalLink,
        move || !local.get() || address.with(|value| normalize_url(value).is_none()),
        move || {
            if !local.get_untracked() {
                return;
            }
            let Some(url) = normalize_url(&address.get_untracked()) else {
                return;
            };
            let opened = open_url(url);
            owner.run(|| {
                spawn(async move {
                    if !opened.await {
                        external_browser_error().await;
                    }
                });
            });
        },
    );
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
                route()
                    .filter(|_| !navigation.get().0.is_empty())
                    .into_iter()
                    .collect::<Vec<_>>()
            },
            |route| *route,
            move |network, _| {
                let network = network.get_untracked();
                let component = match network {
                    NetworkRoute::Local => super::LOCAL_BROWSER,
                    NetworkRoute::Cloud(_) => super::CLOUD_BROWSER,
                };
                let view = native(component)
                    .flex_1()
                    .min_h_0()
                    .label("网页")
                    .prop("src", move || {
                        let (url, revision) = navigation.get();
                        if route() != Some(network) || url.is_empty() {
                            return JsonValue::Null;
                        }
                        let generation = match network {
                            NetworkRoute::Local => None,
                            NetworkRoute::Cloud(id) => Some(id),
                        };
                        serde_json::json!([url, revision, generation])
                    })
                    .prop("zoom", move || JsonValue::from(f64::from(zoom.factor())))
                    .prop("back", move || JsonValue::from(back.get()))
                    .prop("forward", move || JsonValue::from(forward.get()))
                    .prop("reload", move || JsonValue::from(reload.get()));
                #[cfg(not(feature = "gpui"))]
                let view = view.prop("assistant", move || assistant.props());
                view.on_native_event(move |event: &NativeEvent| {
                    if untracked(route) != Some(network) {
                        return;
                    }
                    match event.name.as_ref() {
                        #[cfg(not(feature = "gpui"))]
                        "assistantPage" => assistant.page.set(event.data.as_u64()),
                        #[cfg(not(feature = "gpui"))]
                        "assistantResult" => assistant.result(&event.data),
                        #[cfg(not(feature = "gpui"))]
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
                        "location" => {
                            if let Some(uri) = event.data.as_str() {
                                loaded_url.replace(Some(uri.to_owned()));
                                address.set(uri.to_owned());
                            }
                        }
                        "loaded" => {
                            page.set(PageStatus::Idle);
                            if let Some(uri) = event.data.as_str() {
                                loaded_url.replace(Some(uri.to_owned()));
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
                                .unwrap_or("浏览引擎未提供错误信息")
                                .to_owned(),
                            "检查网址和当前网络连接，然后刷新。",
                        ))),
                        _ => {}
                    }
                })
            },
        ));
    (
        content,
        [network_action, open_external].into_iter().chain(sites),
        feedback,
        assistant,
    )
}

fn browser_generation() -> Option<u64> {
    // Cloud stays unavailable until Servo's requests are constrained to the tunnel.
    #[cfg(feature = "gpui")]
    return None;
    #[cfg(not(feature = "gpui"))]
    tunnel::generation()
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
            "稍后刷新。如果其他网站也打不开，请检查当前网络连接。",
        ),
        _ => ("网站返回错误", "按页面提示操作，或检查网址后重试。"),
    };
    Diagnostic::new(summary, format!("页面响应 HTTP {status}"), suggestion)
}
