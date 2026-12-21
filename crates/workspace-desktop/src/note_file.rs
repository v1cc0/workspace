use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use workspace_protocol::{NOTE_MARKDOWN_LIMIT, NOTE_TITLE_LIMIT, NoteFormat, NoteText};

pub(crate) fn import_paths(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let directory = directory.canonicalize()?;
    // shortcut: import direct children only, add recursion if users want to include subfolders.
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file() && format(&path).is_some() {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

pub(crate) fn format(path: &Path) -> Option<NoteFormat> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("mdx") {
        Some(NoteFormat::Mdx)
    } else if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
        Some(NoteFormat::Markdown)
    } else {
        None
    }
}

pub(crate) fn extension(format: NoteFormat) -> &'static str {
    match format {
        NoteFormat::Markdown => "md",
        NoteFormat::Mdx => "mdx",
    }
}

pub(crate) fn import_text(path: &Path) -> io::Result<(String, NoteText)> {
    let text = read_source(path)?;
    Ok((import_id(path, &text.markdown), text))
}

pub(crate) fn read_source(path: &Path) -> io::Result<NoteText> {
    let format = format(path).ok_or(io::ErrorKind::InvalidInput)?;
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
    Ok(NoteText {
        title: title(path),
        markdown,
        format,
    })
}

fn import_id(path: &Path, markdown: &str) -> String {
    URL_SAFE_NO_PAD.encode(
        Sha256::new()
            .chain_update(b"workspace/import/v1\0")
            .chain_update(path.as_os_str().as_encoded_bytes())
            .chain_update([0])
            .chain_update(markdown.as_bytes())
            .finalize(),
    )
}

fn title(path: &Path) -> String {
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
    TooLarge,
    Write(io::Error),
}

pub(crate) fn save_source(
    path: &Path,
    directory: Option<&Path>,
    text: &str,
    source_format: NoteFormat,
    previous: Option<&str>,
) -> Result<(), SaveError> {
    if format(path) != Some(source_format)
        || directory.is_some_and(|directory| !inside_directory(path, directory).unwrap_or(false))
    {
        return Err(SaveError::InvalidPath);
    }
    if text.len() > NOTE_MARKDOWN_LIMIT {
        return Err(SaveError::TooLarge);
    }
    crate::atomic_file::save(path, text, previous).map_err(SaveError::Write)
}

fn inside_directory(path: &Path, directory: &Path) -> io::Result<bool> {
    Ok(path.parent().map(Path::canonicalize).transpose()? == Some(directory.canonicalize()?))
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
            save_source(
                &note,
                dir.path().parent(),
                "outside",
                NoteFormat::Markdown,
                None
            ),
            Err(SaveError::InvalidPath)
        ));
        Ok(())
    }

    #[test]
    fn mdx_source_round_trips_without_changing_extension_or_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let source = "# 你好🙂\r\n\r\n<Card title={\"日本語\"} />\r\n";
        let original = dir.path().join("输入.MDX");
        let copy = dir.path().join("输出.mdx");
        fs::write(&original, source).unwrap();
        assert_eq!(
            import_paths(dir.path()).unwrap(),
            std::slice::from_ref(&original)
        );
        let (_, note) = import_text(&original).unwrap();
        assert_eq!(note.format, NoteFormat::Mdx);
        assert_eq!(note.markdown, source);
        save_source(&copy, Some(dir.path()), &note.markdown, note.format, None).unwrap();
        assert_eq!(read_source(&copy).unwrap().markdown, source);
        assert!(matches!(
            save_source(
                &copy.with_extension("md"),
                Some(dir.path()),
                source,
                note.format,
                None
            ),
            Err(SaveError::InvalidPath)
        ));
    }

    #[test]
    fn mdx_source_size_limit_applies_to_open_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversized.mdx");
        let oversized = "字".repeat(NOTE_MARKDOWN_LIMIT / 3 + 1);
        assert!(matches!(
            save_source(&path, Some(dir.path()), &oversized, NoteFormat::Mdx, None),
            Err(SaveError::TooLarge)
        ));
        assert!(!path.exists());
        fs::write(&path, oversized).unwrap();
        assert!(
            matches!(read_source(&path), Err(error) if error.kind() == io::ErrorKind::InvalidData)
        );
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
