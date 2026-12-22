# Workspace desktop design

## Scandinavian desktop

A single top bar centers the page tabs, with the editable note title on the left and the account menu, zoom percentage and appearance button on the right, in that order. Press an inactive tab to switch pages. Press the selected tab to open its actions. Appearance starts at the system setting; the sun and crescent button switches directly to the opposite appearance. The account menu includes a disabled Dashboard placeholder and the current GitHub action. The bottom bar holds context on the left, workspace search in the center and errors on the right. The browser groups address, history and bookmarks above its page. The embedded page owns its colors.

On Windows and Linux with client-side decorations, this bar replaces the separate title row. The caption buttons follow the account, zoom and appearance controls. Empty space moves the window and double click toggles maximization. The window manager still owns resize and window placement, and its supported actions determine which caption buttons are enabled. Closing from the caption uses the existing draft check. macOS retains its native title bar.

### Workspace tools motion inventory

| State change | Motion and reduced motion |
| --- | --- |
| Zoom percentage and popup | The percentage uses the shared `instant` hover and press colors. The popup fades below it at `instant` without moving the header. Focus enters the vertical slider immediately, and the value steps immediately with up/down or pointer input. Escape returns focus; an outside press dismisses. Reduced motion removes the fades and color transitions. |
| Appearance button | The new palette and accessible action update immediately. Hover and press colors use `instant`, or zero with reduced motion. |
| Search trigger and query focus | No surrounding frame. A two-point underline uses the selected-tab hue and appears immediately below the control with focus. |
| Search popup, result and pagination buttons | Popup uses the shared `instant` ease-out fade with immediate focus, and Escape returns focus to the trigger. Result and pagination buttons retain their shared hover, press and keyboard focus feedback. No transition with reduced motion. |
| Search awaiting results, empty, error or results received | Immediate text and row updates; no spinner or layout animation. |
| Search result opened | Reuse the existing note/browser tab or assistant expansion motion; scroll to the matched conversation turn immediately. Existing reduced-motion behavior applies. |
| GPUI note editor | Fold long Base64 payloads in the displayed text immediately. Keep the source intact. The vertical scroll thumb follows the visible lines and responds directly to dragging and track clicks. Reduced motion uses the same behavior. |
| Note image preview | Center the full image within the text column, limited by document zoom and viewport height. Preserve the aspect ratio. A remote image replaces its plain-text loading or error status in place once it loads. No animated resize. |

In an isolated Linux window, light and dark captures show the tab, search and composer underlines in the same accent, with no field frame. The search surface retains its shared radius, neutral fill and shadow. The enlarged portrait stays centered without clipping at the captured size, and the compact layout remains covered by headless tests. These captures predate the zoom popup and the new appearance glyphs.

Notes open in a full-document Markdown editor. The Notes menu offers Render Note, Open, Save, Save As and Vim. The same render action returns to the source. The system folder chooser imports Markdown into the active account's local library. Open Cloud Note and Open Local Note share the keyboard-dismissible picker. The title is a single-line field in the top bar. The bottom bar reports import results and save errors. Native confirmation protects the draft before replacing it or closing the window. UI text uses the system font and raw Markdown uses monospace. Window zoom scales the chrome, document and web page.

The Browse tab opens the sites menu when selected. Its first action changes the browser network for this window. The blue globe selects the local network. When cloud browsing is available, the orange cloud action reopens the current page there. Switching back to local requires a new navigation. The page has one row for history and address controls. The bottom-right error button opens an anchored panel showing each current diagnostic and the next action.

| State change | Motion | Reduced motion |
| --- | --- | --- |
| Shared action buttons | nsh-shadcn Default and Secondary variants. 120 ms color transition, lower opacity while pressed and the component focus ring. Browser navigation uses Lucide icons beside its labels | Immediate |
| Tab hover or press | 120 ms color transition, ease-out | Immediate |
| Keyboard focus, zoom and Vim mode | Immediate ring, reflow or label update. Apply saved zoom before first layout | Immediate |
| Notes and Browser switch | The active page fades in over 180 ms, ease-out. The previous page stops taking input immediately and keeps its state | Immediate |
| Markdown preview and server status | Immediate update. The note retains the source and reading position | Same |
| Account and selected-tab menus | 120 ms opacity transition, ease-out. The menu owns dismissal and focus return | Immediate |
| Browser network change | Shared menu row hover and press colors. Selecting closes the menu with its usual fade. The label, icon and status update immediately. Switching to an available cloud network opens the current address again | Immediate |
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

The embedded page fills the region below the toolbar and handles document focus and scrolling. It updates immediately during resize. The browser starts with cloud browsing selected and displays its availability in the status bar.

## AI assistant

Notes and Browser share the conversation on the right. A native divider separates it from the active workspace. A keyboard-focusable arrow moves from the divider to the window edge when the panel closes. Closing the panel gives its width to the active page. Reopening restores the width, conversation and unsent message. The transcript has no model-name header. It starts at the top and stacks chronological turns at their content height, above the bottom-aligned multiline composer. Keep at least three lines clear between the last turn and the composer in normal use. User messages align right and assistant text replies align left in muted bubbles. Replies size to their content and wrap at two thirds of the available conversation width. Generated images and their actions stay outside the text bubble. See the [AI Elements Chat](https://ui.shadcn.com/docs/ai-elements/base/chat) and [Prompt Input](https://ui.shadcn.com/docs/ai-elements/base/prompt-input) patterns.

On every text-only send from an editable note on the Notes tab, capture the live title and Markdown or MDX source, including unsaved edits and applied assistant suggestions. Send up to 120 Unicode characters of title and a UTF-8 prefix of up to 64 KiB of source; flag truncated source. Replace unsupported control characters with spaces in the request only. Omit the note snapshot on the Browser tab, in read-only document previews, for notes owned by another account, and in PDF or image requests. The snapshot is a separate request field and does not become a transcript entry or history message. For text questions, the assistant can search titles and full bodies of notes synced to the signed-in account and receive bounded excerpts. Only the open draft supplies unsaved edits. Clear provisional reply text and cards when the search stream resets.

Show the Markdown for an append or replacement proposed in response to any text-only request and wait for explicit Apply. Reject a proposal if the target note, its title or body revision, or the account changed. Rendering the active note is not a write and retains the existing preview flow. Sharing page text and controlling a webpage from the assistant are pending Servo integration.

| State change | Motion | Reduced motion |
| --- | --- | --- |
| Splitter drag and keyboard resize | The native splitter follows the pointer. The keyboard moves it one step | Same |
| Collapse and reopen | Slide 16 points and fade for 120 ms on close and 180 ms on reopen. The workspace resizes over 180 ms. The Lucide chevron rotates as the button moves between the divider and the window edge. The button keeps focus | Immediate |
| Assistant hover and composer focus | Show the accent underline immediately on panel hover or composer focus. Keep the background unchanged | Same |
| Draft wrapping and expansion | Grow upward from two to six visual lines. Show the expand handle on overflow. Expand in place with two lines clear at the top. Reverse the chevron to collapse. Reflow immediately to keep the caret in view | Same |
| Send and Stop | Send and Stop keep their 120 ms press feedback and accessible names | Instant feedback with no scaling |
| Waiting for a reply | Generating and editing images share the existing ratio menu and request state. A small Lucide loader spins beside the current status until the first text, result, stop or error. It stays still while the panel is closing | Static icon and status |
| Open or restore a conversation | Start at the oldest turn without a scroll animation. Sending brings the new turn into view; incoming replies follow the end only while the reader is near it | Same |
| Streamed reply, stop and error | Grow and reflow the text bubble in place without animating line breaks. Keep the composer and scroll position stable while reading earlier text. Announce completion or failure once | Same |

### Intelligent UI, MDX and in-app document links

Implemented on Linux and Windows. See the [acceptance results](README.md#intelligent-uimdx-和文档导航验收) for the Linux checks and platform gaps.

[OpenAI's GPT‑6 and Intelligent UI article](https://openai.com/index/gpt-6-for-everyone/) is the design reference: use plain text when it answers the question, add a native visual when it makes information easier to compare, and add a control when changing a value helps the user decide. The article describes ChatGPT behavior; Workspace uses its configured text model and its existing response stream.

**1. Intelligent UI in the assistant.** Keep the transcript and composer in the same panel. Start with a comparison card (side by side where space permits, stacked in a narrow panel) and an adjustable quantity card (a labeled numeric input and quantities that update locally, for example scaling recipe servings). The request layer asks for at most one optional, bounded, versioned data block per normal chat turn, with a useful Markdown explanation outside the block. Reuse the current stream: show text progressively and mount a native card as soon as its complete block validates. An incomplete, unsupported, malformed, oversized, stopped or failed block leaves a readable text answer. Reuse themed, semantic NSH controls, the transcript's scroll behavior and stable turn identity. The transcript owns each card's temporary input; adjusting it sends no request and does not edit a note. Persist completed reply data with existing account-scoped history and validate it again on restore. Existing Markdown-only responses, image and PDF flows, and revision-checked note proposals retain their behavior. The model supplies data only. Cards do not run generated HTML, script, expressions or tool calls.

**2. Edit MDX in Notes.** Accept `.mdx` in file open, folder import and Save As alongside Markdown. Retain the format and original source when saving, reopening, syncing or exporting the source; existing notes without format metadata remain Markdown. Carry format alongside existing text through the draft/checkpoint and storage layers where needed. Keep older notes and clients compatible, including when an older client updates an MDX note. Use the same editor, draft protection, size limit and conflict handling. Preview the Markdown portion in the native preview, with JSX, imports/exports and expressions displayed as readable source when unsupported. Never evaluate MDX or resolve module imports. A preview error leaves the source editable and untouched. Preserve Markdown images, Mermaid and PDF export behavior.

**3. Keep document navigation inside Workspace.** Use one destination policy for assistant messages, note previews, Servo page clicks (including new-window links) and the browser address bar. Resolve relative links against the source document and in-document fragments against the preview. Preserve query and fragment where applicable. Match the URL path case-insensitively and use the validated final response type. For an extensionless URL with a generic or absent type, a single valid inline filename can identify Markdown or MDX. An inline `.htm`, `.html` or `.svg` filename can select the embedded web renderer only on GET and without `nosniff`; the enforced response CSP adds sandboxing and `default-src 'none'` while allowing inline styles. A URL suffix alone never selects an inferred web MIME. A filename never grants file access or changes the URL. Attachments do not enter the document preview. Treat `.markdown` like `.md`. Ordinary activation never opens the system browser for these document types. Explicit system-browser and sign-in commands retain their purpose.

| Target | Default destination |
| --- | --- |
| HTTP(S) HTML or SVG | Embedded Servo with the selected browser network and current isolation. From a Notes or assistant link, Back on the opened page returns to that source, even at the first browser history entry. Child pages still use Servo history. |
| HTTP(S) Markdown or MDX | Read-only Notes preview with source available and an explicit action to edit a copy. Fetch once through the selected network without Workspace account credentials. A valid empty body opens an empty document. Reject an oversized declared length before reading the body, and stop reading if the decoded body exceeds 1 MiB. |
| Local Markdown or MDX | Notes editor, with draft confirmation before replacement. A fragment selects the matching source heading. Back restores the originating preview at its previous scroll position. After following a relative link, Save requires explicit confirmation of the original file in the system picker. Reject changes on disk and retain the draft. Save As still creates a copy. |
| Local HTML or SVG | Read-only source in Notes; no general-purpose Servo file access, script execution or subresource loading. |

Local reads require an explicit file choice or a relative path inside the approved directory of an explicitly opened document, after path and symlink checks. Remote pages and assistant output cannot grant local file access. Block unsafe schemes and unapproved paths. Never fall back from cloud browsing to direct network access. Preview navigation, Back and failed loads retain the active draft and its position. Do not upload or index linked content without an explicit user action. Report blocked, missing, oversized, offline and unsupported destinations in the app. Reuse the existing draft confirmation when opening a local document would replace the editor. Focus the destination heading or editor on successful navigation and return to the source on Back.

| State change | Motion and reduced motion |
| --- | --- |
| Card and document actions: hover, press and keyboard focus | Shared `instant` hover and press transitions; visible focus is immediate. Reduced motion removes transitions. |
| Validated card enters a streaming reply | Fade in with the shared `instant` token without moving focus; follow the transcript only if the reader is already at its end. Reduced motion shows the card immediately. |
| Quantity edit, invalid value, stream completion, stop or failure | Numbers, status and accessible output update immediately so they track the input or reply. Keep focus in the input while editing. Same with reduced motion. |
| Document open, Back, edit a copy and draft confirmation | Reuse the existing tab motion when the destination changes tabs. The platform owns the draft dialog. Move or restore focus in the same update; loading and error text update in place. Reduced motion makes app transitions immediate. |

**Implementation and acceptance order.** First test plain text, comparison, quantity adjustment, validation, stop and restored history with a deterministic local stream. Next test MDX source round trips including JSX and Unicode, format retention after restart and sync, preview fallback and Markdown regressions. Before wiring links, verify how the native text view exposes activation and how Servo reports a top-level response, so a document is not requested twice or fetched outside its selected network. Then test link routing through the assistant, Notes and Servo, including anchors, relative paths, redirects, response types, new-window links, unsafe paths, cloud/direct isolation and Back with a dirty draft. Finish with local locked Rust tests and builds for desktop and Servo, plus isolated native keyboard, screen-reader (at least one platform), light/dark, narrow-panel, zoom and reduced-motion checks. Use the desktop README and local test guide for isolation. Record platform-specific results and limitations.

### Account control motion inventory

The account icon opens the same menu in every sign-in state. Dashboard is visible but disabled while it has no destination. Editing remains available during sign-in. The GitHub action opens the system browser, cancels the wait, or signs out as the account state changes. Tab reaches the menu trigger before the editor, and Enter or Space opens it.

| State change | Tool and token | Reduced motion |
| --- | --- | --- |
| Hover, press or keyboard focus | Semantic background transition at `instant` (120 ms, ease-out), with immediate focus ring | Duration zero |
| Restore, wait for browser, accept, fail, expire or sign out | Update status text in place. Update the menu action in place. Send an accessibility announcement | Same |
| Account menu | Shared `instant` opacity transition. The menu owns dismissal, keyboard navigation and focus return | Immediate |

## Browser networking

On Linux and Windows, the account controls remain visible above the browser or notes. The URL field and its open button share one row. A single line reports the active network and page state. The page fills the remaining area. Notes retain their draft when switching views.

| Change | Motion and reduced motion |
| --- | --- |
| Navigation, shortcut and open buttons | Existing hover and press color transition, `instant` (120 ms), ease-out. Zero with reduced motion |
| URL field focus | Same `instant` border transition and keyboard focus ring as the editor. Zero with reduced motion |
| Notes/browser selection, connection, loading and errors | Immediate label and content changes so access loss is visible at once. No animated page transition or spinner |
| Sites menu and error details | Shared popup opacity transition and keyboard dismissal. Zero with reduced motion |
| Open in the default browser | The menu row uses the shared hover and press styles. It dismisses like a bookmark and hands the address to the OS. A system dialog reports a launch failure. |

During a brief interruption, keep the open cloud page visible and disable navigation until the connection returns. Close the page on sign-out or when cloud browsing access ends.
