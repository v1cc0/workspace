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
use net::workspace_navigation::{self, Event, Format, Observer, Rejection};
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
    let rejected = std::cell::RefCell::new(Vec::new());
    let web_pages = std::cell::RefCell::new(Vec::new());
    let mut starts = Vec::new();
    let obsolete_count = std::cell::Cell::new(0);
    let mut spin = |until: &mut dyn FnMut(
        &[(WebViewId, u64, String, Format, String)],
        &[u64],
    ) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            servo.spin_event_loop();
            for (view, pipeline, event) in received.try_iter() {
                match event {
                    Event::WebPage { url } => {
                        web_pages
                            .borrow_mut()
                            .push((view, pipeline, url.to_string()));
                    }
                    Event::Rejected { url, reason } => {
                        rejected
                            .borrow_mut()
                            .push((view, pipeline, url.to_string(), reason));
                    }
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
                "timed out; documents={documents:?}; web pages={:?}; rejections={:?}; requests={:?}",
                web_pages.borrow(),
                rejected.borrow(),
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

    assert!(
        rejected.borrow().is_empty(),
        "the iframe error is not a document error"
    );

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
        "/invalid.md",
        "/attachment.md",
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

    root.load(format!("{origin}/html.md").parse().unwrap());
    spin(&mut |docs, _| {
        assert_eq!(docs.len(), 2);
        root.load_status() == LoadStatus::Complete
            && root.url().is_some_and(|url| url.path() == "/html.md")
            && web_pages
                .borrow()
                .iter()
                .any(|(_, _, url)| url == &format!("{origin}/html.md"))
    });
    for (target, final_path) in [
        ("/unsupported.md", "/unsupported.md"),
        ("/unsupported.svg", "/unsupported.svg"),
        ("/redirect-unsupported.md", "/unsupported"),
        ("/redirect-unsupported.HTML", "/unsupported-html"),
    ] {
        root.load(format!("{origin}{target}").parse().unwrap());
        spin(&mut |docs, _| {
            assert_eq!(docs.len(), 2);
            root.load_status() == LoadStatus::Complete
                && root.url().is_some_and(|url| url.path() == final_path)
                && rejected.borrow().iter().any(|(_, _, url, reason)| {
                    url == &format!("{origin}{final_path}") && *reason == Rejection::UnsupportedType
                })
        });
        assert_eq!(count(target), 1, "{target}");
        assert_eq!(count(final_path), 1, "{final_path}");
    }

    for (target, final_path, expected_status) in [
        ("/missing.mdx", "/missing.mdx", Some(404)),
        ("/gone.md", "/gone.md", Some(410)),
        ("/missing.MARKDOWN", "/missing-redirect-target", Some(404)),
        ("/forbidden.HTML", "/forbidden-target", Some(403)),
        ("/missing.html", "/missing.html", Some(404)),
        ("/missing.svg", "/missing.svg", Some(404)),
        ("/missing-html", "/missing-html", Some(404)),
        ("/unavailable", "/unavailable-html", Some(503)),
        ("/missing-svg", "/missing-svg", Some(404)),
        ("/missing-markdown", "/missing-markdown", Some(404)),
        ("/limited-mdx", "/limited-mdx", Some(429)),
        ("/unavailable.mdx", "/unavailable.mdx", Some(503)),
        ("/ambiguous-type", "/ambiguous-type", None),
        ("/missing-attachment", "/missing-attachment", None),
        ("/missing-range", "/missing-range", None),
    ] {
        let previous_rejections = rejected.borrow().len();
        root.load(format!("{origin}{target}").parse().unwrap());
        spin(&mut |docs, starts| {
            assert_eq!(docs.len(), 2);
            if root.load_status() != LoadStatus::Complete
                || !root
                    .url()
                    .is_some_and(|current| current.path() == final_path)
            {
                return false;
            }
            let rejected = rejected.borrow();
            if let Some(status) = expected_status {
                assert!(
                    !web_pages
                        .borrow()
                        .iter()
                        .any(|(_, _, url)| url == &format!("{origin}{final_path}"))
                );
                let Some(rejection) = rejected.get(previous_rejections) else {
                    return false;
                };
                assert_eq!(rejected.len(), previous_rejections + 1);
                assert_eq!(
                    *rejection,
                    (
                        root.id(),
                        *starts.last().unwrap(),
                        format!("{origin}{final_path}"),
                        Rejection::HttpStatus(status)
                    )
                );
            } else {
                assert_eq!(rejected.len(), previous_rejections, "{target}");
            }
            true
        });
        assert_eq!(count(target), 1, "{target}");
        assert_eq!(count(final_path), 1, "{final_path}");
    }

    for (target, failed_url) in [
        (
            format!("{origin}/offline.mdx"),
            format!("{origin}/offline.mdx"),
        ),
        (
            format!("{origin}/offline.HTML"),
            format!("{origin}/offline-target"),
        ),
        (
            "http://127.0.0.1:25/blocked.svg".into(),
            "http://127.0.0.1:25/blocked.svg".into(),
        ),
    ] {
        let previous_rejections = rejected.borrow().len();
        root.load(target.parse().unwrap());
        spin(&mut |docs, starts| {
            assert_eq!(docs.len(), 2);
            let entries = rejected.borrow();
            let Some(rejection) = entries.get(previous_rejections) else {
                return false;
            };
            assert_eq!(entries.len(), previous_rejections + 1);
            assert_eq!(
                *rejection,
                (
                    root.id(),
                    *starts.last().unwrap(),
                    failed_url.clone(),
                    Rejection::Failed
                )
            );
            // The network failure can arrive before Servo commits its error page.
            root.url()
                .is_some_and(|url| url.as_str() == target || url.as_str() == failed_url)
                && matches!(
                    root.load_status(),
                    LoadStatus::Complete | LoadStatus::Stopped
                )
        });
    }
    for path in ["/offline.mdx", "/offline.HTML", "/offline-target"] {
        assert_eq!(count(path), 1, "{path}");
    }

    root.load(format!("{origin}/direct.MARKDOWN#here").parse().unwrap());
    spin(&mut |docs, _| {
        docs.len() == 3
            && root.load_status() == LoadStatus::Complete
            && root
                .url()
                .is_some_and(|url| url.path() == "/direct.MARKDOWN")
    });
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
    for path in ["/preflight.md", "/stream.md", "/unknown.md", "/gzip.mdx"] {
        root.load(format!("{origin}{path}").parse().unwrap());
        spin(&mut |docs, _| {
            assert_eq!(docs.len(), 4);
            count(&format!("{path}:client-closed")) == 1
                && root.load_status() == LoadStatus::Complete
                && root.url().is_some_and(|url| url.path() == path)
                && rejected.borrow().iter().any(|(_, _, url, reason)| {
                    url == &format!("{origin}{path}") && *reason == Rejection::Oversized
                })
        });
        assert_eq!(count(path), 1, "{path}");
    }
    root.load(format!("{origin}/at-limit.md").parse().unwrap());
    spin(&mut |docs, _| {
        docs.get(4).is_some_and(|document| {
            document.2 == format!("{origin}/at-limit.md") && document.4.len() == LIMIT
        }) && root.load_status() == LoadStatus::Complete
            && root.url().is_some_and(|url| url.path() == "/at-limit.md")
    });
    assert_eq!(count("/at-limit.md"), 1);

    #[derive(Debug, PartialEq)]
    enum Route {
        Document(Format),
        Page,
        Rejected(Rejection),
    }
    use Route::{Document, Page, Rejected};
    let cases = [
        ("/inline-start", Some(Document(Format::Mdx))),
        ("/inline-octets", Some(Document(Format::Mdx))),
        ("/inline-no-type", Some(Document(Format::Mdx))),
        ("/inline-markdown", Some(Document(Format::Markdown))),
        ("/inline-html", Some(Page)),
        ("/inline-svg", Some(Page)),
        ("/inline-invalid", Some(Rejected(Rejection::InvalidUtf8))),
        ("/inline-oversized", Some(Rejected(Rejection::Oversized))),
        (
            "/inline-missing",
            Some(Rejected(Rejection::HttpStatus(404))),
        ),
        (
            "/inline-unsupported",
            Some(Rejected(Rejection::UnsupportedType)),
        ),
        ("/inline-generic-html", Some(Page)),
        ("/inline-generic-htm", Some(Page)),
        ("/inline-generic-svg", Some(Page)),
        ("/inline-csp-html", Some(Page)),
        (
            "/inline-nosniff-html",
            Some(Rejected(Rejection::UnsupportedType)),
        ),
        ("/url-only.html", Some(Rejected(Rejection::UnsupportedType))),
        ("/inline-attachment", None),
        ("/inline-duplicate", None),
        ("/inline-both", None),
        ("/inline-multiple", None),
        ("/inline-combined", None),
        ("/inline-malformed", None),
        ("/inline-path", None),
        ("/inline-encoded-path", None),
    ];
    for (target, expected) in &cases {
        let url = if *target == "/inline-start" {
            format!("{origin}/inline-plain?entry=1#example")
        } else {
            format!("{origin}{target}")
        };
        let mut observed = None;
        let rejected_before = rejected.borrow().len();
        let pages_before = web_pages.borrow().len();
        root.load(format!("{origin}{target}").parse().unwrap());
        spin(&mut |docs, starts| {
            let pipeline = *starts.last().unwrap();
            if let Some((view, id, actual, format, body)) = docs.last()
                && *id == pipeline
                && actual == &url
            {
                assert_eq!(*view, root.id());
                assert_eq!(body, SOURCE);
                observed = Some(Document(*format));
            }
            if let Some((view, id, actual)) = web_pages.borrow().get(pages_before) {
                assert_eq!((*view, *id, actual), (root.id(), pipeline, &url));
                assert!(observed.replace(Page).is_none());
            }
            if let Some((view, id, actual, reason)) = rejected.borrow().get(rejected_before) {
                assert_eq!((*view, *id, actual), (root.id(), pipeline, &url));
                assert!(observed.replace(Rejected(*reason)).is_none());
            }
            let ready = count(target) == 1
                && root.load_status() == LoadStatus::Complete
                && root.url().is_some_and(|actual| actual.as_str() == url);
            if !ready {
                observed = None;
                return false;
            }
            if expected.is_none() {
                assert!(observed.is_none(), "{target}: {observed:?}");
                return true;
            }
            observed.as_ref() == expected.as_ref()
        });
        assert_eq!(&observed, expected, "{target}");
        let check = match *target {
            "/inline-generic-html" => Some("document.title === 'safe' && self.origin === 'null'"),
            "/inline-csp-html" => {
                Some("getComputedStyle(document.body).backgroundColor !== 'rgb(255, 0, 0)'")
            }
            _ => None,
        };
        if let Some(check) = check {
            let (verified, result) = mpsc::channel();
            root.evaluate_javascript(check, move |out| {
                verified
                    .send(matches!(out, Ok(JSValue::Boolean(true))))
                    .unwrap();
            });
            spin(&mut |_, _| match result.try_recv() {
                Ok(value) => {
                    assert!(value, "{target}: {check}");
                    true
                }
                Err(mpsc::TryRecvError::Empty) => false,
                Err(error) => panic!("{target}: {error}"),
            });
        }
        assert_eq!(count(target), 1, "{target}");
    }
    assert_eq!(count("/inline-subrequest"), 0);

    root.load(format!("{origin}/post-opener").parse().unwrap());
    spin(&mut |_, _| {
        count("/post-opener") == 1
            && root.load_status() == LoadStatus::Complete
            && root.url().is_some_and(|url| url.path() == "/post-opener")
    });
    let pages_before_post = web_pages.borrow().len();
    let post_url = format!("{origin}/inline-post-html");
    root.evaluate_javascript("document.forms[0].submit()", |_| {});
    spin(&mut |_, _| {
        count("/inline-post-html") == 1
            && root.load_status() == LoadStatus::Complete
            && root.url().is_some_and(|url| url.as_str() == post_url)
    });
    assert!(
        !web_pages.borrow()[pages_before_post..]
            .iter()
            .any(|(_, _, url)| url == &post_url)
    );

    assert_eq!(count("/inline-plain?entry=1"), 1);
    assert_eq!(count("/guide.mdx"), 0);
    delegate.0.take();
    drop(root);
    drop(servo);
}

#[test]
fn helper_presents_auxiliaries_and_only_goes_back_for_the_current_document() {
    use wire::{Command, Event, Viewport};

    let (origin, counts, release) = fixture();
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
    let wait = |stage: &str, predicate: &mut dyn FnMut(Event, [u8; 4], String) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let (event, color, body) = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!("{stage}: {error}; requests={:?}", counts.lock().unwrap())
                });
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
    let click = |send: &mut dyn FnMut(Command), y| {
        send(Command::MouseMove { x: 20.0, y });
        for down in [true, false] {
            send(Command::MouseButton { x: 20.0, y, down });
        }
    };
    let mut epoch = 0;
    let mut hidden_document = None;
    for (index, (path, expected)) in [
        ("/inline-generic-html", [255, 0, 0, 255]),
        ("/inline-generic-svg", [0, 255, 0, 255]),
        ("/aux.mdx", [0; 4]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut location = false;
        let mut loaded = false;
        wait("opener frame", &mut |event, color, _| {
            location |= matches!(&event, Event::Location { url, back: false, .. } if *url == format!("{origin}/opener"));
            if let Event::DocumentEpoch { epoch: matched } = event {
                epoch = matched;
            }
            assert!(epoch == 21 + index as u64 || !location);
            loaded |= matches!(event, Event::Loaded);
            location && loaded && color == [0, 0, 255, 255]
        });
        click(&mut send, (index * 40 + 20) as f32);
        let mut navigation = None;
        let mut location = false;
        let mut web_page = false;
        let mut page_loaded = false;
        wait(path, &mut |event, color, body| {
            match event {
                Event::NavigationStarted { navigation: id } if id.view > 1 => navigation = Some(id),
                Event::WebPage { navigation: id, .. } if id.view > 1 => {
                    assert_eq!(Some(id), navigation);
                    web_page = true;
                }
                Event::Loaded => page_loaded = true,
                Event::Location {
                    url, back: true, ..
                } if url == format!("{origin}{path}") => location = true,
                Event::Document(header) if path.ends_with(".mdx") => {
                    assert_eq!(Some(header.navigation), navigation);
                    assert!(!header.in_shown_view);
                    assert_eq!(header.url, format!("{origin}{path}"));
                    assert_eq!(header.format, NoteFormat::Mdx);
                    assert_eq!(body, SOURCE);
                    hidden_document = Some(header.navigation);
                    return true;
                }
                _ => {}
            }
            location && page_loaded && color == expected && (path.ends_with(".mdx") || web_page)
        });
        if !path.ends_with(".mdx") {
            send(Command::DocumentEpoch {
                epoch: 22 + index as u64,
            });
            send(Command::Back);
        }
    }
    let hidden_document = hidden_document.unwrap();
    send(Command::DocumentBack {
        navigation: hidden_document,
    });
    send(Command::Resize(Viewport {
        width: 321,
        height: 200,
    }));
    wait("hidden auxiliary remains hidden", &mut |event, color, _| {
        assert!(!matches!(
            event,
            Event::Location { .. } | Event::NavigationClosed { .. }
        ));
        matches!(event, Event::Frame(Viewport { width: 321, .. })) && color == [0, 0, 255, 255]
    });

    let document = |path: &str| {
        let mut id = None;
        let mut committed = false;
        let mut loaded = false;
        wait(path, &mut |event, _, body| {
            committed |=
                matches!(&event, Event::Location { url, .. } if url == &format!("{origin}{path}"));
            loaded |= committed && matches!(&event, Event::Loaded);
            if let Event::Document(header) = event {
                assert_eq!(header.navigation.view, 1);
                assert!(header.in_shown_view);
                assert_eq!(header.url, format!("{origin}{path}"));
                assert_eq!(body, SOURCE);
                id = Some(header.navigation);
            }
            id.is_some() && (path != "/same.mdx" || loaded)
        });
        id.unwrap()
    };
    click(&mut send, 140.0);
    let id = document("/read?q=1#title");
    send(Command::DocumentBack { navigation: id });
    let mut restored = false;
    wait("restore opener", &mut |event, color, _| {
        restored |= matches!(event, Event::Location { url, forward: true, .. } if url == format!("{origin}/opener"));
        restored && color == [0, 0, 255, 255]
    });

    click(&mut send, 180.0);
    let stale = document("/same.mdx");
    send(Command::DocumentEpoch { epoch: 24 });
    send(Command::Navigate {
        url: format!("{origin}/new.html"),
    });
    wait("red page", &mut |event, color, _| {
        matches!(event, Event::Frame(_)) && color == [255, 0, 0, 255]
    });
    send(Command::DocumentBack { navigation: stale });
    send(Command::Resize(Viewport {
        width: 322,
        height: 200,
    }));
    wait("stale Back keeps red page", &mut |event, color, _| {
        assert!(!matches!(event, Event::Location { .. }));
        matches!(event, Event::Frame(Viewport { width: 322, .. })) && color == [255, 0, 0, 255]
    });

    for (path, format) in [
        ("/empty.md", NoteFormat::Markdown),
        ("/empty.mdx", NoteFormat::Mdx),
    ] {
        let url = format!("{origin}{path}");
        send(Command::Navigate { url: url.clone() });
        let mut document = false;
        let mut committed = false;
        let mut loaded = false;
        wait(path, &mut |event, _, body| {
            match event {
                Event::Document(header) => {
                    assert_eq!(header.url, url);
                    assert_eq!(header.format, format);
                    assert!(header.in_shown_view);
                    assert_eq!(header.bytes, 0);
                    assert_eq!(body, "");
                    document = true;
                }
                Event::Location {
                    url: committed_url, ..
                } if committed_url == url => {
                    committed = true;
                }
                Event::Loaded if committed => loaded = true,
                _ => {}
            }
            document && loaded
        });
    }

    send(Command::DocumentEpoch { epoch: 25 });
    send(Command::Navigate {
        url: format!("{origin}/slow.html"),
    });
    let mut navigation = None;
    let mut committed = false;
    let mut confirmed = false;
    wait(
        "slow HTML responds and commits before EOF",
        &mut |event, _, _| {
            match event {
                Event::NavigationStarted { navigation: id } => navigation = Some(id),
                Event::Location { url, .. } if url == format!("{origin}/slow.html") => {
                    committed = true
                }
                Event::WebPage {
                    navigation: id,
                    url,
                } if url == format!("{origin}/slow.html") => {
                    assert_eq!(Some(id), navigation);
                    confirmed = true;
                }
                Event::Loaded if committed => panic!("slow HTML reached EOF before release"),
                _ => {}
            }
            committed && confirmed
        },
    );
    release.send(()).unwrap();
    wait("slow HTML frame after EOF", &mut |_, color, _| {
        color == [0, 255, 0, 255]
    });
    click(&mut send, 20.0);
    let id = document("/slow.mdx");
    assert_ne!(Some(id), navigation);
    send(Command::DocumentBack { navigation: id });
    wait(
        "document Back restores slow HTML",
        &mut |event, _, _| matches!(event, Event::Location { url, forward: true, .. } if url == format!("{origin}/slow.html")),
    );

    send(Command::DocumentEpoch { epoch: 26 });
    send(Command::Navigate {
        url: format!("{origin}/nested-a.html"),
    });
    let mut ready = false;
    wait("nested HTML opener", &mut |event, color, _| {
        ready |= matches!(event, Event::Location { url, .. } if url == format!("{origin}/nested-a.html"));
        ready && color == [0, 0, 255, 255]
    });
    click(&mut send, 20.0);
    let nested = document("/nested-b.mdx");
    // The preview is retained outside Servo while it opens a child page. Its Back must
    // skip both the child and the retained Markdown entry instead of loading Markdown again.
    send(Command::DocumentLinkEpoch {
        epoch: 27,
        opener: nested,
    });
    send(Command::Navigate {
        url: format!("{origin}/new.html"),
    });
    let mut parked = None;
    wait(
        "child of retained preview",
        &mut |event, _, _| match event {
            Event::DocumentLinkEpoch {
                epoch: 27,
                position,
            } => {
                parked = position;
                false
            }
            Event::Location { url, position, .. } if url == format!("{origin}/new.html") => {
                let opener = parked.expect("committed preview position before child navigation");
                assert_eq!(position.view, opener.view);
                assert_eq!(position.index, opener.index + 1);
                true
            }
            _ => false,
        },
    );
    send(Command::DocumentBack { navigation: nested });
    wait(
        "retained preview Back skips Markdown and restores its exact predecessor",
        &mut |event, _, _| match event {
            Event::Document(_) => panic!("Back re-opened a document instead of its predecessor"),
            Event::Location { url, position, .. } if url == format!("{origin}/nested-a.html") => {
                assert_eq!(position.index + 1, parked.unwrap().index);
                true
            }
            _ => false,
        },
    );

    for (target, final_path, status) in [
        ("/missing-html", "/missing-html", 404),
        ("/unavailable", "/unavailable-html", 503),
    ] {
        send(Command::Navigate {
            url: format!("{origin}{target}"),
        });
        let mut started = None;
        let mut rejected = false;
        let mut committed = false;
        let mut loaded = false;
        let final_url = format!("{origin}{final_path}");
        wait(target, &mut |event, _, _| {
            match event {
                Event::NavigationStarted { navigation } => started = Some(navigation),
                Event::DocumentRejected {
                    navigation,
                    url,
                    reason,
                } => {
                    assert_eq!(Some(navigation), started);
                    assert_eq!(url, final_url);
                    assert_eq!(reason, wire::DocumentRejection::HttpStatus(status));
                    assert!(!rejected);
                    rejected = true;
                }
                Event::Location { url, .. } if url == final_url => committed = true,
                Event::Loaded if committed => loaded = true,
                Event::WebPage { navigation, .. } if Some(navigation) == started => {
                    panic!("the HTTP error was reported as an opened web page");
                }
                Event::Document(_) => panic!("the HTTP error body opened as a document"),
                _ => {}
            }
            rejected && loaded
        });
    }

    drop(input);
    assert!(child.wait().unwrap().success());
    let counts = counts.lock().unwrap();
    for path in [
        "/inline-generic-html",
        "/inline-generic-svg",
        "/aux.mdx",
        "/jump.MD?entry=1",
        "/read?q=1",
        "/same.mdx",
        "/empty.md",
        "/empty.mdx",
        "/slow.mdx",
        "/nested-b.mdx",
        "/missing-html",
        "/unavailable",
        "/unavailable-html",
    ] {
        assert_eq!(counts.get(path), Some(&1), "{path}");
    }
    assert_eq!(counts.get("/inline-subrequest"), None);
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
            cache_control = "max-age=600";
            headers = "Content-Type: text/html\r\n";
            body = br"<!doctype html><style>body{margin:0;background:blue}a{display:block;height:40px;color:white}</style><a href='/inline-generic-html' target='_blank'>HTML</a><a href='/inline-generic-svg' target='_blank'>SVG</a><a href='/aux.mdx' target='_blank'>MDX</a><a href='/jump.MD?entry=1'>Markdown</a><a href='/same.mdx'>MDX</a>".to_vec();
        }
        "/aux.html" | "/new.html" | "/html.md" => {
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
        "/slow.html" => {
            headers = "Content-Type: text/html\r\n";
            body = br"<!doctype html><head><meta charset=utf-8><style>body{margin:0;background:lime}a{display:block;height:40px}</style></head><body><a href='/slow.mdx'>Markdown</a>".to_vec();
            extra = usize::from(hit == 1);
        }
        "/nested-a.html" => {
            cache_control = "max-age=600";
            headers = "Content-Type: text/html\r\n";
            body = br"<!doctype html><style>body{margin:0;background:blue}a{display:block;height:40px;color:white}</style><a href='/nested-b.mdx'>Markdown</a>".to_vec();
        }
        "/aux.mdx" | "/same.mdx" | "/direct.MARKDOWN" | "/race.md" | "/slow.mdx"
        | "/nested-b.mdx" => headers = "Content-Type: text/plain\r\n",
        "/jump.MD?entry=1" => {
            status = "302 Found";
            headers = "Location: /read?q=1#title\r\nContent-Type: text/markdown\r\n";
            body = b"# redirect body must not escape".to_vec();
        }
        "/empty.md" => body.clear(),
        "/empty.mdx" => {
            headers = "Content-Type: text/mdx\r\n";
            body.clear();
        }
        "/broken.md" => extra = 32,
        "/at-limit.md" => body.resize(LIMIT, b'a'),
        "/invalid.md" => body = vec![0xff],
        "/attachment.md" => {
            headers = "Content-Type: text/markdown\r\nContent-Disposition: attachment\r\n"
        }
        "/inline-start" => {
            status = "302 Found";
            headers =
                "Location: /inline-plain?entry=1#example\r\nContent-Disposition: attachment\r\n";
        }
        "/inline-plain?entry=1" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: InLiNe ; filename = \"guide; v1.MDX\"\r\n";
        }
        "/inline-octets" => {
            headers = "Content-Type: application/octet-stream\r\nContent-Disposition: inline; filename*=UTF-8'en'%E6%8C%87%E5%8D%97%2Emdx\r\n";
        }
        "/inline-no-type" => headers = "Content-Disposition: inline; filename=guide.mdx\r\n",
        "/inline-markdown" => {
            headers = "Content-Type: text/markdown\r\nContent-Disposition: inline; filename=guide.mdx\r\n";
        }
        "/inline-html" | "/inline-missing" => {
            headers =
                "Content-Type: text/html\r\nContent-Disposition: inline; filename=guide.mdx\r\n";
            body = b"<!doctype html><p>HTML</p>".to_vec();
            if path == "/inline-missing" {
                status = "404 Not Found";
            }
        }
        "/inline-svg" => {
            headers = "Content-Type: image/svg+xml\r\nContent-Disposition: inline; filename=guide.mdx\r\n";
            cache_control = "max-age=60";
            body = br"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec();
        }
        "/inline-invalid" => {
            headers =
                "Content-Type: text/plain\r\nContent-Disposition: inline; filename=guide.mdx\r\n";
            body = vec![0xff];
        }
        "/inline-unsupported" => {
            headers = "Content-Type: application/json\r\nContent-Disposition: inline; filename=guide.mdx\r\n";
            body = b"{}".to_vec();
        }
        "/post-opener" => {
            headers = "Content-Type: text/html\r\n";
            body = br"<!doctype html><form method='POST' action='/inline-post-html'><input name='x' value='1'></form>".to_vec();
        }
        "/inline-post-html" => {
            headers =
                "Content-Type: text/plain\r\nContent-Disposition: inline; filename=page.html\r\n";
            body = b"<!doctype html><title>POST remains plain text</title>".to_vec();
        }
        "/inline-generic-html" => {
            headers = "Content-Type: text/plain; charset=utf-8\r\nContent-Disposition: inline; filename=page.html\r\nContent-Security-Policy: script-src 'unsafe-inline'; img-src 'self'; style-src 'unsafe-inline'\r\n";
            body = br"<!doctype html><html><head><title>safe</title><style>body{margin:0;background:red}</style><script>document.title='unsafe';fetch('/inline-subrequest')</script></head><body>Inert page<img src='/inline-subrequest'></body></html>".to_vec();
        }
        "/inline-generic-htm" => {
            headers = "Content-Type: application/octet-stream\r\nContent-Disposition: inline; filename=page.HTM\r\n";
            body = b"<!doctype html><title>HTM</title>".to_vec();
        }
        "/inline-csp-html" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename=page.html\r\nContent-Security-Policy: style-src 'none'\r\n";
            body = br"<!doctype html><style>body{background:red}</style><body>Existing CSP</body>"
                .to_vec();
        }
        "/inline-generic-svg" => {
            headers = "Content-Disposition: inline; filename=page.svg\r\n";
            body = br"<svg xmlns='http://www.w3.org/2000/svg' width='320' height='200' viewBox='0 0 320 200'><rect width='320' height='200' fill='lime'/><script>fetch('/inline-subrequest')</script></svg>".to_vec();
        }
        "/inline-nosniff-html" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename=page.html\r\nX-Content-Type-Options: nosniff\r\n";
            body = b"<!doctype html><title>must stay plain text</title>".to_vec();
        }
        "/url-only.html" => {
            headers = "Content-Type: text/plain\r\n";
            body = b"<!doctype html><title>URL suffix is not a MIME type</title>".to_vec();
        }
        "/inline-subrequest" => {
            headers = "Content-Type: image/png\r\n";
            body.clear();
        }
        "/inline-attachment" => {
            headers =
                "Content-Type: text/mdx\r\nContent-Disposition: attachment; filename=guide.mdx\r\n";
        }
        "/inline-duplicate" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename=one.md; FILENAME=two.mdx\r\n";
        }
        "/inline-both" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename=guide.mdx; filename*=UTF-8''guide.mdx\r\n";
        }
        "/inline-multiple" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename=guide.mdx\r\nContent-Disposition: attachment\r\n";
        }
        "/inline-combined" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename=guide.mdx, attachment\r\n";
        }
        "/inline-malformed" => {
            headers =
                "Content-Type: text/mdx\r\nContent-Disposition: inline; filename=\"guide.mdx\r\n";
        }
        "/inline-path" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename=\"../guide.mdx\"\r\n";
        }
        "/inline-encoded-path" => {
            headers = "Content-Type: text/plain\r\nContent-Disposition: inline; filename*=UTF-8''..%5Cguide.mdx\r\n";
        }
        "/unsupported.md" | "/unsupported.svg" | "/unsupported" | "/unsupported-html" => {
            headers = "Content-Type: application/json\r\n";
            body = b"{}".to_vec();
        }
        "/redirect-unsupported.md" => {
            status = "302 Found";
            headers = "Location: /unsupported\r\n";
        }
        "/redirect-unsupported.HTML" => {
            status = "302 Found";
            headers = "Location: /unsupported-html\r\n";
        }
        "/offline.mdx" | "/offline-target" => return Ok(()),
        "/offline.HTML" => {
            status = "302 Found";
            headers = "Location: /offline-target\r\n";
        }
        "/missing.MARKDOWN" => {
            status = "302 Found";
            headers = "Location: /missing-redirect-target\r\n";
        }
        "/forbidden.HTML" => {
            status = "302 Found";
            headers = "Location: /forbidden-target\r\n";
        }
        "/forbidden-target" => {
            status = "403 Forbidden";
            headers = "Content-Type: text/html\r\n";
            body = b"<!doctype html><p>Forbidden</p>".to_vec();
        }
        "/missing.mdx"
        | "/frame"
        | "/missing-redirect-target"
        | "/missing-html"
        | "/missing.html"
        | "/missing.svg" => {
            status = "404 Not Found";
            headers = "Content-Type: text/html\r\n";
            body = b"<!doctype html><p>Not found</p>".to_vec();
        }
        "/missing-svg" => {
            status = "404 Not Found";
            // Servo renders standalone SVG through its image document. Allow reuse for
            // that subresource so the count below checks only one network request.
            headers = "Content-Type: image/svg+xml\r\n";
            cache_control = "max-age=60";
            body = br"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec();
        }
        "/missing-markdown" => status = "404 Not Found",
        "/limited-mdx" => {
            status = "429 Too Many Requests";
            headers = "Content-Type: application/mdx; charset=utf-8\r\n";
        }
        "/ambiguous-type" => {
            status = "404 Not Found";
            headers = "Content-Type: text/html\r\nContent-Type: text/markdown\r\nContent-Type: text/plain\r\n";
        }
        "/gone.md" => status = "410 Gone",
        "/unavailable.mdx" => {
            status = "503 Service Unavailable";
            headers = "Content-Type: text/plain\r\n";
        }
        "/unavailable" => {
            status = "302 Found";
            headers = "Location: /unavailable-html\r\nContent-Type: text/html\r\n";
        }
        "/unavailable-html" => {
            status = "503 Service Unavailable";
            headers = "Content-Type: text/html; charset=utf-8\r\n";
            body = b"<!doctype html><p>Unavailable</p>".to_vec();
        }
        "/missing-attachment" => {
            status = "404 Not Found";
            headers = "Content-Type: text/html\r\nContent-Disposition: attachment\r\n";
        }
        "/missing-range" => {
            status = "404 Not Found";
            headers = "Content-Type: text/html\r\nContent-Range: bytes 0-3/6\r\n";
            body = b"part".to_vec();
        }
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
    if matches!(
        path.as_str(),
        "/preflight.md" | "/inline-oversized" | "/stream.md" | "/unknown.md" | "/gzip.mdx"
    ) {
        match path.as_str() {
            "/preflight.md" | "/inline-oversized" => {
                let headers = if path == "/inline-oversized" {
                    "Content-Type: text/plain\r\nContent-Disposition: inline; filename=guide.mdx\r\n"
                } else {
                    headers
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\n\r\n",
                    LIMIT + 1
                )?;
            }
            "/stream.md" => {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/markdown\r\nTransfer-Encoding: chunked\r\n\r\n")?;
                let chunk = [b'x'; 8192];
                for _ in 0..LIMIT / chunk.len() {
                    socket.write_all(b"2000\r\n")?;
                    socket.write_all(&chunk)?;
                    socket.write_all(b"\r\n")?;
                }
                socket.write_all(b"1\r\nx\r\n")?;
            }
            "/unknown.md" => {
                socket.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/markdown\r\nConnection: close\r\n\r\n",
                )?;
                socket.write_all(&vec![b'x'; LIMIT + 1])?;
            }
            _ => {
                // Gzip with a sync flush: 1054 wire bytes decode to LIMIT + 8192 bytes,
                // but the final DEFLATE block and gzip trailer have not been sent.
                let prefix = b"\x1f\x8b\x08\0\0\0\0\0\0\x03\xec\xc1\x01\x01\0\0\0\x82\xa0\xdb\xce\x6f\x48\x40\x01";
                let suffix = b"\xef\x06\0\0\xff\xff";
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/mdx\r\nContent-Encoding: gzip\r\nContent-Length: 1064\r\n\r\n")?;
                socket.write_all(prefix)?;
                socket.write_all(&[0; 1023])?;
                socket.write_all(suffix)?;
            }
        }
        // The response is incomplete until the client closes its connection.
        socket.set_read_timeout(Some(Duration::from_secs(12)))?;
        match socket.read(&mut [0]) {
            Ok(0) => (),
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
            result => return result.map(|_| ()),
        }
        *counts
            .lock()
            .unwrap()
            .entry(format!("{path}:client-closed"))
            .or_default() += 1;
        return Ok(());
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
    socket.write_all(&body)?;
    if path == "/slow.html" && hit == 1 {
        hold.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(12))
            .unwrap();
        socket.write_all(b"\n")?;
    }
    Ok(())
}
