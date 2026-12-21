use std::{
    io,
    sync::{Mutex, mpsc},
};

use nsh_platform_gpui::gpui;
use workspace_protocol::servo::{self as wire, Command};

use super::{
    ContextRequests, DocumentEvents, Input, KeyPhase, PendingEvents, context_image_data,
    context_menu_data, lock_events,
};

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

#[test]
fn document_events_reject_old_epochs_pipelines_and_closed_views() {
    let opener = wire::NavigationId {
        view: 1,
        pipeline: 2,
    };
    let auxiliary = wire::NavigationId {
        view: 2,
        pipeline: 3,
    };
    let latest = wire::NavigationId {
        view: 1,
        pipeline: 4,
    };
    let mut docs = DocumentEvents::default();
    docs.start(opener);
    assert!(docs.finish(opener, "document", "old".into()));

    let old_epoch = docs.advance(None, None);
    let epoch = docs.advance(None, None);
    docs.acknowledge(old_epoch);
    docs.start(opener);
    assert!(!docs.finish(opener, "document", "old".into()));
    assert!(docs.outcome.is_none());

    docs.acknowledge(epoch);
    docs.start(auxiliary);
    assert!(docs.finish(auxiliary, "document", "aux".into()));
    docs.close(auxiliary.view);
    assert!(!docs.finish(auxiliary, "document", "closed".into()));
    docs.start(latest);
    assert!(!docs.finish(opener, "document", "stale".into()));
    assert!(docs.finish(latest, "document", "latest".into()));
    assert!(!docs.finish(latest, "documentError", "duplicate".into()));
    assert!(!docs.take_delivered(latest));
    assert_eq!(
        docs.take_outcome(),
        Some(("document", "latest".into(), None))
    );
    assert!(!docs.take_delivered(opener));
    docs.start(auxiliary);
    assert!(docs.take_delivered(latest));
    assert!(!docs.take_delivered(latest));

    assert!(docs.finish(auxiliary, "document", "aux".into()));
    docs.take_outcome();
    docs.advance(None, None);
    assert!(!docs.take_delivered(auxiliary));
}

#[test]
fn confirmed_linked_page_keeps_its_request_at_the_committed_history_position() {
    let url = "https://example.test/redirected.svg";
    let opener = wire::NavigationId {
        view: 1,
        pipeline: 7,
    };
    let position = wire::HistoryPosition { view: 1, index: 0 };
    let auxiliary = wire::HistoryPosition { view: 2, index: 0 };
    for location_first in [true, false] {
        let mut docs = DocumentEvents::default();
        let epoch = docs.advance(Some(21), None);
        assert_eq!(docs.locate(position, url), None);
        assert_eq!(docs.web_page(opener, url.into()), None);
        docs.acknowledge(epoch);
        assert_eq!(docs.start(opener), None);
        assert_eq!(docs.locate(auxiliary, url), None);
        if location_first {
            assert_eq!(docs.locate(position, url), None);
            assert_eq!(docs.web_page(opener, url.into()), Some((21, position)));
        } else {
            assert_eq!(docs.web_page(opener, url.into()), None);
            assert_eq!(docs.locate(position, url), Some((21, position)));
        }
        assert_eq!(docs.locate(position, url), None);
        assert_eq!(docs.web_page(opener, url.into()), None);
    }
}

#[test]
fn linked_document_focus_requires_a_matching_current_commit_and_is_one_shot() {
    let navigation = wire::NavigationId {
        view: 1,
        pipeline: 7,
    };
    let position = wire::HistoryPosition { view: 1, index: 0 };
    let auxiliary = wire::HistoryPosition { view: 2, index: 0 };
    let url = "https://example.test/redirected.svg";
    let linked = (21, position);
    let mut docs = DocumentEvents::default();
    let epoch = docs.advance(Some(linked.0), None);
    docs.acknowledge(epoch);
    docs.start(navigation);
    assert!(!docs.take_link_focus(linked));
    assert_eq!(docs.web_page(navigation, url.into()), None);
    assert_eq!(docs.locate(auxiliary, url), None);
    assert!(!docs.take_link_focus(linked));
    assert_eq!(docs.locate(position, url), Some(linked));
    assert!(!docs.take_link_focus((20, position)));
    assert!(!docs.take_link_focus((linked.0, auxiliary)));
    assert!(docs.take_link_focus(linked));
    assert!(!docs.take_link_focus(linked));

    // A matching commit must still be current when the native view receives focus.
    for supersede in ["location", "navigation", "epoch", "close"] {
        let mut docs = DocumentEvents::default();
        let epoch = docs.advance(Some(linked.0), None);
        docs.acknowledge(epoch);
        docs.start(navigation);
        assert_eq!(docs.locate(position, url), None);
        assert_eq!(docs.web_page(navigation, url.into()), Some(linked));
        match supersede {
            "location" => {
                docs.locate(auxiliary, url);
                docs.locate(position, url);
            }
            "navigation" => {
                docs.start(wire::NavigationId {
                    pipeline: 8,
                    ..navigation
                });
            }
            "epoch" => {
                docs.advance(None, None);
            }
            "close" => {
                docs.close(position.view);
            }
            _ => unreachable!(),
        }
        assert!(!docs.take_link_focus(linked), "after {supersede}");
    }

    let mut ordinary = DocumentEvents::default();
    ordinary.start(navigation);
    assert_eq!(ordinary.web_page(navigation, url.into()), None);
    assert_eq!(ordinary.locate(position, url), None);
    assert!(!ordinary.take_link_focus(linked));
}

#[test]
fn linked_page_uses_its_history_entry_when_the_same_url_is_pushed_again() {
    let mut docs = DocumentEvents::default();
    let navigation = wire::NavigationId {
        view: 1,
        pipeline: 8,
    };
    let url = "https://example.test/index.html";
    let previous = wire::HistoryPosition { view: 1, index: 0 };
    let linked = wire::HistoryPosition { view: 1, index: 1 };
    let duplicate = wire::HistoryPosition { view: 1, index: 2 };
    assert_eq!(docs.locate(previous, url), None);
    let epoch = docs.advance(Some(21), None);
    docs.acknowledge(epoch);
    assert_eq!(docs.start(navigation), None);
    assert_eq!(docs.locate(linked, url), None);
    assert_eq!(docs.locate(duplicate, url), None);
    assert_eq!(docs.web_page(navigation, url.into()), Some((21, linked)));
}

#[test]
fn linked_page_keeps_its_initial_url_when_the_same_entry_is_replaced() {
    let navigation = wire::NavigationId {
        view: 1,
        pipeline: 8,
    };
    let position = wire::HistoryPosition { view: 1, index: 0 };
    let url = "https://example.test/index.html";
    let replaced_url = "https://example.test/index.html?ready";
    for (response_url, expected) in [(url, Some((21, position))), (replaced_url, None)] {
        let mut docs = DocumentEvents::default();
        let epoch = docs.advance(Some(21), None);
        docs.acknowledge(epoch);
        assert_eq!(docs.start(navigation), None);
        assert_eq!(docs.locate(position, url), None);
        assert_eq!(docs.locate(position, replaced_url), None);
        assert_eq!(docs.web_page(navigation, response_url.into()), expected);
    }
}

#[test]
fn unrelated_navigation_does_not_inherit_a_waiting_link_request() {
    let opener = wire::NavigationId {
        view: 1,
        pipeline: 7,
    };
    let document = wire::NavigationId {
        view: 1,
        pipeline: 8,
    };
    let position = wire::HistoryPosition { view: 1, index: 0 };
    let url = "https://example.test/guide";
    let mut docs = DocumentEvents::default();
    let epoch = docs.advance(Some(21), None);
    docs.acknowledge(epoch);
    assert_eq!(docs.start(opener), None);
    assert_eq!(docs.web_page(opener, url.into()), None);
    assert_eq!(docs.start(document), Some(21));
    assert_eq!(docs.locate(position, url), None);
    assert_eq!(docs.web_page(opener, url.into()), None);
    assert!(docs.finish(document, "document", "source".into()));
    assert_eq!(
        docs.take_outcome(),
        Some(("document", "source".into(), None))
    );
    assert!(docs.take_delivered(document));
}

#[test]
fn directly_linked_document_or_rejection_keeps_its_request() {
    let document = wire::NavigationId {
        view: 1,
        pipeline: 7,
    };
    let mut docs = DocumentEvents::default();
    for outcome in ["document", "documentError"] {
        let epoch = docs.advance(Some(12), None);
        assert_eq!(docs.start(document), None);
        assert!(!docs.finish(document, outcome, "stale".into()));
        docs.acknowledge(epoch);
        assert_eq!(docs.start(document), None);
        assert!(docs.finish(document, outcome, "result".into()));
        assert_eq!(
            docs.take_outcome(),
            Some((outcome, "result".into(), Some(12)))
        );
    }
}

#[test]
fn linked_preview_keeps_its_back_handle_across_a_new_epoch_and_child_page() {
    let mut docs = DocumentEvents::default();
    let a = wire::HistoryPosition { view: 1, index: 0 };
    let b = wire::HistoryPosition { view: 1, index: 1 };
    let c = wire::HistoryPosition { view: 1, index: 2 };
    let markdown = wire::NavigationId {
        view: 1,
        pipeline: 3,
    };
    let child = wire::NavigationId {
        view: 1,
        pipeline: 4,
    };
    let foreign = wire::NavigationId {
        view: 2,
        ..markdown
    };
    let url = "https://example.test/";
    docs.locate(a, url);
    docs.start(markdown);
    assert!(docs.finish(markdown, "document", "exact source".into()));
    assert_eq!(
        docs.take_outcome(),
        Some(("document", "exact source".into(), None))
    );
    let epoch = docs.advance(Some(21), Some(markdown));
    docs.start(foreign);
    assert!(!docs.finish(foreign, "document", "stale epoch".into()));
    docs.acknowledge_link(epoch, Some(b));
    docs.start(child);
    assert!(!docs.finish(markdown, "document", "stale pipeline".into()));
    assert_eq!(docs.web_page(child, url.into()), None);
    assert_eq!(docs.locate(c, url), Some((21, c)));
    assert!(!docs.take_delivered(foreign));
    assert!(docs.take_delivered(markdown));
    assert!(!docs.take_delivered(markdown));
}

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
