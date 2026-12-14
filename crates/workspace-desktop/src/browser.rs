//! Linux browser hosting with separate direct and tunneled WebKit sessions.

use std::{
    cell::{Cell, RefCell},
    net::SocketAddr,
    rc::Rc,
};

use nsh_core::JsonValue;
use nsh_platform_linux::{ComponentContext, Components, NativeComponent, gtk4 as gtk};
use webkit6::{
    LoadEvent, NavigationPolicyDecision, NetworkProxyMode, NetworkProxySettings, NetworkSession,
    PolicyDecisionType, WebView, prelude::*,
};

mod assistant;
mod view;
pub(crate) use assistant::BrowserAssistant;
pub(crate) use view::browser_view;

const CLOUD_BROWSER: &str = "workspace.browser";
const LOCAL_BROWSER: &str = "workspace.browser.local";

pub fn initialize(components: &Components) -> std::io::Result<()> {
    register_local(components);
    let tunnel = crate::tunnel::local()?;
    components.register(
        CLOUD_BROWSER,
        Rc::new(move |context| {
            let (generation, address, password) = tunnel.browser_proxy();
            Box::new(Browser::new(
                &session(address),
                context,
                Some((address, &password)),
                Some(generation),
            ))
        }),
    );
    Ok(())
}

fn ephemeral_session() -> NetworkSession {
    let session = NetworkSession::new_ephemeral();
    session.set_persistent_credential_storage_enabled(false);
    session
}

/// Creates an ephemeral session whose requests use the local HTTP/CONNECT proxy.
pub fn session(proxy: SocketAddr) -> NetworkSession {
    let session = ephemeral_session();
    let settings = NetworkProxySettings::new(Some(&format!("http://{proxy}")), &[]);
    session.set_proxy_settings(NetworkProxyMode::Custom, Some(&settings));
    session
}

fn register_local(components: &Components) {
    components.register(
        LOCAL_BROWSER,
        Rc::new(|context| {
            let session = ephemeral_session();
            session.set_proxy_settings(NetworkProxyMode::NoProxy, None);
            Box::new(Browser::new(&session, context, None, None))
        }),
    );
}

pub fn register(
    components: &Components,
    session: &NetworkSession,
    proxy: SocketAddr,
    password: String,
) {
    register_local(components);
    let session = session.clone();
    components.register(
        CLOUD_BROWSER,
        Rc::new(move |context| {
            Box::new(Browser::new(
                &session,
                context,
                Some((proxy, &password)),
                None,
            ))
        }),
    );
}

struct Browser {
    web: WebView,
    context: ComponentContext,
    pending: Rc<RefCell<Option<String>>>,
    commands: [i64; 3],
    generation: Option<u64>,
    assistant_page: Rc<Cell<Option<u64>>>,
}

impl Browser {
    fn new(
        session: &NetworkSession,
        context: ComponentContext,
        proxy: Option<(SocketAddr, &str)>,
        generation: Option<u64>,
    ) -> Self {
        let settings = webkit6::Settings::new();
        settings.set_enable_webrtc(false);
        settings.set_enable_dns_prefetching(false);
        let web = WebView::builder()
            .network_session(session)
            .settings(&settings)
            .build();
        // WebKit can paint its previous, wider frame while the assistant split resizes.
        web.set_overflow(gtk::Overflow::Hidden);
        if let Some((proxy, password)) = proxy {
            let credential = webkit6::Credential::new(
                crate::proxy::USER,
                password,
                webkit6::CredentialPersistence::ForSession,
            );
            web.connect_authenticate(move |_, request| {
                if !request.is_for_proxy() {
                    return false;
                }
                if !request.is_retry()
                    && request.realm().as_deref() == Some(crate::proxy::REALM)
                    && request.host().as_deref() == Some("127.0.0.1")
                    && request.port() == u32::from(proxy.port())
                {
                    request.authenticate(Some(&credential));
                } else {
                    request.cancel();
                }
                true
            });
        }
        web.connect_decide_policy(|_, decision, kind| {
            if matches!(
                kind,
                PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
            ) {
                let allowed = decision
                    .downcast_ref::<NavigationPolicyDecision>()
                    .and_then(|navigation| navigation.navigation_action())
                    .and_then(|action| action.request())
                    .and_then(|request| request.uri())
                    .is_some_and(|uri| valid_url(&uri));
                if !allowed {
                    // A blocked frame or popup can belong to a page that has already loaded.
                    decision.ignore();
                    return true;
                }
            }
            false
        });
        let pending: Rc<RefCell<Option<String>>> = Rc::default();
        web.connect_map({
            let pending = pending.clone();
            move |web| {
                if let Some(src) = pending.borrow_mut().take() {
                    web.load_uri(&src);
                }
            }
        });
        let failed = Rc::new(Cell::new(false));
        let assistant_page = Rc::new(Cell::new(None));
        let selection_action =
            gtk::gio::SimpleAction::new("workspace-send-selection-to-note", None);
        selection_action.connect_activate({
            let web = web.downgrade();
            let context = context.clone();
            let assistant_page = assistant_page.clone();
            move |_, _| {
                let Some(web) = web.upgrade() else { return };
                let Some(page) = assistant_page.get() else { return };
                let context = context.clone();
                let assistant_page = assistant_page.clone();
                web.evaluate_javascript(
                    r#"(() => {
                        let visited = 0;
                        const selected = (win, depth) => {
                            if (++visited > 128) return '';
                            try {
                                const doc = win.document;
                                const el = doc.activeElement;
                                if (el?.type === 'password') return '';
                                if (typeof el?.selectionStart === 'number') {
                                    const value = el.value.slice(el.selectionStart, el.selectionEnd);
                                    if (value) return value;
                                }
                                const text = String(win.getSelection() || '');
                                if (text || depth >= 8) return text;
                                for (let i = 0; i < Math.min(win.frames.length, 32) && visited < 128; i++) {
                                    const nested = selected(win.frames[i], depth + 1);
                                    if (nested) return nested;
                                }
                            } catch {}
                            return '';
                        };
                        const text = selected(window, 0);
                        return text.length <= 24000 ? text : '';
                    })()"#,
                    Some("workspace-selection-to-note"),
                    None,
                    gtk::gio::Cancellable::NONE,
                    move |result| {
                        if assistant_page.get() == Some(page)
                            && let Ok(value) = result
                            && value.is_string()
                        {
                            context.emit("selectionForNote", JsonValue::from(value.to_str().to_string()));
                        }
                    },
                );
            }
        });
        web.connect_context_menu({
            let selection_action = selection_action.clone();
            move |_, menu, hit| {
                if hit.context_is_selection() || hit.context_is_editable() {
                    menu.append(&webkit6::ContextMenuItem::from_gaction(
                        &selection_action,
                        "加入当前笔记",
                        None,
                    ));
                }
                false
            }
        });
        web.connect_uri_notify({
            let context = context.clone();
            let assistant_page = assistant_page.clone();
            move |web| assistant::set_page(web, &context, &assistant_page)
        });
        web.connect_load_changed({
            let context = context.clone();
            let failed = failed.clone();
            let assistant_page = assistant_page.clone();
            move |web, event| {
                if event == LoadEvent::Started {
                    failed.set(false);
                    assistant_page.set(None);
                    context.emit("assistantPage", JsonValue::Null);
                    context.emit("loading", JsonValue::Null);
                } else if event == LoadEvent::Finished && !failed.get() {
                    assistant::set_page(web, &context, &assistant_page);
                    context.emit("historyChanged", serde_json::json!({"back": web.can_go_back(), "forward": web.can_go_forward()}));
                    context.emit("loaded", JsonValue::from(web.uri().map(|uri| uri.to_string())));
                    if let Some(response) = web.main_resource().and_then(|resource| resource.response()) {
                        let status = response.status_code();
                        if (400..=599).contains(&status) {
                            context.emit("httpError", JsonValue::from(status));
                        }
                    }
                }
            }
        });
        web.connect_load_failed({
            let context = context.clone();
            let failed = failed.clone();
            let assistant_page = assistant_page.clone();
            move |_, event, _, error| {
                failed.set(true);
                assistant_page.set(None);
                context.emit("assistantPage", JsonValue::Null);
                if navigation_interrupted(error) {
                    context.emit("interrupted", JsonValue::Null);
                    return true;
                }
                // WebKit error messages can contain the complete URL, including tokens.
                context.emit(
                    "error",
                    JsonValue::from(format!(
                        "WebKit {event:?}：{} ({})",
                        error.domain().as_str(),
                        error.code()
                    )),
                );
                false
            }
        });
        web.connect_title_notify({
            let context = context.clone();
            move |web| {
                context.emit(
                    "titleChanged",
                    JsonValue::from(web.title().map(|title| title.to_string())),
                )
            }
        });
        Self {
            web,
            context,
            pending,
            commands: [0; 3],
            generation,
            assistant_page,
        }
    }
}

fn navigation_interrupted(error: &gtk::glib::Error) -> bool {
    error.matches(webkit6::NetworkError::Cancelled)
        || error.matches(webkit6::PolicyError::FrameLoadInterruptedByPolicyChange)
}

#[cfg(test)]
#[test]
fn canceled_navigation_does_not_report_a_load_failure() {
    assert!(navigation_interrupted(&gtk::glib::Error::new(
        webkit6::NetworkError::Cancelled,
        "canceled"
    )));
    assert!(navigation_interrupted(&gtk::glib::Error::new(
        webkit6::PolicyError::FrameLoadInterruptedByPolicyChange,
        "redirected"
    )));
    assert!(!navigation_interrupted(&gtk::glib::Error::new(
        webkit6::NetworkError::Failed,
        "failed"
    )));
}

fn valid_url(value: &str) -> bool {
    gtk::glib::Uri::parse(value, gtk::glib::UriFlags::NONE).is_ok_and(|uri| {
        matches!(uri.scheme().as_str(), "http" | "https")
            && uri.host().is_some_and(|host| !host.is_empty())
    })
}

impl NativeComponent for Browser {
    fn widget(&self) -> gtk::Widget {
        self.web.clone().upcast()
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        let Some(value) = value else { return };
        if name == "assistant" {
            assistant::execute(&self.web, &self.context, &self.assistant_page, value);
            return;
        }
        if name == "zoom" {
            if let Some(factor) = value.as_f64() {
                let range = crate::config::WINDOW_SCALE_RANGE;
                self.web.set_zoom_level(factor.clamp(
                    f64::from(*range.start()) / 100.0,
                    f64::from(*range.end()) / 100.0,
                ));
            }
            return;
        }
        let command = match name {
            "back" => 0,
            "forward" => 1,
            "reload" => 2,
            _ => 3,
        };
        if command < 3 {
            let Some(next) = value.as_i64() else { return };
            if next <= self.commands[command] {
                return;
            }
            self.commands[command] = next;
            match command {
                0 if self.web.can_go_back() => self.web.go_back(),
                1 if self.web.can_go_forward() => self.web.go_forward(),
                2 => self.web.reload(),
                _ => {}
            }
            return;
        }
        if name != "src" || value.get(2).and_then(JsonValue::as_u64) != self.generation {
            return;
        }
        match value
            .as_str()
            .or_else(|| value.get(0).and_then(JsonValue::as_str))
        {
            Some(src) if valid_url(src) => {
                if self.web.is_mapped() {
                    self.web.load_uri(src);
                } else {
                    *self.pending.borrow_mut() = Some(src.to_owned());
                }
            }
            None => {}
            _ => {
                self.pending.borrow_mut().take();
                self.web.stop_loading();
                self.context.emit("error", JsonValue::from("无效的网址"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::valid_url;

    #[test]
    fn only_http_and_https_origins_are_accepted() {
        for url in [
            "https://example.com/path?query=1",
            "http://127.0.0.1:8081/",
            "http://[::1]/",
        ] {
            assert!(valid_url(url), "{url}");
        }
        for url in [
            "",
            "example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
        ] {
            assert!(!valid_url(url), "{url}");
        }
    }
}
