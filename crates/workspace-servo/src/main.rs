use std::{
    cell::{Cell, RefCell},
    fmt::Display,
    io::{self, BufRead, BufReader, BufWriter, Write},
    rc::Rc,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::{Duration, Instant},
};

use dpi::PhysicalSize;
use servo::{
    Code, ContextMenu, ContextMenuAction, ContextMenuItem, DeviceIntRect, DeviceIntSize,
    DevicePoint, EmbedderControl, EmbedderControlId, EventLoopWaker, InputEvent, InputEventId,
    InputEventResult, JSValue, KeyState, KeyboardEvent, LoadStatus, Location, Modifiers,
    MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent, NavigationRequest,
    Preferences, RenderingContext, ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder,
    WebViewDelegate, WheelDelta, WheelEvent, WheelMode,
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

#[derive(Clone, Copy)]
struct ContextRequest {
    id: u64,
    x: f32,
    y: f32,
}

#[derive(Default)]
struct Delegate {
    dirty: Cell<bool>,
    events: Rc<RefCell<Vec<Event>>>,
    latest_context: Rc<Cell<Option<u64>>>,
    queued_context: Cell<Option<ContextRequest>>,
    context_probe: Cell<Option<(InputEventId, ContextRequest)>>,
    native_menu: RefCell<Option<ContextMenu>>,
    image_hit: RefCell<Option<(ContextRequest, String)>>,
    image_request: Rc<Cell<Option<u64>>>,
}

impl Delegate {
    fn cancel_context_probe(&self) {
        self.queued_context.set(None);
        self.latest_context.set(None);
        self.native_menu.take();
    }

    fn cancel_context_menu(&self) {
        self.cancel_context_probe();
        self.image_hit.take();
        self.image_request.set(None);
    }

    fn read_context_image(&self, webview: &WebView, request: u64) {
        let mut hit = self.image_hit.borrow_mut();
        let matching = hit.as_ref().is_some_and(|(hit, _)| hit.id == request);
        let Some((hit, url)) = matching.then(|| hit.take()).flatten() else {
            self.events
                .borrow_mut()
                .push(Event::ContextImage { request, png: None });
            return;
        };
        self.image_request.set(Some(request));
        let current = self.image_request.clone();
        let events = self.events.clone();
        webview.evaluate_javascript(image_script(hit, url), move |result| {
            if current.get() != Some(request) {
                return;
            }
            current.set(None);
            let png = match result {
                Ok(JSValue::String(data))
                    if data.len() <= wire::MAX_CONTEXT_PNG_BASE64
                        && !data.is_empty()
                        && data.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')
                        }) =>
                {
                    Some(data)
                }
                _ => None,
            };
            events
                .borrow_mut()
                .push(Event::ContextImage { request, png });
        });
    }

    fn probe_context_menu(&self, webview: &WebView) {
        // Servo's menu doesn't carry the triggering input ID. Keep one secondary press in flight
        // until its input acknowledgement, even when a newer request replaces it.
        if self.context_probe.get().is_none()
            && let Some(request) = self.queued_context.take()
        {
            let id = mouse_button(
                webview,
                request.x,
                request.y,
                MouseButton::Secondary,
                MouseButtonAction::Down,
            );
            self.context_probe.set(Some((id, request)));
            mouse_button(
                webview,
                request.x,
                request.y,
                MouseButton::Secondary,
                MouseButtonAction::Up,
            );
        }
    }
}

impl WebViewDelegate for Delegate {
    fn show_embedder_control(&self, _: WebView, control: EmbedderControl) {
        if let EmbedderControl::ContextMenu(menu) = control
            && self.context_probe.get().is_some()
        {
            self.native_menu.replace(Some(menu));
        }
    }

    fn hide_embedder_control(&self, _: WebView, id: EmbedderControlId) {
        if self
            .native_menu
            .borrow()
            .as_ref()
            .is_some_and(|menu| menu.id() == id)
        {
            self.native_menu.take();
        }
    }

    fn notify_input_event_handled(&self, webview: WebView, id: InputEventId, _: InputEventResult) {
        let Some((probe, request)) = self.context_probe.get() else {
            return;
        };
        if probe != id {
            return;
        }
        self.context_probe.set(None);
        let native = self.native_menu.take();
        if self.latest_context.get() != Some(request.id) {
            return;
        }
        let Some(native) = native else { return };
        let info = native.element_info();
        let mut menu = wire::ContextMenu {
            link: info.link_url.as_ref().and_then(context_address),
            image: info.image_url.as_ref().and_then(context_address),
            selection: None,
        };
        self.image_hit
            .replace(menu.image.as_ref().map(|url| (request, url.clone())));
        let can_copy = native.items().iter().any(|item| {
            matches!(
                item,
                ContextMenuItem::Item {
                    action: ContextMenuAction::Copy,
                    enabled: true,
                    ..
                }
            )
        });
        native.dismiss();
        if can_copy {
            let latest = self.latest_context.clone();
            let events = self.events.clone();
            // The native control reports eligibility, not the text. Do not bridge Servo's
            // page-accessible clipboard delegate to the host clipboard.
            webview.evaluate_javascript(selection_script(request.x, request.y), move |result| {
                if latest.get() != Some(request.id) {
                    return;
                }
                if let Ok(JSValue::String(text)) = result
                    && !text.is_empty()
                    && !text.contains('\0')
                    && text.chars().count() <= 12_000
                    && json_string_fits(&text, 32 * 1024)
                {
                    menu.selection = Some(text);
                }
                events.borrow_mut().push(Event::ContextMenu {
                    request: request.id,
                    menu,
                });
            });
        } else {
            self.events.borrow_mut().push(Event::ContextMenu {
                request: request.id,
                menu,
            });
        }
    }

    fn notify_new_frame_ready(&self, _: WebView) {
        self.dirty.set(true);
    }

    fn request_navigation(&self, _: WebView, request: NavigationRequest) {
        if !wire::is_web_url(&request.url) {
            request.deny();
        }
    }

    fn notify_history_changed(&self, _: WebView, mut entries: Vec<Url>, current: usize) {
        self.cancel_context_menu();
        if entries.get(current).is_some_and(wire::is_web_url) {
            let back = current > 0 && wire::is_web_url(&entries[current - 1]);
            let forward = entries.get(current + 1).is_some_and(wire::is_web_url);
            let url = entries.swap_remove(current).into();
            self.events
                .borrow_mut()
                .push(Event::Location { url, back, forward });
        }
    }

    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        let event = match status {
            LoadStatus::Started => {
                self.cancel_context_menu();
                Event::Loading
            }
            LoadStatus::Complete | LoadStatus::Stopped => Event::Loaded,
            LoadStatus::HeadParsed => return,
        };
        self.events.borrow_mut().push(event);
    }

    fn notify_crashed(&self, _: WebView, _: String, _: Option<String>) {
        self.cancel_context_menu();
        self.events.borrow_mut().push(Event::Failed);
    }
}

fn json_string_fits(text: &str, bytes: usize) -> bool {
    struct Budget(usize);

    impl Write for Budget {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(buf.len())
                .ok_or(io::ErrorKind::InvalidData)?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // Count Serde's escaped bytes without allocating a second copy of the text.
    text.len() <= bytes && serde_json::to_writer(Budget(bytes), text).is_ok()
}

#[cfg(test)]
#[test]
fn json_string_fits_counts_quotes_and_escaped_bytes() {
    for text in ["", "plain", "中文", "\"\\\n\t\0"] {
        let len = serde_json::to_string(text).unwrap().len();
        assert!(json_string_fits(text, len), "{text:?} should fit exactly");
        assert!(!json_string_fits(text, len - 1), "{text:?} is too long");
    }
}

fn context_address(url: &Url) -> Option<String> {
    // These are displayed or copied as text, never passed to navigation or a downloader.
    json_string_fits(url.as_str(), 8 * 1024).then(|| url.to_string())
}

fn selection_script(x: f32, y: f32) -> String {
    context_script(
        x,
        y,
        r#"
        if (element.localName === 'input' || element.localName === 'textarea') {
            if (element.type === 'password') return '';
            const start = element.selectionStart, end = element.selectionEnd;
            return start != null && end > start && end - start <= 12000
                ? element.value.slice(start, end) : '';
        }
        const text = w.getSelection()?.toString();
        return text && text.length <= 12000 ? text : '';
    "#,
    )
}

fn image_script(hit: ContextRequest, url: String) -> String {
    let url = serde_json::Value::String(url);
    let edge = wire::MAX_CONTEXT_PNG_EDGE;
    let limit = wire::MAX_CONTEXT_PNG_BASE64;
    context_script(
        hit.x,
        hit.y,
        format_args!(
            r#"
        if (element.localName !== 'img' || element.currentSrc !== {url}
            || !element.complete || !element.naturalWidth || !element.naturalHeight) return '';
        // Read pixels already in this document. Never assign a src or fetch the URL.
        try {{
            const canvas = w.document.createElement('canvas');
            const context = canvas.getContext('2d');
            const prefix = 'data:image/png;base64,';
            for (const edge of [{edge}, 160, 96]) {{
                const scale = Math.min(1, edge / Math.max(element.naturalWidth, element.naturalHeight));
                canvas.width = Math.max(1, Math.round(element.naturalWidth * scale));
                canvas.height = Math.max(1, Math.round(element.naturalHeight * scale));
                context.drawImage(element, 0, 0, canvas.width, canvas.height);
                const png = canvas.toDataURL('image/png');
                if (png.startsWith(prefix) && png.length <= {limit} + prefix.length) {{
                    return png.slice(prefix.length);
                }}
            }}
        }} catch (_) {{}}
        return '';
    "#
        ),
    )
}

fn context_script(x: f32, y: f32, action: impl Display) -> String {
    format!(
        r#"(() => {{
        let w = window, x = {x} / devicePixelRatio, y = {y} / devicePixelRatio;
        for (let depth = 0; depth < 8; depth++) {{
            const element = w.document.elementFromPoint(x, y);
            if (!element) return '';
            if (element.localName === 'iframe' || element.localName === 'frame') {{
                if (!element.contentDocument) return '';
                const rect = element.getBoundingClientRect();
                x -= rect.left + element.clientLeft;
                y -= rect.top + element.clientTop;
                w = element.contentWindow;
                continue;
            }}
            {action}
        }}
        return '';
    }})()"#
    )
}

#[cfg(test)]
#[test]
fn image_script_embeds_the_image_url_as_a_json_string() {
    let hit = ContextRequest {
        id: 17,
        x: 12.5,
        y: 24.0,
    };
    let url = "http://127.0.0.1/image?q=\"\\\n";
    let script = image_script(hit, url.to_owned());
    assert!(script.contains(r#"element.currentSrc !== "http://127.0.0.1/image?q=\"\\\n""#));
    assert!(script.contains("x = 12.5 / devicePixelRatio, y = 24 / devicePixelRatio"));
}

#[cfg(windows)]
async fn open_relay(pipe: &str) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    for _ in 0..50 {
        match ClientOptions::new().open(pipe) {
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
    #[cfg(windows)]
    let pipe = std::sync::Arc::new(format!(r"\\.\pipe\{name}"));
    std::thread::spawn(move || {
        runtime.block_on(async move {
            let mut streams = JoinSet::new();
            while let Ok((mut socket, _)) = listener.accept().await {
                while streams.try_join_next().is_some() {}
                if streams.len() < 128 {
                    #[cfg(windows)]
                    let pipe = pipe.clone();
                    streams.spawn(async move {
                        #[cfg(windows)]
                        let mut relay = open_relay(&pipe).await?;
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
                        apply(&webview, &delegate, &mut viewport, hover);
                    }
                    if let Command::MouseButton { down, .. } = command {
                        dragging = down;
                    }
                    apply(&webview, &delegate, &mut viewport, command);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if let Some(hover) = hover {
            apply(&webview, &delegate, &mut viewport, hover);
        }
        if processed != 0 {
            last_input = Some(Instant::now());
        }
        delegate.probe_context_menu(&webview);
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
        if processed < 32
            && !(delegate.context_probe.get().is_none() && delegate.queued_context.get().is_some())
        {
            if delegate.dirty.get() {
                let _ = events.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            } else {
                let _ = events.recv();
            }
        }
    }
}

fn mouse_button(
    webview: &WebView,
    x: f32,
    y: f32,
    button: MouseButton,
    action: MouseButtonAction,
) -> InputEventId {
    webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
        action,
        button,
        DevicePoint::new(x, y).into(),
    )))
}

fn apply(webview: &WebView, delegate: &Delegate, current: &mut Viewport, command: Command) {
    match &command {
        Command::MouseMove { .. }
        | Command::ContextMenu { .. }
        | Command::ReadContextImage { .. }
        | Command::Focus { focused: true } => {}
        Command::Focus { focused: false }
        | Command::MouseButton { .. }
        | Command::Key { .. }
        | Command::Wheel { .. }
        | Command::Resize(_) => delegate.cancel_context_probe(),
        _ => delegate.cancel_context_menu(),
    }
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
            mouse_button(webview, x, y, MouseButton::Primary, action);
        }
        Command::ContextMenu { request, x, y } => {
            if x >= 0. && y >= 0. && x < current.width as f32 && y < current.height as f32 {
                delegate.image_hit.take();
                delegate.image_request.set(None);
                delegate.latest_context.set(Some(request));
                delegate
                    .queued_context
                    .set(Some(ContextRequest { id: request, x, y }));
                delegate.probe_context_menu(webview);
            }
        }
        Command::ReadContextImage { request } => delegate.read_context_image(webview, request),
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
