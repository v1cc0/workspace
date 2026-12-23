use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::Path,
};

use cap_primitives::fs::FollowSymlinks;
use cap_std::fs::{Dir, Metadata, OpenOptions};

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

/// Compare identities obtained from the scoped filesystem, rather than display paths.
pub(crate) fn same_file(left: &Metadata, right: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        (left.dev(), left.ino()) == (right.dev(), right.ino())
    }
    #[cfg(windows)]
    {
        use cap_primitives::fs::_WindowsByHandle;
        let identity = |file: &Metadata| file.volume_serial_number().zip(file.file_index());
        identity(left).is_some_and(|id| Some(id) == identity(right))
    }
}

pub(crate) fn replace_in(dir: &Dir, name: &OsStr, text: &str, previous: &str) -> io::Result<()> {
    let name = Path::new(name);
    if !matches!(name.components().next(), Some(std::path::Component::Normal(part)) if part == name.as_os_str())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let changed = || io::Error::new(io::ErrorKind::AlreadyExists, "File changed on disk");
    let entry = dir.symlink_metadata(name)?;
    if !entry.is_file() {
        return Err(changed());
    }
    let mut read = OpenOptions::new();
    read.read(true)._cap_fs_ext_follow(FollowSymlinks::No);
    let mut create = OpenOptions::new();
    create.write(true).create_new(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        read.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
        create.mode(0o600);
    }
    let source = dir.open_with(name, &read)?;
    let metadata = source.metadata()?;
    if !metadata.is_file() || !same_file(&entry, &metadata) {
        return Err(changed());
    }
    let permissions = metadata.permissions();
    if permissions.readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let nonce = getrandom::u64().map_err(io::Error::other)?;
    let temp = format!(".workspace-save-{nonce:016x}.tmp");
    let mut scratch = dir.open_with(&temp, &create)?;
    let result = (|| {
        scratch.write_all(text.as_bytes())?;
        scratch.set_permissions(permissions)?;
        scratch.sync_all()?;
        let mut actual = Vec::new();
        // shortcut: reject stale bytes just before rename, add writer coordination for strict serialization.
        source
            .take(previous.len() as u64 + 1)
            .read_to_end(&mut actual)?;
        let entry = dir.symlink_metadata(name)?;
        if actual != previous.as_bytes() || !entry.is_file() || !same_file(&entry, &metadata) {
            return Err(changed());
        }
        dir.rename(&temp, dir, name)
    })();
    drop(scratch);
    if result.is_err()
        && let Err(error) = dir.remove_file(&temp)
        && error.kind() != io::ErrorKind::NotFound
    {
        log::warn!("Could not remove temporary save file ({:?})", error.kind());
    }
    result
}
