use std::{
    cell::{Cell, RefCell},
    io::{self, BufReader, BufWriter, Write},
    process::{Child, Command as Process, Stdio},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
};

use nsh_core::JsonValue;
use nsh_platform_gpui::{
    ComponentContext, Components, NativeComponent,
    gpui::{self, InteractiveElement, IntoElement, ParentElement, Styled, StyledImage},
};
use workspace_protocol::servo::{self as wire, Command, Event, Viewport, frame_len};

#[path = "view.rs"]
mod view;
pub(crate) use view::browser_view;

const LOCAL_BROWSER: &str = "workspace.browser.local";
// The cloud name is never mounted until browser_generation enables that route.
const CLOUD_BROWSER: &str = "workspace.browser";

pub fn initialize(components: &Components) {
    components.register(
        LOCAL_BROWSER,
        Rc::new(|context| Box::new(Browser::new(context))),
    );
}

struct Session {
    child: Child,
    commands: SyncSender<Command>,
    latest: Arc<Mutex<Option<Frame>>>,
    stopped: Arc<AtomicBool>,
}

type Frame = (Viewport, Vec<u8>);

impl Session {
    fn start(context: ComponentContext) -> io::Result<Self> {
        let mut command = Process::new(
            std::env::current_exe()?
                .with_file_name(format!("workspace-servo{}", std::env::consts::EXE_SUFFIX)),
        );
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command.spawn()?;
        let mut input = BufWriter::new(child.stdin.take().expect("piped Servo stdin"));
        let output = BufReader::new(child.stdout.take().expect("piped Servo stdout"));
        let (commands, pending) = mpsc::sync_channel(128);
        let latest = Arc::new(Mutex::new(None));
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
        let frames = latest.clone();
        let closing = stopped.clone();
        std::thread::spawn(move || {
            let result = read_events(output, &frames, &context);
            if !closing.swap(true, Ordering::Relaxed) {
                if let Err(error) = result {
                    log::warn!("Servo frame stream: {error}");
                }
                context.emit("error", "Servo 浏览进程已关闭。".into());
                context.redraw();
            }
        });
        Ok(Self {
            child,
            commands,
            latest,
            stopped,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_events(
    mut output: impl io::BufRead,
    frames: &Mutex<Option<Frame>>,
    context: &ComponentContext,
) -> io::Result<()> {
    let mut line = Vec::new();
    while wire::read_line(&mut output, &mut line)? {
        match serde_json::from_slice(&line)? {
            Event::Frame(size) => {
                let len = frame_len(size.width, size.height).ok_or(io::ErrorKind::InvalidData)?;
                let mut pixels = vec![0; len];
                output.read_exact(&mut pixels)?;
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                if frames.lock().unwrap().replace((size, pixels)).is_none() {
                    context.redraw();
                }
            }
            Event::Location { url, back, forward } => {
                context.emit("location", url.into());
                context.emit(
                    "historyChanged",
                    serde_json::json!({"back": back, "forward": forward}),
                );
            }
            Event::Loading => context.emit("loading", JsonValue::Null),
            Event::Loaded => context.emit("loaded", JsonValue::Null),
            Event::Failed => context.emit("error", "Servo 无法继续显示此网页。".into()),
        }
    }
    Ok(())
}

#[derive(Default)]
struct Input {
    commands: RefCell<Option<SyncSender<Command>>>,
    geometry: Cell<Option<(gpui::Bounds<gpui::Pixels>, Viewport)>>,
    pressed: Cell<bool>,
    online: Cell<bool>,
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
        let (bounds, frame) = self.geometry.get()?;
        let point = position - bounds.origin;
        Some((
            point.x.as_f32() / bounds.size.width.as_f32() * frame.width as f32,
            point.y.as_f32() / bounds.size.height.as_f32() * frame.height as f32,
        ))
    }

    fn key(&self, stroke: &gpui::Keystroke, down: bool, repeat: bool) -> bool {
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

struct Browser {
    context: ComponentContext,
    input: Rc<Input>,
    session: Option<Session>,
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
            "src" => {
                self.pending_url = value
                    .and_then(|value| value[2].is_null().then_some(value))
                    .and_then(|value| value[0].as_str())
                    .map(str::to_owned);
                if self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.stopped.load(Ordering::Relaxed))
                    || !self.input.online.get()
                {
                    self.clear_session(window, app);
                }
                if self.viewport.is_some()
                    && let Some(url) = self.pending_url.take()
                {
                    self.input.send(Command::Navigate { url });
                }
            }
            "zoom" => {
                if let Some(factor) = value.and_then(JsonValue::as_f64) {
                    self.zoom = factor as f32;
                    self.input.send(Command::Zoom { factor: self.zoom });
                }
            }
            "back" | "forward" | "reload"
                if value
                    .and_then(JsonValue::as_i64)
                    .is_some_and(|count| count > 0) =>
            {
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
            if std::mem::take(&mut self.focused) {
                self.input.send(Command::Focus { focused: false });
            }
            return;
        };
        if self.session.is_none() && self.pending_url.is_some() {
            match Session::start(self.context.clone()) {
                Ok(session) => {
                    self.input.commands.replace(Some(session.commands.clone()));
                    self.input.online.set(true);
                    self.session = Some(session);
                }
                Err(error) => {
                    log::warn!("Start Servo beside Workspace: {error}");
                    self.pending_url = None;
                    self.context.emit(
                        "error",
                        "无法启动 Servo。请检查 Workspace 同目录的浏览程序。".into(),
                    );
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
        self.input.geometry.set(
            self.painted
                .as_ref()
                .and_then(|(size, _)| (*size == viewport).then_some((bounds, *size))),
        );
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
        let frame = session.latest.lock().unwrap().take();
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
        if focused != self.focused {
            self.input.send(Command::Focus { focused });
            self.focused = focused;
        }
        let input = &self.input;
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
                .on_mouse_move({
                    let input = input.clone();
                    move |event, _, _| {
                        if let Some((x, y)) = input.point(event.position) {
                            input.send(Command::MouseMove { x, y });
                        }
                    }
                })
                .on_mouse_down(gpui::MouseButton::Left, {
                    let input = input.clone();
                    move |event, window, app| {
                        if let Some((x, y)) = input.point(event.position) {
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
                    let scale = self.scale;
                    move |event, _, app| {
                        if let Some((x, y)) = input.point(event.position) {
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
                        if input.key(&event.keystroke, true, event.is_held) {
                            app.stop_propagation();
                        }
                    }
                })
                .on_key_up({
                    let input = input.clone();
                    move |event, _, app| {
                        if input.key(&event.keystroke, false, false) {
                            app.stop_propagation();
                        }
                    }
                })
                .into_any_element(),
        )
    }
}
