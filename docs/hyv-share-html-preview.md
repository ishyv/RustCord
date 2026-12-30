# hyv-share HTML preview — design note

Status: proposed, **not implemented**. Written 2026-12-30.
The self-contained implementation brief for another agent is
`docs/hyv-share-html-preview-handoff.md`.

## Goal

A completed `.html` / `.htm` attachment in a hyv-share card gets a **Preview**
action. Clicking it opens an in-app viewer that renders the page and runs its
JavaScript, with a toolbar containing the file name, **Reload**, **Open in
browser**, and **Close**. This is an interactive page preview, not a screenshot
or a syntax-highlighted source view.

The viewer uses the platform webview RustCord already depends on through `wry`:
WebView2 on Windows, WebKitGTK on Linux, and WKWebView on macOS. RustCord does
not implement HTML, CSS, or JavaScript itself.

## Security contract

An HTML file received from another person is untrusted executable content.
Opening it must not grant access to RustCord, Discord credentials, or arbitrary
local files.

- **No RustCord bridge.** The preview webview gets no IPC handler and no
  injected host objects. JavaScript runs with only normal browser APIs.
- **No `file://` loading.** The selected document is served through a dedicated
  preview scheme from memory, with a fresh unguessable host/token for each
  preview. The existing `EmbedView` custom protocol and its `fs1`/`fs0` IPC are
  not reused for previews.
- **Isolated profile.** Use a separate webview data directory from the embed
  player and login views. Clearing it when the preview closes avoids persistence
  between pages; at minimum it must share no cookies or storage with login.
- **Navigation is closed.** Top-level navigation to another document is denied.
  New windows, popups, downloads, devtools, and `<iframe>`/`<object>`/`<embed>`
  content are disabled. External links do not navigate the preview; the
  toolbar's explicit **Open in browser** action hands the original local file
  to the system browser after a deliberate click.
- **Script dialogs do not block the app.** `alert` / `confirm` / `prompt` are
  suppressed or handled asynchronously; they must never freeze the egui loop.
- **Network denied by default.** A restrictive CSP is returned with the
  document: scripts/styles/images may come from the preview scheme, `data:`,
  and `blob:`; `connect-src`, external images/scripts/fonts, frames, forms, and
  top-level navigation are blocked. This prevents a local page from exfiltrating
  what it can read. A future explicit **Allow network** toggle must be opt-in
  per preview, visually announced, and carry the warning that external requests
  can leak page content. It is not part of the first version.
- **Explicit execution.** Preview only starts after the user clicks Preview on a
  completed file. The toolbar should state that scripts are running and that
  network access is blocked.

## Resources

The first version serves the selected HTML document plus assets in the same
directory that the page references relatively (`app.js`, `style.css`, images,
fonts, audio/video, WebAssembly). Requests are handled by the preview scheme
only:

- canonicalize the requested path and the directory root;
- reject path traversal, alternate data streams, and symlinks resolving outside
  the root;
- serve an allowlist of web asset extensions with explicit MIME types;
- never serve arbitrary documents such as `.txt`, `.pdf`, `.exe`, or secrets;
- treat every request as read-only. There is no upload, write, or directory
  listing endpoint.

Absolute paths, `file://` URLs, UNC paths, and external URLs are not mapped.
Pages that depend only on inline JavaScript work with no sibling resources and
are therefore the simplest first milestone. Relative assets are the second.

Because relative assets can still be read by the page's own JavaScript, the
threat model is "the page may read web assets in the directory it was opened
from". Network being blocked is what prevents exfiltration. Allowing network
while serving a directory would need an explicit warning and possibly a stricter
mode that serves only the selected document.

## Viewer lifecycle

1. A completed received/sender job whose local file is a regular `.html` or
   `.htm` file shows a quiet **Preview** text action next to **Open** and
   **Show file** (and in the generic file card's action row). Missing files do
   not show Preview.
2. Preview reads the file, creates a dedicated child webview over a centered
   egui modal area, and positions it with the same native-window placement
   mechanics as the existing embed view. The egui layer owns the modal frame and
   toolbar; the webview occupies the content rectangle beneath it.
3. Resizing follows the window. Closing, navigating away from the channel, or
   starting fullscreen hides/drops the child webview. Escape closes the preview
   when the webview is not consuming the key. One preview at a time keeps the
   lifecycle predictable.
4. **Reload** re-reads the document (and assets) from disk and rebuilds or
   reloads the preview. Watching the file for automatic live reload is a
   follow-up, not required for interactive preview.

## Why not reuse `EmbedView` directly

`src/embed_view.rs` is tailored to provider embeds: it serves a single wrapper
HTML string under `rustcord://localhost/`, accepts IPC fullscreen messages from
that origin, and has one warm instance. A preview served from the same origin
could reach that IPC, and its relative assets/network policy would be wrong. A
separate `HtmlPreview` view (or a shared webview host with a distinct policy
type) keeps the trust boundary explicit and avoids regressing the embed player.

## Implementation outline

- `CrocUiEvent::PreviewHtml(PathBuf)` emitted from the attachment card; map it to
  a `UiAction` handled by `RustCord`.
- New `html_preview` module holding the native webview, preview token, allowed
  root, and state (`Loading` / `Ready` / `Error`).
- Custom scheme response builder: inject CSP and `X-Content-Type-Options:
  nosniff`; map only allowlisted resources; return 404 for everything else.
- egui modal/toolbar painted above the chat, with the child webview placed below
  the toolbar. Hide it whenever the modal is not visible.
- Tests: pure URL/path resolution (traversal, symlink, case, alternate data
  stream), CSP/header construction, MIME allowlist, and UI state for
  completed/missing files. Manual Windows verification with inline JS, a relative
  JS file, an external CDN script (must fail), navigation attempt, download
  attempt, and popup attempt.

## Non-goals for the first version

- A code editor or live development server.
- npm, Node.js, Electron APIs, service workers, or RustCord IPC.
- Rendering HTML as a sanitized subset inside egui.
- Automatic reload on file changes (possible later with a debounced watcher and
  a scripted reload).
- Allowing external network access, which remains an explicit future opt-in.

## Effort

Medium. The rendering and JS execution come from the platform webview already
present in the build; most work is the isolated scheme, CSP/asset rules, modal
placement, and teardown. No dependency on a new browser engine is expected.
