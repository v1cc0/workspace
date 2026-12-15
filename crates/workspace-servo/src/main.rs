use std::{
    cell::{Cell, RefCell},
    io::{self, BufRead, BufReader, BufWriter, Write},
    rc::Rc,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::{Duration, Instant},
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

#[cfg(windows)]
async fn open_relay(name: &str) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    let pipe = format!(r"\\.\pipe\{name}");
    for _ in 0..50 {
        match ClientOptions::new().open(&pipe) {
            Err(e) if e.raw_os_error() == Some(231) => {
                // The parent is creating the next instance after a concurrent CONNECT.
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            result => return result,
        }
    }
    Err(io::Error::other("cloud proxy busy"))
}

#[cfg(any(target_os = "linux", windows))]
fn cloud_proxy(password: &str, #[cfg(windows)] name: String) -> io::Result<String> {
    use tokio::{io::copy_bidirectional, net::TcpListener, task::JoinSet};

    if password.len() != 64 || !password.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid cloud proxy configuration"));
    }
    // Servo expects a TCP proxy. Only the private IPC channel leaves the sandbox.
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    let listener = {
        let _guard = runtime.enter();
        TcpListener::from_std(listener)?
    };
    std::thread::spawn(move || {
        runtime.block_on(async move {
            let mut streams = JoinSet::new();
            while let Ok((mut socket, _)) = listener.accept().await {
                while streams.try_join_next().is_some() {}
                if streams.len() < 128 {
                    #[cfg(windows)]
                    let name = name.clone();
                    streams.spawn(async move {
                        #[cfg(windows)]
                        let mut relay = open_relay(&name).await?;
                        #[cfg(target_os = "linux")]
                        let mut relay =
                            tokio::net::UnixStream::connect("/run/workspace-proxy.sock").await?;
                        copy_bidirectional(&mut socket, &mut relay).await
                    });
                }
            }
        })
    });
    Ok(format!("http://workspace:{password}@{address}"))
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

    #[cfg(windows)]
    let cloud = std::env::args()
        .nth(1)
        .filter(|name| name.starts_with("Workspace.Servo."));
    #[cfg(not(windows))]
    let cloud = std::env::var_os("WORKSPACE_SERVO_CLOUD");
    let proxy = if let Some(_channel) = cloud {
        #[cfg(any(target_os = "linux", windows))]
        {
            let Command::Cloud { password } = commands.recv()? else {
                return Err("missing cloud proxy configuration".into());
            };
            cloud_proxy(
                &password,
                #[cfg(windows)]
                _channel,
            )?
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        return Err("cloud isolation unavailable".into());
    } else {
        String::new()
    };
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
                return run(viewport, url, commands, events, Waker(wake), proxy);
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
    proxy: String,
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
        network_http_proxy_uri: proxy.clone(),
        network_https_proxy_uri: proxy,
        network_http_no_proxy: String::new(),
        // Keep navigation history, but reload old documents instead of keeping them in RAM.
        session_history_max_length: 0,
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
    let mut last_frame = None;
    let mut last_input = None;
    let mut dragging = false;
    loop {
        let mut processed = 0;
        let mut hover = None;
        for _ in 0..32 {
            match commands.try_recv() {
                Ok(command) => {
                    processed += 1;
                    if !dragging && matches!(command, Command::MouseMove { .. }) {
                        hover = Some(command);
                        continue;
                    }
                    if let Some(hover) = hover.take() {
                        apply(&webview, &mut viewport, hover);
                    }
                    if let Command::MouseButton { down, .. } = command {
                        dragging = down;
                    }
                    apply(&webview, &mut viewport, command);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if let Some(hover) = hover {
            apply(&webview, &mut viewport, hover);
        }
        if processed != 0 {
            last_input = Some(Instant::now());
        }
        servo.spin_event_loop();
        for event in delegate.events.borrow_mut().drain(..) {
            wire::write_line(&mut output, &event)?;
        }
        // Each paint reads back and sends the entire viewport. Leave room for
        // input when the page keeps animating on its own.
        let now = Instant::now();
        let interval = if last_input.is_some_and(|t| now - t < Duration::from_millis(100)) {
            Duration::from_micros(16_667)
        } else {
            Duration::from_micros(33_333)
        };
        let deadline = last_frame.map_or(now, |t| t + interval);
        if now >= deadline && delegate.dirty.replace(false) {
            last_frame = Some(now);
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
            if delegate.dirty.get() {
                let _ = events.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            } else {
                let _ = events.recv();
            }
        }
    }
}

fn apply(webview: &WebView, current: &mut Viewport, command: Command) {
    match command {
        Command::Resize(viewport) if frame_len(viewport.width, viewport.height).is_some() => {
            *current = viewport;
            webview.resize(PhysicalSize::new(viewport.width, viewport.height));
        }
        Command::Cloud { .. } | Command::Resize(_) => {}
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
