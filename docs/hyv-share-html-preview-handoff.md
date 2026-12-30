# Handoff prompt — implement hyv-share HTML preview

Give this entire document to the implementing agent. It is self-contained.

---

You are working on **RustCord** (not RustCore), a Windows-first Rust desktop
Discord client that also builds on Linux and macOS. The repository root is:

```text
C:\T\Projects\agents-hq\projects\crocshare\rustcord
```

Current development branch: `crocshare-dev`. Latest documented state before
this task: commit `b5d31f6`, hyv-share feature version 1.3.7, internal release
`v0.4.63.10`. Work only in this repository and inspect `git status` before
editing; preserve any user changes you find.

First read these files completely:

1. `AGENTS.md`
2. `docs/hyv-share-lessons.md`
3. `docs/hyv-share-html-preview.md` — the approved design and threat model for
   this task.

Also inspect the implementation patterns in:

- `apps/rustcord/src/embed_view.rs` — existing `wry` webview child-window,
  placement, hide/show, and teardown lifecycle. Reuse the placement/lifecycle
  ideas, **not** its `rustcord://` origin or `fs1`/`fs0` IPC.
- `apps/rustcord/src/crocshare/ui.rs` — completed media cards and
  `CrocUiEvent` actions.
- `apps/rustcord/src/crocshare/mod.rs` — `CrocShareState`, managed paths, and
  transfer status.
- `apps/rustcord/src/ui/chat.rs` — `UiAction` handling and the inline completed
  attachment loop.
- `apps/rustcord/src/ui/plugin_page.rs` — the other `CrocUiEvent` consumer.
- `apps/rustcord/src/app.rs` — where native players/webviews are pumped and
  managed per frame.
- `apps/rustcord/Cargo.toml` — `wry = "=0.57.0"` is already available. Do not
  add a new browser engine or a JS runtime dependency.

## Task

Implement the first version of the local HTML preview described in
`docs/hyv-share-html-preview.md`:

A completed `.html` or `.htm` file in a hyv-share card gets a quiet **Preview**
action. Clicking it opens an in-app native child webview that renders the page
and executes its JavaScript, with a toolbar containing the file name,
**Reload**, **Open in browser**, and **Close**.

This is an embedded interactive preview, not a screenshot, not a source-code
view, and not an external-browser launch.

## Required scope

1. **Entry point**
   - For a completed transfer whose local path is a regular `.html` or `.htm`
     file, show **Preview** next to the existing quiet **Open** and
     **Show file** actions (and in the generic completed-file action row).
   - A missing file must not show Preview; it keeps the amber missing-file
     recovery card already implemented.
   - Emit a typed action from the crocshare UI and handle it in RustCord state.
     Cover every existing `CrocUiEvent` match site.

2. **Dedicated isolated viewer**
   - Use the platform webview via the existing `wry` dependency.
   - Create a dedicated preview view; do not reuse `EmbedView`'s scheme,
     profile, warm instance, or IPC endpoint.
   - Serve content from a per-preview custom scheme/host token, never directly
     from `file://`.
   - The preview webview must have no IPC handler and no host bridge, no
     devtools, no downloads, no new windows/popups, and no arbitrary top-level
     navigation. Suppress or safely handle blocking script dialogs.
   - Use an isolated profile/data directory separate from login and embed
     players; dispose or clear it when the preview closes.

3. **HTML, CSS, and JavaScript**
   - Inline `<script>` JavaScript, inline CSS, `data:`/`blob:` assets, canvas,
     and normal browser APIs must work.
   - Relative local assets in the **same directory** as the selected HTML
     (`app.js`, CSS, images, fonts, audio/video, wasm) should load through the
     preview scheme for the first version.
   - Canonicalize the requested path and the allowed directory root. Reject
     traversal, alternate data streams, and symlinks resolving outside the
     root. Serve only a conservative web-asset extension allowlist with explicit
     MIME types. Never serve arbitrary local documents or directories.

4. **Network and navigation policy**
   - Block external network access by default with a restrictive CSP: scripts,
     styles, and images may come from the preview scheme plus `data:`/`blob:`;
     `connect-src`, external scripts/styles/fonts/images, frames, objects,
     forms, and top-level navigation are denied.
   - Do not implement an "Allow network" toggle in this version.
   - **Open in browser** is an explicit toolbar action that opens the original
     local file with the system browser; the preview page itself must not be
     able to trigger external navigation or popups.
   - Include `X-Content-Type-Options: nosniff` and a no-store cache policy.

5. **Viewer UX and lifecycle**
   - Use a centered egui modal/preview frame with the toolbar; place the native
     child webview over the content rectangle beneath it, following the
     existing embed-view placement mechanics and window resize.
   - Toolbar: file name, Reload (re-read from disk), Open in browser, Close.
     Escape closes when the webview does not consume it. Starting fullscreen or
     leaving the channel must not leave a floating webview behind.
   - One preview at a time is enough; keep lifetime explicit and test cleanup.
   - No automatic file watcher or live reload on disk changes in this version.

## Explicit non-goals

- No Node.js, npm, Electron APIs, service workers, or RustCord IPC.
- No HTML sanitizer inside egui and no custom HTML/CSS/JS engine.
- No external CDN network support in this version.
- No design changes to videos, audio, images, missing-file recovery, or the
  transfer protocol.
- Do not bump the feature version, tag, build/sign an installer, push a release,
  or copy installers into a VM unless the user asks. Stop after implementation,
  tests, and a concise report.

## Verification and reporting

Follow `docs/hyv-share-lessons.md` for build discipline. Run focused `cargo test`
commands in the test profile using the MSVC/Ninja/LLVM environment described
there; do not run ad-hoc release `cargo build` commands against this checkout.

Add pure unit tests for at least:

- preview URL/path resolution, traversal rejection, symlink escape, and
  alternate-data-stream rejection;
- MIME/extension allowlist decisions;
- CSP and security header construction;
- UI state: Preview present only for an existing completed `.html`/`.htm` file,
  absent for missing files and non-HTML assets.

Manually verify on Windows when possible:

1. An inline-JS page runs (for example, a button changes the DOM).
2. A page loading a relative JS file and CSS/image works.
3. An external CDN script is blocked by default.
4. `window.open`, top-level navigation, downloads, and a blocking dialog cannot
   escape or freeze RustCord.
5. Closing and reopening Preview, resizing, leaving the channel, and a page with
   a very long title all leave no orphan child webview.
6. The original file is not modified by preview.

Report exactly what was compiled, what tests passed, what was manually verified,
and what remains unverified. If something in the design conflicts with the real
codebase, state the conflict and choose the smallest secure behavior that
preserves the security contract above.

## Done means

A completed HTML file can be previewed in RustCord with JavaScript running; the
webview has no privileged bridge and no network by default; relative assets work
from the selected file's directory; navigation/popups/downloads cannot escape;
the viewer has a clear lifecycle and toolbar; missing files never expose the
action; and the change is tested and documented in the final report.
