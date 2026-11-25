use std::{
    io,
    path::{Path, PathBuf},
};

pub(crate) fn directory() -> io::Result<PathBuf> {
    Ok(std::env::current_dir()?.join("notes"))
}

pub(crate) fn validate_path(path: &Path, directory: &Path) -> io::Result<()> {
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
        assert!(validate_path(&note, dir.path().parent().unwrap()).is_err());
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
