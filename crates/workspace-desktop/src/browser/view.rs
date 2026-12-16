use nsh_core::{JsonValue, prelude::*};
use nsh_shadcn::{ButtonVariant, IconName};
use workspace_protocol::servo::normalize_url;

use super::{
    menu::{MenuAt, browser_context_menu},
    servo::{BROWSER, Route},
};
use crate::ui::{
    Diagnostic, Feedback, NoteAssistant, Zoom, action_button, assistant::AssistantPanel,
    browser_address, browser_network_action, external_browser_error, menu_action_icon,
};

#[derive(Clone, PartialEq)]
enum PageStatus {
    Idle,
    Loading,
    Failed(Diagnostic),
}

fn cloud_status() -> (u64, bool) {
    if let Ok(state) = crate::tunnel::browser_state() {
        let (id, connection) = state.browser_snapshot();
        return (id, connection.is_some());
    }
    (0, false)
}

pub(crate) fn browser_view(
    zoom: Zoom,
    selected: Signal<bool>,
    notes: NoteAssistant,
    assistant: AssistantPanel,
) -> (
    impl IntoElement,
    impl IntoIterator<Item = impl IntoElement>,
    impl Fn() -> Feedback + Copy,
) {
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
    let navigation = signal((String::new(), 0_u64, Route::Cloud(0)));
    let loaded_url = stored(None::<String>);
    let page = signal(PageStatus::Idle);
    let local = signal(false);
    let cloud = signal(cloud_status());
    let available = move || local.get() || cloud.get().1;
    let history = signal((false, false));
    let back = signal(0_i64);
    let forward = signal(0_i64);
    let reload = signal(0_i64);
    let context = signal(None::<MenuAt>);
    let context_image = signal(None::<(u64, Signal<String>, String)>);
    let clear_context = move || {
        context.set(None);
        context_image.set(None);
    };
    effect(move || {
        let _ = (
            selected.get(),
            navigation.get(),
            back.get(),
            forward.get(),
            reload.get(),
            zoom.factor(),
        );
        clear_context();
    });
    let reset = move || {
        history.set((false, false));
        back.set(0);
        forward.set(0);
        reload.set(0);
        loaded_url.replace(None);
        navigation.set((String::new(), 0, Route::Cloud(0)));
        page.set(PageStatus::Idle);
    };
    set_interval(std::time::Duration::from_secs(1), move || {
        let current = cloud_status();
        let previous = cloud.get_untracked();
        if current != previous {
            batch(|| {
                if current.0 != previous.0 && !local.get_untracked() {
                    reset();
                    address.set(String::new());
                }
                cloud.set(current);
            });
        }
    });

    let feedback = move || {
        let page = page.get();
        let message = if !local.get() && !cloud.get().1 && !navigation.get().0.is_empty() {
            "云端网络已断开，页面已保留。重连后可刷新。"
        } else if !available() {
            "Servo 云端网络暂不可用。可在「浏览」菜单切换到本机网络。"
        } else if !local.get() {
            if page == PageStatus::Loading {
                "云端网络 · 正在加载网页…"
            } else {
                "正在使用云端网络"
            }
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
        let route = if local.get_untracked() {
            Route::Local
        } else {
            let status = cloud_status();
            if !status.1 || status.0 != cloud.get_untracked().0 {
                return;
            }
            Route::Cloud(status.0)
        };
        if let Some(url) = normalize_url(value) {
            address.set(url.clone());
            loaded_url.replace(None);
            navigation.update(|entry| *entry = (url, entry.1.wrapping_add(1), route));
            page.set(PageStatus::Loading);
        } else {
            page.set(PageStatus::Failed(Diagnostic::new(
                "网址格式无效",
                "地址栏未收到有效的 HTTP 或 HTTPS 地址。",
                "输入完整网址或域名后再打开。",
            )));
        }
    };

    let network_action = browser_network_action(zoom, local, move || {
        let use_local = !local.get_untracked();
        let reopen = loaded_url.get().filter(|_| !use_local && cloud_status().1);
        batch(|| {
            reset();
            local.set(use_local);
            if let Some(url) = reopen {
                navigate(&url);
            }
        });
    });
    let owner = Owner::current();
    let open_external = menu_action_icon(
        zoom,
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
            zoom,
            site,
            move || site,
            IconName::Bookmark,
            move || !available(),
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
                        zoom,
                        "browser-back",
                        || "后退",
                        ButtonVariant::Secondary,
                        move || !available() || !history.get().0,
                        move || back.update(|value| *value += 1),
                    )
                    .icon(Some(IconName::ArrowLeft)),
                )
                .child(
                    action_button(
                        zoom,
                        "browser-forward",
                        || "前进",
                        ButtonVariant::Secondary,
                        move || !available() || !history.get().1,
                        move || forward.update(|value| *value += 1),
                    )
                    .icon(Some(IconName::ArrowRight)),
                )
                .child(
                    action_button(
                        zoom,
                        "browser-reload",
                        || "刷新",
                        ButtonVariant::Secondary,
                        move || !available() || navigation.get().0.is_empty(),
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
                            zoom,
                            field,
                            move || address.get(),
                            move |value| address.set(value.to_owned()),
                            navigate,
                        ))
                        .child(action_button(
                            zoom,
                            "browser-open",
                            || "打开",
                            ButtonVariant::Default,
                            move || !available(),
                            move || navigate(&address.get_untracked()),
                        )),
                ),
        )
        .child(when(
            move || !navigation.get().0.is_empty(),
            move || {
                let browser =
                    native(BROWSER)
                        .flex_1()
                        .min_h_0()
                        .label("网页")
                        .prop("contextMenuOpen", move || {
                            JsonValue::from(context.with(Option::is_some))
                        })
                        .prop("readContextImage", move || {
                            context_image.with(|pending| {
                                pending
                                    .as_ref()
                                    .map_or(JsonValue::Null, |(id, _, _)| JsonValue::from(*id))
                            })
                        })
                        .prop("src", move || {
                            let (url, revision, route) = navigation.get();
                            if url.is_empty() {
                                return JsonValue::Null;
                            }
                            serde_json::json!([url, revision, route])
                        })
                        .prop("zoom", move || JsonValue::from(f64::from(zoom.factor())))
                        .prop("back", move || JsonValue::from(back.get()))
                        .prop("forward", move || JsonValue::from(forward.get()))
                        .prop("reload", move || JsonValue::from(reload.get()))
                        .on_native_event(move |event: &NativeEvent| {
                            if navigation.get_untracked().0.is_empty() {
                                return;
                            }
                            match event.name.as_ref() {
                                "contextMenu" if selected.get_untracked() => {
                                    if let Ok(at) =
                                        serde_json::from_value::<MenuAt>(event.data.clone())
                                        && at.has_actions()
                                    {
                                        context_image.set(None);
                                        context.set(Some(at));
                                    }
                                }
                                "contextImage" if selected.get_untracked() => {
                                    if let Ok((id, png)) =
                                        serde_json::from_value::<(u64, Option<String>)>(
                                            event.data.clone(),
                                        )
                                        && let Some((expected, target, url)) =
                                            context_image.get_untracked()
                                        && expected == id
                                    {
                                        context_image.set(None);
                                        assistant.add_browser_image(target, &url, png);
                                    }
                                }
                                "historyChanged" => {
                                    history.set((
                                        event.data["back"].as_bool().unwrap_or(false),
                                        event.data["forward"].as_bool().unwrap_or(false),
                                    ));
                                }
                                "location" => {
                                    clear_context();
                                    if let Some(uri) = event.data.as_str() {
                                        loaded_url.replace(Some(uri.to_owned()));
                                        address.set(uri.to_owned());
                                    }
                                }
                                "loaded" => page.set(PageStatus::Idle),
                                "loading" => {
                                    clear_context();
                                    page.set(PageStatus::Loading);
                                }
                                "error" => {
                                    clear_context();
                                    page.set(PageStatus::Failed(Diagnostic::new(
                                        "网页加载失败",
                                        event
                                            .data
                                            .as_str()
                                            .unwrap_or("浏览引擎未提供错误信息")
                                            .to_owned(),
                                        "检查网址和当前网络连接，然后刷新。",
                                    )));
                                }
                                _ => {}
                            }
                        });
                view()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(browser)
                    .child(browser_context_menu(
                        zoom,
                        context,
                        notes,
                        assistant,
                        move |request, url| {
                            if let Some(target) = assistant.composer_target() {
                                context_image.set(Some((request, target, url)));
                            }
                        },
                    ))
            },
        ));
    (
        content,
        [network_action, open_external].into_iter().chain(sites),
        feedback,
    )
}
