use std::{future::Future, io, path::PathBuf};

use nsh_base::alert_dialog;
use nsh_core::{
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
    prelude::*,
};

use super::{Diagnostic, Feedback};
use crate::{atomic_file, note_file};

#[derive(Clone, Copy)]
pub(super) struct NoteFiles {
    pub draft: Signal<String>,
    pub revision: Signal<u64>,
    pub busy: Signal<bool>,
    path: Signal<Option<PathBuf>>,
    saved: Signal<String>,
    error: Signal<Option<Diagnostic>>,
}

impl NoteFiles {
    pub fn new(draft: Signal<String>) -> Self {
        Self {
            draft,
            revision: signal(0),
            busy: signal(false),
            path: signal(None),
            saved: signal(draft.get_untracked()),
            error: signal(None),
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
            self.saved.set(text.clone());
            self.path.set(Some(path));
            self.draft.set(text);
            self.revision.update(|revision| *revision += 1);
        }
    }

    pub async fn save(self, copy: bool) {
        self.error.set(None);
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
                .file_name("笔记.md")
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
                announce_for_accessibility("笔记已保存");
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
