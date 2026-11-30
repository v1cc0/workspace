use std::{
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use nsh_core::{JsonValue, prelude::*};
use nsh_platform_linux::{ComponentContext, gtk4::gio};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use webkit6::{FindOptions, WebView, prelude::*};

use crate::assistant::{Action, PAGE_TEXT_LIMIT};

#[derive(Clone, Copy)]
pub(crate) struct BrowserAssistant {
    pub page: Signal<Option<u64>>,
    command: Signal<Option<Command>>,
    pending: Stored<Option<(u64, oneshot::Sender<Option<String>>)>>,
    serial: Stored<u64>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Command {
    serial: u64,
    page: u64,
    action: Option<Action>,
}

impl BrowserAssistant {
    pub(super) fn new() -> Self {
        Self {
            page: signal(None),
            command: signal(None),
            pending: stored(None),
            serial: stored(0),
        }
    }

    pub(super) fn props(self) -> JsonValue {
        serde_json::to_value(self.command.get()).unwrap_or_default()
    }

    pub(super) fn result(self, data: &JsonValue) {
        let serial = data[0].as_u64();
        if self
            .pending
            .with(|pending| pending.as_ref().map(|(id, _)| *id))
            == serial
            && let Some((_, tx)) = self.pending.replace(None)
        {
            let text = data[1]
                .as_str()
                .map(|text| text.chars().take(PAGE_TEXT_LIMIT).collect());
            let _ = tx.send(text);
        }
    }

    pub(crate) async fn run(self, page: u64, action: Option<Action>) -> Option<String> {
        if self.page.get_untracked() != Some(page)
            || self
                .pending
                .with(|pending| pending.as_ref().is_some_and(|(_, tx)| !tx.is_closed()))
        {
            return None;
        }
        let serial = self.serial.with(|serial| serial.wrapping_add(1));
        self.serial.replace(serial);
        let (tx, rx) = oneshot::channel();
        self.pending.replace(Some((serial, tx)));
        let timeout = set_timeout(Duration::from_secs(3), move || {
            self.result(&serde_json::json!([serial, null]));
        });
        self.command.set(Some(Command {
            serial,
            page,
            action,
        }));
        let result = rx.await.ok().flatten();
        timeout.cancel();
        result
    }
}

pub(super) fn set_page(web: &WebView, context: &ComponentContext, page: &Cell<Option<u64>>) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = (!web.is_loading() && web.uri().is_some_and(|uri| super::valid_url(&uri)))
        .then(|| NEXT.fetch_add(1, Ordering::Relaxed));
    page.set(id);
    context.emit("assistantPage", serde_json::json!(id));
}

pub(super) fn execute(
    web: &WebView,
    context: &ComponentContext,
    page: &Rc<Cell<Option<u64>>>,
    value: &JsonValue,
) {
    let Ok(command) = serde_json::from_value::<Command>(value.clone()) else {
        return;
    };
    let serial = command.serial;
    let emit = {
        let context = context.clone();
        move |result: Option<&str>| {
            context.emit("assistantResult", serde_json::json!([serial, result]))
        }
    };
    if page.get() != Some(command.page) || !web.is_mapped() || web.is_loading() {
        emit(None);
        return;
    }
    let opening = matches!(command.action, Some(Action::OpenPageLink { .. }));
    let script = match command.action.as_ref() {
        None => format!("{VISIBLE_TEXT}({PAGE_TEXT_LIMIT})"),
        Some(Action::ScrollPage { down }) => {
            let direction = if *down { 1 } else { -1 };
            format!(
                "window.scrollBy({{top: innerHeight * {direction}, behavior: 'instant'}}); '已滚动网页。'"
            )
        }
        Some(Action::FindOnPage { text }) => {
            let Some(find) = web.find_controller() else {
                emit(None);
                return;
            };
            find.search(
                text,
                (FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND).bits(),
                100,
            );
            emit(Some("已在网页中查找。"));
            return;
        }
        Some(Action::OpenPageLink { label }) => {
            format!("{VISIBLE_LINK}({})", serde_json::json!(label))
        }
        _ => {
            emit(None);
            return;
        }
    };
    let page = page.clone();
    let web_ref = web.downgrade();
    web.evaluate_javascript(
        &script,
        Some("workspace-assistant"),
        None,
        gio::Cancellable::NONE,
        move |result| {
            if page.get() != Some(command.page) {
                emit(None);
                return;
            }
            let text = result
                .ok()
                .filter(|value| value.is_string())
                .map(|value| value.to_str());
            if opening {
                let Some(web) = web_ref.upgrade() else {
                    emit(None);
                    return;
                };
                let target = text
                    .as_deref()
                    .and_then(|href| same_site_link(web.uri()?.as_str(), href));
                if let Some(target) = target {
                    web.load_uri(target.as_str());
                    emit(Some("已打开网页链接。"));
                } else {
                    emit(Some("未找到唯一的同站可见链接。"));
                }
            } else {
                emit(text.as_deref());
            }
        },
    );
}

fn same_site_link(current: &str, href: &str) -> Option<url::Url> {
    let current = url::Url::parse(current).ok()?;
    let href = url::Url::parse(href).ok()?;
    (matches!(href.scheme(), "http" | "https")
        && href.origin() == current.origin()
        && href.username().is_empty()
        && href.password().is_none())
    .then_some(href)
}

// shortcut: inspect main-document text in the viewport; use a WebKit accessibility snapshot if cross-frame coverage becomes necessary.
const VISIBLE_TEXT: &str = r#"((limit) => {
    if (!document.body) return '';
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    const visible = (r, parent) => r.width > 0 && r.height > 0
        && r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight
        && parent.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    let result = '', previous = null;
    for (let node = walker.nextNode(), n = 0; node && n++ < 25000; node = walker.nextNode()) {
        const parent = node.parentElement;
        if (!node.data.trim() || !parent || parent.closest('script,style,template,textarea,input,select,[contenteditable],[role=textbox],[aria-hidden=true]')) continue;
        if (!parent.checkVisibility({visibilityProperty: true, opacityProperty: true})) continue;
        range.selectNodeContents(node);
        const rects = Array.from(range.getClientRects()).filter(r => r.width && r.height);
        if (!rects.length || !rects.every(r => visible(r, parent))) continue;
        const snippet = node.data.replace(/[^\S\n]+/g, ' ').trim();
        if (!snippet) continue;
        const block = parent.closest('p,li,td,th,div,section,h1,h2,h3,h4,h5,h6,pre,blockquote') || parent;
        result += (result ? (block === previous ? ' ' : '\n') : '') + snippet;
        previous = block;
        if (result.length > limit) return result.slice(0, limit - 1) + '…';
    }
    return result;
})"#;

const VISIBLE_LINK: &str = r#"((label) => {
    const matches = Array.from(document.querySelectorAll('a[href]')).filter(a => {
        if (!a.checkVisibility({visibilityProperty: true, opacityProperty: true})) return false;
        const r = a.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && a.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
            && a.innerText.trim().replace(/\s+/g, ' ') === label.trim().replace(/\s+/g, ' ');
    });
    return matches.length === 1 ? matches[0].href : null;
})"#;

#[test]
fn link_is_confined_to_current_origin_without_credentials() {
    let current = "https://example.test/inbox";
    assert!(same_site_link(current, "https://example.test/thread").is_some());
    for href in [
        "https://elsewhere.test/",
        "http://example.test/",
        "javascript:alert(1)",
        "https://secret@example.test/",
    ] {
        assert!(same_site_link(current, href).is_none());
    }
}
