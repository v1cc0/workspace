use nsh_core::{JsonValue, prelude::*};
use nsh_shadcn::IconName;
use workspace_protocol::servo::normalize_url;

use super::servo::LOCAL_BROWSER;
use crate::ui::{
    Diagnostic, Feedback, Zoom, action_button, browser_address, browser_network_action,
    external_browser_error, menu_action_icon,
};

#[derive(Clone, PartialEq)]
enum PageStatus {
    Idle,
    Loading,
    Failed(Diagnostic),
}

pub(crate) fn browser_view(
    selected: Signal<bool>,
) -> (
    impl IntoElement,
    impl IntoIterator<Item = impl IntoElement>,
    impl Fn() -> Feedback + Copy,
) {
    let zoom = Zoom::current();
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
    // Cloud browsing is disabled until Servo's outbound traffic is constrained to the tunnel.
    let local = signal(false);
    let history = signal((false, false));
    let back = signal(0_i64);
    let forward = signal(0_i64);
    let reload = signal(0_i64);
    let loaded_url = stored(None::<String>);

    let feedback = move || {
        let page = page.get();
        let message = if !local.get() {
            "Servo 云端网络暂不可用。可在「浏览」菜单切换到本机网络。"
        } else if page == PageStatus::Loading {
            "本机网络 · 正在加载网页…"
        } else {
            "正在使用本机网络"
        };
        Feedback {
            message: message.into(),
            error: match page {
                PageStatus::Failed(error) => Some(error),
                _ => None,
            },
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
            return;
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
        let url = loaded_url
            .get()
            .unwrap_or_else(|| navigation.get_untracked().0);
        batch(|| {
            history.set((false, false));
            back.set(0);
            forward.set(0);
            reload.set(0);
            loaded_url.replace(None);
            local.set(use_local);
            let load = use_local && !url.is_empty();
            if !url.is_empty() {
                address.set(url.clone());
            }
            // Remember the page to reopen when the user switches back to local browsing.
            navigation.set((url, 0));
            page.set(if load {
                PageStatus::Loading
            } else {
                PageStatus::Idle
            });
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
            move || !local.get(),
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
                        move || !local.get() || !history.get().0,
                        move || back.update(|value| *value += 1),
                    )
                    .icon(Some(IconName::ArrowLeft)),
                )
                .child(
                    action_button(
                        "browser-forward",
                        || "前进",
                        false,
                        move || !local.get() || !history.get().1,
                        move || forward.update(|value| *value += 1),
                    )
                    .icon(Some(IconName::ArrowRight)),
                )
                .child(
                    action_button(
                        "browser-reload",
                        || "刷新",
                        false,
                        move || !local.get() || navigation.get().0.is_empty(),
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
                            move || !local.get(),
                            move || navigate(&address.get_untracked()),
                        )),
                ),
        )
        .child(when(
            move || local.get() && !navigation.get().0.is_empty(),
            move || {
                native(LOCAL_BROWSER)
                    .flex_1()
                    .min_h_0()
                    .label("网页")
                    .prop("src", move || {
                        let (url, revision) = navigation.get();
                        if !local.get() || url.is_empty() {
                            return JsonValue::Null;
                        }
                        serde_json::json!([url, revision])
                    })
                    .prop("zoom", move || JsonValue::from(f64::from(zoom.factor())))
                    .prop("back", move || JsonValue::from(back.get()))
                    .prop("forward", move || JsonValue::from(forward.get()))
                    .prop("reload", move || JsonValue::from(reload.get()))
                    .on_native_event(move |event: &NativeEvent| {
                        if !local.get_untracked() {
                            return;
                        }
                        match event.name.as_ref() {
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
                            "loaded" => page.set(PageStatus::Idle),
                            "loading" => page.set(PageStatus::Loading),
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
    )
}
