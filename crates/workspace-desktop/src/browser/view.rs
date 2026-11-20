use std::time::Duration;

use nsh_core::{JsonValue, prelude::*};

use crate::ui::{Zoom, action_button, browser_address, status_text};

pub(crate) fn browser_view(selected: Signal<bool>) -> impl IntoElement {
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
    let message = signal("");
    let generation = signal(super::remote::generation());
    let ready = move || generation.get().is_some();
    let status = signal(super::status());
    let history = signal((false, false));
    let back = signal(0_i64);
    let forward = signal(0_i64);
    let reload = signal(0_i64);

    set_interval(Duration::from_millis(500), move || {
        let current = super::remote::generation();
        if generation.get_untracked() != current {
            address.set(String::new());
            navigation.set((String::new(), 0));
            history.set((false, false));
            message.set("");
            generation.set(current);
        }
        status.set(super::status());
    });
    effect(move || announce_for_accessibility(format!("{} {}", status.get(), message.get())));

    let navigate = move |value: &str| {
        let Some(current) = generation.get_untracked() else {
            return;
        };
        if super::remote::generation() != Some(current) {
            return;
        }
        if let Some(url) = super::remote::normalize_url(value) {
            address.set(url.clone());
            navigation.update(|entry| *entry = (url, entry.1.wrapping_add(1)));
            message.set("正在加载网页…");
        } else {
            message.set("请输入有效的 HTTP 或 HTTPS 地址。");
        }
    };

    view()
        .flex_1()
        .min_h_0()
        .gap(zoom.size(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(zoom.size(6.0))
                .child(action_button(
                    "browser-back",
                    || "后退",
                    false,
                    move || !ready() || !history.get().0,
                    move || back.update(|value| *value += 1),
                ))
                .child(action_button(
                    "browser-forward",
                    || "前进",
                    false,
                    move || !ready() || !history.get().1,
                    move || forward.update(|value| *value += 1),
                ))
                .child(action_button(
                    "browser-reload",
                    || "刷新",
                    false,
                    move || !ready() || navigation.get().0.is_empty(),
                    move || reload.update(|value| *value += 1),
                ))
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
        )
        .child(
            view().flex_row().flex_wrap().gap(zoom.size(6.0)).children(
                [
                    ("Google", "https://www.google.com/"),
                    ("Twitter", "https://twitter.com/"),
                    ("Reddit", "https://www.reddit.com/"),
                    ("YouTube", "https://www.youtube.com/"),
                    ("Facebook", "https://www.facebook.com/"),
                ]
                .into_iter()
                .map(move |(site, url)| {
                    action_button(
                        site,
                        move || site,
                        false,
                        move || !ready(),
                        move || navigate(url),
                    )
                }),
            ),
        )
        .child(status_text("browser-status", move || {
            let message = message.get();
            if message.is_empty() {
                status.get().into()
            } else {
                format!("{} · {message}", status.get())
            }
        }))
        .child(each(
            move || generation.get().into_iter().collect::<Vec<_>>(),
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
                    .on_native_event(move |event: &NativeEvent| {
                        if generation.get_untracked() != Some(id) {
                            return;
                        }
                        match event.name.as_ref() {
                            "historyChanged" => {
                                history.set((
                                    event.data["back"].as_bool().unwrap_or(false),
                                    event.data["forward"].as_bool().unwrap_or(false),
                                ));
                            }
                            "loaded" => {
                                message.set("");
                                if let Some(uri) = event.data.as_str() {
                                    address.set(uri.to_owned());
                                }
                            }
                            "loading" => message.set("正在加载网页…"),
                            "error" => message.set("网页加载失败。请检查网址或重试。"),
                            _ => {}
                        }
                    })
            },
        ))
}
