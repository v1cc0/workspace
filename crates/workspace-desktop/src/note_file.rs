use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use workspace_protocol::{NOTE_MARKDOWN_LIMIT, NOTE_TITLE_LIMIT, NoteText};

pub(crate) fn import_paths(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let directory = directory.canonicalize()?;
    // shortcut: import direct children only, add recursion if users want to include subfolders.
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
                })
        {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

pub(crate) fn import_text(path: &Path) -> io::Result<(String, NoteText)> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut markdown = String::new();
    file.take(NOTE_MARKDOWN_LIMIT as u64 + 1)
        .read_to_string(&mut markdown)?;
    if markdown.len() > NOTE_MARKDOWN_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let id = URL_SAFE_NO_PAD.encode(
        Sha256::new()
            .chain_update(b"workspace/import/v1\0")
            .chain_update(path.as_os_str().as_encoded_bytes())
            .chain_update([0])
            .chain_update(markdown.as_bytes())
            .finalize(),
    );
    Ok((
        id,
        NoteText {
            title: title(path),
            markdown,
        },
    ))
}

pub(crate) fn title(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|c| !c.is_control())
        .take(NOTE_TITLE_LIMIT as usize)
        .collect()
}

pub(crate) fn create_directory() -> io::Result<PathBuf> {
    let directory = std::env::current_dir()?.join("notes");
    fs::create_dir_all(&directory)?;
    Ok(directory)
}

#[derive(Debug)]
pub(crate) enum SaveError {
    InvalidPath,
    Write(io::Error),
}

pub(crate) fn save_markdown(
    path: &Path,
    directory: Option<&Path>,
    text: &str,
    previous: Option<&str>,
) -> Result<(), SaveError> {
    if let Some(directory) = directory {
        validate_path(path, directory).map_err(|_| SaveError::InvalidPath)?;
    }
    crate::atomic_file::save(path, text, previous).map_err(SaveError::Write)
}

fn validate_path(path: &Path, directory: &Path) -> io::Result<()> {
    let is_markdown = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
    if !is_markdown
        || path.parent().map(Path::canonicalize).transpose()? != Some(directory.canonicalize()?)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a Markdown file directly inside notes/",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::atomic_file::{read, save};

    #[test]
    fn saves_empty_and_unicode_notes_without_clobbering_other_edits() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let note = dir.path().join("工作.md");
        validate_path(&note, dir.path())?;
        save(&note, "", None)?;
        assert_eq!(read(&note)?, "");
        save(&note, "你好🙂\n", Some(""))?;
        assert_eq!(read(&note)?, "你好🙂\n");
        assert!(save(&note, "意外覆盖", None).is_err());
        fs::write(&note, "外部修改")?;
        assert!(save(&note, "草稿", Some("你好🙂\n")).is_err());
        assert_eq!(read(&note)?, "外部修改");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        fs::write(&note, [0xff])?;
        assert_eq!(read(&note).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(matches!(
            save_markdown(&note, dir.path().parent(), "outside", None),
            Err(SaveError::InvalidPath)
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn does_not_read_or_replace_links() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("target.md");
        let link = dir.path().join("link.md");
        fs::write(&target, "原文")?;
        std::os::unix::fs::symlink(&target, &link)?;
        assert!(read(&link).is_err());
        assert!(save(&link, "覆盖", Some("原文")).is_err());
        assert!(save(&link, "覆盖", None).is_err());
        assert_eq!(read(&target)?, "原文");
        assert!(link.symlink_metadata()?.is_symlink());
        Ok(())
    }
}
