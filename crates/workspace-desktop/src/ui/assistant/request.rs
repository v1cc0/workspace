use std::sync::Arc;

use nsh_core::{
    element::{Spawned, after_render, announce_for_accessibility},
    prelude::*,
};
use workspace_protocol::model::{ConversationPair, HISTORY_PAIRS, bounded_history};

use super::{Composer, History};
use crate::{
    account::Account,
    assistant::{self, Action, AssistantUi, GeneratedImage, ImageRatio, Message, ReplyUpdate, Tab},
    local_db::{self, Conversation},
    session::{Error, network},
    ui::notes::{NoteAssistant, NoteTarget},
};

#[derive(Clone, PartialEq)]
pub(super) struct Turn {
    // Rendering and archiving can snapshot the content without copying the pending action.
    pub(super) content: TurnContent,
    pub(super) proposal: Option<(Action, NoteTarget)>,
    replay: Option<ConversationPair>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replay: Option<ConversationPair>,
}

impl TurnContent {
    fn archive(&self, replay: Option<ConversationPair>) -> Result<Conversation, Error> {
        let text = TurnText {
            prompt: self.prompt.as_str(),
            reply: self.reply.as_str(),
            tab: self.tab,
            shared_page: self.shared_page,
            pdf_name: self.pdf_name.as_deref(),
            ui: self.ui.clone(),
            replay,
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
        let replay = if !text.shared_page
            && text.pdf_name.is_none()
            && turn.prompt_png.is_none()
            && turn.reply_png.is_none()
        {
            text.replay
        } else {
            None
        };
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
            replay,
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
        replay: None,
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
    let archived = snapshot.archive(None).unwrap();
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
    let mut invalid = turn.content.archive(None).unwrap();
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

fn replay_text(source: &str) -> Option<String> {
    use markdown::mdast::Node;

    fn collect(node: &Node, output: &mut String) -> Option<()> {
        match node {
            Node::Text(text) => output.push_str(&text.value),
            Node::InlineCode(text) => output.push_str(&text.value),
            Node::Break(_) => output.push('\n'),
            Node::Html(_) => return None,
            Node::Image(_) | Node::ImageReference(_) | Node::Code(_) => {}
            node => {
                if let Some(children) = node.children() {
                    for child in children {
                        collect(child, output)?;
                    }
                }
                if matches!(
                    node,
                    Node::Heading(_) | Node::Paragraph(_) | Node::TableCell(_)
                ) {
                    output.push('\n');
                }
            }
        }
        Some(())
    }

    let tree = markdown::to_mdast(source, &markdown::ParseOptions::gfm()).ok()?;
    let mut text = String::new();
    collect(&tree, &mut text)?;
    let text = text.trim();
    (!text.is_empty() && !text.contains('<') && !text.contains("data:")).then(|| text.to_owned())
}

fn replay_pair(content: &TurnContent, eligible: bool) -> Option<ConversationPair> {
    if !eligible
        || content.status.is_some()
        || content.shared_page
        || content.pdf_name.is_some()
        || content.prompt_image.is_some()
        || content.image.is_some()
    {
        return None;
    }
    bounded_history(vec![ConversationPair {
        user: replay_text(&content.prompt)?,
        assistant: replay_text(&content.reply)?,
    }])
    .pop()
}

fn context_history(turns: &[Turn], tab: Tab) -> Vec<ConversationPair> {
    let mut history: Vec<_> = turns
        .iter()
        .rev()
        .filter(|turn| turn.content.tab == tab && turn.content.status.is_none())
        .filter_map(|turn| turn.replay.clone())
        .take(HISTORY_PAIRS)
        .collect();
    history.reverse();
    bounded_history(history)
}

#[tokio::test]
async fn archive_reopens_with_only_completed_plain_pairs_in_the_exact_scope() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("workspace.db");
    let key = [32; 32];
    let db = local_db::Database::open(&path, key, local_db::Database::lock(&path)?).await?;
    let api = crate::session::Api::new("http://127.0.0.1:32001").unwrap();
    let other_origin = crate::session::Api::new("http://127.0.0.1:32002").unwrap();
    let scope = api.notes_scope(1);
    let other_account = api.notes_scope(2);
    let other_origin = other_origin.notes_scope(1);
    let legacy = Conversation {
        text: r#"{"prompt":"legacy","reply":"unknown","tab":"Notes","shared_page":false,"pdf_name":null}"#.into(),
        prompt_png: None,
        reply_png: None,
    };
    let mut normal = Turn::from_archive(Conversation {
        text: legacy.text.clone(),
        prompt_png: None,
        reply_png: None,
    })
    .unwrap()
    .content;
    db.append_turn(&scope, legacy).await?;
    normal.reply =
        "**A**, [B](https://private.invalid/token) or C🙂 ![secret](data:image/png;base64,abc)"
            .into();
    normal.prompt = "Which option?".into();
    assert!(replay_pair(&normal, false).is_none());
    for excluded in [
        TurnContent {
            pdf_name: Some("secret.pdf".into()),
            ..normal.clone()
        },
        TurnContent {
            shared_page: true,
            ..normal.clone()
        },
        TurnContent {
            reply: "<div>private HTML</div>".into(),
            ..normal.clone()
        },
        TurnContent {
            status: Some("stopped"),
            ..normal.clone()
        },
    ] {
        assert!(replay_pair(&excluded, true).is_none());
    }
    db.append_turn(&scope, normal.archive(None).unwrap())
        .await?;
    for (scope, reply) in [
        (&scope, normal.reply.clone()),
        (&other_account, "other account".into()),
        (&other_origin, "other origin".into()),
    ] {
        normal.reply = reply;
        db.append_turn(scope, normal.archive(replay_pair(&normal, true)).unwrap())
            .await?;
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        normal.tab = Tab::Browser;
        normal.reply = "browser reply".into();
        db.append_turn(&scope, normal.archive(replay_pair(&normal, true)).unwrap())
            .await?;
    }
    drop(db);
    let db = local_db::Database::open(&path, key, local_db::Database::lock(&path)?).await?;
    let turns = db
        .turns(&scope)
        .await?
        .into_iter()
        .map(Turn::from_archive)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(turns[0].replay.is_none());
    let notes = context_history(&turns, Tab::Notes);
    assert_eq!(
        notes,
        [ConversationPair {
            user: "Which option?".into(),
            assistant: "A, B or C🙂".into()
        }]
    );
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    assert_eq!(
        context_history(&turns, Tab::Browser)[0].assistant,
        "browser reply"
    );
    Ok(())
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
    committing: Signal<bool>,
    includes_browser_context: Stored<bool>,
    archive_loaded: Signal<bool>,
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
            committing: signal(false),
            includes_browser_context: stored(false),
            archive_loaded: signal(false),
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
                        Ok(history) => {
                            turns.set(history);
                            self.archive_loaded.set(true);
                        }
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
            self.composer
                .browser_context
                .set(self.includes_browser_context.get());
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
        if self.committing.get_untracked() {
            return;
        }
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
            browser_context,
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
        let scope = self.scope.get();
        let verified_scope = self.account.verified_conversation_scope();
        let replay_verified =
            session.is_some() && scope.is_some() && scope.as_deref() == verified_scope.as_deref();
        let mut history = if replay_verified
            && self.archive_loaded.get_untracked()
            && mode == SendMode::Chat
            && attachment.is_none()
        {
            turns.with_untracked(|turns| context_history(turns, tab))
        } else {
            Vec::new()
        };
        let index = turns.with_untracked(Vec::len);
        let includes_browser_context = browser_context.get_untracked();
        self.includes_browser_context
            .replace(includes_browser_context);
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
                replay: None,
            })
        });
        draft.set(String::new());
        browser_context.set(false);
        if prompt_image.is_some() {
            pending_image.set(None);
        }
        composer_error.set(None);
        busy.set(true);
        self.at_end.set(true);
        self.follow();
        let task = async move {
            let Some((api, token)) = session else {
                self.restore_attachment();
                if matches!(mode, SendMode::Image(_)) && draft.with_untracked(String::is_empty) {
                    browser_context.set(includes_browser_context);
                    draft.set(prompt.to_string());
                }
                self.finish(Some(assistant::Error::SignIn.message()));
                return;
            };
            let current_token = token.clone();
            let current_session = || {
                self.account.has_session_token(&current_token)
                    && self.account.conversation_scope().as_deref() == scope.as_deref()
            };
            if !current_session() {
                self.finish(Some(assistant::Error::SignIn.message()));
                return;
            }
            if self.account.verified_conversation_scope().as_deref() != scope.as_deref() {
                history.clear();
            }
            let complete = async |eligible| {
                if let Some(scope) = scope.as_ref()
                    && let Some(content) = turns
                        .with_untracked(|turns| turns.get(index).map(|turn| turn.content.clone()))
                {
                    // Keep the next send behind this accepted turn's archive write.
                    self.committing.set(true);
                    let eligible = eligible
                        && replay_verified
                        && self.account.verified_conversation_scope().as_deref() == Some(scope);
                    let scope = scope.clone();
                    let result = network(async move {
                        let replay = replay_pair(&content, eligible);
                        local_db::open()
                            .await?
                            .append_turn(&scope, content.archive(replay.clone())?)
                            .await
                            .map_err(|_| Error::LocalNotes)?;
                        Ok(replay)
                    })
                    .await;
                    match result {
                        Ok(replay) => turns.update(|turns| turns[index].replay = replay),
                        Err(_) => {
                            let message =
                                "这条对话未能保存到本机。关闭 Workspace 前请复制需要保留的内容。";
                            history_error.set(Some(message));
                            announce_for_accessibility(message);
                        }
                    }
                    self.committing.set(false);
                }
                self.finish(None);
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
                if !current_session() {
                    self.finish(Some(assistant::Error::SignIn.message()));
                    return;
                }
                match result {
                    Ok(image) => {
                        turns.update(|turns| {
                            if let Some(turn) = turns.get_mut(index) {
                                turn.content.image = Some(image);
                            }
                        });
                        complete(false).await;
                    }
                    Err(error) => {
                        self.restore_attachment();
                        if draft.with_untracked(String::is_empty) {
                            browser_context.set(includes_browser_context);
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
                Ok(assistant::stream(
                    (&api, &token),
                    tab,
                    Message {
                        content: &prompt,
                        image: prompt_image.as_ref(),
                    },
                    history,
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
                    if !current_session() {
                        break;
                    }
                    turns.update(|turns| {
                        if let Some(turn) = turns.get_mut(index) {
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
                drop(rx);
                is_pdf.then_some(reply)
            };
            let (result, pdf_reply) = tokio::join!(network, receive);
            if !current_session() {
                self.finish(Some(assistant::Error::SignIn.message()));
                return;
            }
            match result.unwrap_or(Err(assistant::Error::Network)) {
                Ok(action) => {
                    let eligible = text_only && !includes_browser_context && action.is_none();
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
                    complete(eligible).await;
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
