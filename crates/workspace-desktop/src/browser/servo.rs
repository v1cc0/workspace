use std::{
    cell::{Cell, RefCell},
    io::{self, BufReader, BufWriter, Write},
    process::{Child, Command as Process, Stdio},
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
};

use nsh_core::JsonValue;
use nsh_platform_gpui::{
    ComponentContext, Components, NativeComponent,
    gpui::{
        self, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
        StyledImage,
    },
};
use serde::Deserialize;
use workspace_protocol::servo::{self as wire, Command, Event, Viewport, frame_len};

pub(super) const BROWSER: &str = "workspace.browser";

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Route {
    Local,
    Cloud(u64),
}

pub fn initialize(components: &Components) {
    components.register(BROWSER, Rc::new(|context| Box::new(Browser::new(context))));
}

enum Engine {
    Local(Child),
    Cloud(super::cloud::Browser),
}

struct Session {
    child: Engine,
    commands: SyncSender<Command>,
    pending: Arc<Mutex<PendingEvents>>,
    stopped: Arc<AtomicBool>,
}

type Frame = (Viewport, Vec<u8>);

#[derive(Default)]
struct PendingEvents {
    frame: Option<Frame>,
    menu: Option<(u64, wire::ContextMenu)>,
    documents: DocumentEvents,
}

type DocumentOutcome = (&'static str, JsonValue, Option<u64>);
pub(super) type LinkedPage = (u64, wire::HistoryPosition);

#[derive(Default)]
struct DocumentEvents {
    epoch: u64,
    acknowledged: u64,
    navigation: Option<wire::NavigationId>,
    link_request: Option<u64>,
    current_position: Option<wire::HistoryPosition>,
    link_position: Option<wire::HistoryPosition>,
    link_location: Option<(wire::HistoryPosition, String)>,
    link_page: Option<String>,
    link_commit: Option<LinkedPage>,
    delivered: Option<wire::NavigationId>,
    parked: Vec<wire::NavigationId>,
    outcome: Option<(&'static str, JsonValue)>,
}

impl DocumentEvents {
    fn advance(&mut self, link_request: Option<u64>, opener: Option<wire::NavigationId>) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        self.navigation = None;
        self.link_request = link_request;
        self.link_position = self.current_position.map(|current| wire::HistoryPosition {
            index: current.index + 1,
            ..current
        });
        self.link_location = None;
        self.link_page = None;
        self.link_commit = None;
        if let Some(opener) = opener.filter(|opener| Some(*opener) == self.delivered) {
            if self.parked.len() == wire::MAX_DOCUMENT_HISTORY {
                self.parked.remove(0);
            }
            self.parked.push(opener);
        } else if let Some(index) = self.parked.iter().position(|id| Some(*id) == opener) {
            self.parked.truncate(index + 1);
        }
        self.delivered = None;
        self.outcome = None;
        self.epoch
    }

    fn acknowledge(&mut self, epoch: u64) {
        if epoch == self.epoch {
            self.acknowledged = epoch;
        }
    }

    fn acknowledge_link(&mut self, epoch: u64, position: Option<wire::HistoryPosition>) {
        if epoch == self.epoch {
            self.link_position = position.map(|at| wire::HistoryPosition {
                index: at.index + 1,
                ..at
            });
            self.acknowledge(epoch);
        }
    }

    fn start(&mut self, navigation: wire::NavigationId) -> Option<u64> {
        if self.acknowledged != self.epoch || self.navigation == Some(navigation) {
            return None;
        }
        // Redirects keep the same navigation. A different pipeline is no longer the source link.
        let superseded = if self.navigation.replace(navigation).is_some() {
            self.link_request.take()
        } else {
            None
        };
        if self
            .delivered
            .is_some_and(|delivered| delivered.view == navigation.view)
        {
            self.delivered = None;
        }
        self.link_page = None;
        if self
            .link_commit
            .is_some_and(|(_, at)| at.view == navigation.view)
        {
            self.link_commit = None;
        }
        self.outcome = None;
        superseded
    }

    fn web_page(&mut self, navigation: wire::NavigationId, url: String) -> Option<LinkedPage> {
        if self.navigation == Some(navigation) && self.outcome.is_none() {
            if self.link_request.is_none() {
                self.navigation = None;
            } else {
                self.link_page = Some(url);
                return self.take_link_page();
            }
        }
        None
    }

    fn locate(&mut self, position: wire::HistoryPosition, url: &str) -> Option<LinkedPage> {
        self.current_position = Some(position);
        if self.link_commit.is_some_and(|(_, at)| at != position) {
            self.link_commit = None;
        }
        // Keep the first location at the expected entry: replaceState can change its URL
        // before the response and location are paired.
        if self.acknowledged == self.epoch
            && self.link_request.is_some()
            && self.link_location.is_none()
            && position
                == self
                    .link_position
                    .unwrap_or(wire::HistoryPosition { view: 1, index: 0 })
        {
            self.link_location = Some((position, url.to_owned()));
            return self.take_link_page();
        }
        None
    }

    fn take_link_page(&mut self) -> Option<LinkedPage> {
        // The response and the committed history location can arrive in either order.
        let (position, url) = self.link_location.as_ref()?;
        if self.navigation?.view != position.view || self.link_page.as_ref()? != url {
            return None;
        }
        let position = *position;
        self.navigation = None;
        self.link_location = None;
        self.link_page = None;
        let opened = (self.link_request.take()?, position);
        self.link_commit = (self.current_position == Some(position)).then_some(opened);
        Some(opened)
    }

    fn take_link_focus(&mut self, opened: LinkedPage) -> bool {
        // Focus can reach the native view a frame after the commit event.
        self.link_commit == Some(opened) && self.link_commit.take().is_some()
    }

    fn close(&mut self, view: u64) -> Option<u64> {
        if self.link_commit.is_some_and(|(_, at)| at.view == view) {
            self.link_commit = None;
        }
        self.parked.retain(|id| id.view != view);
        if self
            .delivered
            .is_some_and(|navigation| navigation.view == view)
        {
            self.delivered = None;
        }
        if self
            .navigation
            .is_some_and(|navigation| navigation.view == view)
        {
            self.navigation = None;
            self.outcome = None;
            return self.link_request.take();
        }
        None
    }

    fn take_outcome(&mut self) -> Option<DocumentOutcome> {
        let outcome = self.outcome.take()?;
        let navigation = self.navigation.take();
        if outcome.0 == "document" {
            self.delivered = navigation;
        }
        Some((outcome.0, outcome.1, self.link_request.take()))
    }

    fn take_delivered(&mut self, navigation: wire::NavigationId) -> bool {
        if self.delivered == Some(navigation) {
            self.delivered = None;
            return true;
        }
        if let Some(index) = self.parked.iter().position(|id| *id == navigation) {
            self.delivered = None;
            self.parked.truncate(index);
            return true;
        }
        false
    }

    fn finish(
        &mut self,
        navigation: wire::NavigationId,
        event: &'static str,
        data: JsonValue,
    ) -> bool {
        if self.navigation != Some(navigation) || self.outcome.is_some() {
            return false;
        }
        self.outcome = Some((event, data));
        true
    }
}

fn lock_events(events: &Mutex<PendingEvents>) -> io::Result<MutexGuard<'_, PendingEvents>> {
    events
        .lock()
        .map_err(|_| io::Error::other("Servo event cache is poisoned"))
}

impl Session {
    fn start(context: ComponentContext, route: Route) -> io::Result<Self> {
        let executable = std::env::current_exe()?
            .with_file_name(format!("workspace-servo{}", std::env::consts::EXE_SUFFIX));
        let (commands, pending) = mpsc::sync_channel(128);
        let (reader, input) = io::pipe()?;
        let (output, writer) = io::pipe()?;
        let child = match route {
            Route::Local => {
                let mut command = Process::new(executable);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                }
                Engine::Local(
                    command
                        .stdin(reader)
                        .stdout(writer)
                        .stderr(Stdio::inherit())
                        .spawn()?,
                )
            }
            Route::Cloud(id) => {
                let state = crate::tunnel::browser_state()?;
                let (browser, password) =
                    super::cloud::Browser::start(&executable, state, id, reader, writer)?;
                commands
                    .try_send(Command::Cloud { password })
                    .map_err(|_| io::Error::other("could not enqueue Servo cloud configuration"))?;
                Engine::Cloud(browser)
            }
        };
        let mut input = BufWriter::new(input);
        let output = BufReader::new(output);
        let events = Arc::new(Mutex::new(PendingEvents::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        std::thread::spawn(move || {
            for command in pending {
                if wire::write_line(&mut input, &command)
                    .and_then(|()| input.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let incoming = events.clone();
        let closing = stopped.clone();
        std::thread::spawn(move || {
            let result = read_events(output, &incoming, &context);
            if !closing.swap(true, Ordering::Relaxed) {
                if let Err(error) = result {
                    log::warn!("Servo frame stream: {error}");
                }
                let message = match route {
                    Route::Local => "Servo 浏览进程已关闭。",
                    #[cfg(target_os = "linux")]
                    Route::Cloud(_) => "云端浏览进程已关闭。请检查 Bubblewrap 和用户命名空间。",
                    #[cfg(windows)]
                    Route::Cloud(_) => "云端浏览进程已关闭。请检查 AppContainer 和 ANGLE。",
                };
                context.emit("error", message.into());
                context.redraw();
            }
        });
        Ok(Self {
            child,
            commands,
            pending: events,
            stopped,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        match &mut self.child {
            Engine::Local(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Engine::Cloud(browser) => browser.stop(),
        }
    }
}

fn read_events(
    mut output: impl io::BufRead,
    events: &Mutex<PendingEvents>,
    context: &ComponentContext,
) -> io::Result<()> {
    let mut line = Vec::new();
    while wire::read_line(&mut output, &mut line)? {
        match serde_json::from_slice(&line)? {
            Event::Frame(size) => {
                let len = frame_len(size.width, size.height).ok_or(io::ErrorKind::InvalidData)?;
                let mut pixels = vec![0; len];
                output.read_exact(&mut pixels)?;
                // GPUI uses BGRA. Avoid a bounds-checked swap for every pixel.
                for [red, _, blue, _] in pixels.as_chunks_mut::<4>().0 {
                    std::mem::swap(red, blue);
                }
                if lock_events(events)?.frame.replace((size, pixels)).is_none() {
                    context.redraw();
                }
            }
            Event::DocumentEpoch { epoch } => lock_events(events)?.documents.acknowledge(epoch),
            Event::DocumentLinkEpoch { epoch, position } => {
                lock_events(events)?
                    .documents
                    .acknowledge_link(epoch, position);
            }
            Event::NavigationStarted { navigation } => {
                let request = lock_events(events)?.documents.start(navigation);
                close_remote_origin(context, request);
            }
            Event::WebPage { navigation, url } => {
                let opened = lock_events(events)?.documents.web_page(navigation, url);
                emit_link_page(context, opened);
            }
            Event::NavigationClosed { view } => {
                let request = lock_events(events)?.documents.close(view);
                close_remote_origin(context, request);
                context.emit("browserViewClosed", view.into());
            }
            Event::Document(header) => {
                let source = wire::read_document(&mut output, &header)?;
                let format = match header.format {
                    workspace_protocol::NoteFormat::Markdown => "markdown",
                    workspace_protocol::NoteFormat::Mdx => "mdx",
                };
                let data = JsonValue::Array(vec![
                    header.url.into(),
                    format.into(),
                    source.into(),
                    serde_json::json!(header.in_shown_view.then_some(header.navigation)),
                ]);
                if lock_events(events)?
                    .documents
                    .finish(header.navigation, "document", data)
                {
                    context.redraw();
                }
            }
            Event::DocumentRejected {
                navigation, reason, ..
            } => {
                let message = match reason {
                    wire::DocumentRejection::Oversized => "文档超过 1 MiB，未打开。".into(),
                    wire::DocumentRejection::InvalidUtf8 => {
                        "文档不是有效的 UTF-8 文本，未打开。".into()
                    }
                    wire::DocumentRejection::Failed => "未收到完整的文档，未打开。".into(),
                    wire::DocumentRejection::UnsupportedType => {
                        "远程响应不是受支持的文档格式，未打开。".into()
                    }
                    wire::DocumentRejection::HttpStatus(status) => {
                        format!("服务器返回 HTTP {status}，未打开文档。")
                    }
                };
                if lock_events(events)?.documents.finish(
                    navigation,
                    "documentError",
                    message.into(),
                ) {
                    context.redraw();
                }
            }
            Event::ContextMenu { request, menu } => {
                lock_events(events)?.menu.replace((request, menu));
                context.redraw();
            }
            Event::ContextImage { request, png } => {
                context.emit("contextImage", context_image_data(request, png));
            }
            ref location @ Event::Location {
                ref url, position, ..
            } => {
                let opened = {
                    let mut pending = lock_events(events)?;
                    pending.menu = None;
                    pending.documents.locate(position, url)
                };
                context.emit("location", serde_json::json!(location));
                emit_link_page(context, opened);
            }
            Event::Loading => {
                lock_events(events)?.menu = None;
                context.emit("loading", JsonValue::Null);
            }
            Event::Loaded => context.emit("loaded", JsonValue::Null),
            Event::Failed => {
                lock_events(events)?.menu = None;
                context.emit("error", "Servo 无法继续显示此网页。".into());
            }
        }
    }
    Ok(())
}

fn emit_link_page(context: &ComponentContext, opened: Option<LinkedPage>) {
    if let Some(opened) = opened {
        context.emit("remotePageOpened", serde_json::json!(opened));
    }
}

fn close_remote_origin(context: &ComponentContext, request: Option<u64>) {
    if let Some(request) = request {
        context.emit("remoteOriginClosed", request.into());
    }
}

fn context_image_data(request: u64, png: Option<String>) -> JsonValue {
    JsonValue::Array(vec![request.into(), png.into()])
}

fn context_menu_data(
    request: u64,
    local: gpui::Point<gpui::Pixels>,
    wire::ContextMenu {
        link,
        image,
        selection,
    }: wire::ContextMenu,
) -> JsonValue {
    let menu = [("link", link), ("image", image), ("selection", selection)]
        .into_iter()
        .collect();
    JsonValue::Array(vec![
        request.into(),
        local.x.as_f32().into(),
        local.y.as_f32().into(),
        menu,
    ])
}

#[cfg(test)]
mod tests;

#[derive(Default)]
struct ContextRequests {
    sequence: Cell<u64>,
    pending: Cell<Option<(u64, gpui::Point<gpui::Pixels>)>>,
}

impl ContextRequests {
    fn start(&self, point: gpui::Point<gpui::Pixels>) -> u64 {
        let id = self.sequence.get().wrapping_add(1);
        self.sequence.set(id);
        self.pending.set(Some((id, point)));
        id
    }

    fn take(&self, id: u64) -> Option<gpui::Point<gpui::Pixels>> {
        let (expected, point) = self.pending.get()?;
        if id != expected {
            return None;
        }
        self.cancel();
        Some(point)
    }

    fn cancel(&self) {
        self.pending.set(None);
    }
}

enum KeyPhase {
    Down { repeat: bool },
    Up,
}

#[derive(Default)]
struct Input {
    commands: RefCell<Option<SyncSender<Command>>>,
    geometry: Cell<Option<(gpui::Bounds<gpui::Pixels>, Viewport)>>,
    pressed: Cell<bool>,
    online: Cell<bool>,
    context_requests: ContextRequests,
    menu_open: Cell<bool>,
}

impl Input {
    fn send(&self, command: Command) -> bool {
        let queue = self.commands.borrow();
        let Some(queue) = queue.as_ref() else {
            return false;
        };
        match queue.try_send(command) {
            Ok(()) => true,
            Err(TrySendError::Full(Command::MouseMove { .. })) => false,
            Err(_) => {
                self.online.set(false);
                false
            }
        }
    }

    fn point(&self, position: gpui::Point<gpui::Pixels>) -> Option<(f32, f32)> {
        if self.menu_open.get() {
            return None;
        }
        let (bounds, frame) = self.geometry.get()?;
        let point = position - bounds.origin;
        Some((
            point.x.as_f32() / bounds.size.width.as_f32() * frame.width as f32,
            point.y.as_f32() / bounds.size.height.as_f32() * frame.height as f32,
        ))
    }

    fn key(&self, stroke: &gpui::Keystroke, phase: KeyPhase) -> bool {
        if self.menu_open.get() {
            return false;
        }
        let modifiers = stroke.modifiers;
        let key = match stroke.key.as_str() {
            // Tab and workspace shortcuts keep their host bindings.
            "tab" | "escape" => return false,
            "l" if modifiers.control => return false,
            "1" | "2" if modifiers.alt => return false,
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "left" => "ArrowLeft",
            "right" => "ArrowRight",
            "backspace" => "Backspace",
            "delete" => "Delete",
            "enter" => "Enter",
            "home" => "Home",
            "end" => "End",
            "pageup" => "PageUp",
            "pagedown" => "PageDown",
            "space" => " ",
            _ => stroke.key_char.as_deref().unwrap_or(&stroke.key),
        };
        let (down, repeat) = match phase {
            KeyPhase::Down { repeat } => (true, repeat),
            KeyPhase::Up => (false, false),
        };
        self.send(Command::Key {
            key: key.to_owned(),
            down,
            repeat,
            shift: modifiers.shift,
            control: modifiers.control,
            alt: modifiers.alt,
            meta: modifiers.platform,
        })
    }
}

type LinkedOrigin = (u64, Option<wire::NavigationId>);

struct Browser {
    context: ComponentContext,
    input: Rc<Input>,
    session: Option<Session>,
    route: Option<Route>,
    pending_url: Option<(String, Option<LinkedOrigin>)>,
    viewport: Option<Viewport>,
    painted: Option<(Viewport, Arc<gpui::RenderImage>)>,
    window: Option<gpui::AsyncWindowContext>,
    focus: Option<gpui::FocusHandle>,
    document_focus: Option<LinkedPage>,
    focused: bool,
    scale: f32,
    zoom: f32,
}

impl Browser {
    fn new(context: ComponentContext) -> Self {
        Self {
            context,
            input: Rc::default(),
            session: None,
            route: None,
            pending_url: None,
            viewport: None,
            painted: None,
            window: None,
            focus: None,
            document_focus: None,
            focused: false,
            scale: 1.0,
            zoom: 1.0,
        }
    }

    fn clear_session(&mut self, window: &mut gpui::Window, app: &mut gpui::App) {
        self.session = None;
        self.input.commands.replace(None);
        self.input.geometry.set(None);
        self.input.pressed.set(false);
        self.input.context_requests.cancel();
        self.viewport = None;
        self.focused = false;
        self.discard_image(window, app);
    }

    fn send_navigation(&self, command: Command, link: Option<LinkedOrigin>) {
        let Some(session) = &self.session else {
            return;
        };
        let Ok(mut events) = lock_events(&session.pending) else {
            self.input.online.set(false);
            return;
        };
        let opener = link.and_then(|(_, opener)| opener);
        let epoch = events
            .documents
            .advance(link.map(|(request, _)| request), opener);
        drop(events);
        let barrier = match opener {
            Some(opener) => Command::DocumentLinkEpoch { epoch, opener },
            None => Command::DocumentEpoch { epoch },
        };
        if self.input.send(barrier) {
            self.input.send(command);
        }
    }

    fn discard_image(&mut self, window: &mut gpui::Window, app: &mut gpui::App) {
        if let Some((_, old)) = self.painted.take() {
            app.drop_image(old, Some(window));
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let (Some((_, image)), Some(window)) = (self.painted.take(), self.window.take()) {
            window
                .spawn(async move |window| {
                    let _ = window.update(|window, app| app.drop_image(image, Some(window)));
                })
                .detach();
        }
    }
}

impl NativeComponent for Browser {
    fn set_prop(
        &mut self,
        name: &str,
        value: Option<&JsonValue>,
        window: &mut gpui::Window,
        app: &mut gpui::App,
    ) {
        match name {
            "contextMenuOpen" => self
                .input
                .menu_open
                .set(value.and_then(JsonValue::as_bool) == Some(true)),
            "readContextImage" => {
                if let Some(request) = value.and_then(JsonValue::as_u64)
                    && !self.input.send(Command::ReadContextImage { request })
                {
                    self.context
                        .emit("contextImage", context_image_data(request, None));
                }
            }
            "src" => {
                self.input.context_requests.cancel();
                let source = value.and_then(|v| {
                    <(String, u64, Route, Option<u64>, Option<wire::NavigationId>)>::deserialize(v)
                        .ok()
                });
                let route = source.as_ref().map(|entry| entry.2);
                self.pending_url = source.map(|(url, _, _, request, opener)| {
                    (url, request.map(|request| (request, opener)))
                });
                if self.route != route
                    || self
                        .session
                        .as_ref()
                        .is_some_and(|session| session.stopped.load(Ordering::Relaxed))
                    || !self.input.online.get()
                {
                    self.clear_session(window, app);
                }
                self.route = route;
                if self.viewport.is_some()
                    && let Some((url, request)) = self.pending_url.take()
                {
                    self.send_navigation(Command::Navigate { url }, request);
                }
            }
            "zoom" => {
                if let Some(factor) = value.and_then(JsonValue::as_f64) {
                    self.input.context_requests.cancel();
                    self.zoom = factor as f32;
                    self.input.send(Command::Zoom { factor: self.zoom });
                }
            }
            "documentFocus" => {
                self.document_focus = value.and_then(|v| LinkedPage::deserialize(v).ok());
            }
            "documentBack" => {
                if let Some(navigation) =
                    value.and_then(|v| wire::NavigationId::deserialize(v).ok())
                    && let Some(session) = &self.session
                    && lock_events(&session.pending)
                        .is_ok_and(|mut events| events.documents.take_delivered(navigation))
                {
                    self.input.context_requests.cancel();
                    self.input.send(Command::DocumentBack { navigation });
                }
            }
            "back" | "forward" | "reload"
                if value
                    .and_then(JsonValue::as_i64)
                    .is_some_and(|count| count > 0) =>
            {
                self.input.context_requests.cancel();
                let command = match name {
                    "back" => Command::Back,
                    "forward" => Command::Forward,
                    _ => Command::Reload,
                };
                self.send_navigation(command, None);
            }
            _ => {}
        }
    }

    fn placed(&mut self, bounds: Option<gpui::Bounds<gpui::Pixels>>) {
        let Some(bounds) = bounds
            .filter(|bounds| bounds.size.width > gpui::px(0.) && bounds.size.height > gpui::px(0.))
        else {
            self.input.geometry.set(None);
            self.input.pressed.set(false);
            self.input.context_requests.cancel();
            if std::mem::take(&mut self.focused) {
                self.input.send(Command::Focus { focused: false });
            }
            return;
        };
        if let Some(route) = self.route
            && self.session.is_none()
            && self.pending_url.is_some()
        {
            match Session::start(self.context.clone(), route) {
                Ok(session) => {
                    self.input.commands.replace(Some(session.commands.clone()));
                    self.input.online.set(true);
                    self.session = Some(session);
                }
                Err(error) => {
                    log::warn!("Start Servo beside Workspace: {error}");
                    self.pending_url = None;
                    let message = match route {
                        Route::Cloud(_) => "无法启动云端浏览。请检查网络隔离环境和 Servo 安装。",
                        Route::Local => "无法启动 Servo。请检查 Workspace 同目录的浏览程序。",
                    };
                    self.context.emit("error", message.into());
                }
            }
        }
        let dimension =
            |value: gpui::Pixels| (value.as_f32() * self.scale).round().clamp(1., 4096.) as u32;
        let viewport = Viewport {
            width: dimension(bounds.size.width),
            height: dimension(bounds.size.height),
        };
        if self.session.is_some()
            && self.viewport != Some(viewport)
            && self.input.send(Command::Resize(viewport))
        {
            self.viewport = Some(viewport);
            if let Some((url, request)) = self.pending_url.take() {
                self.send_navigation(Command::Navigate { url }, request);
                self.input.send(Command::Zoom { factor: self.zoom });
            }
        }
        let geometry = self
            .painted
            .as_ref()
            .and_then(|(size, _)| (*size == viewport).then_some((bounds, *size)));
        if self.input.geometry.replace(geometry) != geometry {
            self.input.context_requests.cancel();
        }
    }

    fn focus_handle(&self) -> Option<gpui::FocusHandle> {
        self.focus.clone()
    }

    fn takes_pointer(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        window: &mut gpui::Window,
        app: &mut gpui::App,
    ) -> Option<gpui::AnyElement> {
        self.scale = window.scale_factor();
        if self.window.is_none() {
            self.window = Some(window.to_async(app));
        }
        let session = self.session.as_ref()?;
        if session.stopped.load(Ordering::Relaxed) || !self.input.online.get() {
            if !session.stopped.load(Ordering::Relaxed) {
                self.context
                    .emit("error", "Servo 未能及时处理输入。请重新打开网址。".into());
            }
            self.clear_session(window, app);
            return None;
        }
        let pending = lock_events(&session.pending).map(|mut events| {
            let document = events.documents.take_outcome();
            (events.frame.take(), events.menu.take(), document)
        });
        let (frame, menu, document) = match pending {
            Ok(events) => events,
            Err(error) => {
                let report = !session.stopped.swap(true, Ordering::Relaxed);
                self.clear_session(window, app);
                if report {
                    log::warn!("Servo frame stream: {error}");
                    self.context
                        .emit("error", "Servo 无法继续显示此网页。".into());
                }
                return None;
            }
        };
        if let Some((event, data, request)) = document {
            self.context
                .emit(event, JsonValue::Array(vec![request.into(), data]));
        }
        if let Some((size, bytes)) = frame
            && self.viewport == Some(size)
        {
            self.discard_image(window, app);
            let pixels = image::RgbaImage::from_raw(size.width, size.height, bytes)?;
            self.painted = Some((
                size,
                Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)])),
            ));
        }
        let (size, image) = self.painted.as_ref()?;
        let focus = self.focus.get_or_insert_with(|| app.focus_handle()).clone();
        if let Some(opened) = self.document_focus.take()
            && window.is_window_active()
            && self.session.as_ref().is_some_and(|session| {
                lock_events(&session.pending)
                    .is_ok_and(|mut events| events.documents.take_link_focus(opened))
            })
        {
            focus.focus(window, app);
            if focus.is_focused(window) {
                self.context
                    .emit("documentFocused", serde_json::json!(opened));
            }
        }
        let focused = focus.is_focused(window) && window.is_window_active();
        if !focused {
            self.input.context_requests.cancel();
        }
        if focused != self.focused {
            self.input.send(Command::Focus { focused });
            self.focused = focused;
        }
        let input = &self.input;
        if let Some((request, menu)) = menu
            && let Some(point) = input.context_requests.take(request)
            && self.context.is_pointer_target(point)
            && let Some((bounds, _)) = input.geometry.get()
        {
            let local = point - bounds.origin;
            self.context
                .emit("contextMenu", context_menu_data(request, local, menu));
        }
        Some(
            gpui::div()
                .id("workspace-servo-page")
                .role(gpui::Role::Document)
                .aria_label("网页")
                .size_full()
                .overflow_hidden()
                .track_focus(&focus)
                .child(
                    // Keep the last frame at its own size until Servo reflows.
                    gpui::img(image.clone())
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(gpui::px(size.width as f32 / self.scale))
                        .h(gpui::px(size.height as f32 / self.scale))
                        .object_fit(gpui::ObjectFit::Fill),
                )
                .child(
                    gpui::canvas(|_, _, _| (), {
                        let input = input.clone();
                        move |_, (), window, _| {
                            window.on_mouse_event(move |_: &gpui::MouseDownEvent, phase, _, _| {
                                if phase == gpui::DispatchPhase::Capture {
                                    input.context_requests.cancel();
                                }
                            });
                        }
                    })
                    .absolute(),
                )
                .on_mouse_move({
                    let input = input.clone();
                    let context = self.context.clone();
                    move |event, _, _| {
                        if (input.pressed.get() || context.is_pointer_target(event.position))
                            && let Some((x, y)) = input.point(event.position)
                        {
                            input.send(Command::MouseMove { x, y });
                        }
                    }
                })
                .on_mouse_down(gpui::MouseButton::Left, {
                    let input = input.clone();
                    let context = self.context.clone();
                    let focus = focus.clone();
                    move |event, window, app| {
                        if context.is_pointer_target(event.position)
                            && let Some((x, y)) = input.point(event.position)
                        {
                            focus.focus(window, app);
                            input.send(Command::Focus { focused: true });
                            input.pressed.set(input.send(Command::MouseButton {
                                x,
                                y,
                                down: true,
                            }));
                            app.stop_propagation();
                        }
                    }
                })
                .on_mouse_down(gpui::MouseButton::Right, {
                    let input = input.clone();
                    let context = self.context.clone();
                    move |event, window, app| {
                        if !input.pressed.get()
                            && context.is_pointer_target(event.position)
                            && let Some((x, y)) = input.point(event.position)
                        {
                            focus.focus(window, app);
                            input.send(Command::Focus { focused: true });
                            let request = input.context_requests.start(event.position);
                            if !input.send(Command::ContextMenu { request, x, y }) {
                                input.context_requests.cancel();
                            }
                            app.stop_propagation();
                        }
                    }
                })
                .on_mouse_up(gpui::MouseButton::Left, {
                    let input = input.clone();
                    move |event, _, app| {
                        if input.pressed.replace(false)
                            && let Some((x, y)) = input.point(event.position)
                        {
                            input.send(Command::MouseButton { x, y, down: false });
                            app.stop_propagation();
                        }
                    }
                })
                .on_mouse_up_out(gpui::MouseButton::Left, {
                    let input = input.clone();
                    move |event, _, _| {
                        if input.pressed.replace(false)
                            && let Some((x, y)) = input.point(event.position)
                        {
                            input.send(Command::MouseButton { x, y, down: false });
                        }
                    }
                })
                .on_scroll({
                    let input = input.clone();
                    let context = self.context.clone();
                    let scale = self.scale;
                    move |event, _, app| {
                        if context.is_pointer_target(event.position)
                            && let Some((x, y)) = input.point(event.position)
                        {
                            input.context_requests.cancel();
                            let delta = event.delta.pixel_delta(gpui::px(40.));
                            input.send(Command::Wheel {
                                x,
                                y,
                                dx: delta.x.as_f32() * scale,
                                dy: delta.y.as_f32() * scale,
                            });
                            app.stop_propagation();
                        }
                    }
                })
                .on_key_down({
                    let input = input.clone();
                    move |event, _, app| {
                        input.context_requests.cancel();
                        if input.key(
                            &event.keystroke,
                            KeyPhase::Down {
                                repeat: event.is_held,
                            },
                        ) {
                            app.stop_propagation();
                        }
                    }
                })
                .on_key_up({
                    let input = input.clone();
                    move |event, _, app| {
                        if input.key(&event.keystroke, KeyPhase::Up) {
                            app.stop_propagation();
                        }
                    }
                })
                .into_any_element(),
        )
    }
}
