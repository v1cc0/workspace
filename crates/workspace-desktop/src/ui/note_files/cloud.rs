use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use nsh_core::{file_dialog::OpenDialog, prelude::*};
use workspace_protocol::{NotePage, NoteText};

use super::{NoteFiles, RecoveryMode};
use crate::{
    note_outbox::{Draft, Outbox, State},
    session::{Error, network},
};

#[derive(Clone, PartialEq)]
pub(super) struct CloudNote {
    id: String,
    pub(super) revision: i64,
    pub(super) saved: Option<Arc<NoteText>>,
    pub(super) pending: Option<Arc<NoteText>>,
    pub(super) queued_import: bool,
}

impl CloudNote {
    fn pending_write(&mut self, current: &Arc<NoteText>) -> (i64, Arc<NoteText>) {
        let pending = self.pending.get_or_insert_with(|| Arc::clone(current));
        (self.revision, Arc::clone(pending))
    }
}

impl NoteFiles {
    pub(super) fn needs_sync(self) -> bool {
        let owner = self.note_owner.get();
        let user = self.account.notes_user();
        if self.local_only.get() || user.is_none() || (owner.is_some() && owner != user) {
            return false;
        }
        self.cloud.with(|state| match state {
            Some(note) => {
                note.pending.is_some() || note.saved.as_ref().is_none_or(|text| self.differs(text))
            }
            None => self.has_path() || self.dirty(),
        })
    }

    pub(super) fn needs_checkpoint(self) -> bool {
        !self.local_only.get()
            && self.note_owner.get().is_some()
            && (self.dirty() || self.local_text.with(Option::is_some))
            && !self.checkpointed()
    }

    pub(super) fn checkpointed(self) -> bool {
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

    pub(in crate::ui) async fn recover(self, mode: RecoveryMode) {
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
            network(async move { store.latest(&except).await }).await
        }
        .await;
        match result {
            Ok(Some(draft))
                if self.account.local_user() == Some(user)
                    && !untracked(|| self.differs(&previous))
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
        let latest = Arc::new(draft.latest);
        self.replace(
            Arc::clone(&latest),
            None,
            Some(user),
            Some(CloudNote {
                id: draft.id,
                revision: draft.revision,
                saved: (draft.state == State::Synced).then(|| Arc::clone(&latest)),
                pending: draft.pending.map(Arc::new),
                queued_import: draft.state == State::Import,
            }),
        );
        if draft.state != State::Synced {
            self.local_text.set(Some(latest));
        }
    }

    async fn checkpoint(
        self,
        outbox: &Outbox,
        id: String,
        revision: i64,
        pending: Option<Arc<NoteText>>,
        latest: Arc<NoteText>,
    ) -> Result<(), Error> {
        let store = outbox.clone();
        let queued = latest.valid()
            && self.cloud_error.get_untracked() != Some(Error::NoteConflict)
            && self
                .cloud
                .with_untracked(|note| note.as_ref().is_some_and(|note| note.queued_import));
        let latest = network(async move {
            let draft = Draft {
                id,
                revision,
                pending: pending.as_deref(),
                latest: latest.as_ref(),
                state: if queued { State::Import } else { State::Draft },
            };
            store.save(&draft).await?;
            Ok(latest)
        })
        .await?;
        self.local_text.set(Some(latest));
        Ok(())
    }

    pub(super) async fn sync(self) {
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
        let mut current = Arc::new(self.current());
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
        let credentials = Arc::new((api, token));
        self.cloud_error.set(None);
        // Resolve any unacknowledged write before sending the latest text.
        for _ in 0..2 {
            if untracked(|| self.differs(&current)) {
                current = Arc::new(self.current());
            }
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
            let Some((id, (revision, text))) = write else {
                return;
            };
            if let Err(error) = self
                .checkpoint(
                    &outbox,
                    id.clone(),
                    revision,
                    Some(Arc::clone(&text)),
                    Arc::clone(&current),
                )
                .await
            {
                self.cloud_error.set(Some(error));
                return;
            }
            if self.account.notes_user() != Some(user)
                || !self.account.has_session_token(&credentials.1)
            {
                return;
            }
            let worker = Arc::clone(&credentials);
            let target = id.clone();
            let pending = Arc::clone(&text);
            let result = network(async move {
                let (api, token) = worker.as_ref();
                api.save_note(token, &target, revision, &pending).await
            })
            .await;
            if !self.is_active(user, &id) {
                return;
            }
            match result {
                Ok(revision) => {
                    let done = !untracked(|| self.differs(&text));
                    let local = if done {
                        let store = outbox.clone();
                        let id = id.clone();
                        let saved = Arc::clone(&text);
                        network(async move {
                            store
                                .save(&Draft::synced(id, revision, saved.as_ref()))
                                .await
                        })
                        .await
                    } else {
                        current = Arc::new(self.current());
                        self.checkpoint(&outbox, id.clone(), revision, None, Arc::clone(&current))
                            .await
                    };
                    if !self.is_active(user, &id) {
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
                            state.saved = Some(Arc::clone(&text));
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
                    let disk_result = if !untracked(|| self.differs(&current)) {
                        Ok(())
                    } else {
                        let Some(state) = self.cloud.get_untracked() else {
                            return;
                        };
                        self.checkpoint(
                            &outbox,
                            state.id,
                            state.revision,
                            state.pending,
                            Arc::new(self.current()),
                        )
                        .await
                    };
                    // A rejected old token must not block autosave after sign-in.
                    let stale_auth = error == Error::Unauthorized
                        && (self.account.local_user() != Some(user)
                            || !self.account.has_session_token(&credentials.1));
                    self.cloud_error
                        .set(disk_result.err().or((!stale_auth).then_some(error)));
                    return;
                }
            }
        }
    }

    pub(in crate::ui) async fn import_directory(self) {
        let Some(user) = self.account.local_user() else {
            return;
        };
        self.error.set(None);
        let dialog = OpenDialog::folders()
            .title("选择笔记源文件所在目录")
            .button_label("导入并同步");
        let Some(directory) = self.pick_file(dialog).await else {
            return;
        };
        let result = async {
            let store = self.outbox(user).await?;
            self.notice.set(Some("正在导入笔记源文件…".into()));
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
                    "所选目录没有 Markdown 或 MDX 文件".into()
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
                    "无法导入笔记源文件",
                    error.message(),
                    "检查目录访问权限、钥匙串和可用磁盘空间后重试。",
                );
            }
        }
    }

    pub(super) async fn sync_imports(self) {
        let Some((user, api, token)) = self.account.notes_session() else {
            return;
        };
        let result = async {
            let store = self.outbox(user).await?;
            let active = self.active_id(user).unwrap_or_default();
            let batch = Arc::new((store, api, token, active));
            // Yield the menu to the user between batches.
            for _ in 0..8 {
                if self.account.notes_user() != Some(user) {
                    return Ok(true);
                }
                let batch = Arc::clone(&batch);
                if !network(async move {
                    let (store, api, token, active) = batch.as_ref();
                    store.sync_import(api, token, active).await
                })
                .await?
                {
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

    pub(in crate::ui) async fn local_notes(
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

    fn is_active(self, user: i64, id: &str) -> bool {
        self.note_owner.get_untracked() == Some(user)
            && self
                .cloud
                .with_untracked(|note| note.as_ref().is_some_and(|note| note.id == id))
    }

    pub(in crate::ui) async fn open_local(self, user: i64, id: String) {
        if self.is_active(user, &id) {
            return;
        }
        if !self.confirm_discard().await || self.account.local_user() != Some(user) {
            return;
        }
        let previous = self.current();
        let result = async {
            let store = self.outbox(user).await?;
            network(async move { store.find(&id).await }).await
        }
        .await;
        if self.account.local_user() != Some(user) || untracked(|| self.differs(&previous)) {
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

    pub(super) async fn delete_workspace_note(self, note: CloudNote) -> Result<(), Error> {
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
        network(async move { store.delete(&note.id).await }).await
    }

    pub(in crate::ui) async fn open_cloud(self, owner: i64, id: String) {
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
        match network(async move { reader.find(&key).await }).await {
            Ok(Some(draft)) if draft.state != State::Synced => {
                if self.is_active(user, &id) {
                    return;
                }
                if self.account.notes_user() == Some(user) && !untracked(|| self.differs(&previous))
                {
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
            Ok(note)
                if self.account.notes_user() == Some(user)
                    && !untracked(|| self.differs(&previous)) =>
            {
                let local = Draft::synced(id, note.revision, note.text);
                match network(async move {
                    store.save(&local).await?;
                    Ok(local)
                })
                .await
                {
                    Ok(local)
                        if self.account.notes_user() == Some(user)
                            && !untracked(|| self.differs(&previous)) =>
                    {
                        self.restore_draft(user, local)
                    }
                    Ok(_) => {}
                    Err(error) => self.cloud_error.set(Some(error)),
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
    let original = Arc::new(NoteText {
        format: workspace_protocol::NoteFormat::Mdx,
        title: "Original title".into(),
        markdown: "Original draft".into(),
    });
    let (_, first) = cloud.pending_write(&original);
    assert!(
        Arc::ptr_eq(&first, &original),
        "the first write must use the original draft"
    );
    let latest = Arc::new(NoteText {
        format: workspace_protocol::NoteFormat::Mdx,
        title: "New title".into(),
        markdown: "Edited while waiting".into(),
    });
    let (revision, retry) = cloud.pending_write(&latest);
    assert_eq!(revision, 3);
    assert!(
        Arc::ptr_eq(&retry, &original),
        "the retry must use the unacknowledged draft"
    );
}
