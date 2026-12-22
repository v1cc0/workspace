use std::{future::Future, io, path::PathBuf, sync::Arc, time::Duration};

use workspace_protocol::{NoteFormat, NoteText};

use nsh_base::alert_dialog;
use nsh_core::{
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
    geometry::{Point, Points},
    prelude::*,
};

mod cloud;

use super::{
    Diagnostic, Feedback,
    documents::{Documents, LinkBase},
};
use crate::{
    account::Account,
    atomic_file,
    document::{LocalDocument, LocalDocumentRoot},
    note_file,
    note_outbox::Outbox,
    note_pdf,
    session::Error,
};
use cloud::CloudNote;

pub(super) enum RecoveryMode {
    Startup,
    Manual,
}

pub(super) enum SaveMode {
    Current,
    Copy,
}

const LOCAL_BACK_LIMIT: usize = 4;

struct LocalNoteCheckpoint {
    baseline: Arc<NoteText>,
    saved: Arc<NoteText>,
    path: Option<PathBuf>,
    base: Arc<LocalDocument>,
    scroll: Point<Points>,
}

#[derive(Clone, Copy)]
pub(super) struct NoteFiles {
    pub draft: Signal<String>,
    pub title: Signal<String>,
    pub format: Signal<NoteFormat>,
    pub revision: Signal<u64>,
    pub edit_revision: Signal<u64>,
    pub rendered: Signal<bool>,
    pub busy: Signal<bool>,
    pub deleting: Signal<bool>,
    path: Signal<Option<PathBuf>>,
    pub(super) local_only: Signal<bool>,
    pub(super) link_base: Stored<Option<LinkBase>>,
    local_back: Stored<Vec<LocalNoteCheckpoint>>,
    saved: Signal<Arc<NoteText>>,
    baseline: Signal<Arc<NoteText>>,
    error: Signal<Option<Diagnostic>>,
    cloud_error: Signal<Option<Error>>,
    cloud: Signal<Option<CloudNote>>,
    note_owner: Signal<Option<i64>>,
    outbox: Stored<Option<(i64, Outbox)>>,
    checked_outbox: Signal<Option<i64>>,
    imports_pending: Signal<bool>,
    import_error: Signal<Option<Error>>,
    notice: Signal<Option<String>>,
    local_text: Signal<Option<Arc<NoteText>>>,
    account: Account,
    window_owner: Owner,
}

impl NoteFiles {
    pub fn new(draft: Signal<String>, account: Account) -> Self {
        let files = Self::state(draft, account);
        files.bind_background_tasks();
        files
    }

    #[cfg(test)]
    pub(super) fn for_test(draft: Signal<String>, account: Account) -> Self {
        Self::state(draft, account)
    }

    fn state(draft: Signal<String>, account: Account) -> Self {
        Self {
            draft,
            title: signal(String::new()),
            format: signal(NoteFormat::Markdown),
            revision: signal(0),
            edit_revision: signal(0),
            rendered: signal(false),
            busy: signal(false),
            deleting: signal(false),
            path: signal(None),
            local_only: signal(false),
            link_base: stored(None),
            local_back: stored(Vec::new()),
            saved: signal(Arc::default()),
            baseline: signal(Arc::new(NoteText {
                title: String::new(),
                markdown: draft.get_untracked(),
                format: NoteFormat::Markdown,
            })),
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
        }
    }

    fn bind_background_tasks(self) {
        let files = self;
        effect(move || {
            files.account.local_user();
            files.imports_pending.set(true);
            files.import_error.set(None);
            files.notice.set(None);
        });
        effect(move || {
            let user = files.account.notes_user();
            if user.is_some()
                && !files.local_only.get()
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

    pub fn has_local_back(self) -> bool {
        self.revision.get();
        self.local_back.with(|back| !back.is_empty())
    }

    pub fn can_export(self) -> bool {
        self.local_only.get()
            || self.has_path()
            || self.account.notes_user().is_some()
            || self.note_owner.get().is_some()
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
        if !self.local_only.get_untracked() && self.note_owner.get_untracked().is_none() {
            self.note_owner.set(self.account.local_user());
        }
        if self.cloud_error.get_untracked() == Some(Error::NoteTooLarge) {
            self.cloud_error.set(None);
        }
    }

    pub fn available_to(self, user: Option<i64>) -> bool {
        self.note_owner
            .get_untracked()
            .is_none_or(|owner| user == Some(owner))
    }

    #[cfg(test)]
    pub(super) fn switch_to_account_note_for_test(self, owner: i64) {
        self.install(Arc::default(), None, Some(owner), None);
    }

    pub fn account_user(self) -> Option<i64> {
        untracked(|| self.account.local_user())
    }

    fn current(self) -> NoteText {
        NoteText {
            title: self.title.get_untracked(),
            markdown: self.draft.get_untracked(),
            format: self.format.get_untracked(),
        }
    }

    fn differs(self, text: &NoteText) -> bool {
        let title_changed = self.title.with(|title| title != &text.title);
        let body_changed = self.draft.with(|draft| draft != &text.markdown);
        title_changed || body_changed || self.format.get() != text.format
    }

    fn dirty(self) -> bool {
        self.baseline.with(|saved| self.differs(saved))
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
                    Error::NoteConflict => "用「另存源文件」保留草稿。当前版本不会自动合并。",
                    Error::NoteTooLarge => "缩短标题或拆分正文后重试。",
                    Error::LocalNotes => "检查钥匙串、可用磁盘空间和是否已打开另一窗口，再保存。",
                    _ => "检查登录和网络后，选择「保存」重试。",
                },
            )
        });
        Feedback {
            message: if let Some(notice) = self.notice.get() {
                notice.into()
            } else if self.local_only.get() && !self.has_path() {
                if matches!(self.link_base.get(), Some(LinkBase::Local(_))) {
                    if self.dirty() {
                        "有未保存的修改 · 保存时确认原文件"
                    } else {
                        "笔记已保存在本机"
                    }
                } else {
                    "本机文档 · 使用「另存源文件」保留修改"
                }
                .into()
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

    pub async fn open(self, documents: Documents) {
        self.error.set(None);
        let dialog = OpenDialog::files()
            .title("打开本机文档")
            .filter(FileFilter::new(
                "文档",
                ["md", "markdown", "mdx", "htm", "html", "svg"],
            ));
        let Some(path) = self.pick_file(dialog).await else {
            return;
        };
        match blocking(move || {
            LocalDocumentRoot::from_picked_file(&path).map(|document| (path, document))
        })
        .await
        {
            Ok(Ok((path, document))) => documents.open_picked(self, path, document).await,
            Ok(Err(error)) => documents.local_error(&error),
            Err(_) => documents.report("无法读取本机文件。"),
        }
    }

    pub(super) fn open_document(
        self,
        mut document: LocalDocument,
        format: NoteFormat,
        path: Option<PathBuf>,
        scroll: Point<Points>,
    ) {
        if path.is_some() {
            self.local_back.replace(Vec::new());
        } else if let Some(LinkBase::Local(base)) = self.link_base.get() {
            let checkpoint = LocalNoteCheckpoint {
                baseline: self.baseline.get_untracked(),
                saved: self.saved.get_untracked(),
                path: self.path.get_untracked(),
                base,
                scroll,
            };
            self.local_back.with(|back| {
                if back.len() == LOCAL_BACK_LIMIT {
                    back.remove(0);
                }
                back.push(checkpoint);
            });
        }
        let text = Arc::new(NoteText {
            title: source_title(
                document
                    .relative_path()
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default(),
            ),
            markdown: std::mem::take(&mut document.source),
            format,
        });
        self.replace_local(text, path, Some(LinkBase::Local(Arc::new(document))));
    }

    pub(super) fn restore_local(self) -> Option<Point<Points>> {
        let entry = self.local_back.with(Vec::pop)?;
        batch(|| {
            self.replace_local(
                entry.baseline,
                entry.path,
                Some(LinkBase::Local(entry.base)),
            );
            // Keep the last written bytes even if the file changed while we were away.
            self.saved.set(entry.saved);
        });
        Some(entry.scroll)
    }

    pub(super) fn open_remote_copy(self, url: &url::Url, format: NoteFormat, source: &str) {
        self.local_back.replace(Vec::new());
        self.replace_local(
            Arc::new(NoteText {
                title: source_title(
                    url.path_segments()
                        .and_then(Iterator::last)
                        .filter(|name| !name.is_empty())
                        .unwrap_or("文档副本"),
                ),
                markdown: source.to_owned(),
                format,
            }),
            None,
            Some(LinkBase::Web(url.clone())),
        );
        self.baseline.set(Arc::default());
    }

    fn replace_local(self, text: Arc<NoteText>, path: Option<PathBuf>, base: Option<LinkBase>) {
        batch(|| {
            self.install(text, path, None, None);
            self.link_base.replace(base);
            self.local_only.set(true);
        });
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

    fn replace(
        self,
        text: Arc<NoteText>,
        path: Option<PathBuf>,
        owner: Option<i64>,
        cloud: Option<CloudNote>,
    ) {
        self.local_back.replace(Vec::new());
        self.install(text, path, owner, cloud);
    }

    fn install(
        self,
        text: Arc<NoteText>,
        path: Option<PathBuf>,
        owner: Option<i64>,
        cloud: Option<CloudNote>,
    ) {
        self.rendered.set(false);
        self.link_base.replace(None);
        self.local_only.set(false);
        self.saved.set(if path.is_some() {
            Arc::clone(&text)
        } else {
            Arc::default()
        });
        self.baseline.set(Arc::clone(&text));
        self.path.set(path);
        self.title.set(text.title.clone());
        self.format.set(text.format);
        self.draft.set(text.markdown.clone());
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
            self.replace(Arc::default(), None, None, None);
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
            "将把笔记源文件移到系统废纸篓。未保存的修改会丢失。"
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
                let unchanged = blocking(move || {
                    atomic_file::read(&path)
                        .is_ok_and(|text| text == saved.markdown)
                        .then_some(path)
                })
                .await;
                let trashed = match unchanged {
                    Ok(Some(path)) => move_to_trash(path).await.is_ok(),
                    _ => false,
                };
                if !trashed {
                    self.report(
                        "无法移到废纸篓",
                        "文件已更改或系统废纸篓不可用。",
                        "检查磁盘上的文件和废纸篓，再重试删除。",
                    );
                    self.deleting.set(false);
                    return;
                }
            }
            self.replace(Arc::default(), None, None, None);
            self.report_notice("笔记已删除");
        }
        self.deleting.set(false);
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

    async fn save_linked_source(self, document: Arc<LocalDocument>) {
        let Some(expected) = document.save_picker_path() else {
            return self.report(
                "无法保存到原文件",
                "原文件不是可安全替换的普通文件。草稿仍保留。",
                "选择「另存源文件」保存副本。",
            );
        };
        let (Some(directory), Some(name)) = (
            expected.parent(),
            expected.file_name().and_then(|name| name.to_str()),
        ) else {
            return;
        };
        let dialog = SaveDialog::new()
            .title("确认保存到原文件")
            .directory(directory)
            .file_name(name);
        let picked = match pick_save_path(dialog).await {
            Ok(picked) => picked,
            Err(_) => {
                return self.report(
                    "无法打开保存对话框",
                    "系统保存对话框没有返回结果。草稿仍保留。",
                    "确认桌面文件选择服务可用后重试。",
                );
            }
        };
        let previous = self.baseline.get_untracked();
        let text = self.draft.get_untracked();
        let format = self.format.get_untracked();
        match blocking(move || {
            document
                .save_picked_source(picked.as_deref(), &text, &previous.markdown)
                .map(|saved| saved.then_some(text))
        })
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)))
        {
            Ok(Some(text)) => {
                batch(|| record_source_save(self.saved, self.baseline, text, format));
                announce_for_accessibility("笔记已保存到本地");
            }
            Ok(None) => (),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
                ) =>
            {
                self.report(
                    "磁盘上的笔记已修改",
                    "为保留磁盘版本，已取消覆盖。草稿仍保留。",
                    "选择「另存源文件」保存副本。",
                )
            }
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => self.report(
                "笔记超过大小上限",
                "笔记源文件不能超过 1 MiB。草稿仍保留。",
                "缩短或拆分正文后重试。",
            ),
            Err(_) => self.report(
                "无法保存到原文件",
                "没有确认原文件，或无法安全写入。草稿仍保留。",
                "确认原文件仍在原位置，或选择「另存源文件」保存副本。",
            ),
        }
    }

    pub async fn save(self, mode: SaveMode) {
        use note_file::SaveError;

        self.error.set(None);
        self.notice.set(None);
        let save_current = matches!(mode, SaveMode::Current);
        if save_current
            && self.path.get_untracked().is_none()
            && let Some(LinkBase::Local(document)) = self.link_base.get()
        {
            return self.save_linked_source(document).await;
        }
        if save_current && !self.local_only.get_untracked() && self.account.local_user().is_some() {
            self.sync().await;
            if !self.has_path() {
                return;
            }
        }
        let format = self.format.get_untracked();
        let extension = note_file::extension(format);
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
                        format!("笔记.{extension}")
                    } else {
                        format!("{name}.{extension}")
                    }
                }))
                .filter(match format {
                    NoteFormat::Markdown => FileFilter::new("Markdown", ["md", "markdown"]),
                    NoteFormat::Mdx => FileFilter::new("MDX", ["mdx"]),
                });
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
            note_file::save_source(
                &path,
                directory.as_deref(),
                &text,
                format,
                previous.as_deref().map(|note| note.markdown.as_str()),
            )?;
            Ok((path, text))
        })
        .await
        .unwrap_or_else(|error| Err(SaveError::Write(io::Error::other(error))));
        match result {
            Ok((path, text)) => {
                batch(|| {
                    record_source_save(self.saved, self.baseline, text, format);
                    self.path.set(Some(path));
                    if matches!(self.link_base.get(), Some(LinkBase::Local(_))) && !replacing {
                        self.link_base.replace(None);
                    }
                });
                announce_for_accessibility("笔记已保存到本地");
            }
            Err(SaveError::InvalidPath) => self.report(
                "保存路径无效",
                "目标路径不在 notes/ 下，或扩展名与笔记格式不符。",
                "在 notes/ 中使用与笔记格式相同的扩展名。",
            ),
            Err(SaveError::TooLarge) => self.report(
                "笔记超过大小上限",
                "笔记源文件不能超过 1 MiB。草稿仍保留。",
                "缩短或拆分正文后重试。",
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

fn source_title(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(workspace_protocol::NOTE_TITLE_LIMIT as usize)
        .collect()
}

fn record_source_save(
    saved: Signal<Arc<NoteText>>,
    baseline: Signal<Arc<NoteText>>,
    text: String,
    format: NoteFormat,
) {
    // Source exports contain the body only. A renamed title still needs cloud storage.
    let note = Arc::new(NoteText {
        title: baseline.with_untracked(|note| note.title.clone()),
        markdown: text,
        format,
    });
    baseline.set(Arc::clone(&note));
    saved.set(note);
}

#[cfg(test)]
#[test]
fn linked_note_back_restores_the_approved_source_and_conflict_baseline() -> io::Result<()> {
    use crate::document::LocalNavigation;
    use nsh_core::element::reactive::{Runtime, create_root};

    let directory = tempfile::tempdir()?;
    let source = directory.path().join("source.mdx");
    let target = directory.path().join("sibling.md");
    let original = "# 源🙂\r\n<Card />\r\n";
    std::fs::write(&source, original)?;
    std::fs::write(&target, "# Destination")?;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, files) =
        create_root(|| NoteFiles::state(signal(String::new()), Account::signed_out_for_test()));
    let open = LocalDocumentRoot::from_picked_file(&source)?;
    let LocalNavigation::Document(linked) = open.open_link("sibling.md#destination")? else {
        panic!("expected a sibling document");
    };
    let scroll = Point {
        x: Points(0.0),
        y: Points(212.0),
    };
    files.open_document(
        open,
        NoteFormat::Mdx,
        Some(source.clone()),
        Point::default(),
    );
    files.change_draft("Only kept if the user cancels navigation");
    assert!(files.dirty());
    // Simulate the user's explicit discard; the snapshot must not keep discarded bytes.
    files.open_document(linked, NoteFormat::Markdown, None, scroll);
    assert!(!files.has_path());
    assert!(files.local_only.get_untracked());
    assert!(files.has_local_back());

    std::fs::write(&source, "Changed elsewhere")?;
    assert_eq!(files.restore_local(), Some(scroll));
    assert!(!files.has_local_back());
    assert_eq!(
        files.path.get_untracked().as_deref(),
        Some(source.as_path())
    );
    assert_eq!(files.format.get_untracked(), NoteFormat::Mdx);
    assert_eq!(files.draft.get_untracked(), original);
    assert!(!files.dirty());
    let Some(LinkBase::Local(restored)) = files.link_base.get() else {
        panic!("expected restored directory approval");
    };
    assert!(matches!(
        restored.open_link("sibling.md"),
        Ok(LocalNavigation::Document(_))
    ));
    assert!(restored.open_link("../outside.md").is_err());
    let saved = files.saved.get_untracked();
    assert!(
        matches!(note_file::save_source(&source, None, "New edit", NoteFormat::Mdx, Some(&saved.markdown)), Err(note_file::SaveError::Write(error)) if error.kind() == io::ErrorKind::AlreadyExists)
    );
    assert_eq!(std::fs::read_to_string(&source)?, "Changed elsewhere");

    let LocalNavigation::Document(linked) = restored.open_link("sibling.md")? else {
        panic!("expected a sibling document");
    };
    files.open_document(linked, NoteFormat::Markdown, None, scroll);
    let Some(LinkBase::Local(linked)) = files.link_base.get() else {
        panic!("expected linked document");
    };
    files.change_draft("Linked edit");
    let previous = files.baseline.get_untracked();
    let draft = files.draft.get_untracked();
    assert!(linked.save_picked_source(Some(&target), &draft, &previous.markdown)?);
    record_source_save(files.saved, files.baseline, draft, NoteFormat::Markdown);
    assert!(!files.has_path());
    assert!(!files.dirty());
    assert_eq!(files.restore_local(), Some(scroll));
    assert_eq!(files.draft.get_untracked(), original);
    assert_eq!(files.saved.get_untracked().markdown, original);

    for _ in 0..=LOCAL_BACK_LIMIT {
        let LocalNavigation::Document(linked) = restored.open_link("sibling.md")? else {
            panic!("expected a sibling document");
        };
        files.open_document(linked, NoteFormat::Markdown, None, scroll);
    }
    for _ in 0..LOCAL_BACK_LIMIT {
        assert_eq!(files.restore_local(), Some(scroll));
    }
    assert_eq!(files.restore_local(), None);
    owner.dispose();
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn source_save_keeps_edits_made_before_write_completion() {
    use nsh_core::element::reactive::{Runtime, create_root};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.md");
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, (draft, saved, baseline)) = create_root(|| {
        (
            signal("First draft".to_owned()),
            signal(Arc::default()),
            signal(Arc::new(NoteText {
                title: "Saved title".to_owned(),
                markdown: String::new(),
                format: NoteFormat::Markdown,
            })),
        )
    });
    let snapshot = draft.get_untracked();
    let write = blocking(move || {
        note_file::save_source(&path, path.parent(), &snapshot, NoteFormat::Markdown, None)?;
        Ok::<_, note_file::SaveError>((path, snapshot))
    });
    draft.set("Edited while saving".to_owned());
    let (path, snapshot) = write.await.unwrap().unwrap();
    record_source_save(saved, baseline, snapshot, NoteFormat::Markdown);

    assert_eq!(atomic_file::read(&path).unwrap(), "First draft");
    baseline.with_untracked(|note| {
        assert_eq!(note.title, "Saved title");
        assert_eq!(note.markdown, "First draft");
    });
    saved.with_untracked(|note| {
        assert_eq!(note.markdown, "First draft");
        baseline.with_untracked(|baseline| assert!(Arc::ptr_eq(note, baseline)));
    });
    assert_eq!(draft.get_untracked(), "Edited while saving");
    owner.dispose();
}
