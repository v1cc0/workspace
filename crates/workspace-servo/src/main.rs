use std::{
    cell::{Cell, RefCell},
    io::{self, BufRead, BufReader, BufWriter, Write},
    rc::Rc,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
};

use dpi::PhysicalSize;
use servo::{
    Code, DeviceIntRect, DeviceIntSize, DevicePoint, EventLoopWaker, InputEvent, KeyState,
    KeyboardEvent, LoadStatus, Location, Modifiers, MouseButton, MouseButtonAction,
    MouseButtonEvent, MouseMoveEvent, NavigationRequest, Preferences, RenderingContext,
    ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate, WheelDelta,
    WheelEvent, WheelMode,
};
use url::Url;
use workspace_protocol::servo::{self as wire, Command, Event, Viewport, frame_len};

#[derive(Clone)]
struct Waker(SyncSender<()>);

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        let _ = self.0.try_send(());
    }
}

#[derive(Default)]
struct Delegate {
    dirty: Cell<bool>,
    events: RefCell<Vec<Event>>,
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.dirty.set(true);
    }

    fn request_navigation(&self, _: WebView, request: NavigationRequest) {
        if !wire::is_web_url(&request.url) {
            request.deny();
        }
    }

    fn notify_history_changed(&self, _: WebView, entries: Vec<Url>, current: usize) {
        if let Some(url) = entries.get(current).filter(|url| wire::is_web_url(url)) {
            self.events.borrow_mut().push(Event::Location {
                url: url.to_string(),
                back: current > 0 && wire::is_web_url(&entries[current - 1]),
                forward: entries.get(current + 1).is_some_and(wire::is_web_url),
            });
        }
    }

    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        let event = match status {
            LoadStatus::Started => Event::Loading,
            LoadStatus::Complete | LoadStatus::Stopped => Event::Loaded,
            LoadStatus::HeadParsed => return,
        };
        self.events.borrow_mut().push(event);
    }

    fn notify_crashed(&self, _: WebView, _: String, _: Option<String>) {
        self.events.borrow_mut().push(Event::Failed);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (commands_tx, commands) = mpsc::sync_channel(32);
    let (wake, events) = mpsc::sync_channel(1);
    let input_waker = Waker(wake.clone());
    std::thread::spawn(move || {
        let input = BufReader::new(io::stdin().lock());
        let result = read_commands(input, &commands_tx, &input_waker);
        drop(commands_tx);
        input_waker.wake();
        if let Err(error) = result {
            eprintln!("Servo command stream: {error}");
        }
    });

    // Give the WebView its first URL at construction, before it starts a blank navigation.
    let Ok(Command::Resize(mut viewport)) = commands.recv() else {
        return Ok(());
    };
    while let Ok(command) = commands.recv() {
        match command {
            Command::Resize(size) => viewport = size,
            Command::Navigate { url } => {
                let url = Url::parse(&url)?;
                if !wire::is_web_url(&url) {
                    return Err("invalid initial Servo URL".into());
                }
                return run(viewport, url, commands, events, Waker(wake));
            }
            _ => {}
        }
    }
    Ok(())
}

fn read_commands(
    mut input: impl BufRead,
    commands: &SyncSender<Command>,
    waker: &Waker,
) -> io::Result<()> {
    let mut line = Vec::new();
    while wire::read_line(&mut input, &mut line)? {
        let command = serde_json::from_slice(&line)?;
        if commands.send(command).is_err() {
            return Ok(());
        }
        waker.wake();
    }
    Ok(())
}

fn run(
    mut viewport: Viewport,
    url: Url,
    commands: Receiver<Command>,
    events: Receiver<()>,
    waker: Waker,
) -> Result<(), Box<dyn std::error::Error>> {
    if frame_len(viewport.width, viewport.height).is_none() {
        return Err("invalid Servo viewport".into());
    }
    let rendering = Rc::new(
        SoftwareRenderingContext::new(PhysicalSize::new(viewport.width, viewport.height))
            .map_err(|error| format!("create Servo renderer: {error:?}"))?,
    );
    rendering
        .make_current()
        .map_err(|error| format!("activate Servo renderer: {error:?}"))?;
    let prefs = Preferences {
        network_http_proxy_uri: String::new(),
        network_https_proxy_uri: String::new(),
        network_http_no_proxy: String::new(),
        ..Preferences::default()
    };
    let servo = ServoBuilder::default()
        .preferences(prefs)
        .event_loop_waker(Box::new(waker))
        .build();
    let delegate = Rc::new(Delegate::default());
    let webview = WebViewBuilder::new(&servo, rendering.clone())
        .url(url)
        .delegate(delegate.clone())
        .build();
    webview.show();
    let mut output = BufWriter::new(io::stdout().lock());
    loop {
        let mut processed = 0;
        for _ in 0..32 {
            match commands.try_recv() {
                Ok(command) => {
                    apply(&webview, &mut viewport, command);
                    processed += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        servo.spin_event_loop();
        for event in delegate.events.borrow_mut().drain(..) {
            wire::write_line(&mut output, &event)?;
        }
        if delegate.dirty.replace(false) {
            webview.paint();
            let rect = DeviceIntRect::from_size(DeviceIntSize::new(
                viewport.width as i32,
                viewport.height as i32,
            ));
            if let Some(image) = rendering.read_to_image(rect) {
                wire::write_frame(&mut output, viewport, image.as_raw())?;
            }
        }
        output.flush()?;
        if processed < 32 {
            let _ = events.recv();
        }
    }
}

fn apply(webview: &WebView, current: &mut Viewport, command: Command) {
    match command {
        Command::Resize(viewport) if frame_len(viewport.width, viewport.height).is_some() => {
            *current = viewport;
            webview.resize(PhysicalSize::new(viewport.width, viewport.height));
        }
        Command::Resize(_) => {}
        Command::Navigate { url } => {
            if let Ok(url) = Url::parse(&url)
                && wire::is_web_url(&url)
            {
                webview.load(url);
            }
        }
        Command::MouseMove { x, y } => {
            webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
                DevicePoint::new(x, y).into(),
            )));
        }
        Command::MouseButton { x, y, down } => {
            let action = if down {
                MouseButtonAction::Down
            } else {
                MouseButtonAction::Up
            };
            webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                action,
                MouseButton::Primary,
                DevicePoint::new(x, y).into(),
            )));
        }
        Command::Focus { focused } => webview.set_focused(focused),
        Command::Key {
            key,
            down,
            repeat,
            shift,
            control,
            alt,
            meta,
        } => {
            if let Ok(key) = key.parse() {
                let mut modifiers = Modifiers::empty();
                modifiers.set(Modifiers::SHIFT, shift);
                modifiers.set(Modifiers::CONTROL, control);
                modifiers.set(Modifiers::ALT, alt);
                modifiers.set(Modifiers::META, meta);
                let state = if down { KeyState::Down } else { KeyState::Up };
                webview.notify_input_event(InputEvent::Keyboard(KeyboardEvent::new_without_event(
                    state,
                    key,
                    Code::Unidentified,
                    Location::Standard,
                    modifiers,
                    repeat,
                    false,
                )));
            }
        }
        Command::Wheel { x, y, dx, dy } => {
            webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                WheelDelta {
                    x: dx.into(),
                    y: dy.into(),
                    z: 0.0,
                    mode: WheelMode::DeltaPixel,
                },
                DevicePoint::new(x, y).into(),
                Modifiers::empty(),
            )));
        }
        Command::Back => {
            webview.go_back(1);
        }
        Command::Forward => {
            webview.go_forward(1);
        }
        Command::Reload => webview.reload(),
        Command::Zoom { factor } if (0.5..=2.0).contains(&factor) => webview.set_page_zoom(factor),
        Command::Zoom { .. } => {}
    }
}
