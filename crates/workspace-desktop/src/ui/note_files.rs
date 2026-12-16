use std::{future::Future, io, path::PathBuf, time::Duration};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use workspace_protocol::{Note, NotePage, NoteText};

use nsh_base::alert_dialog;
use nsh_core::{
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
    prelude::*,
};

use super::{Diagnostic, Feedback};
use crate::{
    account::Account,
    atomic_file, note_file,
    note_outbox::{Draft, Outbox, State},
    note_pdf,
    session::{Error, network},
};

#[derive(Clone, PartialEq)]
struct CloudNote {
    id: String,
    revision: i64,
    saved: Option<NoteText>,
    pending: Option<NoteText>,
    queued_import: bool,
}

impl CloudNote {
    fn pending_write(&mut self, current: &NoteText) -> Note {
        Note {
            revision: self.revision,
            text: self.pending.get_or_insert_with(|| current.clone()).clone(),
        }
    }
}

pub(super) enum RecoveryMode {
    Startup,
    Manual,
}

pub(super) enum SaveMode {
    Current,
    Copy,
}

#[derive(Clone, Copy)]
pub(super) struct NoteFiles {
    pub draft: Signal<String>,
    pub title: Signal<String>,
    pub revision: Signal<u64>,
    pub edit_revision: Signal<u64>,
    pub busy: Signal<bool>,
    pub deleting: Signal<bool>,
    path: Signal<Option<PathBuf>>,
    saved: Signal<String>,
    baseline: Signal<NoteText>,
    error: Signal<Option<Diagnostic>>,
    cloud_error: Signal<Option<Error>>,
    cloud: Signal<Option<CloudNote>>,
    note_owner: Signal<Option<i64>>,
    outbox: Stored<Option<(i64, Outbox)>>,
    checked_outbox: Signal<Option<i64>>,
    imports_pending: Signal<bool>,
    import_error: Signal<Option<Error>>,
    notice: Signal<Option<String>>,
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
            edit_revision: signal(0),
            busy: signal(false),
            deleting: signal(false),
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
            imports_pending: signal(true),
            import_error: signal(None),
            notice: signal(None),
            local_text: signal(None),
            account,
            window_owner: Owner::current(),
        };
        effect(move || {
            files.account.local_user();
            files.imports_pending.set(true);
            files.import_error.set(None);
            files.notice.set(None);
        });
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
                files.run(files.recover(RecoveryMode::Startup));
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
        set_interval(Duration::from_secs(2), move || {
            if files.imports_pending.get_untracked() && files.account.notes_user().is_some() {
                files.run(files.sync_imports());
            }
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

    pub fn report_notice(self, message: &str) {
        self.notice.set(Some(message.to_owned()));
        announce_for_accessibility(message);
    }

    pub fn change_draft(self, text: &str) {
        self.draft.set(text.to_owned());
        self.edited();
    }

    fn edited(self) {
        self.edit_revision.update(|revision| *revision += 1);
        self.notice.set(None);
        if self.note_owner.get_untracked().is_none() {
            self.note_owner.set(self.account.local_user());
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
        let api = self.account.local_api(user).ok_or(Error::Unavailable)?;
        if let Some((owner, store)) = self.outbox.get()
            && owner == user
        {
            return Ok(store);
        }
        let outbox = network(async move { Outbox::open(&api, user).await }).await?;
        if self.account.local_user() != Some(user) {
            return Err(Error::Unavailable);
        }
        self.outbox.replace(Some((user, outbox.clone())));
        Ok(outbox)
    }

    pub async fn recover(self, mode: RecoveryMode) {
        let Some(user) = self.account.local_user() else {
            return;
        };
        let manual = matches!(mode, RecoveryMode::Manual);
        if manual && !self.confirm_discard().await {
            return;
        }
        let previous = self.current();
        let result = async {
            let store = self.outbox(user).await?;
            let except = self.active_id(user).unwrap_or_default();
            network(async move { store.latest(except).await }).await
        }
        .await;
        match result {
            Ok(Some(draft))
                if self.account.local_user() == Some(user)
                    && self.current() == previous
                    && (manual || !untracked(|| self.dirty())) =>
            {
                self.restore_draft(user, draft);
            }
            Ok(None) if manual => self.report(
                "没有其他待同步的笔记",
                "本地草稿库没有其他待传到服务器的笔记。",
                "如要查看服务器上的笔记，请选择「打开云端笔记」。",
            ),
            Err(error) if manual => self.cloud_error.set(Some(error)),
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
                saved: (draft.state == State::Synced).then(|| draft.latest.clone()),
                pending: draft.pending,
                queued_import: draft.state == State::Import,
            }),
        );
        if draft.state != State::Synced {
            self.local_text.set(Some(draft.latest));
        }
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
        let queued = latest.valid()
            && self.cloud_error.get_untracked() != Some(Error::NoteConflict)
            && self
                .cloud
                .with_untracked(|note| note.as_ref().is_some_and(|note| note.queued_import));
        let draft = Draft {
            id,
            revision,
            pending,
            latest: latest.clone(),
            state: if queued { State::Import } else { State::Draft },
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
                queued_import: false,
            }));
        }
        let valid = current.valid();
        let session = session.filter(|(owner, _, _)| {
            *owner == user
                && self.account.notes_user() == Some(user)
                && valid
                && self.cloud_error.get_untracked() != Some(Error::NoteConflict)
        });
        let Some((_, api, token)) = session else {
            let Some(state) = self.cloud.get_untracked() else {
                return;
            };
            if let Err(error) = self
                .checkpoint(&outbox, state.id, state.revision, state.pending, current)
                .await
            {
                self.cloud_error.set(Some(error));
            } else if !valid {
                self.cloud_error.set(Some(Error::NoteTooLarge));
            }
            return;
        };
        self.cloud_error.set(None);
        // Resolve any unacknowledged write before sending the latest text.
        for _ in 0..2 {
            let current = self.current();
            if !current.valid() {
                // The next checkpoint preserves the newer text locally and reports the limit.
                return;
            }
            let mut write = None;
            self.cloud.update(|state| {
                write = state
                    .as_mut()
                    .map(|state| (state.id.clone(), state.pending_write(&current)));
            });
            let Some((id, note)) = write else {
                return;
            };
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
            if self.active_id(user).as_deref() != Some(id.as_str()) {
                return;
            }
            match result {
                Ok((revision, text)) => {
                    let latest = self.current();
                    let done = text == latest;
                    let local = if done {
                        let store = outbox.clone();
                        let synced = Draft::synced(id.clone(), revision, text.clone());
                        network(async move { store.save(synced).await }).await
                    } else {
                        self.checkpoint(&outbox, id.clone(), revision, None, latest)
                            .await
                    };
                    if self.active_id(user).as_deref() != Some(id.as_str()) {
                        return;
                    }
                    if let Err(error) = local {
                        self.cloud_error.set(Some(error));
                        return;
                    }
                    self.cloud.update(|state| {
                        if let Some(state) = state {
                            state.revision = revision;
                            state.pending = None;
                            state.queued_import &= !done;
                            state.saved = Some(text.clone());
                        }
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
                    let Some(state) = self.cloud.get_untracked() else {
                        return;
                    };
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
                    Error::Unavailable => "暂时无法连接笔记服务器。",
                    _ => error.message(),
                },
                match error {
                    Error::NoteConflict => "用「另存为 Markdown」保留草稿。当前版本不会自动合并。",
                    Error::NoteTooLarge => "缩短标题或拆分正文后重试。",
                    Error::LocalNotes => "检查钥匙串、可用磁盘空间和是否已打开另一窗口，再保存。",
                    _ => "检查登录和网络后，选择「保存」重试。",
                },
            )
        });
        Feedback {
            message: if let Some(notice) = self.notice.get() {
                notice.into()
            } else {
                (if self.checkpointed() && (error.is_some() || owner != user) {
                    "笔记已保存在本机 · 待同步"
                } else if owner.is_some() && owner == self.account.local_user() && user.is_none() {
                    "离线 · 当前修改尚未保存在本机"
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
                })
                .into()
            },
            error: self.error.get().or(error).or_else(|| {
                self.import_error.get().map(|error| {
                    Diagnostic::new(
                        "导入笔记尚未全部同步",
                        error.message(),
                        "笔记已保存在本机。连接恢复后会自动重试。",
                    )
                })
            }),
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
        let dialog = OpenDialog::files()
            .title("打开 Markdown 文件")
            .filter(markdown());
        let Some(path) = self.pick_file(dialog).await else {
            return;
        };
        if !markdown().matches(&path) {
            return self.report(
                "文件格式无效",
                "所选文件不是 Markdown 文件。",
                "选择扩展名为 .md 或 .markdown 的文件。",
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
        if self.confirm_discard().await && self.account.local_user().is_none() {
            let title = note_file::title(&path);
            self.replace(
                NoteText {
                    title,
                    markdown: text,
                },
                Some(path),
                None,
                None,
            );
        }
    }

    async fn pick_file(self, dialog: OpenDialog) -> Option<PathBuf> {
        match pick_paths(dialog).await {
            Ok(paths) => paths.and_then(|paths| paths.into_iter().next()),
            Err(_) => {
                self.report(
                    "无法打开文件选择器",
                    "系统没有返回选择结果。",
                    "确认桌面文件选择服务可用后重试。",
                );
                None
            }
        }
    }

    pub async fn import_directory(self) {
        let Some(user) = self.account.local_user() else {
            return;
        };
        self.error.set(None);
        let dialog = OpenDialog::folders()
            .title("选择 Markdown 文件所在目录")
            .button_label("导入并同步");
        let Some(directory) = self.pick_file(dialog).await else {
            return;
        };
        let result = async {
            let store = self.outbox(user).await?;
            self.notice.set(Some("正在导入 Markdown 文件…".into()));
            network(async move { store.import(directory).await }).await
        }
        .await;
        if self.account.local_user() != Some(user) {
            self.notice.set(None);
            return;
        }
        match result {
            Ok(summary) => {
                let message = if summary.added + summary.duplicates + summary.skipped == 0 {
                    "所选目录没有 Markdown 文件".into()
                } else {
                    format!(
                        "已导入 {} 篇 · 已存在 {} 篇 · 跳过 {} 个文件",
                        summary.added, summary.duplicates, summary.skipped
                    )
                };
                if summary.skipped > 0 {
                    self.report(
                        "部分文件无法导入",
                        "文件无法读取、不是有效的 UTF-8 文本或超过 1 MiB。",
                        "检查所选文件后，可重新导入该目录。",
                    );
                }
                announce_for_accessibility(message.clone());
                self.notice.set(Some(message));
                self.imports_pending.set(true);
            }
            Err(error) => {
                self.notice.set(None);
                self.report(
                    "无法导入 Markdown 文件",
                    error.message(),
                    "检查目录访问权限、钥匙串和可用磁盘空间后重试。",
                );
            }
        }
    }

    async fn sync_imports(self) {
        let Some((user, api, token)) = self.account.notes_session() else {
            return;
        };
        let result = async {
            let store = self.outbox(user).await?;
            let active = self.active_id(user).unwrap_or_default();
            // Yield the menu to the user between batches.
            for _ in 0..8 {
                let (store, api, token, active) =
                    (store.clone(), api.clone(), token.clone(), active.clone());
                if self.account.notes_user() != Some(user) {
                    return Ok(true);
                }
                if !network(async move { store.sync_import(&api, &token, active).await }).await? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        .await;
        if self.account.local_user() == Some(user) {
            match result {
                Ok(more) => {
                    self.imports_pending.set(more);
                    self.import_error.set(None);
                }
                Err(error) => self.import_error.set(Some(error)),
            }
        }
    }

    pub async fn local_notes(
        self,
        user: i64,
        page: u32,
        search: String,
    ) -> Result<NotePage, Error> {
        let store = self.outbox(user).await?;
        network(async move { store.notes(page, &search).await }).await
    }

    fn active_id(self, user: i64) -> Option<String> {
        if self.note_owner.get_untracked() == Some(user) {
            self.cloud
                .with_untracked(|note| note.as_ref().map(|note| note.id.clone()))
        } else {
            None
        }
    }

    pub async fn open_local(self, user: i64, id: String) {
        if self.active_id(user).as_ref() == Some(&id) {
            return;
        }
        if !self.confirm_discard().await || self.account.local_user() != Some(user) {
            return;
        }
        let previous = self.current();
        let result = async {
            let store = self.outbox(user).await?;
            network(async move { store.find(id).await }).await
        }
        .await;
        if self.account.local_user() != Some(user) || self.current() != previous {
            return;
        }
        match result {
            Ok(Some(draft)) => self.restore_draft(user, draft),
            _ => self.report(
                "无法打开本机笔记",
                "本机笔记库未返回所选笔记。",
                "检查钥匙串和磁盘访问权限后重试。",
            ),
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
        if self
            .cloud
            .with_untracked(|note| note.as_ref().is_some_and(|note| note.queued_import))
        {
            self.imports_pending.set(true);
        }
        self.cloud.set(cloud);
        self.local_text.set(None);
        self.note_owner.set(owner);
        self.cloud_error.set(None);
        self.error.set(None);
        self.notice.set(None);
        self.revision.update(|revision| *revision += 1);
    }

    pub async fn create(self) {
        if self.confirm_discard().await {
            self.replace(NoteText::default(), None, None, None);
        }
    }

    pub fn can_delete(self) -> bool {
        !self.busy.get()
            && self
                .note_owner
                .get()
                .is_none_or(|user| self.account.local_user() == Some(user))
            && (self.has_path() || self.cloud.with(Option::is_some) || self.dirty())
    }

    pub async fn delete(self) {
        let cloud = self.cloud.get_untracked();
        let path = self.path.get_untracked();
        let title = self.title.get_untracked();
        let title = if title.trim().is_empty() {
            "未命名笔记"
        } else {
            &title
        };
        if cloud.as_ref().is_some_and(|note| {
            note.revision == 0 && (note.pending.is_some() || note.queued_import)
        }) {
            // A save that timed out can still create revision 1 on the server.
            self.report(
                "笔记首次同步尚未确认",
                "这篇笔记可能已上传。",
                "连接服务器并确认首次同步后，再删除笔记。",
            );
            return;
        }
        let scope = if let Some(note) = &cloud {
            if note.revision > 0 {
                "将删除云端笔记和本机副本。此操作无法撤销。"
            } else {
                "将删除保存在本机的草稿。此操作无法撤销。"
            }
        } else if path.is_some() {
            "将把 Markdown 文件移到系统废纸篓。未保存的修改会丢失。"
        } else {
            "此窗口中的草稿会丢失。"
        };
        self.deleting.set(true);
        let confirmed = alert_dialog()
            .title("删除当前笔记？")
            .description(format!("「{title}」\n{scope}"))
            .cancel("cancel", "取消")
            .destructive("delete", "删除笔记")
            .close_on_escape(true)
            .show()
            .await
            .is_ok_and(|result| result.action.as_deref() == Some("delete"));
        if confirmed {
            if let Some(note) = cloud {
                if let Err(error) = self.delete_workspace_note(note).await {
                    let help = if error == Error::NoteConflict {
                        "检查云端最新版本后，再重试删除。"
                    } else {
                        "检查登录、网络和本机笔记库后，再重试删除。"
                    };
                    self.report("无法删除笔记", error.message(), help);
                    self.deleting.set(false);
                    return;
                }
            } else if let Some(path) = path {
                let saved = self.saved.get_untracked();
                let file = path.clone();
                let unchanged =
                    blocking(move || atomic_file::read(&file).is_ok_and(|text| text == saved))
                        .await;
                if !matches!(unchanged, Ok(true)) || move_to_trash(path).await.is_err() {
                    self.report(
                        "无法移到废纸篓",
                        "文件已更改或系统废纸篓不可用。",
                        "检查磁盘上的文件和废纸篓，再重试删除。",
                    );
                    self.deleting.set(false);
                    return;
                }
            }
            self.replace(NoteText::default(), None, None, None);
            self.report_notice("笔记已删除");
        }
        self.deleting.set(false);
    }

    async fn delete_workspace_note(self, note: CloudNote) -> Result<(), Error> {
        let user = self.note_owner.get_untracked().ok_or(Error::Unauthorized)?;
        let store = self.outbox(user).await?;
        if note.revision > 0 {
            let (_, api, token) = self
                .account
                .notes_session()
                .filter(|(owner, _, _)| *owner == user)
                .ok_or(Error::Unavailable)?;
            let id = note.id.clone();
            network(async move { api.delete_note(&token, &id, note.revision).await }).await?;
        }
        network(async move { store.delete(note.id).await }).await
    }

    pub async fn open_cloud(self, owner: i64, id: String) {
        if !self.confirm_discard().await {
            return;
        }
        let previous = self.current();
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
        let (key, reader) = (id.clone(), store.clone());
        match network(async move { reader.find(key).await }).await {
            Ok(Some(draft)) if draft.state != State::Synced => {
                if self.active_id(user).as_ref() == Some(&id) {
                    return;
                }
                if self.account.notes_user() == Some(user) && self.current() == previous {
                    self.restore_draft(user, draft);
                }
                return;
            }
            Ok(_) => {}
            Err(error) => {
                self.cloud_error.set(Some(error));
                return;
            }
        }
        let key = id.clone();
        match network(async move { api.note(&token, &key).await }).await {
            Ok(note) if self.account.notes_user() == Some(user) && self.current() == previous => {
                let local = Draft::synced(id, note.revision, note.text);
                let record = local.clone();
                if let Err(error) = network(async move { store.save(record).await }).await {
                    self.cloud_error.set(Some(error));
                } else if self.account.notes_user() == Some(user) && self.current() == previous {
                    self.restore_draft(user, local);
                }
            }
            Ok(_) => {}
            Err(_) => self.report(
                "无法打开云端笔记",
                "服务器未返回笔记。当前草稿仍保留。",
                "检查登录和网络后重新打开。",
            ),
        }
    }

    pub async fn save_pdf(self) {
        self.error.set(None);
        let note = self.current();
        let title = note.title.trim().replace(['/', '\\'], "_");
        let suggested = if title.is_empty() { "笔记" } else { &title };
        let pdf = FileFilter::new("PDF", ["pdf"]);
        let dialog = SaveDialog::new()
            .title("另存为 PDF")
            .file_name(format!("{suggested}.pdf"))
            .filter(pdf.clone());
        let mut path = match pick_save_path(dialog).await {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(_) => {
                return self.report(
                    "无法打开保存对话框",
                    "系统没有返回 PDF 保存路径。",
                    "确认桌面文件选择服务可用后重试。",
                );
            }
        };
        if !pdf.matches(&path) {
            let Some(name) = path.file_name() else { return };
            let mut name = name.to_owned();
            name.push(".pdf");
            path.set_file_name(name);
        }
        self.notice.set(Some("正在导出 PDF…".into()));
        let result = blocking(move || note_pdf::export(&path, note)).await;
        self.notice.set(None);
        match result {
            Ok(Ok(())) => {
                self.notice.set(Some("PDF 已保存".into()));
                announce_for_accessibility("PDF 已保存");
            }
            Ok(Err(error)) if error.kind() == io::ErrorKind::AlreadyExists => self.report(
                "PDF 文件已存在",
                "未覆盖原有文件。",
                "选择其他文件名后重试。",
            ),
            _ => self.report(
                "无法保存 PDF",
                "未能生成或写入 PDF。笔记未修改。",
                "检查文件夹的写入权限、磁盘空间和 Markdown 内容后重试。",
            ),
        }
    }

    pub async fn save(self, mode: SaveMode) {
        use note_file::SaveError;

        self.error.set(None);
        self.notice.set(None);
        let save_current = matches!(mode, SaveMode::Current);
        if save_current && self.account.local_user().is_some() {
            self.sync().await;
            if !self.has_path() {
                return;
            }
        }
        let current = self.path.get_untracked().filter(|_| save_current);
        let (path, directory) = if let Some(path) = current {
            (path, None)
        } else {
            let Ok(Ok(directory)) = blocking(note_file::create_directory).await else {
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
                .filter(FileFilter::new("Markdown", ["md"]));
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
            (path, Some(directory))
        };
        let replacing = directory.is_none();
        let previous = replacing.then(|| self.saved.get_untracked());
        let text = self.draft.get_untracked();
        let result = blocking(move || {
            note_file::save_markdown(&path, directory.as_deref(), &text, previous.as_deref())?;
            Ok((path, text))
        })
        .await
        .unwrap_or_else(|error| Err(SaveError::Write(io::Error::other(error))));
        match result {
            Ok((path, text)) => {
                batch(|| {
                    record_markdown_save(self.saved, self.baseline, text);
                    self.path.set(Some(path));
                });
                announce_for_accessibility("Markdown 已保存到本地");
            }
            Err(SaveError::InvalidPath) => self.report(
                "保存路径无效",
                "目标路径不在 notes/ 下，或文件名不是 .md。",
                "在 notes/ 中填写以 .md 结尾的文件名。",
            ),
            Err(SaveError::Write(error)) if error.kind() == io::ErrorKind::AlreadyExists => {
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
            Err(SaveError::Write(error)) => self.report(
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

fn record_markdown_save(saved: Signal<String>, baseline: Signal<NoteText>, text: String) {
    // Markdown exports contain the body only. A renamed title still needs cloud storage.
    baseline.update(|baseline| baseline.markdown.clone_from(&text));
    saved.set(text);
}

fn markdown() -> FileFilter {
    FileFilter::new("Markdown", ["md", "markdown"])
}

#[cfg(test)]
#[tokio::test]
async fn markdown_save_keeps_edits_made_before_write_completion() {
    use nsh_core::element::reactive::{Runtime, create_root};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.md");
    let output = path.clone();
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, (draft, saved, baseline)) = create_root(|| {
        (
            signal("First draft".to_owned()),
            signal(String::new()),
            signal(NoteText {
                title: "Saved title".to_owned(),
                markdown: String::new(),
            }),
        )
    });
    let snapshot = draft.get_untracked();
    let write = blocking(move || {
        note_file::save_markdown(&output, output.parent(), &snapshot, None)?;
        Ok::<_, note_file::SaveError>(snapshot)
    });
    draft.set("Edited while saving".to_owned());
    record_markdown_save(saved, baseline, write.await.unwrap().unwrap());

    assert_eq!(atomic_file::read(&path).unwrap(), "First draft");
    baseline.with_untracked(|note| {
        assert_eq!(note.title, "Saved title");
        assert_eq!(note.markdown, "First draft");
    });
    assert_eq!(saved.get_untracked(), "First draft");
    assert_eq!(draft.get_untracked(), "Edited while saving");
    owner.dispose();
}

#[cfg(test)]
#[test]
fn retry_keeps_the_unacknowledged_note_text_and_revision() {
    let mut cloud = CloudNote {
        id: "note-id".into(),
        revision: 3,
        saved: None,
        pending: None,
        queued_import: false,
    };
    let original = NoteText {
        title: "Original title".into(),
        markdown: "Original draft".into(),
    };
    let first = cloud.pending_write(&original);
    assert!(
        first.text == original,
        "the first write must use the original draft"
    );
    let latest = NoteText {
        title: "New title".into(),
        markdown: "Edited while waiting".into(),
    };
    let retry = cloud.pending_write(&latest);
    assert_eq!(retry.revision, 3);
    assert!(
        retry.text == original,
        "the retry must use the unacknowledged draft"
    );
}
