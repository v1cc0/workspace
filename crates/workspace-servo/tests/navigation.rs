use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command as Process, Stdio},
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use dpi::PhysicalSize;
use net::workspace_navigation::{self, Event, Format, Observer};
use servo::{
    CreateNewWebViewRequest, JSValue, LoadStatus, ServoBuilder, SoftwareRenderingContext, WebView,
    WebViewBuilder, WebViewDelegate, WebViewId,
};

use workspace_protocol::{NoteFormat, servo as wire};

const SOURCE: &str = "# 中文 🧪\n\nline two\r\n";
const LIMIT: usize = 1024 * 1024;

#[derive(Default)]
struct TestViews(std::cell::RefCell<Option<WebView>>);

impl WebViewDelegate for TestViews {
    fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        let view = request
            .builder(parent.rendering_context())
            .delegate(parent.delegate())
            .build();
        self.0.replace(Some(view));
    }
}

#[test]
fn servo_navigation_observes_the_real_final_top_level_response() {
    let (origin, counts, release) = fixture();

    let (send, received) = mpsc::channel();
    assert!(
        workspace_navigation::install(Observer {
            max_source_bytes: LIMIT,
            notify: Box::new(move |view, pipeline, event| {
                let _ = send.send((view, pipeline, event));
            }),
        })
        .is_ok()
    );
    let rendering = Rc::new(SoftwareRenderingContext::new(PhysicalSize::new(320, 200)).unwrap());
    let servo = ServoBuilder::default().build();
    let delegate = Rc::new(TestViews::default());
    let root = WebViewBuilder::new(&servo, rendering)
        .url(format!("{origin}/page").parse().unwrap())
        .delegate(delegate.clone())
        .build();
    root.show();
    let mut current = BTreeMap::new();
    let mut documents = Vec::new();
    let mut starts = Vec::new();
    let obsolete_count = std::cell::Cell::new(0);
    let mut spin =
        |until: &mut dyn FnMut(&[(WebViewId, u64, String, Format, String)], &[u64]) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                servo.spin_event_loop();
                for (view, pipeline, event) in received.try_iter() {
                    match event {
                        Event::WebPage { .. } | Event::Rejected { .. } => {}
                        Event::Started => {
                            current.insert(view, pipeline);
                            starts.push(pipeline);
                        }
                        Event::Document {
                            url,
                            format,
                            source,
                        } => {
                            if current.get(&view) != Some(&pipeline) {
                                obsolete_count.set(obsolete_count.get() + 1);
                                continue;
                            }
                            documents.push((view, pipeline, url.to_string(), format, source));
                        }
                    }
                }
                if until(&documents, &starts) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out; documents={documents:?}; requests={:?}",
                    counts.lock().unwrap()
                );
                thread::sleep(Duration::from_millis(3));
            }
        };
    let count = |path: &str| counts.lock().unwrap().get(path).copied().unwrap_or(0);
    spin(&mut |docs, _| {
        assert!(docs.is_empty());
        count("/frame") == 1
            && count("/fetch") == 1
            && count("/image") == 1
            && root.load_status() == LoadStatus::Complete
    });

    // Open an actual auxiliary via script on the opener. Its initial URL must not be loaded again.
    root.evaluate_javascript("window.open('/aux.mdx', '_blank') !== null", |out| {
        assert!(matches!(out, Ok(JSValue::Boolean(true))));
    });
    spin(&mut |docs, _| docs.len() == 1);
    spin(&mut |docs, _| {
        let auxiliary = delegate.0.borrow();
        let auxiliary = auxiliary.as_ref().unwrap();
        assert_eq!(
            docs[0],
            (
                auxiliary.id(),
                docs[0].1,
                format!("{origin}/aux.mdx"),
                Format::Mdx,
                SOURCE.into()
            )
        );
        assert_ne!(auxiliary.id(), root.id());
        assert_eq!(root.url().unwrap().path(), "/page");
        true
    });

    root.load(format!("{origin}/jump.MD?entry=1").parse().unwrap());
    spin(&mut |docs, _| docs.len() == 2);
    spin(&mut |docs, _| {
        assert_eq!(
            docs[1],
            (
                root.id(),
                docs[1].1,
                format!("{origin}/read?q=1#title"),
                Format::Markdown,
                SOURCE.into()
            )
        );
        root.load_status() == LoadStatus::Complete
    });

    for target in [
        "/broken.md",
        "/large.md",
        "/invalid.md",
        "/attachment.md",
        "/html.md",
        "/partial.md",
        "/redirect-data.md",
    ] {
        let url = format!("{origin}{target}");
        root.load(url.parse().unwrap());
        spin(&mut |docs, _| {
            assert_eq!(docs.len(), 2);
            count(target) == 1
                && root.load_status() == LoadStatus::Complete
                && root.url().is_some_and(|url| url.path() == target)
        });
    }

    root.load(format!("{origin}/direct.MARKDOWN#here").parse().unwrap());
    spin(&mut |docs, _| docs.len() == 3 && root.load_status() == LoadStatus::Complete);
    spin(&mut |docs, _| {
        assert_eq!(
            docs[2],
            (
                root.id(),
                docs[2].1,
                format!("{origin}/direct.MARKDOWN#here"),
                Format::Markdown,
                SOURCE.into()
            )
        );
        true
    });
    for path in [
        "/page",
        "/frame",
        "/fetch",
        "/image",
        "/aux.mdx",
        "/jump.MD?entry=1",
        "/read?q=1",
        "/direct.MARKDOWN",
    ] {
        assert_eq!(count(path), 1, "{path}");
    }

    let race_url = format!("{origin}/race.md");
    root.load(race_url.parse().unwrap());
    spin(&mut |docs, _| {
        docs.len() == 3
            && count("/race.md") == 1
            && root.url().is_some_and(|url| url.as_str() == race_url)
    });
    root.reload();
    spin(&mut |docs, _| docs.len() == 4 && count("/race.md") == 2);
    release.send(()).unwrap();
    spin(&mut |docs, _| {
        assert_eq!(docs.len(), 4);
        assert_eq!(docs[3].4, SOURCE);
        obsolete_count.get() == 1 && root.load_status() == LoadStatus::Complete
    });
    delegate.0.take();
    drop(root);
    drop(servo);
}

#[test]
fn helper_presents_actual_auxiliaries_and_back_restores_the_opener() {
    use wire::{Command, Event, Viewport};

    let (origin, counts, _release) = fixture();
    let mut child = Process::new(env!("CARGO_BIN_EXE_workspace-servo"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (send, events) = mpsc::sync_channel(8);
    thread::spawn(move || {
        let mut line = Vec::new();
        while wire::read_line(&mut output, &mut line).unwrap() {
            let event: Event = serde_json::from_slice(&line).unwrap();
            let mut body = String::new();
            let mut color = [0; 4];
            match &event {
                Event::Frame(size) => {
                    let mut frame = vec![0; wire::frame_len(size.width, size.height).unwrap()];
                    output.read_exact(&mut frame).unwrap();
                    let center = (size.width as usize * 64 + 64) * 4;
                    color.copy_from_slice(&frame[center..center + 4]);
                }
                Event::Document(header) => body = wire::read_document(&mut output, header).unwrap(),
                _ => {}
            }
            if send.send((event, color, body)).is_err() {
                return;
            }
        }
    });
    let mut send = |command| wire::write_line(&mut input, &command).unwrap();
    let wait = |predicate: &mut dyn FnMut(Event, [u8; 4], String) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let (event, color, body) = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if predicate(event, color, body) {
                break;
            }
        }
    };
    send(Command::Resize(Viewport {
        width: 320,
        height: 200,
    }));
    send(Command::DocumentEpoch { epoch: 21 });
    send(Command::Navigate {
        url: format!("{origin}/opener"),
    });
    let mut epoch = 0;
    for (index, (path, expected)) in [
        ("/aux.html", [255, 0, 0, 255]),
        ("/aux.svg", [0, 255, 0, 255]),
        ("/aux.mdx", [0; 4]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut location = false;
        let mut loaded = false;
        wait(&mut |event, color, _| {
            location |= matches!(&event, Event::Location { url, back: false, .. } if *url == format!("{origin}/opener"));
            if let Event::DocumentEpoch { epoch: matched } = event {
                epoch = matched;
            }
            assert!(epoch == 21 + index as u64 || !location);
            loaded |= matches!(event, Event::Loaded);
            location && loaded && color == [0, 0, 255, 255]
        });
        let y = (index * 40 + 20) as f32;
        send(Command::MouseMove { x: 20.0, y });
        send(Command::MouseButton {
            x: 20.0,
            y,
            down: true,
        });
        send(Command::MouseButton {
            x: 20.0,
            y,
            down: false,
        });
        let mut navigation = None;
        let mut location = false;
        wait(&mut |event, color, body| {
            match event {
                Event::NavigationStarted { navigation: id } if id.view > 1 => navigation = Some(id),
                Event::Location {
                    url, back: true, ..
                } if url == format!("{origin}{path}") => location = true,
                Event::Document(header) if path.ends_with(".mdx") => {
                    assert_eq!(Some(header.navigation), navigation);
                    assert_eq!(header.url, format!("{origin}{path}"));
                    assert_eq!(header.format, NoteFormat::Mdx);
                    assert_eq!(body, SOURCE);
                    return true;
                }
                _ => {}
            }
            location && color == expected
        });
        if !path.ends_with(".mdx") {
            send(Command::DocumentEpoch {
                epoch: 22 + index as u64,
            });
            send(Command::Back);
        }
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    let counts = counts.lock().unwrap();
    for path in ["/opener", "/aux.html", "/aux.svg", "/aux.mdx"] {
        assert_eq!(counts.get(path), Some(&1), "{path}");
    }
}

fn fixture() -> (
    String,
    Arc<Mutex<BTreeMap<String, usize>>>,
    mpsc::Sender<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let counts = Arc::new(Mutex::new(BTreeMap::new()));
    let (release, hold) = mpsc::channel();
    let hold = Arc::new(Mutex::new(hold));
    let tally = counts.clone();
    thread::spawn(move || {
        for socket in listener.incoming() {
            let tally = tally.clone();
            let hold = hold.clone();
            thread::spawn(move || respond(socket.unwrap(), &tally, &hold).ok());
        }
    });

    (origin, counts, release)
}

fn respond(
    mut socket: TcpStream,
    counts: &Mutex<BTreeMap<String, usize>>,
    hold: &Mutex<mpsc::Receiver<()>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(&mut socket);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let Some(path) = line.split_ascii_whitespace().nth(1).map(str::to_owned) else {
        return Ok(());
    };
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    let hit = {
        let mut counts = counts.lock().unwrap();
        let count = counts.entry(path.clone()).or_default();
        *count += 1;
        *count
    };
    let mut status = "200 OK";
    let mut headers = "Content-Type: text/markdown; charset=utf-8\r\n";
    let mut body = SOURCE.as_bytes().to_vec();
    let mut extra = 0;
    let mut cache_control = "no-store";
    match path.as_str() {
        "/opener" => {
            headers = "Content-Type: text/html\r\n";
            body = br"<!doctype html><style>body{margin:0;background:blue}a{display:block;height:40px;color:white}</style><a href='/aux.html' target='_blank'>HTML</a><a href='/aux.svg' target='_blank'>SVG</a><a href='/aux.mdx' target='_blank'>MDX</a>".to_vec();
        }
        "/aux.html" => {
            headers = "Content-Type: text/html\r\n";
            body = br"<!doctype html><body style='background:red'>Auxiliary HTML</body>".to_vec();
        }
        "/aux.svg" => {
            cache_control = "max-age=600";
            headers = "Content-Type: image/svg+xml\r\n";
            body = br"<svg xmlns='http://www.w3.org/2000/svg' width='320' height='200' viewBox='0 0 320 200'><rect width='320' height='200' fill='lime'/></svg>".to_vec();
        }
        "/page" => {
            headers = "Content-Type: text/html\r\n";
            body = br"<!doctype html><iframe src='/frame'></iframe><img src='/image'><script>fetch('/fetch')</script>".to_vec();
        }
        "/aux.mdx" | "/direct.MARKDOWN" | "/race.md" => headers = "Content-Type: text/plain\r\n",
        "/jump.MD?entry=1" => {
            status = "302 Found";
            headers = "Location: /read?q=1#title\r\nContent-Type: text/markdown\r\n";
            body = b"# redirect body must not escape".to_vec();
        }
        "/broken.md" => extra = 32,
        "/large.md" => body.resize(LIMIT + 1, b'a'),
        "/invalid.md" => body = vec![0xff],
        "/attachment.md" => {
            headers = "Content-Type: text/markdown\r\nContent-Disposition: attachment\r\n"
        }
        "/html.md" => headers = "Content-Type: text/html\r\n",
        "/partial.md" => status = "206 Partial Content",
        "/redirect-data.md" => {
            status = "302 Found";
            headers = "Location: data:text/markdown,wrong\r\nContent-Type: text/markdown\r\n";
        }
        _ => (),
    }
    if path == "/race.md" && hit == 1 {
        body = b"# obsolete body".to_vec();
    }
    write!(
        socket,
        "HTTP/1.1 {status}\r\n{headers}Cache-Control: {cache_control}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len() + extra
    )?;
    if path == "/race.md" && hit == 1 {
        hold.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(12))
            .unwrap();
    }
    socket.write_all(&body)
}
