use std::{future::Future, io, path::PathBuf, time::Duration};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use workspace_protocol::{Note, NoteText};

use nsh_base::alert_dialog;
use nsh_core::{
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
    prelude::*,
};

use super::{Diagnostic, Feedback};
use crate::{
    account::Account,
    atomic_file, note_file,
    note_outbox::{Draft, Outbox},
    session::{Error, network},
};

#[derive(Clone, PartialEq)]
struct CloudNote {
    id: String,
    revision: i64,
    saved: Option<NoteText>,
    pending: Option<NoteText>,
}

#[derive(Clone, Copy)]
pub(super) struct NoteFiles {
    pub draft: Signal<String>,
    pub title: Signal<String>,
    pub revision: Signal<u64>,
    pub busy: Signal<bool>,
    path: Signal<Option<PathBuf>>,
    saved: Signal<String>,
    baseline: Signal<NoteText>,
    error: Signal<Option<Diagnostic>>,
    cloud_error: Signal<Option<Error>>,
    cloud: Signal<Option<CloudNote>>,
    note_owner: Signal<Option<i64>>,
    outbox: Stored<Option<(i64, Outbox)>>,
    checked_outbox: Signal<Option<i64>>,
    local_text: Signal<Option<NoteText>>,
    account: Account,
    window_owner: Owner,
}

impl NoteFiles {
    pub fn new(draft: Signal<String>, account: Account) -> Self {
        let files = Self {
            draft,
            title: signal(String::new()),
            revision: signal(0),
            busy: signal(false),
            path: signal(None),
            saved: signal(draft.get_untracked()),
            baseline: signal(NoteText {
                title: String::new(),
                markdown: draft.get_untracked(),
            }),
            error: signal(None),
            cloud_error: signal(None),
            cloud: signal(None),
            note_owner: signal(None),
            outbox: stored(None),
            checked_outbox: signal(None),
            local_text: signal(None),
            account,
            window_owner: Owner::current(),
        };
        effect(move || {
            let user = files.account.notes_user();
            if user.is_some()
                && files.checked_outbox.get() != user
                && !files.busy.get()
                && files
                    .note_owner
                    .get()
                    .is_none_or(|owner| Some(owner) == user)
            {
                files.checked_outbox.set(user);
                files.run(files.recover(true));
            }
        });
        effect(move || {
            if files.busy.get() || !(files.needs_sync() || files.needs_checkpoint()) {
                return;
            }
            let delay = match files.cloud_error.get() {
                None => Duration::from_millis(650),
                Some(Error::Unavailable | Error::LocalNotes) => Duration::from_secs(5),
                _ if files.needs_checkpoint() => Duration::from_millis(650),
                _ => return,
            };
            let task = set_timeout(delay, move || files.run(files.sync()));
            cleanup(move || task.cancel());
        });
        files
    }

    pub fn run(self, operation: impl Future<Output = ()> + 'static) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        // The debounce effect is disposed as soon as busy changes. Keep the write with the window.
        self.window_owner.run(move || {
            spawn(async move {
                operation.await;
                // Closing the window disposes this signal before the operation returns.
                self.busy.try_set(false);
            });
        });
    }

    pub fn has_path(self) -> bool {
        self.path.with(Option::is_some)
    }

    pub fn can_export(self) -> bool {
        self.has_path() || self.account.notes_user().is_some() || self.note_owner.get().is_some()
    }

    pub fn change_title(self, title: &str) {
        self.title.set(title.to_owned());
        self.edited();
    }

    pub fn change_draft(self, text: &str) {
        self.draft.set(text.to_owned());
        self.edited();
    }

    fn edited(self) {
        if self.note_owner.get_untracked().is_none() {
            self.note_owner.set(self.account.notes_user());
        }
        if self.cloud_error.get_untracked() == Some(Error::NoteTooLarge) {
            self.cloud_error.set(None);
        }
    }

    fn current(self) -> NoteText {
        NoteText {
            title: self.title.get_untracked(),
            markdown: self.draft.get_untracked(),
        }
    }

    fn differs(self, text: &NoteText) -> bool {
        let title_changed = self.title.with(|title| title != &text.title);
        let body_changed = self.draft.with(|draft| draft != &text.markdown);
        title_changed || body_changed
    }

    fn dirty(self) -> bool {
        self.baseline.with(|saved| self.differs(saved))
    }

    fn needs_sync(self) -> bool {
        let owner = self.note_owner.get();
        let user = self.account.notes_user();
        if user.is_none() || (owner.is_some() && owner != user) {
            return false;
        }
        self.cloud.with(|state| match state {
            Some(note) => {
                note.pending.is_some() || note.saved.as_ref().is_none_or(|text| self.differs(text))
            }
            None => self.has_path() || self.dirty(),
        })
    }

    fn needs_checkpoint(self) -> bool {
        self.note_owner.get().is_some()
            && (self.dirty() || self.local_text.with(Option::is_some))
            && !self.checkpointed()
    }

    fn checkpointed(self) -> bool {
        self.local_text
            .with(|text| text.as_ref().is_some_and(|text| !self.differs(text)))
    }

    async fn outbox(self, user: i64) -> Result<Outbox, Error> {
        if let Some((owner, store)) = self.outbox.get()
            && owner == user
        {
            return Ok(store);
        }
        let (_, api, _) = self
            .account
            .notes_session()
            .filter(|(owner, _, _)| *owner == user)
            .ok_or(Error::Unavailable)?;
        let outbox = network(async move { Outbox::open(&api, user).await }).await?;
        self.outbox.replace(Some((user, outbox.clone())));
        Ok(outbox)
    }

    pub async fn recover(self, startup: bool) {
        let Some(user) = self.account.notes_user() else {
            return;
        };
        if !startup && !self.confirm_discard().await {
            return;
        }
        let previous = self.current();
        let result = async {
            let store = self.outbox(user).await?;
            let except = self.cloud.with_untracked(|note| {
                note.as_ref()
                    .map(|note| note.id.clone())
                    .unwrap_or_default()
            });
            network(async move { store.latest(except).await }).await
        }
        .await;
        match result {
            Ok(Some(draft))
                if self.account.notes_user() == Some(user)
                    && self.current() == previous
                    && (!startup || !untracked(|| self.dirty())) =>
            {
                self.restore_draft(user, draft);
            }
            Ok(None) if !startup => self.report(
                "没有其他待同步的笔记",
                "本地草稿库没有其他待传到服务器的笔记。",
                "如要查看服务器上的笔记，请选择「打开云端笔记」。",
            ),
            Err(error) if !startup => self.cloud_error.set(Some(error)),
            _ => {}
        }
    }

    fn restore_draft(self, user: i64, draft: Draft) {
        self.replace(
            draft.latest.clone(),
            None,
            Some(user),
            Some(CloudNote {
                id: draft.id,
                revision: draft.revision,
                saved: None,
                pending: draft.pending,
            }),
        );
        self.local_text.set(Some(draft.latest));
    }

    async fn checkpoint(
        self,
        outbox: &Outbox,
        id: String,
        revision: i64,
        pending: Option<NoteText>,
        latest: NoteText,
    ) -> Result<(), Error> {
        let store = outbox.clone();
        let draft = Draft {
            id,
            revision,
            pending,
            latest: latest.clone(),
        };
        network(async move { store.save(draft).await }).await?;
        self.local_text.set(Some(latest));
        Ok(())
    }

    async fn sync(self) {
        let session = self.account.notes_session();
        let Some(user) = self
            .note_owner
            .get_untracked()
            .or_else(|| session.as_ref().map(|(user, _, _)| *user))
        else {
            return;
        };
        if !untracked(|| self.needs_sync() || self.needs_checkpoint()) {
            return;
        }
        self.note_owner.set(Some(user));
        let current = self.current();
        let outbox = match self.outbox(user).await {
            Ok(outbox) => outbox,
            Err(error) => {
                self.cloud_error.set(Some(error));
                return;
            }
        };
        if self.cloud.with(Option::is_none) {
            let mut bytes = [0; 32];
            if getrandom::fill(&mut bytes).is_err() {
                self.cloud_error.set(Some(Error::Unavailable));
                return;
            }
            self.cloud.set(Some(CloudNote {
                id: URL_SAFE_NO_PAD.encode(bytes),
                revision: 0,
                saved: None,
                pending: None,
            }));
        }
        let session = session
            .filter(|(owner, _, _)| *owner == user && self.account.notes_user() == Some(user));
        if !current.valid()
            || session.is_none()
            || self.cloud_error.get_untracked() == Some(Error::NoteConflict)
        {
            let state = self.cloud.get_untracked().expect("active cloud note");
            if let Err(error) = self
                .checkpoint(
                    &outbox,
                    state.id,
                    state.revision,
                    state.pending,
                    current.clone(),
                )
                .await
            {
                self.cloud_error.set(Some(error));
            } else if !current.valid() {
                self.cloud_error.set(Some(Error::NoteTooLarge));
            }
            return;
        }
        let (_, api, token) = session.expect("confirmed session");
        self.cloud_error.set(None);
        // Resolve any unacknowledged write before sending the latest text.
        for _ in 0..2 {
            let current = self.current();
            if !current.valid() {
                // The next checkpoint preserves the newer text locally and reports the limit.
                return;
            }
            self.cloud.update(|state| {
                state
                    .as_mut()
                    .expect("active cloud note")
                    .pending
                    .get_or_insert_with(|| current.clone());
            });
            let (id, note) = self.cloud.with_untracked(|state| {
                let state = state.as_ref().expect("active cloud note");
                let text = state.pending.clone().expect("pending cloud write");
                (
                    state.id.clone(),
                    Note {
                        revision: state.revision,
                        text,
                    },
                )
            });
            if let Err(error) = self
                .checkpoint(
                    &outbox,
                    id.clone(),
                    note.revision,
                    Some(note.text.clone()),
                    current.clone(),
                )
                .await
            {
                self.cloud_error.set(Some(error));
                return;
            }
            if self.account.notes_user() != Some(user) {
                return;
            }
            let (worker, credential) = (api.clone(), token.clone());
            let target = id.clone();
            let result = network(async move {
                worker
                    .save_note(&credential, &target, &note)
                    .await
                    .map(|revision| (revision, note.text))
            })
            .await;
            match result {
                Ok((revision, text)) => {
                    let latest = self.current();
                    let done = text == latest;
                    let local = if done {
                        let store = outbox.clone();
                        network(async move { store.remove(id).await }).await
                    } else {
                        self.checkpoint(&outbox, id, revision, None, latest).await
                    };
                    if let Err(error) = local {
                        self.cloud_error.set(Some(error));
                        return;
                    }
                    self.cloud.update(|state| {
                        let state = state.as_mut().expect("active cloud note");
                        state.revision = revision;
                        state.pending = None;
                        state.saved = Some(text.clone());
                    });
                    self.baseline.set(text);
                    if done {
                        self.local_text.set(None);
                    }
                    if done || self.account.notes_user() != Some(user) {
                        return;
                    }
                }
                Err(error) => {
                    let state = self.cloud.get_untracked().expect("active cloud note");
                    let disk_result = if self.current() != current {
                        self.checkpoint(
                            &outbox,
                            state.id,
                            state.revision,
                            state.pending,
                            self.current(),
                        )
                        .await
                    } else {
                        Ok(())
                    };
                    self.cloud_error
                        .set(Some(disk_result.err().unwrap_or(error)));
                    return;
                }
            }
        }
    }

    pub fn feedback(self) -> Feedback {
        let owner = self.note_owner.get();
        let user = self.account.notes_user();
        let error = self.cloud_error.get().map(|error| {
            Diagnostic::new(
                "云端笔记未保存",
                match error {
                    Error::Unavailable => "暂时无法连接笔记服务器，草稿仍保留。",
                    _ => error.message(),
                },
                match error {
                    Error::NoteConflict => "先用「另存为 Markdown」保留草稿，再打开云端版本。",
                    Error::NoteTooLarge => "缩短标题或拆分正文后重试。",
                    Error::LocalNotes => "检查钥匙串、可用磁盘空间和是否已打开另一窗口，再保存。",
                    _ => "检查登录和网络后，选择「保存」重试。",
                },
            )
        });
        Feedback {
            message: if self.checkpointed() && (error.is_some() || owner != user) {
                "笔记已保存在本机 · 待同步"
            } else if owner.is_some() && owner != user {
                "登录此笔记所属账户后同步"
            } else if self.needs_sync() {
                if error.is_some() {
                    "云端笔记未保存"
                } else {
                    "正在保存到云端…"
                }
            } else if self
                .cloud
                .with(|note| note.as_ref().is_some_and(|note| note.saved.is_some()))
            {
                "笔记已保存到云端"
            } else if self.dirty() {
                "有未保存的修改"
            } else if self.has_path() {
                "笔记已保存到本地"
            } else {
                "草稿仅保留在此窗口"
            },
            error: self.error.get().or(error),
        }
    }

    pub async fn confirm_discard(self) -> bool {
        self.sync().await;
        !untracked(|| self.dirty() && !self.checkpointed())
            || alert_dialog()
                .title("放弃未保存的修改？")
                .description("选择继续编辑，可以返回并保存笔记。")
                .cancel("cancel", "继续编辑")
                .destructive("discard", "放弃修改")
                .close_on_escape(true)
                .show()
                .await
                .is_ok_and(|result| result.action.as_deref() == Some("discard"))
    }

    pub async fn open(self) {
        self.error.set(None);
        let Ok(directory) = note_file::directory() else {
            return self.report(
                "无法找到笔记目录",
                "无法解析当前工作目录。",
                "从可访问的工作目录重新启动 Workspace。",
            );
        };
        if !directory.is_dir() {
            return self.report(
                "无法打开 notes/",
                "当前工作目录中没有可用的 notes/ 目录。",
                "首次保存会创建该目录。若目录已存在，请检查访问权限。",
            );
        }
        let dialog = OpenDialog::files()
            .title("打开笔记")
            .directory(&directory)
            .filter(markdown());
        let path = match pick_paths(dialog).await {
            Ok(Some(paths)) => paths.into_iter().next(),
            Ok(None) => None,
            Err(_) => {
                return self.report(
                    "无法打开文件选择器",
                    "系统文件选择器没有返回结果。",
                    "确认桌面文件选择服务可用后重试。",
                );
            }
        };
        let Some(path) = path else { return };
        if note_file::validate_path(&path, &directory).is_err() {
            return self.report(
                "打开路径无效",
                "所选路径不在 notes/ 下，或文件名不是 .md。",
                "在 notes/ 目录中选择 .md 文件。",
            );
        }
        let text = match atomic_file::read(&path) {
            Ok(text) => text,
            Err(error) => {
                return self.report(
                    "无法读取笔记",
                    format!("读取文件失败（{:?}）", error.kind()),
                    "确认文件可访问且使用 UTF-8 编码。",
                );
            }
        };
        if self.confirm_discard().await {
            let title = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .filter(|c| !c.is_control())
                .take(workspace_protocol::NOTE_TITLE_LIMIT as usize)
                .collect();
            self.replace(
                NoteText {
                    title,
                    markdown: text,
                },
                Some(path),
                self.account.notes_user(),
                None,
            );
        }
    }

    fn replace(
        self,
        text: NoteText,
        path: Option<PathBuf>,
        owner: Option<i64>,
        cloud: Option<CloudNote>,
    ) {
        self.saved.set(text.markdown.clone());
        self.baseline.set(text.clone());
        self.path.set(path);
        self.title.set(text.title);
        self.draft.set(text.markdown);
        self.cloud.set(cloud);
        self.local_text.set(None);
        self.note_owner.set(owner);
        self.cloud_error.set(None);
        self.error.set(None);
        self.revision.update(|revision| *revision += 1);
    }

    pub async fn create(self) {
        if self.confirm_discard().await {
            self.replace(NoteText::default(), None, None, None);
        }
    }

    pub async fn open_cloud(self, owner: i64, id: String) {
        if !self.confirm_discard().await {
            return;
        }
        let Some((user, api, token)) = self
            .account
            .notes_session()
            .filter(|(user, _, _)| *user == owner)
        else {
            return;
        };
        let store = match self.outbox(user).await {
            Ok(store) => store,
            Err(error) => {
                self.cloud_error.set(Some(error));
                return;
            }
        };
        let key = id.clone();
        match network(async move { store.find(key).await }).await {
            Ok(Some(draft)) => {
                if self
                    .cloud
                    .with_untracked(|note| note.as_ref().is_some_and(|note| note.id == id))
                {
                    return;
                }
                if self.account.notes_user() == Some(user)
                    && self.confirm_discard().await
                    && self.account.notes_user() == Some(user)
                {
                    self.restore_draft(user, draft);
                }
                return;
            }
            Ok(None) => {}
            Err(error) => {
                self.cloud_error.set(Some(error));
                return;
            }
        }
        let key = id.clone();
        match network(async move { api.note(&token, &key).await }).await {
            Ok(note) if self.account.notes_user() == Some(user) => {
                if untracked(|| self.dirty()) && !self.confirm_discard().await {
                    return;
                }
                if self.account.notes_user() != Some(user) {
                    return;
                }
                self.replace(
                    note.text.clone(),
                    None,
                    Some(owner),
                    Some(CloudNote {
                        id,
                        revision: note.revision,
                        saved: Some(note.text),
                        pending: None,
                    }),
                );
            }
            Ok(_) => {}
            Err(_) => self.report(
                "无法打开云端笔记",
                "服务器未返回笔记。当前草稿仍保留。",
                "检查登录和网络后重新打开。",
            ),
        }
    }

    pub async fn save(self, copy: bool) {
        self.error.set(None);
        if !copy && self.account.notes_user().is_some() {
            self.sync().await;
            if !self.has_path() {
                return;
            }
        }
        let current = self.path.get_untracked();
        let replacing = current.is_some() && !copy;
        let path = if replacing {
            current.unwrap()
        } else {
            let Ok(directory) = note_file::directory().and_then(|dir| {
                std::fs::create_dir_all(&dir)?;
                Ok(dir)
            }) else {
                return self.report(
                    "无法创建 notes/ 目录",
                    "创建笔记目录失败。草稿仍保留。",
                    "检查当前工作目录是否可写，再保存。",
                );
            };
            let dialog = SaveDialog::new()
                .title("保存笔记")
                .directory(&directory)
                .file_name(self.title.with_untracked(|title| {
                    let name = title.trim().replace(['/', '\\'], "_");
                    if name.is_empty() {
                        "笔记.md".into()
                    } else {
                        format!("{name}.md")
                    }
                }))
                .filter(markdown());
            let path = match pick_save_path(dialog).await {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(_) => {
                    return self.report(
                        "无法打开保存对话框",
                        "系统保存对话框没有返回结果。草稿仍保留。",
                        "确认桌面文件选择服务可用后重试。",
                    );
                }
            };
            if note_file::validate_path(&path, &directory).is_err() {
                return self.report(
                    "保存路径无效",
                    "目标路径不在 notes/ 下，或文件名不是 .md。",
                    "在 notes/ 中填写以 .md 结尾的文件名。",
                );
            }
            path
        };
        let text = self.draft.get_untracked();
        let result = self.saved.with_untracked(|saved| {
            atomic_file::save(&path, &text, replacing.then_some(saved.as_str()))
        });
        match result {
            Ok(()) => {
                self.saved.set(text);
                self.path.set(Some(path));
                // Markdown exports contain the body only. A renamed title still needs cloud storage.
                self.baseline
                    .update(|baseline| baseline.markdown = self.draft.get_untracked());
                announce_for_accessibility("Markdown 已保存到本地");
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if replacing {
                    self.report(
                        "磁盘上的笔记已修改",
                        "为保留磁盘版本，已取消覆盖。",
                        "选择「另存为」保存副本。",
                    )
                } else {
                    self.report(
                        "文件名已存在",
                        "目标文件已经存在。草稿仍保留。",
                        "使用另一个文件名保存。",
                    )
                }
            }
            Err(error) => self.report(
                "无法保存笔记",
                format!("写入文件失败（{:?}）。草稿仍保留。", error.kind()),
                "检查 notes/ 目录的权限和磁盘空间，再保存。",
            ),
        }
    }

    fn report(
        self,
        summary: &'static str,
        detail: impl Into<std::borrow::Cow<'static, str>>,
        suggestion: &'static str,
    ) {
        self.error
            .set(Some(Diagnostic::new(summary, detail, suggestion)));
        announce_for_accessibility(summary);
    }
}

fn markdown() -> FileFilter {
    FileFilter::new("Markdown", ["md"])
}
