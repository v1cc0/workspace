use nsh_core::{JsonValue, prelude::*};
use nsh_shadcn::{ButtonVariant, IconName};
use url::Url;
use workspace_protocol::{
    NoteFormat,
    servo::{
        Event, HistoryPosition, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_URL_BYTES, NavigationId,
        is_web_url,
    },
};

use super::{
    menu::{MenuAt, browser_context_menu},
    servo::{BROWSER, Route},
};
use crate::ui::{
    Diagnostic, Feedback, NoteAssistant, Zoom, action_button,
    assistant::AssistantPanel,
    browser_address, browser_network_action,
    documents::{Documents, address_url},
    external_browser_error, menu_action_icon,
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
    documents: Documents,
) -> (
    impl IntoElement,
    impl IntoIterator<Item = impl IntoElement>,
    impl Fn() -> Feedback + Copy,
) {
    let field = documents.browser_field;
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
    let navigation = signal((
        String::new(),
        0_u64,
        Route::Cloud(0),
        None::<u64>,
        None::<NavigationId>,
    ));
    let loaded_url = stored(None::<String>);
    let page = signal(PageStatus::Idle);
    let local = signal(false);
    let cloud = signal(cloud_status());
    let available = move || local.get() || cloud.get().1;
    let history = signal((None::<HistoryPosition>, false, false));
    let back = signal(0_i64);
    let forward = signal(0_i64);
    let reload = signal(0_i64);
    let context = signal(None::<MenuAt>);
    let context_image = signal(None::<(u64, Signal<String>, String)>);
    let document_focus = signal(None::<(u64, HistoryPosition)>);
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
        );
        document_focus.set(None);
        clear_context();
    });
    effect(move || {
        let _ = zoom.factor();
        clear_context();
    });
    let reset = move || {
        documents.remote_back.set(None);
        documents.clear_browser_origins();
        history.set((None, false, false));
        back.set(0);
        forward.set(0);
        reload.set(0);
        loaded_url.replace(None);
        navigation.set((String::new(), 0, Route::Cloud(0), None, None));
        page.set(PageStatus::Idle);
    };
    set_interval(std::time::Duration::from_secs(1), move || {
        let current = cloud_status();
        let previous = cloud.get_untracked();
        if current != previous {
            batch(|| {
                if current.0 != previous.0 && !local.get_untracked() {
                    reset();
                    if documents.has_remote_origin() {
                        documents.remote_error("云端网络已切换。请重试。");
                    }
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

    let navigate_url = move |url: Url, request: Option<u64>, opener: Option<NavigationId>| {
        let route = if local.get_untracked() {
            Route::Local
        } else {
            let status = cloud_status();
            if !status.1 || status.0 != cloud.get_untracked().0 {
                documents.remote_error("云端网络暂不可用。可在「浏览」菜单切换到本机网络后重试。");
                return;
            }
            Route::Cloud(status.0)
        };
        let url = url.to_string();
        batch(|| {
            address.set(url.clone());
            loaded_url.replace(None);
            history.update(|state| state.0 = None);
            page.set(PageStatus::Loading);
            navigation
                .update(|entry| *entry = (url, entry.1.wrapping_add(1), route, request, opener));
        });
    };
    let navigate = move |value: &str| {
        documents.clear_remote_origin();
        documents.error.set(None);
        if let Some(url) = address_url(value) {
            navigate_url(url, None, None);
        } else {
            page.set(PageStatus::Failed(Diagnostic::new(
                "网址格式无效",
                "地址栏未收到有效的 HTTP 或 HTTPS 地址。",
                "输入完整网址或域名后再打开。",
            )));
        }
    };
    effect(move || {
        let (request, url, opener) = documents.remote_request.get();
        if let Some(url) = url {
            untracked(|| navigate_url(url, Some(request), opener));
        }
    });

    let network_action = browser_network_action(zoom, local, move || {
        documents.clear_remote_origin();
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
        move || !local.get() || address.with(|value| address_url(value).is_none()),
        move || {
            if !local.get_untracked() {
                return;
            }
            let Some(url) = address_url(&address.get_untracked()) else {
                return;
            };
            let opened = open_url(url.as_str());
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
                        move || {
                            let (current, back, _) = history.get();
                            !documents.browser_can_return(current) && (!available() || !back)
                        },
                        move || {
                            if !documents.back_from_browser(history.get_untracked().0) {
                                documents.clear_remote_origin();
                                back.update(|value| *value += 1);
                            }
                        },
                    )
                    .icon(Some(IconName::ArrowLeft)),
                )
                .child(
                    action_button(
                        zoom,
                        "browser-forward",
                        || "前进",
                        ButtonVariant::Secondary,
                        move || !available() || !history.get().2,
                        move || {
                            documents.clear_remote_origin();
                            forward.update(|value| *value += 1);
                        },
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
                        move || {
                            documents.clear_remote_origin();
                            reload.update(|value| *value += 1);
                        },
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
                        .prop("documentFocus", move || {
                            serde_json::json!(document_focus.get().filter(|&(_, position)| {
                                selected.get() && history.get().0 == Some(position)
                            }))
                        })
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
                            let (url, revision, route, request, opener) = navigation.get();
                            if url.is_empty() {
                                return JsonValue::Null;
                            }
                            serde_json::json!([url, revision, route, request, opener])
                        })
                        .prop("zoom", move || JsonValue::from(f64::from(zoom.factor())))
                        .prop("back", move || JsonValue::from(back.get()))
                        .prop("documentBack", move || {
                            serde_json::json!(documents.remote_back.get())
                        })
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
                                "location" => {
                                    clear_context();
                                    if let Ok(Event::Location {
                                        url,
                                        back,
                                        forward,
                                        position,
                                        replaced,
                                    }) = <Event as serde::Deserialize>::deserialize(&event.data)
                                    {
                                        batch(|| {
                                            documents.visit_browser_history(position, replaced);
                                            history.set((Some(position), back, forward));
                                            address.set(url.clone());
                                            loaded_url.replace(Some(url));
                                        });
                                    }
                                }
                                "remotePageOpened" => {
                                    if let Ok((request, position)) =
                                        <(u64, HistoryPosition) as serde::Deserialize>::deserialize(
                                            &event.data,
                                        )
                                        && documents.confirm_browser_origin(request, position)
                                        && selected.get_untracked()
                                        && history.get_untracked().0 == Some(position)
                                    {
                                        document_focus.set(Some((request, position)));
                                    }
                                }
                                "documentFocused" => {
                                    if let Ok(ticket) =
                                        <(u64, HistoryPosition) as serde::Deserialize>::deserialize(
                                            &event.data,
                                        )
                                        && document_focus.get_untracked() == Some(ticket)
                                        && selected.get_untracked()
                                        && history.get_untracked().0 == Some(ticket.1)
                                    {
                                        document_focus.set(None);
                                        nsh_core::element::dismiss_keyboard();
                                    }
                                }
                                "browserViewClosed" => {
                                    if let Some(view) = event.data.as_u64() {
                                        documents.close_browser_view(view);
                                    }
                                }
                                "remoteOriginClosed" => {
                                    if let Some(request) = event.data.as_u64() {
                                        documents.close_remote_origin(request);
                                    }
                                }
                                "document" | "documentError" => {
                                    clear_context();
                                    page.set(PageStatus::Idle);
                                    let Some((request, data)) = document_outcome(&event.data)
                                    else {
                                        documents.report("浏览引擎返回了无效的文档。");
                                        return;
                                    };
                                    if event.name.as_ref() == "document"
                                        && let Some((url, format, source, navigation)) =
                                            document_data(data)
                                    {
                                        documents
                                            .open_remote(url, format, source, navigation, request);
                                    } else {
                                        documents.remote_document_error(
                                            data.as_str().unwrap_or("浏览引擎返回了无效的文档。"),
                                            request,
                                        );
                                    }
                                }
                                "loaded" => page.set(PageStatus::Idle),
                                "loading" => {
                                    clear_context();
                                    page.set(PageStatus::Loading);
                                }
                                "error" => {
                                    clear_context();
                                    documents.clear_browser_origins();
                                    if documents.has_remote_origin() {
                                        page.set(PageStatus::Idle);
                                        documents.remote_error(
                                            event
                                                .data
                                                .as_str()
                                                .unwrap_or("浏览引擎未提供错误信息。"),
                                        );
                                        return;
                                    }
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

fn document_outcome(data: &JsonValue) -> Option<(Option<u64>, &JsonValue)> {
    let [request, data] = data.as_array()?.as_slice() else {
        return None;
    };
    let request = if request.is_null() {
        None
    } else {
        Some(request.as_u64()?)
    };
    Some((request, data))
}

fn document_data(data: &JsonValue) -> Option<(Url, NoteFormat, &str, Option<NavigationId>)> {
    let [url, format, source, navigation] = data.as_array()?.as_slice() else {
        return None;
    };
    let url = url.as_str()?;
    if url.len() > MAX_DOCUMENT_URL_BYTES || url.contains('\\') || url.chars().any(char::is_control)
    {
        return None;
    }
    let url = Url::parse(url).ok().filter(is_web_url)?;
    let format = match format.as_str()? {
        "markdown" => NoteFormat::Markdown,
        "mdx" => NoteFormat::Mdx,
        _ => return None,
    };
    let source = source.as_str()?;
    let navigation = <Option<NavigationId> as serde::Deserialize>::deserialize(navigation).ok()?;
    if navigation.is_some_and(|id| id.view == 0 || id.pipeline == 0) {
        return None;
    }
    (source.len() <= MAX_DOCUMENT_BYTES).then_some((url, format, source, navigation))
}

#[cfg(test)]
#[test]
fn document_data_validates_tuple_and_preserves_source() {
    use serde_json::json;
    let id = json!({"view": 1, "pipeline": 2});
    let data = json!([
        "https://example.test/redirected?x=1#title",
        "mdx",
        "<Card />\r\n中文🙂",
        id
    ]);
    let (url, format, source, navigation) = document_data(&data).unwrap();
    assert_eq!(
        navigation,
        Some(NavigationId {
            view: 1,
            pipeline: 2
        })
    );
    assert_eq!(url.fragment(), Some("title"));
    assert_eq!(format, NoteFormat::Mdx);
    assert_eq!(source, "<Card />\r\n中文🙂");
    let hidden = json!(["https://example.test/aux.mdx", "mdx", "# Aux", null]);
    assert_eq!(document_data(&hidden).unwrap().3, None);
    for (path, format, expected) in [
        ("empty.md", "markdown", NoteFormat::Markdown),
        ("empty.mdx", "mdx", NoteFormat::Mdx),
    ] {
        let data = json!([format!("https://example.test/{path}"), format, "", id]);
        let (_, format, source, _) = document_data(&data).unwrap();
        assert_eq!((format, source), (expected, ""));
    }
    for data in [
        json!([
            "https://example.test/a",
            "html",
            "<script>ignored</script>",
            id
        ]),
        json!(["file:///tmp/a.md", "markdown", "body", id]),
        json!(["https://user@example.test/a", "markdown", "body", id]),
        json!([
            "https://example.test/a",
            "markdown",
            "x".repeat(MAX_DOCUMENT_BYTES + 1),
            id
        ]),
        json!(["https://example.test/a", "markdown", 4, id]),
        json!(["https://example.test/a", "markdown", "body"]),
        json!(["https://example.test/a", "markdown", "body", {"view": 0, "pipeline": 2}]),
    ] {
        assert!(document_data(&data).is_none());
    }
}
