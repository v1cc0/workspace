# Workspace desktop design

## Scandinavian desktop

A single top bar centers the page tabs, with the editable note title on the left and a zoom ruler, appearance button and account actions on the right. Press an inactive tab to switch pages. Press the selected tab to open its actions. Appearance starts at the system setting; the eclipse button switches directly to the opposite appearance. Sign-out remains in the account menu. The bottom bar holds context on the left, workspace search in the center and errors on the right. The browser groups address, history and bookmarks above its page. The embedded page owns its colors.

### Workspace tools motion inventory

| State change | Motion and reduced motion |
| --- | --- |
| Ruler hover, press, focus and value changes | Thumb color transitions at `instant`; focus ring and tick snapping are immediate. Click arms the wheel and adds a pink underline until the pointer leaves. Click, drag and wheel update zoom without smoothing. With reduced motion, only the color duration goes to zero. |
| Appearance button | The new palette and accessible action update immediately. Hover and press colors use `instant`, or zero with reduced motion. |
| Search trigger and query focus | No surrounding frame. A two-point underline uses the selected-tab hue and appears immediately below the control with focus. |
| Search popup, result and pagination buttons | Popup uses the shared `instant` ease-out fade with immediate focus, and Escape returns focus to the trigger. Result and pagination buttons retain their shared hover, press and keyboard focus feedback. No transition with reduced motion. |
| Search awaiting results, empty, error or results received | Immediate text and row updates; no spinner or layout animation. |
| Search result opened | Reuse the existing note/browser tab or assistant expansion motion; scroll to the matched conversation turn immediately. Existing reduced-motion behavior applies. |
| Note editor in the GPUI preview | Fold long Base64 payloads in the displayed text immediately. Keep the source intact. The vertical scroll thumb follows the visible lines and responds directly to dragging and track clicks. Reduced motion uses the same behavior. |
| Note image preview | Center the full image within the text column, limited by document zoom and viewport height. Preserve the aspect ratio. A remote image replaces its plain-text loading or error status in place once the tunnel delivers it. No animated resize. |

In an isolated Linux window, light and dark captures show the tab, search and composer underlines in the same accent, with no field frame. The search surface retains its shared radius, neutral fill and shadow. The enlarged portrait stays centered without clipping at the captured size, and the compact layout remains covered by headless tests. Native pointer tests exercised click-to-arm, both wheel directions, disarming on exit, and switching appearance. Exact transition timing and screen-reader traversal were not checked in this pass.

Notes open in a full-document Markdown editor. The Notes menu offers Render Note, Open, Save, Save As and Vim. The same render action returns to the source. The system folder chooser imports Markdown into the active account's local library. Open Cloud Note and Open Local Note share the keyboard-dismissible picker. The title is a single-line field in the top bar. The bottom bar reports import results and save errors. Native confirmation protects the draft before replacing it or closing the window. UI text uses the system font and raw Markdown uses monospace. Window zoom scales the chrome, document and web page.

The Browse tab opens the sites menu when selected. Its first action changes the browser network for this window. The blue globe action selects the local network. The orange cloud action selects the authenticated tunnel. The page has one row for history and address controls. The bottom-right error button opens an anchored panel showing each current diagnostic and the next action.

| State change | Motion | Reduced motion |
| --- | --- | --- |
| Shared action buttons | nsh-shadcn Default and Secondary variants. 120 ms color transition, lower opacity while pressed and the component focus ring. Browser navigation uses Lucide icons beside its labels | Immediate |
| Tab hover or press | 120 ms color transition, ease-out | Immediate |
| Keyboard focus, zoom and Vim mode | Immediate ring, reflow or label update. Apply saved zoom before first layout | Immediate |
| Notes and Browser switch | The active page fades in over 180 ms, ease-out. The previous page stops taking input immediately and keeps its state | Immediate |
| Markdown preview and server status | Immediate update. The note retains the source and reading position | Same |
| Account and selected-tab menus | 120 ms opacity transition, ease-out. The menu owns dismissal and focus return | Immediate |
| Browser network change | Shared menu row hover and press colors. Selecting closes the menu with its usual fade. The label, icon and status update immediately. The browser opens the current address in a fresh session when the selected network is available | Immediate |
| Keychain unlock | The system displays its own prompt. Workspace shows a status update while waiting | System setting |
| Error details opens or closes | 120 ms opacity transition, ease-out. Focus enters on Close. Escape returns focus to the trigger | Immediate |
| Delete note | The tab menu uses a Lucide trash icon. The native dialog names the note and returns focus on cancel. The status bar reports the result | System dialogs follow platform settings |
| Open, Import, Save and Save As | Existing button transition and focus ring. System file, folder and discard dialogs use platform motion and focus. Import counts update in the status bar | App button and status updates are immediate. System dialogs follow the platform |
| Title and editor focus | A full-width pink underline appears immediately for pointer and keyboard focus. Cloud save status changes in place after editing pauses | Same |
| Save as PDF | Existing save dialog and status bar show export progress, completion or error | System dialogs follow the platform. Status updates are immediate |
| Mermaid preview | The preview shows a status while the diagram renders. It replaces the status with the diagram or its source and an error message | Same |
| New note or cloud selection | The document and title change together. The native dialog owns focus and Escape dismissal | Native dialog follows platform settings |
| Selected tab underline | The existing follow spring moves the pink underline between tabs. The hover and menu fills end above the underline | Immediate |

Linux captures in `.nsh/workspace-07-*.png` check light and dark appearance, compact navigation, menu focus and the three status positions. The 800×600 capture at 150% shows the error wrapping on the right without shifting the zoom value. Keyboard testing checked `Alt+↓`, menu navigation, appearance switching and focus return. Complete screen-reader navigation and transition timing remain open.

The notes toolbar matches the button radii, type, spacing, alignment and colors in the 800×600 light and dark captures (`.nsh/notes-storage-*.png`). The captures show the disabled Save As button on an untitled document and the filename after saving a copy. Native Linux testing reached the editor with Tab, saved with `Ctrl+S`, recovered a draft after an external edit and cancelled a close with Escape. AT-SPI exposed the file actions and confirmation buttons. Orca 51.2 read the editor, saved status and close confirmation during the native flow. Speech Dispatcher synthesized audio into a test sink. The app reuses the existing button hover and pressed styles. Their timing still needs verification.

The Linux window at 800×600 shows the centered tabs, note actions, single browser toolbar, and error popover at 100% and 160%. The right-side controls wrap at high scale when they need more width. The light and dark captures in `.nsh/compact-*.png` show consistent menu and popover radii, legible type, aligned content edges, and distinct selected and disabled states. Escape and the Close button dismiss the error details. The native test checked the trigger’s expanded state and the captures show its focus ring after dismissal. Exact hover and press timing and a screen-reader pass for the new controls remain open.

The standalone Linux app restores the scale before the first layout. The native status label measures 65×16 points at 100% and 84×21 points at the restored 130%. The status bar reports a failed configuration write and the zoom shortcut still updates the window.

Linux GTK captures at 800×600 show the editable title, cloud picker and pink tab underline (`.nsh/cloud-notes-*.png`). Light at 100% and dark at 160% preserve the theme radii, text hierarchy, header alignment and editor insets. The underline stays visible when the tab is hovered or its menu is open. The title has a visible focus ring. The cloud picker shows disabled pagination and dismisses on Escape. Native testing used an isolated account and verified opening a saved note. Exact transition timing and a full screen-reader pass remain open.

Linux GTK captures in `.nsh/mermaid-{title,editor,preview}-{light,dark}.png` show square field edges, bold italic titles, aligned insets and readable diagrams. Pixel checks confirmed the two-point pink underline spans the focused field in both appearances. Native input tests covered editing, opening the preview and returning to the same source. The compositor supplied a 1920×2120 viewport. The related menu hover and pressed styles were not re-tested, and complete screen-reader navigation remains open.

The GPUI Servo preview uses the same tab, menu, address field, navigation controls and status text. Its webpage fills the existing content region. Frames replace each other immediately, including during resize. The web renderer owns document focus and scrolling. The preview starts with the cloud route selected and displays its availability in the status bar.

## AI assistant

Notes and Browser share the conversation on the right. A native divider separates it from the active workspace. A keyboard-focusable arrow moves from the divider to the window edge when the panel closes. Closing the panel gives its width to the active page. Reopening restores the width, conversation and unsent message. The transcript has no model-name header. It starts at the top and stacks chronological turns at their content height, above the bottom-aligned multiline composer. Keep at least three lines clear between the last turn and the composer in normal use. The panel retains its muted user bubbles and unframed model replies. See the [AI Elements Chat](https://ui.shadcn.com/docs/ai-elements/base/chat) and [Prompt Input](https://ui.shadcn.com/docs/ai-elements/base/prompt-input) patterns.

The send action captures the active tab. Note edits target the same draft revision that was active when the user sent the message. A replacement shows its Markdown before applying. Browser actions target the same WebKit page. A separate send button shares visible page text for that request. The link action shows the visible label before navigating.

| State change | Motion | Reduced motion |
| --- | --- | --- |
| Splitter drag and keyboard resize | The native splitter follows the pointer. The keyboard moves it one step | Same |
| Collapse and reopen | Slide 16 points and fade for 120 ms on close and 180 ms on reopen. The workspace resizes over 180 ms. The Lucide chevron rotates as the button moves between the divider and the window edge. The button keeps focus | Immediate |
| Assistant hover and composer focus | Show the accent underline immediately on panel hover or composer focus. Keep the background unchanged | Same |
| Draft wrapping and expansion | Grow upward from two to six visual lines. Show the expand handle on overflow. Expand in place with two lines clear at the top. Reverse the chevron to collapse. Reflow immediately to keep the caret in view | Same |
| Send and Stop | Send and Stop keep their 120 ms press feedback and accessible names | Instant feedback with no scaling |
| Waiting for a reply | Generating and editing images share the existing ratio menu and request state. A small Lucide loader spins beside the current status until the first text, result, stop or error. It stays still while the panel is closing | Static icon and status |
| Open or restore a conversation | Start at the oldest turn without a scroll animation. Sending brings the new turn into view; incoming replies follow the end only while the reader is near it | Same |
| Streamed reply, stop and error | Update in place. Keep the composer and scroll position stable while reading earlier text. Announce completion or failure once | Same |

At 150% in isolated Linux GTK captures, both themes show the first turn at the top and the next prompt just below a portrait's image actions, whether the panel is narrow or wider than the image cap. The existing bubble radius, text, colors, button states and fixed composer remain. The native regression test also checks two short turns. Live models, screen-reader traversal and transition timing were not re-tested for this layout change.

Linux GTK captures in `.nsh/assistant-{light,dark}.png` show the theme radius, readable type, aligned composer and native grip, and distinct disabled Send. In the native window, the initial 48% width, pointer drag, keyboard sizing, live Sol reply and Stop all passed. The composer stayed at the same bottom coordinate. Headless tests preserve the chat draft across tabs with reduced motion. The Wayland test driver inserts a newline directly instead of dispatching a real Return to the native input. Physical Return and IME composition, exact hover and press timing, long-thread scroll behavior, and full screen-reader and non-Linux verification remain open.

## Earlier NSH 0.6 baseline

### Scope and foundations

P0 verifies a Linux desktop Markdown editing surface in Rust NSH 0.6.0. The primary task is editing Chinese Markdown and reading its native preview. The draft belongs to `App` and lives only until the window closes; this probe does not open or save notes. The repository launches this editor by default.

Use the NSH neutral semantic theme, recorded in `theme.json`, in light and dark. Background, foreground, muted, input, border and ring have their standard roles. Use platform UI typography; only the editing buffer uses monospace. Spacing follows the NSH scale. Two equal panes share a single header and have independent vertical scrolling. Linux is the only validated target for this phase; no mobile, web or TUI support is claimed.

`src/ui/mod.rs` owns the styled multiline input and native Markdown preview. Add other controls only when a real screen needs them. The native input owns selection, undo, IME and scrolling; the preview's scroll owns document scrolling. `App` owns the unmodified `String` editing buffer and passes it through reactive bindings. Preview links only report; remote images render as text so this probe makes no preview network requests.

## Motion inventory (written before implementation)

| State change | Tool and token | Reduced motion |
| --- | --- | --- |
| Editor focus enters or leaves | Border-color transition, `instant` = 120 ms, ease-out | Duration zero |
| Preview gets keyboard focus | Immediate theme focus ring. Arrow keys, Page Up/Down and Home/End use native scrolling | Native reduced-motion setting |
| Preview changes while typing | No motion: keep reading position stable during frequent edits | Same |
| Empty draft | Native input placeholder; empty preview remains in its labelled pane | Same |
| Press/hover actions, selection navigation, popup, layout changes, drag release, loading | None: this probe has no application buttons, navigation, overlays or async loading | Same |

Keyboard: Tab moves from the named editor to the named preview scroll pane. Shift+Tab returns to the editor. Text entry, selection, scrolling and undo belong to the native platform. The labelled panes retain their headings in either appearance. Do not rewrite input during composition.

### Account control motion inventory

The editor header shows the current account and one account action. Editing remains available during sign-in. The sign-in action opens the system browser. The same button cancels the wait, retries a connection, or signs out as the account state changes. Tab reaches the button before the editor, and Enter or Space activates it. Focus stays on the same button across states where it remains enabled.

| State change | Tool and token | Reduced motion |
| --- | --- | --- |
| Hover, press or keyboard focus | Semantic background transition at `instant` (120 ms, ease-out), with immediate focus ring | Duration zero |
| Restore, wait for browser, accept, fail, expire or sign out | Update status text in place. Swap the button label in place. Send an accessibility announcement | Same |
| Selection, local overlays, drag and continuously animated progress | None | None |

## Verification

- `nsh check` and the two headless flows pass: Chinese edit → preview → clear → edit again, and 80 paragraphs at 800×600 in dark appearance with reduced motion and a scroll followed by further editing. These tests also locate the editor by its accessible name.
- The standalone Linux runner opens. A temporary GTK capture harness changed the native multiline buffer and captured the window's own render tree in light and dark; the source was removed after verification. Local evidence: `.nsh/p0-light.png` and `.nsh/p0-dark.png`. The tiling window manager supplied a 1920×2120 viewport, so this does not verify a native minimum-size window.
- `GTK_IM_MODULE=fcitx nsh test --target linux` now passes both editing flows after the user installed WebKitGTK 6 and `fcitx5-gtk`.
- A temporary native input harness observed real fcitx `shuangpin` preedit `n` → `ni`, then a space committed `你`; Ctrl+Z undid it and Ctrl+Y redid it. Shift+Left selected the character. AT-SPI reported the editor's labelled grouping, editable Chinese text and the selection range 0–1. This verifies the exposed interfaces, not the full experience in a screen reader.
- The native window was resized to an actual 800×600 with font scale 1.5. Its own render-tree capture, `.nsh/p0-ime-small.png`, shows both panes, headings and the Chinese input/preview without overlap. The harness was removed, and input method/focus were restored. This supplements the original light/dark captures; it does not establish a product minimum-window policy.

- In NSH 0.6.0, native GTK keys moved focus from the editor to the named preview (Tab), scrolled the preview (End), and returned to the editor (Shift+Tab). The focus ring is visible in both appearances (`.nsh/p0-nsh-0.6.0-focus-{light,dark}.png`); pane alignment, spacing and text hierarchy are unchanged. The default Wayland `nsh test` key driver does not exercise GTK Tab traversal; use real GTK input to check it.
- Switching `gtk-enable-animations` inside the running probe changed NSH's `reduce_motion()` from `false` to `true` and back without restarting the window or changing global preferences. This checks the dynamic flag, not millisecond transition timing.

| Finishing group | Evidence / remaining work |
| --- | --- |
| Radius, typography | Light/dark screenshots: shared theme radius, platform UI text, monospace editor, legible CJK, table and code text |
| Spacing, alignment | Screenshots: matching pane header baselines, equal widths and insets, one border per pane; no overlap at the captured size |
| Color and surfaces | Screenshots: semantic neutral colors in both appearances; no floating or nested card surfaces |
| Hover and pressed | No application press controls in this probe; native text-selection/link behavior still needs manual input review |
| App `ui` / component standards | The only controls are the named native multiline input and the native preview, styled in one module using theme tokens |
| Focus and other states | Named editor and preview, empty/re-entry flows, real Tab / Shift+Tab and End scrolling checked; preview has a visible theme outline |
| Motion inventory | Preview does not animate content replacement. Real GTK setting changes update the NSH reduced-motion flag; exact timing of the editor border transition was not measured |
| Accessibility, platforms and content | Real fcitx composition and AT-SPI text/selection verified earlier; actual 800×600 and 150% text captured earlier; full Orca use remains open |

Official NSH 0.6.0 still logs `a kept row is gone` five times in both the existing headless bulk-typing test and an independent input + TextView reproducer. In an isolated copy, carrying the row owner on `RegionElement::Kept` allows both the kept prefix and general matching code to reject disposed rows. The reproducer reported zero errors and all 1,772 enabled NSH core tests passed (15 ignored). The candidate is not applied to app dependencies, and its fast-path performance has not been measured. Do not treat paced typing or final content assertions as a fix.

## Browser networking

Linux NSH keeps the account controls visible above the browser or notes. The URL field and its open button share one row. A single line reports the active network and page state. The page fills the remaining area. Notes retain their draft when switching views. The cloud browser replaces the page with its empty state when the account or tunnel becomes unavailable.

| Change | Motion and reduced motion |
| --- | --- |
| Navigation, shortcut and open buttons | Existing hover and press color transition, `instant` (120 ms), ease-out. Zero with reduced motion |
| URL field focus | Same `instant` border transition and keyboard focus ring as the editor. Zero with reduced motion |
| Notes/browser selection, connection, loading and errors | Immediate label and content changes so access loss is visible at once. No animated page transition or spinner |
| Sites menu and error details | Shared popup opacity transition and keyboard dismissal. Zero with reduced motion |
| Open in the default browser | The menu row uses the shared hover and press styles. It dismisses like a bookmark and hands the address to the OS. A system dialog reports a launch failure. |

NSH owns the browser frame and lifetime. WebKit owns page layout, keyboard focus and interaction. The `workspace.browser` component uses the authenticated proxy. The `workspace.browser.local` component opens direct connections. Each creates an ephemeral network session before it opens a page. Both accept HTTP and HTTPS navigation and send their loading and error events to the engine.

Switching networks opens the current page in a fresh session when the selected network is available. Browser history and site sign-in state reset. In cloud mode, a tunnel change clears the address and history. The proxy rejects credentials issued to earlier views. Both modes disable WebRTC and DNS prefetch.

Acceptance: real WebKit HTTP/HTTPS, redirect/subresource/WebSocket traffic must traverse the local proxy and QUIC fixture; closing QUIC must fail closed in strict mode, and closing the proxy must not cause WebKit to connect directly. Test-only TLS trust is scoped to the fixture's certificate and hostname. Production TLS verification stays enabled.

Light and dark Linux captures show the blue globe and orange cloud at the top of the existing menu. The new row shares the bookmark rows' type, spacing, alignment, radius and hover fill. The native menu test covers clicking, keyboard activation, focus through the menu, the two accessible labels and immediate reduced-motion updates. A separate WebKit test loads a redirect, subresources and a WebSocket over QUIC, verifies that cloud mode stops reaching the origin after disconnect, and loads the same page directly after stopping the proxy. Full screen-reader traversal and exact press and animation timing remain open.

`tests/browser_proxy.rs` passes these checks with real WebKit: HTTP/HTTPS, redirects, CSS, SVG image, script, fetch and WS/WSS all reach a restricted local QUIC egress fixture. A loopback URL also traverses QUIC. A server-initiated QUIC close leaves the stale connection in tunnel state; subsequent HTTP and HTTPS produce no origin TCP connections. Stopping the local proxy also fails without direct origin connections. Invalid file URLs are rejected. These checks establish this session's tested request paths, not whole-device routing or public-server readiness.

The browser test exposed a shared proxy defect: absolute-form HTTP/WS targets were forwarded unchanged to origins. The original backend now translates them to origin-form, preserves request bodies and Upgrade, removes proxy-only headers (including Proxy-Authorization), and explicitly closes ordinary HTTP connections after one request. The regression tests check HTTP request rewriting, strict GET and CONNECT handling, and rejection of stale local proxy credentials.

The Linux release window restored a test account, showed the connected browser, accepted typed navigation, displayed the denied destination, and cleared the page and address on logout. The dark capture showed the control radii, type hierarchy, aligned toolbar, disabled states, and the address focus ring. The native and headless navigation tests confirmed that switching tabs preserves the draft. Light capture, full keyboard traversal, screen-reader operation, hover and press timing, and reduced-motion behavior on this screen still need verification.
