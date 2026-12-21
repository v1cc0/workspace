//! Local document reads rooted at an explicit picker approval.

use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use cap_std::{ambient_authority, fs::Dir};
use percent_encoding::percent_decode_str;
use workspace_protocol::{NOTE_MARKDOWN_LIMIT, NoteFormat};

#[derive(Clone, Debug)]
pub struct LocalDocumentRoot(Arc<Dir>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDocumentKind {
    Editable(NoteFormat),
    InertSource,
}

#[derive(Debug)]
pub struct LocalDocument {
    root: LocalDocumentRoot,
    path: PathBuf,
    pub kind: LocalDocumentKind,
    pub source: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

#[derive(Debug)]
pub enum LocalNavigation {
    Document(LocalDocument),
    Fragment(String),
}

impl LocalDocumentRoot {
    /// Only pass an absolute directory returned by an explicit user picker.
    pub fn from_picked_directory(directory: &Path) -> io::Result<Self> {
        if !directory.is_absolute() {
            return Err(blocked_path());
        }
        Ok(Self(Arc::new(Dir::open_ambient_dir(
            directory,
            ambient_authority(),
        )?)))
    }

    /// Only pass an absolute file returned by an explicit user picker.
    pub fn from_picked_file(file: &Path) -> io::Result<LocalDocument> {
        let parent = file.parent().ok_or_else(blocked_path)?;
        let name = file.file_name().ok_or_else(blocked_path)?;
        // A picker supplies a literal filename, not a link to percent-decode.
        if !name.to_str().is_some_and(safe_component) {
            return Err(blocked_path());
        }
        Self::from_picked_directory(parent)?.read(PathBuf::from(name), None, None)
    }

    /// Open a link relative to an explicitly approved directory.
    pub fn open_link(&self, href: &str) -> io::Result<LocalNavigation> {
        self.follow(None, href)
    }

    fn follow(&self, from: Option<&Path>, href: &str) -> io::Result<LocalNavigation> {
        let (href, fragment) = split(href, '#');
        let (path, query) = split(href, '?');
        let path = if path.is_empty() {
            let from = from.ok_or_else(blocked_path)?;
            if query.is_none() {
                return fragment
                    .map(|value| LocalNavigation::Fragment(value.to_owned()))
                    .ok_or_else(blocked_path);
            }
            from.to_owned()
        } else {
            resolve_path(from.and_then(Path::parent).unwrap_or(Path::new("")), path)?
        };
        self.read(path, query, fragment)
            .map(LocalNavigation::Document)
    }

    fn read(
        &self,
        path: PathBuf,
        query: Option<&str>,
        fragment: Option<&str>,
    ) -> io::Result<LocalDocument> {
        let kind = match crate::note_file::format(&path) {
            Some(format) => LocalDocumentKind::Editable(format),
            None if path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|ext| {
                    ["htm", "html", "svg"]
                        .iter()
                        .any(|v| ext.eq_ignore_ascii_case(v))
                }) =>
            {
                LocalDocumentKind::InertSource
            }
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "unsupported local document",
                ));
            }
        };
        let not_regular = || io::Error::new(io::ErrorKind::InvalidInput, "not a regular document");
        if !self.0.metadata(&path)?.is_file() {
            return Err(not_regular());
        }
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            // The entry can change after the metadata check; don't block on a FIFO.
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        // The open itself is scoped, and only the opened handle controls what is read.
        let file = self.0.open_with(&path, &options)?;
        if !file.metadata()?.is_file() {
            return Err(not_regular());
        }
        let mut bytes = Vec::new();
        file.take(NOTE_MARKDOWN_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > NOTE_MARKDOWN_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "local document exceeds 1 MiB",
            ));
        }
        let source = String::from_utf8(bytes).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "local document is not UTF-8")
        })?;
        Ok(LocalDocument {
            root: self.clone(),
            path,
            kind,
            source,
            query: query.map(str::to_owned),
            fragment: fragment.map(str::to_owned),
        })
    }
}

impl LocalDocument {
    /// A display path relative to the approval; the path itself grants no access.
    pub fn relative_path(&self) -> &Path {
        &self.path
    }

    /// Resolve against this document and retain its original directory approval.
    pub fn open_link(&self, href: &str) -> io::Result<LocalNavigation> {
        self.root.follow(Some(&self.path), href)
    }
}

fn split(value: &str, delimiter: char) -> (&str, Option<&str>) {
    value
        .split_once(delimiter)
        .map_or((value, None), |(a, b)| (a, Some(b)))
}

fn blocked_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "unapproved local document path",
    )
}

fn safe_component(component: &str) -> bool {
    !component.is_empty()
        && !component.contains(|c: char| matches!(c, '/' | '\\' | ':') || c.is_control())
        && !(cfg!(windows) && component.ends_with(['.', ' ']))
}

fn resolve_path(base: &Path, href: &str) -> io::Result<PathBuf> {
    let mut path = base.to_owned();
    let mut components = href.split('/').peekable();
    while let Some(raw) = components.next() {
        if raw.match_indices('%').any(|(i, _)| {
            !raw.as_bytes()
                .get(i + 1..i + 3)
                .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
        }) {
            return Err(blocked_path());
        }
        let component = percent_decode_str(raw)
            .decode_utf8()
            .map_err(|_| blocked_path())?;
        match component.as_ref() {
            "." if components.peek().is_some() => (),
            ".." if components.peek().is_some() && path.pop() => (),
            "." | ".." => return Err(blocked_path()),
            part if safe_component(part) => path.push(part),
            _ => return Err(blocked_path()),
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn document(navigation: LocalNavigation) -> LocalDocument {
        match navigation {
            LocalNavigation::Document(document) => document,
            LocalNavigation::Fragment(_) => panic!("expected a document"),
        }
    }

    #[test]
    fn opens_unicode_and_nested_sources_with_url_suffixes() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let picked = fixture.path().join("起点 #%.MARKDOWN");
        fs::write(&picked, "# 起点🙂\r\n")?;
        fs::create_dir(fixture.path().join("nested"))?;
        fs::write(fixture.path().join("nested/笔记+.MDX"), "<Card />\r\n")?;
        let source = LocalDocumentRoot::from_picked_file(&picked)?;
        assert_eq!(
            source.kind,
            LocalDocumentKind::Editable(NoteFormat::Markdown)
        );
        assert_eq!(source.source, "# 起点🙂\r\n");

        let nested = document(source.open_link("./nested/%E7%AC%94%E8%AE%B0+.MD%58?q=../x#标题")?);
        assert_eq!(nested.relative_path(), Path::new("nested/笔记+.MDX"));
        assert_eq!(nested.kind, LocalDocumentKind::Editable(NoteFormat::Mdx));
        assert_eq!(nested.source, "<Card />\r\n");
        assert_eq!(nested.query.as_deref(), Some("q=../x"));
        assert_eq!(nested.fragment.as_deref(), Some("标题"));
        let back = document(nested.open_link("../起点%20%23%25.MARKDOWN")?);
        assert_eq!(back.relative_path(), Path::new("起点 #%.MARKDOWN"));
        assert_eq!(back.source, source.source);
        let same = document(nested.open_link("?new#section?q")?);
        assert_eq!(same.relative_path(), nested.relative_path());
        assert_eq!(same.query.as_deref(), Some("new"));
        assert_eq!(same.fragment.as_deref(), Some("section?q"));
        fs::remove_file(fixture.path().join(nested.relative_path()))?;
        assert!(
            matches!(nested.open_link("#%E5%88%86"), Ok(LocalNavigation::Fragment(id)) if id == "%E5%88%86")
        );
        Ok(())
    }

    #[test]
    fn rejects_escape_and_scheme_like_paths() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let approved = fixture.path().join("notes");
        let sibling = fixture.path().join("notes-backup");
        fs::create_dir(&approved)?;
        fs::create_dir(&sibling)?;
        fs::write(sibling.join("outside.md"), "outside")?;
        let root = LocalDocumentRoot::from_picked_directory(&approved)?;
        for href in [
            "../notes-backup/outside.md",
            "%2e%2e/notes-backup/outside.md",
            "a/../../outside.md",
            "/outside.md",
            "//server/outside.md",
            "%2Foutside.md",
            "nested%2Foutside.md",
            "\\\\server\\outside.md",
            "nested%5Coutside.md",
            "C:/outside.md",
            "C:outside.md",
            "nested/C%3Aoutside.md",
            "file:///outside.md",
            "https://server/outside.md",
            "javascript:outside.md",
            "data:text/plain,outside.md",
            "c%3A/outside.md",
            "note.md::$DATA",
            "x%00.md",
            "x%0A.md",
            "x%GG.md",
            "x%.md",
            "%FF.md",
            "x.md/",
            "x.md/.",
            "#fragment",
        ] {
            assert_eq!(
                root.open_link(href).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied,
                "{href}"
            );
        }
        assert!(LocalDocumentRoot::from_picked_file(Path::new("relative.md")).is_err());
        assert!(LocalDocumentRoot::from_picked_directory(Path::new(".")).is_err());
        Ok(())
    }

    #[test]
    fn opens_only_supported_regular_utf8_documents_within_the_byte_limit() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = LocalDocumentRoot::from_picked_directory(fixture.path())?;
        for name in ["source.HTM", "source.HTML", "source.SVG"] {
            let raw = "<script>not executed</script>\r\n";
            fs::write(fixture.path().join(name), raw)?;
            let source = document(root.open_link(name)?);
            assert_eq!(source.kind, LocalDocumentKind::InertSource);
            assert_eq!(source.source, raw);
        }
        fs::create_dir(fixture.path().join("directory.md"))?;
        assert_eq!(
            root.open_link("directory.md").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            root.open_link("unknown.txt").unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            root.open_link("missing.md").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::write(fixture.path().join("invalid.md"), [0xff])?;
        assert_eq!(
            root.open_link("invalid.md").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let limit = fixture.path().join("limit.md");
        fs::write(&limit, vec![b'a'; NOTE_MARKDOWN_LIMIT])?;
        assert_eq!(
            document(root.open_link("limit.md")?).source.len(),
            NOTE_MARKDOWN_LIMIT
        );
        fs::write(&limit, vec![b'a'; NOTE_MARKDOWN_LIMIT + 1])?;
        assert_eq!(
            root.open_link("limit.md").unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn blocks_escaping_symlinks_and_keeps_the_approved_directory_handle() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let fixture = tempfile::tempdir()?;
        let approved = fixture.path().join("docs");
        let sibling = fixture.path().join("docs-outside");
        fs::create_dir(&approved)?;
        fs::create_dir(&sibling)?;
        fs::write(approved.join("source.md"), "approved")?;
        fs::write(sibling.join("source.md"), "outside")?;
        let root = LocalDocumentRoot::from_picked_directory(&approved)?;
        symlink("../docs-outside/source.md", approved.join("relative.md"))?;
        symlink(sibling.join("source.md"), approved.join("absolute.md"))?;
        symlink("../docs-outside", approved.join("nested"))?;
        for href in ["relative.md", "absolute.md", "nested/source.md"] {
            assert_eq!(
                root.open_link(href).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        fs::rename(&approved, fixture.path().join("moved"))?;
        symlink(&sibling, &approved)?;
        assert_eq!(document(root.open_link("source.md")?).source, "approved");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn racing_symlink_replacements_never_read_outside() -> io::Result<()> {
        use std::{os::unix::fs::symlink, sync::Barrier, thread};

        let fixture = tempfile::tempdir()?;
        let approved = fixture.path().join("approved");
        fs::create_dir(&approved)?;
        fs::write(approved.join("inside.md"), "inside")?;
        fs::write(fixture.path().join("outside.md"), "outside")?;
        symlink("inside.md", approved.join("switch.md"))?;
        let root = LocalDocumentRoot::from_picked_directory(&approved)?;
        let start = Barrier::new(2);
        thread::scope(|scope| {
            let swap = scope.spawn(|| -> io::Result<()> {
                start.wait();
                for target in ["../outside.md", "inside.md"].into_iter().cycle().take(128) {
                    symlink(target, approved.join("next.md"))?;
                    fs::rename(approved.join("next.md"), approved.join("switch.md"))?;
                }
                Ok(())
            });
            start.wait();
            for _ in 0..256 {
                match root.open_link("switch.md") {
                    Ok(navigation) => assert_eq!(document(navigation).source, "inside"),
                    Err(error) => assert_eq!(error.kind(), io::ErrorKind::PermissionDenied),
                }
            }
            swap.join().unwrap()
        })
    }
}
