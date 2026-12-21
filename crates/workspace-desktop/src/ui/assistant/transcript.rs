use std::{io::Write, sync::Arc};

use nsh_base::{
    text_view,
    text_view::{MarkdownOptions, TextViewLinkPressEvent},
    theme,
};
use nsh_core::{
    element::{ImageSrc, ScrollEvent, announce_for_accessibility, blocking},
    file_dialog::{FileFilter, SaveDialog},
    geometry::{Bounds, Size},
    prelude::*,
};
use nsh_shadcn::{ButtonVariant, IconName, icon};

use super::{Composer, History, request::Requests};
use crate::{
    assistant::{Action, AssistantUi, GeneratedImage, Tab, format_quantity, scale_quantity},
    ui::{Zoom, action_button, duration, field, notes::NoteAssistant, selection_menu},
};

pub(super) fn transcript(
    zoom: Zoom,
    expanded: Signal<bool>,
    requests: Requests,
    input: ElementRef,
    composer_open: impl Fn() -> bool + 'static,
) -> impl IntoElement {
    let Requests {
        history: History { turns, thread, .. },
        composer:
            Composer {
                image: pending_image,
                pdf,
                picking,
                ..
            },
        notes,
        owner: chat_owner,
        busy,
        at_end,
        ..
    } = requests;
    let row = move |at: Position| {
        let turn = computed(move || {
            let index = at.index();
            turns.with(|turns| turns.get(index).map(|turn| turn.content.clone()))
        });
        let question_selection = signal(String::new());
        let response_selection = signal(SharedString::default());
        view()
            .gap(zoom.size(6.0))
            .px(zoom.size(8.0))
            .py(zoom.size(6.0))
            .child(
                view().items_end().child(
                    selection_menu(
                        zoom,
                        text(move || {
                            turn.with(|turn| {
                                turn.as_ref().map(|t| t.prompt.clone()).unwrap_or_default()
                            })
                        })
                        .test_id("assistant-question")
                        .label("你的消息")
                        .selectable(true)
                        .on_text_selection_change(
                            move |event: &nsh_core::element::TextSelectionEvent| {
                                question_selection.set(event.text.clone())
                            },
                        )
                        .text_size(zoom.size(14.0))
                        .bg(move || theme().muted)
                        .rounded(move || px(theme().radius.0 * zoom.factor()))
                        .px(zoom.size(12.0))
                        .py(zoom.size(8.0)),
                        move || question_selection.get_untracked(),
                        notes,
                    )
                    .max_w(relative(0.9)),
                ),
            )
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| !t.reply.is_empty())),
                move || {
                    let response = element_ref();
                    selection_menu(
                        zoom,
                        text_view()
                            .test_id("assistant-response")
                            .focusable(true)
                            .element_ref(&response)
                            .markdown(move || {
                                turn.with(|turn| turn.as_ref().map(|t| t.reply.clone()))
                            })
                            .options(MarkdownOptions {
                                streaming: true,
                                ..Default::default()
                            })
                            .selectable(true)
                            .on_selection_change(
                                move |event: &nsh_base::text_view::TextViewSelectionEvent| {
                                    response_selection.set(event.text.clone())
                                },
                            )
                            .render_image(|_: &_| text("[图片未加载]"))
                            .on_link_press(move |event: &TextViewLinkPressEvent| {
                                let documents = notes.documents;
                                documents.follow_with_fallback(
                                    event.url.as_str(),
                                    None,
                                    response,
                                    Some(input),
                                    notes.files,
                                    |_| {
                                        documents.report("此链接没有可跳转的文档预览。");
                                    },
                                );
                            })
                            .text_size(zoom.size(14.0))
                            .text_color(move || theme().foreground),
                        move || response_selection.get_untracked().to_string(),
                        notes,
                    )
                    .self_start()
                    .max_w(relative(2.0 / 3.0))
                    .bg(move || theme().muted)
                    .rounded(move || px(theme().radius.0 * zoom.factor()))
                    .px(zoom.size(12.0))
                    .py(zoom.size(8.0))
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.ui.is_some())),
                move || {
                    turn.with_untracked(|turn| turn.as_ref().and_then(|t| t.ui.clone()))
                        .map(|card| native_card(zoom, card))
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.status.is_some())),
                move || {
                    view()
                        .flex_row()
                        .items_center()
                        .gap(zoom.size(4.0))
                        .text_color(move || theme().muted_foreground)
                        .child(when(
                            move || busy.get() && turns.with(|turns| at.index() + 1 == turns.len()),
                            move || {
                                icon(IconName::LoaderCircle)
                                    .size(zoom.size(14.0))
                                    .style_when(
                                        move || expanded.get() && !reduce_motion(),
                                        |s| s.animate_spin(),
                                    )
                            },
                        ))
                        .child(
                            text(move || {
                                turn.with(|turn| {
                                    turn.as_ref().and_then(|t| t.status).unwrap_or_default()
                                })
                            })
                            .test_id("assistant-status")
                            .text_size(zoom.size(13.0)),
                        )
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.pdf_name.is_some())),
                move || {
                    text(move || {
                        turn.with(|turn| {
                            turn.as_ref()
                                .and_then(|t| t.pdf_name.clone())
                                .unwrap_or_default()
                        })
                    })
                    .text_size(zoom.size(12.0))
                    .text_color(move || theme().muted_foreground)
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.image.is_some())),
                move || {
                    turn.with_untracked(|turn| turn.as_ref().and_then(|t| t.image.clone()))
                        .map(|result| {
                            generated_image(
                                result,
                                zoom,
                                chat_owner,
                                notes,
                                pending_image,
                                input,
                                move || busy.get() || picking.get() || pdf.with(Option::is_some),
                            )
                        })
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.shared_page)),
                move || {
                    text("本条附带网页文字")
                        .text_size(zoom.size(12.0))
                        .text_color(move || theme().muted_foreground)
                },
            ))
            .child(when(
                move || {
                    let index = at.index();
                    turns.with(|turns| turns.get(index).is_some_and(|turn| turn.proposal.is_some()))
                },
                move || {
                    let index = at.index();
                    let proposal = turns.with_untracked(|turns| {
                        let turn = turns.get(index)?;
                        let (action, _) = turn.proposal.as_ref()?;
                        Some(match action {
                            Action::WriteNote {
                                markdown, replace, ..
                            } => {
                                let label = if *replace {
                                    "替换笔记正文"
                                } else {
                                    "追加到笔记"
                                };
                                let detail = (turn.content.pdf_name.is_none()
                                    && !markdown.is_empty())
                                .then(|| SharedString::from(Arc::<str>::from(markdown.as_str())));
                                (label, detail)
                            }
                            Action::RenderNote {} => ("打开笔记预览", None),
                        })
                    });
                    let Some((label, detail)) = proposal else {
                        return view().into_element();
                    };
                    view()
                        .gap(zoom.size(8.0))
                        .p(zoom.size(8.0))
                        .border_1()
                        .border_color(move || theme().border)
                        .rounded(move || px(theme().radius.0 * zoom.factor()))
                        .child(
                            detail.map(|detail| {
                                text(detail).selectable(true).text_size(zoom.size(13.0))
                            }),
                        )
                        .child(view().items_start().child(action_button(
                            zoom,
                            "assistant-apply",
                            move || label,
                            ButtonVariant::Secondary,
                            move || busy.get() || requests.active_tab() != Tab::Notes,
                            move || requests.apply(at.index()),
                        )))
                        .into_element()
                },
            ))
            .child(when(
                move || turn.with(|turn| turn.as_ref().is_some_and(|t| t.applied.is_some())),
                move || {
                    text(move || {
                        turn.with(|turn| turn.as_ref().and_then(|t| t.applied).unwrap_or_default())
                    })
                    .text_size(zoom.size(13.0))
                    .text_color(move || theme().muted_foreground)
                },
            ))
    };
    list(move || turns.with(Vec::len), row)
        .estimated_item_size(px(124.0))
        .follow_end(px(32.0))
        .test_id("assistant-thread")
        .label("助手对话")
        .focusable(true)
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .element_ref(&thread)
        .on_scroll(move |event: &ScrollEvent| {
            at_end
                .set(event.content_size.height.0 <= event.offset.y.0 + event.size.height.0 + 32.0);
        })
        .min_h_0()
        .flex_1()
        .style_when(composer_open, |s| s.invisible().flex_grow(0.0))
}

fn native_card(zoom: Zoom, card: AssistantUi) -> impl IntoElement {
    let title = match &card {
        AssistantUi::Comparison { title, .. } | AssistantUi::Quantity { title, .. } => {
            title.clone()
        }
    };
    let content = match card {
        AssistantUi::Comparison { items, .. } => {
            let wide = signal(false);
            items.into_iter().fold(
                view()
                    .gap(zoom.size(8.0))
                    .on_layout(move |bounds: &Bounds<Points>| {
                        wide.set(bounds.size.width.0 >= 480.0 * zoom.factor());
                    })
                    .style_when(wide, |s| s.flex_row().flex_wrap()),
                |row, item| {
                    row.child(
                        view()
                            .min_w_0()
                            .gap(zoom.size(4.0))
                            .style_when(wide, |s| s.flex_1())
                            .child(
                                text(item.label)
                                    .text_size(zoom.size(14.0))
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                text(item.detail)
                                    .text_size(zoom.size(14.0))
                                    .selectable(true),
                            ),
                    )
                },
            )
        }
        AssistantUi::Quantity {
            label,
            base,
            min,
            max,
            items,
            ..
        } => {
            let value = signal(base.to_string());
            let count = computed(move || {
                value.with(|value| {
                    value
                        .parse::<u32>()
                        .ok()
                        .filter(|count| (min..=max).contains(count))
                })
            });
            let results = items
                .into_iter()
                .fold(view().gap(zoom.size(4.0)), |rows, item| {
                    rows.child(
                        text(move || {
                            let amount = count
                                .get()
                                .and_then(|count| scale_quantity(item.amount, count, base));
                            match amount {
                                Some(amount) => format!(
                                    "{}：{} {}",
                                    item.label,
                                    format_quantity(amount),
                                    item.unit
                                ),
                                None => format!("{}：—", item.label),
                            }
                        })
                        .text_size(zoom.size(14.0)),
                    )
                });
            view()
                .gap(zoom.size(6.0))
                .child(text(label.clone()).text_size(zoom.size(14.0)))
                .child(
                    field(zoom)
                        .test_id("assistant-quantity")
                        .label(label)
                        .value(value)
                        .on_change(move |next: &str| value.set(next.to_owned()))
                        .w(zoom.size(100.0))
                        .h(zoom.size(32.0))
                        .px(zoom.size(6.0)),
                )
                .child(
                    text(move || {
                        if count.get().is_some() {
                            format!("范围：{min}–{max}")
                        } else {
                            format!("请输入 {min}–{max} 之间的整数。")
                        }
                    })
                    .text_size(zoom.size(13.0))
                    .text_color(move || theme().muted_foreground),
                )
                .child(results)
        }
    };
    let enter = motion().entering(MotionPreset::FadeIn.spec().timing(|mut timing| {
        timing.duration_ms = duration();
        timing
    }));
    view()
        .test_id("assistant-native-card")
        .bind_motion(&enter)
        .gap(zoom.size(8.0))
        .p(zoom.size(12.0))
        .bg(move || theme().muted)
        .rounded(move || px(theme().radius.0 * zoom.factor()))
        .child(
            text(title)
                .text_size(zoom.size(14.0))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(content)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "interactive GPUI window; use the isolated desktop from TESTING.local.md"]
fn native_card_preview() {
    use nsh_platform_gpui::{AppOptions, AppSource, Root, run_app};

    #[component]
    fn Cards() -> impl IntoElement {
        let zoom = Zoom::install(crate::ui::ZoomPersistence::WindowOnly);
        let comparison = serde_json::json!({
            "type": "comparison", "title": "Travel options", "items": [
                {"label": "Train", "detail": "Direct service"},
                {"label": "Bus", "detail": "One transfer"}
            ]
        });
        let quantity = serde_json::json!({
            "type": "quantity", "title": "Recipe", "label": "Servings", "base": 2,
            "min": 1, "max": 8, "items": [{"label": "Flour", "amount": 100, "unit": "g"}]
        });
        [comparison, quantity].into_iter().fold(
            view()
                .flex_1()
                .p(px(16.0))
                .gap(px(12.0))
                .bg(|| theme().background),
            |column, data| {
                let card = serde_json::from_value::<AssistantUi>(data)
                    .unwrap()
                    .validate()
                    .unwrap();
                column.child(native_card(zoom, card))
            },
        )
    }

    let options = AppOptions {
        app_id: "com.v1cc0.workspace.cards-test".to_owned(),
        ..Default::default()
    };
    let tokens = nsh_base::tokens_of(Some(include_str!("../../../theme.json"))).unwrap();
    let root = Root::new::<Cards>(|| ()).tokens(tokens);
    assert_eq!(
        run_app(AppSource::Rust(root), options),
        std::process::ExitCode::SUCCESS
    );
}

fn generated_image(
    result: GeneratedImage,
    zoom: Zoom,
    owner: Owner,
    notes: NoteAssistant,
    pending_image: Signal<Option<GeneratedImage>>,
    input: ElementRef,
    attachment_disabled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let size = Size::new(px(result.width as f32), px(result.height as f32));
    let src = ImageSrc::from(result.data_uri()).size(size);
    let saved = signal(None::<&'static str>);
    let saving = signal(false);
    let note_image = result.clone();
    let chat_image = result.clone();
    let image_for_open = result.clone();
    let open_image = result.clone();
    let actions = view().flex_row().flex_wrap().gap(zoom.size(4.0));
    let preview = image(src)
        .test_id("assistant-generated-image")
        .label("助手生成的图片")
        .w_full()
        .aspect_ratio(size.width.0 / size.height.0)
        .on_press(move |event: &PressEvent| {
            if event.clicks >= 2 {
                open_system_image(image_for_open.clone(), owner, saved);
            }
        });
    let actions = actions
        .child(action_button(
            zoom,
            "assistant-open-image",
            || "打开图片",
            ButtonVariant::Secondary,
            || false,
            move || open_system_image(open_image.clone(), owner, saved),
        ))
        .child(action_button(
            zoom,
            "assistant-image-to-note",
            || "追加到笔记",
            ButtonVariant::Secondary,
            || false,
            move || {
                let image = note_image.clone();
                let target = notes.target();
                let budget = notes.append_budget();
                owner.run(move || {
                    spawn(async move {
                        let message = match blocking(move || image.note_markdown(budget)).await {
                            Ok(Some(markdown)) => notes.apply(
                                target,
                                Action::WriteNote {
                                    markdown,
                                    replace: false,
                                    preview: true,
                                },
                            ),
                            _ => "图片无法嵌入笔记。请检查剩余空间，或保存 PNG。",
                        };
                        saved.try_set(Some(message));
                        announce_for_accessibility(message);
                    });
                });
            },
        ))
        .child(action_button(
            zoom,
            "assistant-image-to-chat",
            || "插入到聊天",
            ButtonVariant::Secondary,
            move || attachment_disabled() || pending_image.with(Option::is_some),
            move || {
                pending_image.set(Some(chat_image.clone()));
                input.focus();
                saved.set(Some(
                    "图片已加到草稿；可发送给助手，也可用「生成图片」修改它。",
                ));
            },
        ))
        .child(action_button(
            zoom,
            "assistant-save-image",
            || "保存 PNG",
            ButtonVariant::Secondary,
            move || saving.get(),
            move || {
                let bytes = result.bytes.clone();
                saving.set(true);
                owner.run(move || {
                    spawn(async move {
                        let dialog = SaveDialog::new()
                            .file_name("生成图片.png")
                            .filter(FileFilter::new("PNG", ["png"]));
                        let message = match pick_save_path(dialog).await {
                            Ok(Some(path)) => {
                                let result = blocking(move || -> std::io::Result<()> {
                                    let dir =
                                        path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
                                    let mut file = tempfile::NamedTempFile::new_in(dir)?;
                                    file.write_all(&bytes)?;
                                    file.as_file().sync_all()?;
                                    file.persist_noclobber(path).map_err(|error| error.error)?;
                                    Ok(())
                                })
                                .await;
                                match result {
                                    Ok(Ok(())) => Some("已保存 PNG。"),
                                    Ok(Err(error))
                                        if error.kind() == std::io::ErrorKind::AlreadyExists =>
                                    {
                                        Some("文件已存在。请另选文件名。")
                                    }
                                    _ => Some("无法保存 PNG。"),
                                }
                            }
                            Ok(None) => None,
                            Err(_) => Some("无法打开保存对话框。"),
                        };
                        saved.try_set(message);
                        saving.try_set(false);
                        if let Some(message) = message {
                            announce_for_accessibility(message);
                        }
                    });
                });
            },
        ));
    view()
        .items_start()
        .gap(zoom.size(6.0))
        // Cap the parent width so the list measures the image at its displayed aspect ratio.
        .child(
            view()
                .w(zoom.size(480.0))
                .max_w(relative(1.0))
                .child(preview),
        )
        .child(actions)
        .child(when(
            move || saved.get().is_some(),
            move || text(move || saved.get().unwrap_or_default()).text_size(zoom.size(12.0)),
        ))
}

fn open_system_image(image: GeneratedImage, owner: Owner, status: Signal<Option<&'static str>>) {
    owner.run(move || {
        spawn(async move {
            let retained = image.clone();
            let path = blocking(move || image.materialize()).await;
            let message = match path {
                Ok(Ok(path)) => match open_path(path).await {
                    Ok(()) => "已在系统图片查看器中打开。",
                    Err(_) => "无法打开图片查看器。",
                },
                _ => "无法准备图片文件。",
            };
            drop(retained);
            status.try_set(Some(message));
            announce_for_accessibility(message);
        });
    });
}
