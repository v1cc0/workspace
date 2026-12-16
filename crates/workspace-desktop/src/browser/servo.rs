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
    gpui::{self, InteractiveElement, IntoElement, ParentElement, Styled, StyledImage},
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
            Event::ContextMenu { request, menu } => {
                lock_events(events)?.menu.replace((request, menu));
                context.redraw();
            }
            Event::ContextImage { request, png } => {
                context.emit("contextImage", context_image_data(request, png));
            }
            Event::Location { url, back, forward } => {
                lock_events(events)?.menu = None;
                context.emit("location", url.into());
                context.emit(
                    "historyChanged",
                    serde_json::json!({"back": back, "forward": forward}),
                );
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
#[test]
fn context_event_data_moves_text_and_preserves_payload_shape() {
    let png = "QUJD".to_owned();
    let png_bytes = png.as_ptr();
    let data = context_image_data(17, Some(png));
    assert_eq!(data, serde_json::json!([17, "QUJD"]));
    assert_eq!(data[1].as_str().unwrap().as_ptr(), png_bytes);
    assert_eq!(context_image_data(17, None), serde_json::json!([17, null]));

    let selection = "中文\n\"选中\"".to_owned();
    let selection_bytes = selection.as_ptr();
    let data = context_menu_data(
        17,
        gpui::point(gpui::px(12.5), gpui::px(24.)),
        wire::ContextMenu {
            link: Some("http://127.0.0.1/link".into()),
            image: None,
            selection: Some(selection),
        },
    );
    assert_eq!(
        data,
        serde_json::json!([17, 12.5, 24.0, {
            "link": "http://127.0.0.1/link",
            "image": null,
            "selection": "中文\n\"选中\"",
        }])
    );
    assert_eq!(
        data[3]["selection"].as_str().unwrap().as_ptr(),
        selection_bytes
    );
}

#[cfg(test)]
#[test]
fn poisoned_servo_event_cache_returns_an_io_error() {
    let events = Mutex::new(PendingEvents::default());
    let interrupted = std::panic::catch_unwind(|| {
        let _guard = events.lock().expect("fresh event cache");
        panic!("interrupt the event writer while it holds the lock");
    });
    assert!(interrupted.is_err());
    let Err(error) = lock_events(&events) else {
        panic!("a poisoned event cache must not be reused");
    };
    assert_eq!(error.kind(), io::ErrorKind::Other);
}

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

#[cfg(test)]
#[test]
fn context_requests_ignore_superseded_and_cancelled_replies() {
    let requests = ContextRequests::default();
    let first = requests.start(gpui::point(gpui::px(10.), gpui::px(20.)));
    let latest_point = gpui::point(gpui::px(30.), gpui::px(40.));
    let latest = requests.start(latest_point);
    assert_eq!(requests.take(first), None);
    assert_eq!(requests.take(latest), Some(latest_point));
    assert_eq!(requests.take(latest), None);
    let cancelled = requests.start(latest_point);
    requests.cancel();
    assert_eq!(requests.take(cancelled), None);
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

#[cfg(test)]
#[test]
fn key_phase_preserves_servo_wire_flags() {
    let (sender, commands) = mpsc::sync_channel(1);
    let input = Input::default();
    input.commands.replace(Some(sender));
    let stroke = gpui::Keystroke::parse("up").expect("valid arrow key");
    for (phase, expected) in [
        (KeyPhase::Down { repeat: false }, (true, false)),
        (KeyPhase::Down { repeat: true }, (true, true)),
        (KeyPhase::Up, (false, false)),
    ] {
        assert!(input.key(&stroke, phase));
        let Command::Key {
            key, down, repeat, ..
        } = commands.try_recv().expect("queued key command")
        else {
            panic!("expected a key command");
        };
        assert_eq!(key, "ArrowUp");
        assert_eq!((down, repeat), expected);
    }
}

struct Browser {
    context: ComponentContext,
    input: Rc<Input>,
    session: Option<Session>,
    route: Option<Route>,
    pending_url: Option<String>,
    viewport: Option<Viewport>,
    painted: Option<(Viewport, Arc<gpui::RenderImage>)>,
    window: Option<gpui::AsyncWindowContext>,
    focus: Option<gpui::FocusHandle>,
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
                let source = value.and_then(|v| <(String, u64, Route)>::deserialize(v).ok());
                let route = source.as_ref().map(|entry| entry.2);
                self.pending_url = source.map(|entry| entry.0);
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
                    && let Some(url) = self.pending_url.take()
                {
                    self.input.send(Command::Navigate { url });
                }
            }
            "zoom" => {
                if let Some(factor) = value.and_then(JsonValue::as_f64) {
                    self.input.context_requests.cancel();
                    self.zoom = factor as f32;
                    self.input.send(Command::Zoom { factor: self.zoom });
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
                self.input.send(command);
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
            if let Some(url) = self.pending_url.take() {
                self.input.send(Command::Navigate { url });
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
        let pending = lock_events(&session.pending).map(|mut events| std::mem::take(&mut *events));
        let PendingEvents { frame, menu } = match pending {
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
