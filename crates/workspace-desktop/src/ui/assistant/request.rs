use std::sync::Arc;

use nsh_core::{
    element::{Spawned, after_render, announce_for_accessibility},
    prelude::*,
};

use super::{Composer, History};
use crate::{
    account::Account,
    assistant::{self, Action, AssistantUi, GeneratedImage, ImageRatio, Message, ReplyUpdate, Tab},
    local_db::{self, Conversation},
    session::{Error, network},
    ui::notes::{NoteAssistant, NoteTarget},
};

// shortcut: send the latest 12 completed turns, revisit if longer conversations need a summary.
const CONTEXT_TURNS: usize = workspace_protocol::model::HISTORY_TURNS;

#[derive(Clone, PartialEq)]
pub(super) struct Turn {
    // Rendering and archiving can snapshot the content without copying the pending action.
    pub(super) content: TurnContent,
    pub(super) proposal: Option<(Action, NoteTarget)>,
}

#[derive(Clone, PartialEq)]
pub(super) struct TurnContent {
    pub(super) prompt: SharedString,
    pub(super) reply: SharedString,
    pub(super) status: Option<&'static str>,
    tab: Tab,
    pub(super) shared_page: bool,
    pub(super) pdf_name: Option<SharedString>,
    prompt_image: Option<GeneratedImage>,
    pub(super) image: Option<GeneratedImage>,
    pub(super) applied: Option<&'static str>,
    pub(super) ui: Option<AssistantUi>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TurnText<T> {
    prompt: T,
    reply: T,
    tab: Tab,
    // Preserve the marker so archived page-sharing turns stay out of model context.
    shared_page: bool,
    pdf_name: Option<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ui: Option<AssistantUi>,
}

impl TurnContent {
    fn archive(&self) -> Result<Conversation, Error> {
        let text = TurnText {
            prompt: self.prompt.as_str(),
            reply: self.reply.as_str(),
            tab: self.tab,
            shared_page: self.shared_page,
            pdf_name: self.pdf_name.as_deref(),
            ui: self.ui.clone(),
        };
        Ok(Conversation {
            text: serde_json::to_string(&text).map_err(|_| Error::LocalNotes)?,
            prompt_png: self.prompt_image.as_ref().map(|image| image.bytes.to_vec()),
            reply_png: self.image.as_ref().map(|image| image.bytes.to_vec()),
        })
    }
}

impl Turn {
    fn from_archive(turn: Conversation) -> Result<Self, Error> {
        let text: TurnText<String> =
            serde_json::from_str(&turn.text).map_err(|_| Error::LocalNotes)?;
        let decode = |bytes: Option<Vec<u8>>| {
            bytes
                .map(GeneratedImage::from_png)
                .transpose()
                .map_err(|_| Error::LocalNotes)
        };
        Ok(Self {
            content: TurnContent {
                prompt: text.prompt.into(),
                reply: text.reply.into(),
                status: None,
                tab: text.tab,
                shared_page: text.shared_page,
                pdf_name: text.pdf_name.map(Into::into),
                prompt_image: decode(turn.prompt_png)?,
                image: decode(turn.reply_png)?,
                applied: None,
                ui: text.ui.and_then(AssistantUi::validate),
            },
            // Old proposals are not valid for the current note.
            proposal: None,
        })
    }
}

fn finish_turn(turns: &mut [Turn], status: Option<&'static str>) -> Option<&'static str> {
    if let Some(turn) = turns.last_mut() {
        turn.content.status = status;
        if status.is_some() {
            turn.content.ui = None;
        }
        Some(status.unwrap_or("回复已完成"))
    } else {
        status
    }
}

#[test]
fn missing_turn_does_not_report_completion() {
    assert_eq!(finish_turn(&mut [], None), None);
    assert_eq!(
        finish_turn(&mut [], Some("已停止生成。")),
        Some("已停止生成。")
    );
}

#[test]
fn restored_turn_keeps_content_without_replaying_actions() {
    let target = NoteTarget::for_test();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let image = GeneratedImage::from_png(png.into_inner()).unwrap();
    let turn = Turn {
        content: TurnContent {
            prompt: "请总结".into(),
            reply: "这是摘要。".into(),
            status: None,
            tab: Tab::Notes,
            shared_page: true,
            pdf_name: Some("notes.pdf".into()),
            prompt_image: Some(image.clone()),
            image: Some(image.clone()),
            applied: None,
            ui: None,
        },
        proposal: Some((Action::RenderNote {}, target)),
    };
    let snapshot = turn.content.clone();
    assert!(Arc::ptr_eq(
        &snapshot.prompt_image.as_ref().unwrap().bytes,
        &image.bytes,
    ));
    assert!(Arc::ptr_eq(
        &snapshot.image.as_ref().unwrap().bytes,
        &image.bytes
    ));
    let archived = snapshot.archive().unwrap();
    assert_eq!(
        archived.text,
        r#"{"prompt":"请总结","reply":"这是摘要。","tab":"Notes","shared_page":true,"pdf_name":"notes.pdf"}"#,
    );
    let restored = Turn::from_archive(archived).unwrap();
    assert_eq!(restored.content.prompt.as_ref(), "请总结");
    assert_eq!(restored.content.reply.as_ref(), "这是摘要。");
    assert!(restored.content.shared_page);
    assert_eq!(restored.content.pdf_name.as_deref(), Some("notes.pdf"));
    assert!(restored.content.prompt_image.as_ref() == Some(&image));
    assert!(restored.content.image.as_ref() == Some(&image));
    assert!(restored.proposal.is_none());
}

#[test]
fn cards_restore_only_if_valid_and_stop_keeps_the_text() {
    let mut turn = Turn::from_archive(Conversation {
        text: r#"{"prompt":"compare","reply":"A or B","tab":"Notes","shared_page":false,"pdf_name":null,"ui":{"type":"comparison","title":"Options","items":[{"label":"A","detail":"Fast"},{"label":"B","detail":"Cheap"}]}}"#.into(),
        prompt_png: None,
        reply_png: None,
    }).unwrap();
    assert!(turn.content.ui.is_some());
    let mut invalid = turn.content.archive().unwrap();
    invalid.text = invalid.text.replace("Options", "");
    let restored = Turn::from_archive(invalid).unwrap();
    assert!(restored.content.ui.is_none());
    assert_eq!(restored.content.reply.as_str(), "A or B");
    finish_turn(std::slice::from_mut(&mut turn), Some("stopped"));
    assert!(turn.content.ui.is_none());
    assert_eq!(turn.content.reply.as_str(), "A or B");
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SendMode {
    Chat,
    Image(ImageRatio),
}

fn action_requires_confirmation(action: &Action, text_only: bool) -> bool {
    match action {
        Action::WriteNote { replace, .. } => *replace || text_only,
        Action::RenderNote {} => false,
    }
}

#[test]
fn text_append_and_replace_require_confirmation() {
    let append = Action::WriteNote {
        markdown: "新段落".into(),
        replace: false,
        preview: false,
    };
    let replace = Action::WriteNote {
        markdown: "重写正文".into(),
        replace: true,
        preview: true,
    };
    assert!(action_requires_confirmation(&append, true));
    assert!(action_requires_confirmation(&replace, true));
    assert!(!action_requires_confirmation(&Action::RenderNote {}, true));
    assert!(!action_requires_confirmation(&append, false));
    assert!(action_requires_confirmation(&replace, false));
}

fn accumulate_reply(reply: &mut String, update: ReplyUpdate) {
    match update {
        ReplyUpdate::Delta(delta) => reply.push_str(&delta),
        ReplyUpdate::NoteSearchReset => reply.clear(),
    }
}

#[test]
fn note_search_reset_removes_provisional_reply_and_card() {
    let mut reply = String::new();
    accumulate_reply(&mut reply, ReplyUpdate::Delta(concat!(
        "Temporary text\n<workspace-ui version=\"1\">\n",
        r#"{"type":"comparison","title":"Choices","items":[{"label":"A","detail":"Fast"},{"label":"B","detail":"Cheap"}]}"#,
        "\n</workspace-ui>",
    ).into()));
    assert!(assistant::parse_reply(&reply).ui.is_some());
    accumulate_reply(&mut reply, ReplyUpdate::NoteSearchReset);
    let reset = assistant::parse_reply(&reply);
    assert!(reset.markdown.is_empty() && reset.ui.is_none());
    accumulate_reply(&mut reply, ReplyUpdate::Delta("Final answer".into()));
    let updated = assistant::parse_reply(&reply);
    assert_eq!(updated.markdown, "Final answer");
    assert!(updated.ui.is_none());
}

fn context_history(turns: &[Turn], tab: Tab) -> Vec<(SharedString, SharedString)> {
    let mut history: Vec<_> = turns
        .iter()
        .rev()
        .map(|turn| &turn.content)
        .filter(|turn| {
            turn.tab == tab
                && turn.status.is_none()
                && !turn.shared_page
                && turn.pdf_name.is_none()
                && turn.prompt_image.is_none()
                && !turn.reply.is_empty()
        })
        .take(CONTEXT_TURNS)
        .map(|turn| (turn.prompt.clone(), turn.reply.clone()))
        .collect();
    history.reverse();
    history
}

#[test]
fn context_history_keeps_latest_eligible_turns_in_order() {
    let plain = TurnContent {
        prompt: "older question".into(),
        reply: "older reply".into(),
        status: None,
        tab: Tab::Notes,
        shared_page: false,
        pdf_name: None,
        prompt_image: None,
        image: None,
        applied: None,
        ui: None,
    };
    let excluded = TurnContent {
        prompt: "excluded question".into(),
        ..plain.clone()
    };
    let turns: Vec<_> = std::iter::repeat_n(plain.clone(), CONTEXT_TURNS)
        .chain([
            TurnContent {
                shared_page: true,
                ..excluded.clone()
            },
            TurnContent {
                pdf_name: Some("synthetic.pdf".into()),
                ..excluded.clone()
            },
            TurnContent {
                status: Some("stopped"),
                ..excluded
            },
            TurnContent {
                prompt: "latest question".into(),
                reply: "latest reply".into(),
                ..plain
            },
        ])
        .map(|content| Turn {
            content,
            proposal: None,
        })
        .collect();
    let history = context_history(&turns, Tab::Notes);
    assert_eq!(history.len(), CONTEXT_TURNS);
    assert!(
        history[..CONTEXT_TURNS - 1]
            .iter()
            .all(|(prompt, reply)| prompt == "older question" && reply == "older reply")
    );
    let (prompt, reply) = history.last().unwrap();
    assert_eq!(prompt, "latest question");
    assert_eq!(reply, "latest reply");
}

#[derive(Clone, Copy)]
pub(super) struct Requests {
    account: Account,
    scope: Stored<Option<Arc<str>>>,
    browser: Signal<bool>,
    task: Stored<Option<Spawned<()>>>,
    pub(super) history: History,
    pub(super) composer: Composer,
    pub(super) notes: NoteAssistant,
    pub(super) owner: Owner,
    pub(super) busy: Signal<bool>,
    pub(super) at_end: Signal<bool>,
}

impl Requests {
    pub(super) fn new(
        account: Account,
        scope: Option<Arc<str>>,
        browser: Signal<bool>,
        notes: NoteAssistant,
        owner: Owner,
        history: History,
        composer: Composer,
    ) -> Self {
        Self {
            account,
            scope: stored(scope),
            browser,
            task: stored(None),
            history,
            composer,
            notes,
            owner,
            busy: signal(false),
            at_end: signal(true),
        }
    }

    pub(super) fn active_tab(self) -> Tab {
        match self.browser.get() {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            true => Tab::Browser,
            _ => Tab::Notes,
        }
    }

    pub(super) fn load_history(self) {
        let History {
            turns,
            loading,
            error: history_error,
            ..
        } = self.history;
        if let Some(scope) = self.scope.get() {
            effect(move || {
                let scope = scope.clone();
                spawn(async move {
                    let result = network(async move {
                        local_db::open()
                            .await?
                            .turns(&scope)
                            .await
                            .map_err(|_| Error::LocalNotes)?
                            .into_iter()
                            .map(Turn::from_archive)
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .await;
                    match result {
                        Ok(history) => turns.set(history),
                        Err(_) => {
                            let message = "无法读取本机对话记录。请重开 Workspace 后重试。";
                            history_error.set(Some(message));
                            announce_for_accessibility(message);
                        }
                    }
                    loading.set(false);
                });
            });
        }
    }

    fn follow(self) {
        let thread = self.history.thread;
        if self.at_end.get_untracked() {
            after_render(move || thread.scroll_to_end(false));
        }
    }

    fn restore_attachment(self) {
        let draft = self.composer.draft;
        let Some((image, prompt)) = self.history.turns.with_untracked(|turns| {
            let turn = &turns.last()?.content;
            (turn.prompt_image.is_some() || turn.pdf_name.is_some())
                .then(|| (turn.prompt_image.clone(), turn.prompt.clone()))
        }) else {
            return;
        };
        if let Some(image) = image {
            self.composer.image.set(Some(image));
        }
        if draft.with_untracked(String::is_empty) {
            draft.set(prompt.to_string());
        }
    }

    fn finish(self, status: Option<&'static str>) {
        let mut message = None;
        self.history
            .turns
            .update(|turns| message = finish_turn(turns, status));
        self.busy.set(false);
        self.follow();
        if let Some(message) = message {
            announce_for_accessibility(message);
        } else {
            log::warn!("Assistant reply finished without a turn");
        }
    }

    pub(super) fn apply(self, index: usize) {
        let turns = self.history.turns;
        if turns.with_untracked(|turns| turns[index].proposal.is_none()) {
            return;
        }
        let mut proposal = None;
        turns.update(|turns| proposal = turns[index].proposal.take());
        if let Some((action, target)) = proposal {
            let message = self.notes.apply(target, action);
            announce_for_accessibility(message);
            turns.update(|turns| turns[index].content.applied = Some(message));
            self.follow();
        }
    }

    pub(super) fn stop(self) {
        if let Some(task) = self.task.replace(None) {
            task.cancel();
        }
        self.restore_attachment();
        self.finish(Some("已停止生成。"));
    }

    pub(super) fn send(self, mode: SendMode) {
        let History {
            turns,
            loading,
            error: history_error,
            ..
        } = self.history;
        let Composer {
            draft,
            pdf,
            image: pending_image,
            error: composer_error,
            picking,
        } = self.composer;
        let busy = self.busy;
        if busy.get_untracked() || loading.get_untracked() || picking.get_untracked() {
            return;
        }
        let tab = self.active_tab();
        let attachment = pdf.get_untracked();
        let prompt_image = pending_image.get_untracked();
        if attachment.is_some()
            && (mode != SendMode::Chat || tab != Tab::Notes || prompt_image.is_some())
        {
            return;
        }
        let prompt = draft.with_untracked(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| SharedString::from(Arc::<str>::from(trimmed)))
        });
        let prompt = match prompt {
            Some(prompt) => prompt,
            None if matches!(mode, SendMode::Image(_)) => return,
            None if prompt_image.is_some() => "请查看这张图片。".into(),
            None if attachment.is_some() => "请用 Markdown 总结这份 PDF。".into(),
            None => return,
        };
        let session = self.account.assistant_session();
        let target = self.notes.target();
        let current_note = if session.is_some()
            && mode == SendMode::Chat
            && tab == Tab::Notes
            && attachment.is_none()
            && prompt_image.is_none()
        {
            self.notes.current_note(target)
        } else {
            None
        };
        let history = if mode == SendMode::Chat {
            turns.with_untracked(|turns| context_history(turns, tab))
        } else {
            Vec::new()
        };
        turns.update(|turns| {
            turns.push(Turn {
                content: TurnContent {
                    prompt: prompt.clone(),
                    reply: SharedString::default(),
                    status: Some(match mode {
                        SendMode::Image(_) if prompt_image.is_some() => "正在修改图片…",
                        SendMode::Image(_) => "正在生成图片…",
                        _ if attachment.is_some() => "正在总结 PDF…",
                        _ => "正在等待回复…",
                    }),
                    tab,
                    shared_page: false,
                    pdf_name: attachment.as_ref().map(|pdf| pdf.name.clone().into()),
                    image: None,
                    prompt_image: prompt_image.clone(),
                    applied: None,
                    ui: None,
                },
                proposal: None,
            })
        });
        draft.set(String::new());
        if prompt_image.is_some() {
            pending_image.set(None);
        }
        composer_error.set(None);
        busy.set(true);
        self.at_end.set(true);
        self.follow();
        let scope = self.scope.get();
        let task = async move {
            let complete = async move || {
                if let Some(scope) = scope
                    && let Some(content) =
                        turns.with_untracked(|turns| turns.last().map(|turn| turn.content.clone()))
                {
                    let result = network(async move {
                        local_db::open()
                            .await?
                            .append_turn(&scope, content.archive()?)
                            .await
                            .map_err(|_| Error::LocalNotes)
                    })
                    .await;
                    if result.is_err() {
                        let message =
                            "这条对话未能保存到本机。关闭 Workspace 前请复制需要保留的内容。";
                        history_error.set(Some(message));
                        announce_for_accessibility(message);
                    }
                }
                self.finish(None);
            };
            let Some((api, token)) = session else {
                self.restore_attachment();
                if matches!(mode, SendMode::Image(_)) && draft.with_untracked(String::is_empty) {
                    draft.set(prompt.to_string());
                }
                self.finish(Some(assistant::Error::SignIn.message()));
                return;
            };
            if let SendMode::Image(ratio) = mode {
                let request_prompt = prompt.clone();
                let result = network(async move {
                    Ok(assistant::generate(
                        (&api, &token),
                        &request_prompt,
                        ratio,
                        prompt_image.as_ref(),
                    )
                    .await)
                })
                .await
                .unwrap_or(Err(assistant::Error::Network));
                match result {
                    Ok(image) => {
                        turns.update(|turns| {
                            if let Some(turn) = turns.last_mut() {
                                turn.content.image = Some(image);
                            }
                        });
                        complete().await;
                    }
                    Err(error) => {
                        self.restore_attachment();
                        if draft.with_untracked(String::is_empty) {
                            draft.set(prompt.to_string());
                        }
                        self.finish(Some(error.message()));
                    }
                }
                return;
            }
            let (tx, mut rx) = tokio::sync::mpsc::channel(32);
            let is_pdf = attachment.is_some();
            let text_only = !is_pdf && prompt_image.is_none();
            let network = network(async move {
                let mut messages = Vec::with_capacity(history.len() * 2 + 1);
                for (question, reply) in &history {
                    messages.push(Message {
                        role: assistant::Role::User,
                        content: question,
                        image: None,
                    });
                    messages.push(Message {
                        role: assistant::Role::Assistant,
                        content: reply,
                        image: None,
                    });
                }
                messages.push(Message {
                    role: assistant::Role::User,
                    content: &prompt,
                    image: prompt_image.as_ref(),
                });
                Ok(assistant::stream(
                    (&api, &token),
                    tab,
                    &messages,
                    attachment.as_ref(),
                    current_note,
                    tx,
                )
                .await)
            });
            let receive = async {
                let mut reply = String::new();
                while let Some(update) = rx.recv().await {
                    accumulate_reply(&mut reply, update);
                    while let Ok(update) = rx.try_recv() {
                        accumulate_reply(&mut reply, update);
                    }
                    turns.update(|turns| {
                        if let Some(turn) = turns.last_mut() {
                            if text_only {
                                let parsed = assistant::parse_reply(&reply);
                                turn.content.reply = parsed.markdown.into();
                                turn.content.ui = parsed.ui;
                            } else {
                                turn.content.reply = Arc::<str>::from(reply.as_str()).into();
                            }
                            turn.content.status = None;
                        }
                    });
                    self.follow();
                }
                is_pdf.then_some(reply)
            };
            let (result, pdf_reply) = tokio::join!(network, receive);
            match result.unwrap_or(Err(assistant::Error::Network)) {
                Ok(action) => {
                    let Some(index) = turns.with_untracked(|turns| turns.len().checked_sub(1))
                    else {
                        self.finish(None);
                        return;
                    };
                    if let Some(markdown) = pdf_reply {
                        pdf.set(None);
                        turns.update(|turns| {
                            let turn = &mut turns[index];
                            turn.proposal = Some((
                                Action::WriteNote {
                                    markdown,
                                    replace: false,
                                    preview: false,
                                },
                                target,
                            ));
                        });
                    } else if let Some(action) = action.filter(|_| tab == Tab::Notes) {
                        let needs_confirmation = action_requires_confirmation(&action, text_only);
                        turns.update(|turns| {
                            turns[index].content.ui = None;
                            turns[index].proposal = Some((action, target));
                        });
                        if !needs_confirmation && self.active_tab() == tab {
                            self.apply(index);
                        }
                    }
                    complete().await;
                }
                Err(error) => {
                    self.restore_attachment();
                    self.finish(Some(error.message()));
                }
            }
        };
        self.task.replace(Some(self.owner.run(move || spawn(task))));
    }
}
