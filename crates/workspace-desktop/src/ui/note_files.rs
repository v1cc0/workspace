use std::{future::Future, io, path::PathBuf};

use nsh_base::alert_dialog;
use nsh_core::{
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
    prelude::*,
};

use super::Feedback;
use crate::{atomic_file, note_file};

#[derive(Clone, Copy)]
pub(super) struct NoteFiles {
    pub draft: Signal<String>,
    pub revision: Signal<u64>,
    pub busy: Signal<bool>,
    path: Signal<Option<PathBuf>>,
    saved: Signal<String>,
    error: Signal<&'static str>,
}

impl NoteFiles {
    pub fn new(draft: Signal<String>) -> Self {
        Self {
            draft,
            revision: signal(0),
            busy: signal(false),
            path: signal(None),
            saved: signal(draft.get_untracked()),
            error: signal(""),
        }
    }

    pub fn run(self, operation: impl Future<Output = ()> + 'static) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        spawn(async move {
            operation.await;
            // Closing the window disposes this signal before the operation returns.
            self.busy.try_set(false);
        });
    }

    pub fn filename(self) -> String {
        self.path.with(|path| {
            path.as_ref().and_then(|path| path.file_name()).map_or_else(
                || "未命名笔记".into(),
                |name| name.to_string_lossy().into_owned(),
            )
        })
    }

    pub fn has_path(self) -> bool {
        self.path.with(Option::is_some)
    }

    pub fn dirty(self) -> bool {
        self.saved
            .with(|saved| self.draft.with(|draft| draft != saved))
    }

    pub fn feedback(self) -> Feedback {
        Feedback {
            message: if self.dirty() {
                "有未保存的修改"
            } else if self.has_path() {
                "笔记已保存"
            } else {
                "草稿仅保留在此窗口"
            },
            error: self.error.get(),
        }
    }

    pub async fn confirm_discard(self) -> bool {
        !untracked(|| self.dirty())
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
        self.error.set("");
        let Ok(directory) = note_file::directory() else {
            return self.report("无法找到笔记目录。");
        };
        if !directory.is_dir() {
            return self.report("无法打开 notes/。首次保存会创建该目录。");
        }
        let dialog = OpenDialog::files()
            .title("打开笔记")
            .directory(&directory)
            .filter(markdown());
        let path = match pick_paths(dialog).await {
            Ok(Some(paths)) => paths.into_iter().next(),
            Ok(None) => None,
            Err(_) => return self.report("无法打开文件选择器。"),
        };
        let Some(path) = path else { return };
        if note_file::validate_path(&path, &directory).is_err() {
            return self.report("请选择 notes/ 目录中的 .md 文件。");
        }
        let Ok(text) = atomic_file::read(&path) else {
            return self.report("无法读取笔记。请确认文件可访问且使用 UTF-8 编码。");
        };
        if self.confirm_discard().await {
            self.saved.set(text.clone());
            self.path.set(Some(path));
            self.draft.set(text);
            self.revision.update(|revision| *revision += 1);
        }
    }

    pub async fn save(self, copy: bool) {
        self.error.set("");
        let current = self.path.get_untracked();
        let replacing = current.is_some() && !copy;
        let path = if replacing {
            current.unwrap()
        } else {
            let Ok(directory) = note_file::directory().and_then(|dir| {
                std::fs::create_dir_all(&dir)?;
                Ok(dir)
            }) else {
                return self.report("无法创建 notes/ 目录。草稿仍保留。");
            };
            let dialog = SaveDialog::new()
                .title("保存笔记")
                .directory(&directory)
                .file_name("笔记.md")
                .filter(markdown());
            let path = match pick_save_path(dialog).await {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(_) => return self.report("无法打开保存对话框。草稿仍保留。"),
            };
            if note_file::validate_path(&path, &directory).is_err() {
                return self.report("请在 notes/ 中填写以 .md 结尾的文件名。");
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
                announce_for_accessibility("笔记已保存");
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                self.report(if replacing {
                    "磁盘上的笔记已修改。请另存为副本。"
                } else {
                    "文件名已存在。请使用其他名称。"
                })
            }
            Err(_) => self.report("无法保存笔记。草稿仍保留。"),
        }
    }

    fn report(self, error: &'static str) {
        self.error.set(error);
        announce_for_accessibility(error);
    }
}

fn markdown() -> FileFilter {
    FileFilter::new("Markdown", ["md"])
}
