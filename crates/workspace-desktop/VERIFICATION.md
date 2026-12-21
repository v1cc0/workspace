# Intelligent UI, MDX and document navigation — Linux verification

Baseline implementation: `cc5e5c6fb22433227790f21c65a3aa04d99ab294`. This commit records the final audit follow-up. Rust 1.100.1 (20ddd0171), Linux x86_64, 2026-12-21.

## Baseline locked offline build and tests

The following commands ran locally in a network namespace with only loopback up. HOME and XDG directories were isolated, with no host D-Bus or AT-SPI connection. The Servo build used `MOZJS_FROM_SOURCE=1`.

~~~sh
cargo build --locked --offline -p nsh-app-workspace --bin workspace
cargo test --workspace --locked --offline
cargo build --locked --offline --manifest-path crates/workspace-servo/Cargo.toml
cargo test --locked --offline --manifest-path crates/workspace-servo/Cargo.toml
~~~

Selected Cargo output from the tested revision. Absolute artifact paths are omitted; workspace nonempty results are in Cargo's run order.

~~~text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.86s
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.85s
test assistant::tests::parses_cards_only_after_a_complete_single_block ... ok
test assistant::tests::comparison_waits_for_complete_data_and_rejects_unknown_or_oversized_blocks ... ok
test document::tests::linked_save_requires_the_exact_picker_path_and_unchanged_bytes ... ok
test note_file::tests::mdx_source_round_trips_without_changing_extension_or_bytes ... ok
test ui::notes::selection_tests::mdx_preview_shows_inert_source_and_native_markdown ... ok
test result: ok. 84 passed; 0 failed; 5 ignored; 0 measured; 0 filtered out; finished in 4.19s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test note_formats_default_for_legacy_json_and_round_trip_mdx ... ok
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test tests::mdx_format_survives_migration_legacy_put_retry_and_restart ... ok
test result: ok. 27 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.11s
~~~

~~~text
    Finished `dev` profile [unoptimized] target(s) in 6.29s
    Finished `test` profile [unoptimized] target(s) in 2.43s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test helper_presents_auxiliaries_and_only_goes_back_for_the_current_document ... ok
test servo_navigation_observes_the_real_final_top_level_response ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.01s
~~~

Three additional consecutive locked offline Servo runs on the same implementation before final whitespace formatting each passed 3 unit and 2 integration tests. The integration cases verify actual frames, an opaque HTML origin, original CSP enforcement, no fixture subrequest, and Markdown/MDX handoff and history.

## Baseline isolated native desktop

The fixtures used nested Niri, private HOME/XDG and private D-Bus with no service activation. The card fixture also ran a private AT-SPI bus and Orca 51.2. The host D-Bus and AT-SPI socket inodes remained 30 and 121. All test content and HTTP traffic were local synthetic data; no production account or endpoint was used.

![Native test captures: dark and light Notes, address field focus, stacked cards and quantity input, HTML and SVG rendering, and Notes after Back](assets/intelligent-ui-verification.png)

The rows show, left to right:

1. Dark Notes, light Notes, and the address field after Ctrl+L and typing `workspace-qa.invalid`. Niri reported 550×760 and focused for both themes. Ctrl+= wrote `window_scale = 110` to the private config in both runs. The separate crop below the grid shows the visible 110% control after the light-theme retest. The private Settings portal disabled animations, and both app logs recorded `reduce_motion: true`.
2. The 430×650 native card fixture, with stacked comparison items; then the focused quantity input at 3 and 9. Tab moved to Servings. The display changed from 100 g to 150 g and showed the range error for 9.
3. Extensionless inline HTML, extensionless inline SVG, and the restored Notes preview. The response fixture recorded one GET per document and none to `/no-request`. Both Back captures matched the original Notes PNG byte-for-byte. These screenshots were recaptured with the desktop and Servo binaries from the tested commit.

Selected native harness output (paths and process addresses omitted):

~~~text
window_size: [430,650]; is_focused: true (Niri, native card fixture)
window_size: [550,760]; is_focused: true (Niri, both appearance runs)
window_scale = 110 (private Workspace config, both appearance runs)
1:2  110% (OCR output for the control crop)
desktop settings: Desktop { font_scale: 1.0, reduce_motion: true, screen_reader: false, accent: None, twelve_hour: None }
test ui::assistant::transcript::native_card_preview ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 88 filtered out; finished in 3.75s
12:45:18.142161 - SPEECH OUTPUT: 'Servings entry'{'established': 'False'}
12:45:18.733206 - EVENT MANAGER: object:property-change:accessible-name for [label: 'Flour：150 g' …]
12:45:19.363887 - EVENT MANAGER: object:property-change:accessible-name for [label: '请输入 1–8 之间的整数。' …]
127.0.0.1 - - [21/Dec/2026 12:59:08] "GET /page-html HTTP/1.1" 200 -
127.0.0.1 - - [21/Dec/2026 12:59:10] "GET /page-svg HTTP/1.1" 200 -
~~~

SHA-256 for each of the three original-size Notes captures (before, HTML Back, SVG Back): `f2ec5718a36fa67afad8a60fe2500973e92a0597738b94c55fb3a19a5bb08cd0`. The SVG capture also matched navy and orange at the two fixture sample coordinates.

Earlier isolated milestones exercised the deterministic assistant stream (plain Markdown, both cards, incomplete/invalid/oversized data, Stop/error fallback, and restart restoration), the native UTF-8 MDX picker/save with byte comparison, and the remaining navigation entry points. See the [desktop README](README.md) for that coverage. Linux supplies the required native and screen-reader target. Windows/macOS native pickers, live OAuth and production cloud were not run. Orca generated the spoken text for the field label; synthesized audio and speech for the quantity/error change were not verified.

## Final isolated retest: reply focus and reduced motion

On the final implementation, the same locked offline commands passed again: desktop build in 1m 16s and Workspace tests in 1m 24s (84 + 3 + 10 + 27 passed; 5 ignored); Servo build in 6m 43s and Servo tests in 6.55s (3 unit + 2 integration passed). Both format checks and the Git diff check passed. The Servo source and lockfile did not change after the baseline.

Two fresh loopback-only desktop sessions used private HOME/XDG, D-Bus, AT-SPI, and a synthetic account. The compositor's animations were disabled in both sessions; only the app's private Settings portal changed between runs. The fixture sent a complete comparison card after an explicit release signal. Once streaming finished, the harness opened the HTML link in that reply and clicked Workspace Back. Each run made one credential-free HTML GET. After Back, Orca recorded focus on the original reply and generated its spoken text in both runs:

~~~text
13:18:29.120851 - object:state-changed:focused for [panel: '助手对话'] (1, 0, 0)
13:18:29.159922 - SPEECH OUTPUT: '助手对话 Open HTML and Open MDX'
13:18:37.793931 - object:state-changed:focused for [panel: '助手对话'] (1, 0, 0)
13:18:37.836855 - SPEECH OUTPUT: '助手对话 Open HTML and Open MDX'
~~~

The focus target is the original reply's native text view. If the view is no longer mounted, focus falls back to the composer. The native test exercised a pointer-activated link and checked the subsequent focus event, not individual inline-link keyboard navigation or synthesized speech audio.

![Paired frame sequences: card entry, opening HTML, and Back to Notes](assets/intelligent-ui-motion.png)

The documentation focus panel now has a stable, named AccessKit document node (`网页`) and the native component moves to it only after the matching real main-frame history commit. It does not focus on stale, auxiliary or unrelated commits. On a fresh isolated native HTML session, Orca logged `object:state-changed:focused for [document frame: '网页']`. Sending `k` without clicking inside the page changed the fixture from “Waiting for keyboard” to “Keyboard reached page”. Workspace Back then moved focus to the originating assistant reply; Orca logged its spoken label. The link came from a synthetic SSE reply. The fixture recorded one credential-free top-level HTML GET. A second run verified focus and visible rendering for SVG. Its loopback log had one top-level request (`Accept: text/html`) and a second same-URL request (`Accept: image/png,image/svg+xml,...`, with the SVG URL as Referer), followed by `/favicon.ico`; these response headers identify the second request as an image resource, not a second top-level document navigation. The SVG request carried no Workspace credential.

![HTML keyboard delivery and SVG render after native focus transfer](assets/intelligent-ui-navigation-focus.png)

A separate isolated Notes run opened extensionless explicit-HTML fixtures returning 404 and 503. The app stayed in Workspace, showed HTTP status details, and retained the original source note. The local fixture recorded one GET for each URL. The same run checked an extensionless Markdown 404 and an SVG 404. See `~/.cache/workspace-html-final.QdIg5yqB/failed-types-{http.log,html-details.txt,unavailable-details.txt}` for the private raw evidence. It used a private HOME/XDG tree, session bus, and nested loopback-only Niri. Native focus runs used private D-Bus and AT-SPI; host session and AT-SPI socket inodes remained `30` and `121`.

The final locked offline desktop build and Workspace tests passed: 85 + 3 + 10 + 27 tests (125 passed, 5 ignored). The locked offline Servo build and tests passed: 3 unit and 2 process tests. Both Rust format checks and `git diff --check` passed. No production credentials, deployment or network service was used. Windows/macOS picker and screen-reader checks, live OAuth/cloud, and synthesized Orca audio remain unverified. Individual inline-link keyboard activation remains unverified; the native pointer opened the test link and the page itself received `k` through keyboard focus.
