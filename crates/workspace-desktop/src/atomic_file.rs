use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub(crate) fn read(path: &Path) -> io::Result<String> {
    regular_file(path)?;
    fs::read_to_string(path)
}

fn regular_file(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Not a regular file",
        ));
    }
    Ok(metadata)
}

pub(crate) fn save(path: &Path, text: &str, previous: Option<&str>) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(text.as_bytes())?;
    if let Some(previous) = previous {
        let permissions = regular_file(path)?.permissions();
        if permissions.readonly() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        temp.as_file().set_permissions(permissions)?;
        temp.as_file().sync_all()?;
        // shortcut: detect external edits before replacement, use file locking if concurrent writers need serialization.
        if read(path)? != previous {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "File changed on disk",
            ));
        }
        temp.persist(path).map_err(|err| err.error)?;
    } else {
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path).map_err(|err| err.error)?;
    }
    Ok(())
}
