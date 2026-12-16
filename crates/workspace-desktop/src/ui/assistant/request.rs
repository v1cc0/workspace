use std::sync::Arc;

use nsh_core::{
    element::{Spawned, after_render, announce_for_accessibility},
    prelude::*,
};

use super::{Composer, History};
use crate::{
    account::Account,
    assistant::{self, Action, GeneratedImage, ImageRatio, Message, Tab},
    local_db::{self, Conversation},
    session::{Error, network},
    ui::notes::NoteAssistant,
};

// shortcut: send the latest 12 completed turns, revisit if longer conversations need a summary.
const CONTEXT_TURNS: usize = workspace_protocol::model::HISTORY_TURNS;

#[derive(Clone, PartialEq)]
pub(super) struct Turn {
    pub(super) prompt: SharedString,
    pub(super) reply: SharedString,
    pub(super) status: Option<&'static str>,
    tab: Tab,
    pub(super) shared_page: bool,
    pub(super) pdf_name: Option<SharedString>,
    prompt_image: Option<GeneratedImage>,
    pub(super) image: Option<GeneratedImage>,
    pub(super) proposal: Option<(Action, (u64, u64))>,
    pub(super) applied: Option<&'static str>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TurnText {
    prompt: String,
    reply: String,
    tab: Tab,
    // Preserve the marker so archived page-sharing turns stay out of model context.
    shared_page: bool,
    pdf_name: Option<String>,
}

impl Turn {
    fn archive(self) -> Result<Conversation, Error> {
        let text = TurnText {
            prompt: self.prompt.to_string(),
            reply: self.reply.to_string(),
            tab: self.tab,
            shared_page: self.shared_page,
            pdf_name: self.pdf_name.map(|name| name.to_string()),
        };
        Ok(Conversation {
            text: serde_json::to_string(&text).map_err(|_| Error::LocalNotes)?,
            prompt_png: self.prompt_image.map(|image| image.bytes.to_vec()),
            reply_png: self.image.map(|image| image.bytes.to_vec()),
        })
    }

    fn from_archive(turn: Conversation) -> Result<Self, Error> {
        let text: TurnText = serde_json::from_str(&turn.text).map_err(|_| Error::LocalNotes)?;
        let decode = |bytes: Option<Vec<u8>>| {
            bytes
                .map(GeneratedImage::from_png)
                .transpose()
                .map_err(|_| Error::LocalNotes)
        };
        Ok(Self {
            prompt: text.prompt.into(),
            reply: text.reply.into(),
            status: None,
            tab: text.tab,
            shared_page: text.shared_page,
            pdf_name: text.pdf_name.map(Into::into),
            prompt_image: decode(turn.prompt_png)?,
            image: decode(turn.reply_png)?,
            // Old proposals are not valid for the current note.
            proposal: None,
            applied: None,
        })
    }
}

fn finish_turn(turns: &mut [Turn], status: Option<&'static str>) -> Option<&'static str> {
    if let Some(turn) = turns.last_mut() {
        turn.status = status;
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
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let image = GeneratedImage::from_png(png.into_inner()).unwrap();
    let turn = Turn {
        prompt: "请总结".into(),
        reply: "这是摘要。".into(),
        status: None,
        tab: Tab::Notes,
        shared_page: false,
        pdf_name: Some("notes.pdf".into()),
        prompt_image: None,
        image: Some(image.clone()),
        proposal: Some((Action::RenderNote {}, (0, 0))),
        applied: None,
    };
    let restored = Turn::from_archive(turn.archive().unwrap()).unwrap();
    assert_eq!(restored.prompt.as_ref(), "请总结");
    assert_eq!(restored.reply.as_ref(), "这是摘要。");
    assert_eq!(restored.pdf_name.as_deref(), Some("notes.pdf"));
    assert!(restored.image.as_ref() == Some(&image));
    assert!(restored.proposal.is_none());
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SendMode {
    Chat,
    Image(ImageRatio),
}

fn context_history(turns: &[Turn], tab: Tab) -> Vec<(SharedString, SharedString)> {
    let mut history: Vec<_> = turns
        .iter()
        .rev()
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
    let plain = Turn {
        prompt: "older question".into(),
        reply: "older reply".into(),
        status: None,
        tab: Tab::Notes,
        shared_page: false,
        pdf_name: None,
        prompt_image: None,
        image: None,
        proposal: None,
        applied: None,
    };
    let mut turns = vec![plain.clone(); CONTEXT_TURNS];
    let excluded = Turn {
        prompt: "excluded question".into(),
        ..plain.clone()
    };
    turns.extend([
        Turn {
            shared_page: true,
            ..excluded.clone()
        },
        Turn {
            pdf_name: Some("synthetic.pdf".into()),
            ..excluded.clone()
        },
        Turn {
            status: Some("stopped"),
            ..excluded
        },
        Turn {
            prompt: "latest question".into(),
            reply: "latest reply".into(),
            ..plain
        },
    ]);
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
            let turn = turns.last()?;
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
            turns.update(|turns| turns[index].applied = Some(message));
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
        let history = turns.with_untracked(|turns| context_history(turns, tab));
        turns.update(|turns| {
            turns.push(Turn {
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
                proposal: None,
                applied: None,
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
                    && let Some(turn) = turns.with_untracked(|turns| turns.last().cloned())
                {
                    let result = network(async move {
                        local_db::open()
                            .await?
                            .append_turn(&scope, turn.archive()?)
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
                                turn.image = Some(image);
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
            let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(32);
            let is_pdf = attachment.is_some();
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
                Ok(
                    assistant::stream((&api, &token), tab, &messages, attachment.as_ref(), tx)
                        .await,
                )
            });
            let receive = async {
                let mut reply = String::new();
                while let Some(delta) = rx.recv().await {
                    reply.push_str(&delta);
                    while let Ok(delta) = rx.try_recv() {
                        reply.push_str(&delta);
                    }
                    turns.update(|turns| {
                        if let Some(turn) = turns.last_mut() {
                            turn.reply = Arc::<str>::from(reply.as_str()).into();
                            turn.status = None;
                        }
                    });
                    self.follow();
                }
            };
            let (result, ()) = tokio::join!(network, receive);
            match result.unwrap_or(Err(assistant::Error::Network)) {
                Ok(action) => {
                    let Some(index) = turns.with_untracked(|turns| turns.len().checked_sub(1))
                    else {
                        self.finish(None);
                        return;
                    };
                    if is_pdf {
                        pdf.set(None);
                        turns.update(|turns| {
                            let turn = &mut turns[index];
                            turn.proposal = Some((
                                Action::WriteNote {
                                    markdown: turn.reply.to_string(),
                                    replace: false,
                                    preview: false,
                                },
                                target,
                            ));
                        });
                    } else if let Some(action) = action.filter(|_| tab == Tab::Notes) {
                        let needs_confirmation = match action {
                            Action::WriteNote { replace, .. } => replace,
                            _ => false,
                        };
                        turns.update(|turns| turns[index].proposal = Some((action, target)));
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
