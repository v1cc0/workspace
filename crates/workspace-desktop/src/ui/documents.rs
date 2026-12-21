use std::{cell::Cell, io, path::PathBuf, rc::Rc, sync::Arc};

use nsh_core::{
    element::{after_render, blocking},
    geometry::{Point, Points},
    prelude::*,
};
use url::Url;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use workspace_protocol::servo::{HistoryPosition, MAX_DOCUMENT_HISTORY, NavigationId};
use workspace_protocol::{
    NoteFormat,
    servo::{is_web_url, normalize_url},
};

use super::{Diagnostic, Feedback, note_files::NoteFiles};
use crate::document::{LocalDocument, LocalDocumentKind, LocalNavigation};

#[derive(Clone, Debug)]
pub(super) enum LinkBase {
    Local(Arc<LocalDocument>),
    Web(Url),
}

#[derive(Debug, PartialEq, Eq)]
enum Destination<'a> {
    Web(Url),
    Local(&'a str),
    Anchor(&'a str),
}

fn destination<'a>(
    href: &'a str,
    base: Option<&LinkBase>,
    address: bool,
) -> Option<Destination<'a>> {
    let href = href.trim_matches(' ');
    if href.is_empty() || href.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    if !address && let Some(fragment) = href.strip_prefix('#') {
        return Some(Destination::Anchor(fragment));
    }
    let (prefix, rest) = href.split_once(':').unwrap_or(("", ""));
    let explicit_web = prefix.eq_ignore_ascii_case("http") || prefix.eq_ignore_ascii_case("https");
    let url = if explicit_web {
        if !rest.starts_with("//") {
            return None;
        }
        Url::parse(href).ok()?
    } else if address {
        // Bare addresses may have ports; a scheme-like prefix cannot grant a different URL type.
        if href.starts_with(['/', '#', '?'])
            || (!prefix.is_empty()
                && !prefix.contains('.')
                && !prefix.starts_with('[')
                && !prefix.eq_ignore_ascii_case("localhost"))
        {
            return None;
        }
        Url::parse(&normalize_url(href)?).ok()?
    } else if let Some(LinkBase::Web(base)) = base {
        base.join(href).ok()?
    } else if matches!(base, Some(LinkBase::Local(_)))
        && !href.starts_with('/')
        && !href.split(['/', '?', '#']).next()?.contains(':')
    {
        return Some(Destination::Local(href));
    } else {
        return None;
    };
    is_web_url(&url).then_some(Destination::Web(url))
}

// Only the address field accepts a bare host name. Links need a web or document base.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn address_url(value: &str) -> Option<Url> {
    match destination(value, None, true)? {
        Destination::Web(url) => Some(url),
        _ => None,
    }
}

#[derive(Clone, PartialEq)]
struct Origin {
    browser: bool,
    preview: Option<Rc<ReadOnlyDocument>>,
    focus: ElementRef,
    fallback: Option<ElementRef>,
}

pub(crate) struct ReadOnlyDocument {
    pub title: String,
    pub source: SharedString,
    pub web: Option<(Url, NoteFormat)>,
    pub(super) preview_scroll: Cell<Option<Point<Points>>>,
    origin: Origin,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    browser_back: Option<NavigationId>,
}

impl PartialEq for ReadOnlyDocument {
    fn eq(&self, other: &Self) -> bool {
        // Reopening the same URL starts a new preview; Back reuses its original entry.
        std::ptr::eq(self, other)
    }
}

pub(super) enum NoteLanding {
    Anchor(String),
    Scroll(Point<Points>),
}

#[derive(Clone, Copy)]
pub(crate) struct Documents {
    browser: Signal<bool>,
    pub editor: ElementRef,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub browser_field: ElementRef,
    pub preview_heading: ElementRef,
    pub(super) note_scroll: Stored<Point<Points>>,
    pub(super) note_landing: Stored<Option<NoteLanding>>,
    pub preview: Signal<Option<Rc<ReadOnlyDocument>>>,
    pub error: Signal<Option<Diagnostic>>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub remote_request: Signal<(u64, Option<Url>, Option<NavigationId>)>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    remote_origin: Stored<Option<(u64, Origin)>>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    browser_origins: Signal<Vec<(HistoryPosition, Origin)>>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub remote_back: Signal<Option<NavigationId>>,
}

impl Documents {
    pub(crate) fn new(browser: Signal<bool>) -> Self {
        Self {
            browser,
            editor: element_ref(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            browser_field: element_ref(),
            preview_heading: element_ref(),
            note_scroll: stored(Point::default()),
            note_landing: stored(None),
            preview: signal(None),
            error: signal(None),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            remote_request: signal((0, None, None)),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            remote_origin: stored(None),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            browser_origins: signal(Vec::new()),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            remote_back: signal(None),
        }
    }

    pub fn preview_visible(self) -> bool {
        !self.browser.get() && self.preview.with(Option::is_some)
    }

    pub fn notes_feedback(self, original: Feedback) -> Feedback {
        if self.preview_visible() {
            Feedback {
                message: "文档 · 只读".into(),
                error: None,
            }
        } else {
            original
        }
    }

    fn origin(self, focus: ElementRef) -> Origin {
        self.origin_with_fallback(focus, None)
    }

    fn origin_with_fallback(self, focus: ElementRef, fallback: Option<ElementRef>) -> Origin {
        Origin {
            browser: self.browser.get_untracked(),
            preview: self.preview.get_untracked(),
            focus,
            fallback,
        }
    }

    fn restore(self, origin: &Origin) {
        let focus = origin.focus;
        let fallback = origin.fallback;
        batch(|| {
            self.preview.set(origin.preview.clone());
            self.browser.set(origin.browser);
        });
        after_render(move || {
            let target = if focus.node().is_some() {
                Some(focus)
            } else {
                fallback.filter(|target| target.node().is_some())
            };
            if let Some(target) = target {
                target.focus();
                target.set_accessibility_focus();
            }
        });
    }

    pub fn back(self) {
        if let Some(current) = self.preview.get_untracked() {
            self.error.set(None);
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            self.remote_back.set(current.browser_back);
            self.restore(&current.origin);
        }
    }

    pub(super) fn back_local(self, files: NoteFiles) {
        let origin = self.origin(self.editor);
        files.run(async move {
            if self.confirm_note_navigation(files, &origin).await {
                batch(|| {
                    if let Some(scroll) = files.restore_local() {
                        self.land_note(files, NoteLanding::Scroll(scroll));
                    }
                });
            }
        });
    }

    async fn confirm_note_navigation(self, files: NoteFiles, origin: &Origin) -> bool {
        let edit_revision = files.edit_revision.get_untracked();
        let rendered = files.rendered.get_untracked();
        self.origin(origin.focus) == *origin
            && files.confirm_discard().await
            && self.origin(origin.focus) == *origin
            && files.edit_revision.get_untracked() == edit_revision
            && files.rendered.get_untracked() == rendered
    }

    fn land_note(self, files: NoteFiles, landing: NoteLanding) {
        let rendered = matches!(landing, NoteLanding::Scroll(_));
        self.note_landing.replace(Some(landing));
        self.error.set(None);
        self.preview.set(None);
        self.browser.set(false);
        files.rendered.set(rendered);
    }

    pub fn show_editor(self) {
        batch(|| {
            self.note_landing.replace(None);
            self.preview.set(None);
            self.browser.set(false);
        });
        after_render(move || {
            self.editor.focus();
            self.editor.set_accessibility_focus();
        });
    }

    fn show_preview(self, preview: ReadOnlyDocument) {
        batch(|| {
            self.error.set(None);
            self.preview.set(Some(Rc::new(preview)));
            self.browser.set(false);
        });
        after_render(move || {
            self.preview_heading.focus();
            self.preview_heading.set_accessibility_focus();
        });
    }

    pub(super) fn follow(
        self,
        href: &str,
        base: Option<LinkBase>,
        focus: ElementRef,
        files: NoteFiles,
        anchor: impl FnOnce(&str),
    ) {
        self.follow_with_fallback(href, base, focus, None, files, anchor);
    }

    pub(super) fn follow_with_fallback(
        self,
        href: &str,
        base: Option<LinkBase>,
        focus: ElementRef,
        fallback: Option<ElementRef>,
        files: NoteFiles,
        anchor: impl FnOnce(&str),
    ) {
        self.error.set(None);
        let origin = self.origin_with_fallback(focus, fallback);
        match destination(href, base.as_ref(), false) {
            Some(Destination::Anchor(fragment)) => anchor(fragment),
            Some(Destination::Web(url)) => self.open_web(url, origin),
            Some(Destination::Local(href)) => {
                let Some(LinkBase::Local(base)) = base else {
                    return;
                };
                let href = href.to_owned();
                let scroll = self.note_scroll.get();
                if files.busy.get_untracked() {
                    self.report("笔记正在处理。请稍后重试。");
                    return;
                }
                files.run(async move {
                    match blocking(move || base.open_link(&href)).await {
                        Ok(Ok(LocalNavigation::Document(document))) => {
                            self.open_local(files, document, None, origin, scroll).await;
                        }
                        Ok(Ok(LocalNavigation::Fragment(_))) => (),
                        Ok(Err(error)) => self.local_error(&error),
                        Err(_) => self.report("无法读取本机文档。"),
                    }
                });
            }
            None => self.report("链接无效或没有访问本机文件的权限。"),
        }
    }

    pub(super) async fn open_picked(
        self,
        files: NoteFiles,
        path: PathBuf,
        document: LocalDocument,
    ) {
        self.open_local(
            files,
            document,
            Some(path),
            self.origin(self.editor),
            Point::default(),
        )
        .await;
    }

    async fn open_local(
        self,
        files: NoteFiles,
        mut document: LocalDocument,
        path: Option<PathBuf>,
        origin: Origin,
        scroll: Point<Points>,
    ) {
        if self.origin(origin.focus) != origin {
            return;
        }
        match document.kind {
            LocalDocumentKind::Editable(format) => {
                if self.confirm_note_navigation(files, &origin).await {
                    let fragment = document.fragment.take();
                    batch(|| {
                        files.open_document(document, format, path, scroll);
                        if let Some(fragment) = fragment {
                            self.land_note(files, NoteLanding::Anchor(fragment));
                        } else {
                            self.show_editor();
                        }
                    });
                }
            }
            LocalDocumentKind::InertSource => self.show_preview(ReadOnlyDocument {
                title: document.relative_path().to_string_lossy().into_owned(),
                source: document.source.into(),
                web: None,
                preview_scroll: Cell::default(),
                origin,
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                browser_back: None,
            }),
        }
    }

    fn open_web(self, url: Url, origin: Origin) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let request = self
                .remote_request
                .with_untracked(|entry| entry.0.wrapping_add(1));
            let mut preview = (!origin.browser)
                .then(|| origin.preview.as_deref())
                .flatten();
            let opener = loop {
                match preview {
                    Some(document) if document.browser_back.is_none() => {
                        preview = document.origin.preview.as_deref();
                    }
                    Some(document) => break document.browser_back,
                    None => break None,
                }
            };
            self.remote_origin.replace(Some((request, origin)));
            batch(|| {
                self.browser.set(true);
                self.remote_request.set((request, Some(url), opener));
            });
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (url, origin);
            self.report("此平台暂不支持在 Workspace 中浏览网页。");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn has_remote_origin(self) -> bool {
        self.remote_origin.with(|origin| origin.is_some())
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn clear_remote_origin(self) {
        self.remote_origin.replace(None);
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn take_remote_origin(self, request: u64) -> Option<Origin> {
        self.remote_origin.with(|pending| {
            if pending.as_ref().is_some_and(|(id, _)| *id == request) {
                pending.take().map(|(_, origin)| origin)
            } else {
                None
            }
        })
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn close_remote_origin(self, request: u64) {
        self.take_remote_origin(request);
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn confirm_browser_origin(self, request: u64, position: HistoryPosition) -> bool {
        let Some(origin) = self.take_remote_origin(request) else {
            return false;
        };
        self.browser_origins.update(|origins| {
            origins.retain(|(at, _)| at.view != position.view || at.index < position.index);
            if origins.len() == MAX_DOCUMENT_HISTORY {
                origins.remove(0);
            }
            origins.push((position, origin));
        });
        true
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn clear_browser_origins(self) {
        self.browser_origins.set(Vec::new());
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn close_browser_view(self, view: u64) {
        self.browser_origins
            .update(|origins| origins.retain(|(at, _)| at.view != view));
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn visit_browser_history(self, current: HistoryPosition, replaced: bool) {
        // Moving before or replacing an opener can reuse its history index.
        self.browser_origins.update(|origins| {
            origins.retain(|(at, _)| {
                at.view != current.view || at.index < current.index || (*at == current && !replaced)
            });
        });
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn browser_can_return(self, current: Option<HistoryPosition>) -> bool {
        self.browser_origins
            .with(|origins| origins.iter().any(|(at, _)| Some(*at) == current))
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn back_from_browser(self, current: Option<HistoryPosition>) -> bool {
        let mut origin = None;
        self.browser_origins.update(|origins| {
            if let Some(index) = origins.iter().position(|(at, _)| Some(*at) == current) {
                origin = Some(origins.remove(index).1);
            }
        });
        let Some(origin) = origin else {
            return false;
        };
        self.clear_remote_origin();
        self.error.set(None);
        self.restore(&origin);
        true
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn open_remote(
        self,
        url: Url,
        format: NoteFormat,
        source: &str,
        navigation: Option<NavigationId>,
        request: Option<u64>,
    ) {
        let origin = match request {
            Some(request) => {
                let Some(origin) = self.take_remote_origin(request) else {
                    return;
                };
                origin
            }
            None => self.origin(self.browser_field),
        };
        if self.browser.get_untracked() {
            self.remote_back.set(None);
            self.show_preview(ReadOnlyDocument {
                browser_back: navigation.filter(|_| origin.browser),
                title: url.to_string(),
                source: Arc::<str>::from(source).into(),
                web: Some((url, format)),
                preview_scroll: Cell::default(),
                origin,
            });
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn remote_document_error(self, message: &str, request: Option<u64>) {
        match request {
            Some(request) => {
                if let Some(origin) = self.take_remote_origin(request) {
                    self.return_remote_error(message, Some(origin));
                }
            }
            None => self.report(message),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn remote_error(self, message: &str) {
        self.return_remote_error(
            message,
            self.remote_origin.replace(None).map(|(_, origin)| origin),
        );
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn return_remote_error(self, message: &str, origin: Option<Origin>) {
        if let Some(origin) = origin
            && self.browser.get_untracked()
        {
            self.restore(&origin);
        }
        self.report(message);
    }

    pub(super) fn local_error(self, error: &io::Error) {
        self.report(match error.kind() {
            io::ErrorKind::PermissionDenied => "没有访问该本机文件的权限。",
            io::ErrorKind::NotFound => "找不到该本机文件。",
            io::ErrorKind::Unsupported => "不支持此本机文件格式。",
            io::ErrorKind::FileTooLarge => "文档超过 1 MiB。",
            io::ErrorKind::InvalidData => "文档不是有效的 UTF-8 文本。",
            _ => "无法读取该本机文件。",
        });
    }

    pub fn report(self, message: &str) {
        self.error.set(Some(Diagnostic::new(
            "无法打开文档",
            message.to_owned(),
            "检查链接、文件权限或当前网络后重试。",
        )));
        announce_for_accessibility(message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::LocalDocumentRoot;

    #[test]
    fn destination_keeps_web_links_in_the_same_policy_as_addresses() {
        let input = "HTTPS://example.test/Guide.MDX?view=full#start";
        let expected = Url::parse("https://example.test/Guide.MDX?view=full#start").unwrap();
        assert_eq!(
            destination(input, None, false),
            Some(Destination::Web(expected.clone()))
        );
        assert_eq!(
            destination(input, None, true),
            Some(Destination::Web(expected))
        );
        let input = "localhost:8080/guide";
        assert!(matches!(
            destination(input, None, true),
            Some(Destination::Web(_))
        ));
        assert_eq!(destination(input, None, false), None);
        assert_eq!(destination("manual.md", None, false), None);
        for blocked in [
            "file:///tmp/a.md",
            "javascript:alert(1)",
            "data:text/html,hello",
            "C:/x.md",
            "/tmp/a.md",
            "//example.test/a.md",
            "https://user@example.test/a.md",
            "https:\\example.test\\a.md",
            "\thttps://example.test/x.md",
        ] {
            assert_eq!(destination(blocked, None, true), None, "{blocked}");
            assert_eq!(destination(blocked, None, false), None, "{blocked}");
        }
    }

    #[test]
    fn destination_resolves_remote_links_against_the_final_url() {
        let base =
            LinkBase::Web(Url::parse("https://example.test/guides/start.md?old#first").unwrap());
        for (href, expected) in [
            (
                "../new.MARKDOWN?q=x#title",
                "https://example.test/new.MARKDOWN?q=x#title",
            ),
            (
                "?new#title",
                "https://example.test/guides/start.md?new#title",
            ),
            ("//other.test/a.svg#title", "https://other.test/a.svg#title"),
        ] {
            assert_eq!(
                destination(href, Some(&base), false),
                Some(Destination::Web(Url::parse(expected).unwrap()))
            );
        }
        assert_eq!(
            destination("#标题", Some(&base), false),
            Some(Destination::Anchor("标题"))
        );
        assert_eq!(destination("file:///tmp/a.md", Some(&base), false), None);
        assert_eq!(
            destination("//user@other.test/a.md", Some(&base), false),
            None
        );
    }

    #[test]
    fn destination_requires_a_picked_file_for_local_links() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let file = fixture.path().join("start.md");
        std::fs::write(&file, "# Start")?;
        let base = LinkBase::Local(Arc::new(LocalDocumentRoot::from_picked_file(&file)?));
        let href = "nested/other.md?x=../escape#title";
        assert_eq!(
            destination(href, Some(&base), false),
            Some(Destination::Local(href))
        );
        assert_eq!(destination(href, None, false), None);
        for blocked in [
            "/etc/hosts",
            "//server/share/a.md",
            "C:/a.md",
            "file:///a.md",
        ] {
            assert_eq!(destination(blocked, Some(&base), false), None, "{blocked}");
        }
        Ok(())
    }
}
