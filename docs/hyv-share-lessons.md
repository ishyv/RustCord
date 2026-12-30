# hyv-share engineering notes

Living lessons from building and debugging hyv-share inside RustCord. Last
updated 2026-12-30, after hyv-share 1.3.7 / release 0.4.63.10.

Read this before changing hyv-share's media cards, transfer state machine, or
release build. It records causes that were verified from logs and file data,
not guesses. When a future fix disproves something here, update this document.

## 1. Use the host's native media pipeline first

The first implementation of media previews grew a parallel custom layer:
its own images, sliders, video surface, seek handling, and player lifetime.
That layer was the source of most bugs: duplicate players sharing state, seek
that stopped playback, no fullscreen, and poor presentation. RustCord already
has the right machinery for native attachments. Reusing it removed an entire
category of problems.

Current integration points:

- **Images:** completed image cards open the native `MediaView` / `Viewer`
  (`UiAction::View`) with zoom, instead of launching the system image app.
- **Images served from disk:** build the URI with
  `crocshare::preview::local_file_uri`, not `url::Url::from_file_path`.
- **Video:** completed videos are rendered by `RustCord::video_box` and the
  single native `VideoPlayer`. The native overlay supplies play/pause, seek,
  mute/volume, and fullscreen (`video_fullscreen_ui`).
- **Per-message identity:** every transfer card is keyed by `tx_id`. A native
  `VideoPlayer` uses a per-message key in `url` and the verified local path in
  its private `source` (`VideoPlayer::start_local`). `CrocShareState.video_sources`
  maps that key back to the file for `UiAction::VideoToggle`.
- **Audio:** one `AudioPlayer` per `tx_id` in `audio_previews`; do not go back
  to one global player.
- **Wrappers still exist:** the old custom video/audio renderers and maps remain
  for some preview/footer/plugin paths. Before touching media rendering, check
  which call site reaches which renderer. The chat's inline completed-video
  loop bypasses `draw_attachment_tile`'s old custom video branch.

Rule: if the host app already has a native player/viewer, connect to it. Do not
recreate its controls or its timeline. A wrapper that looks similar will still
diverge in seek units, repaint scheduling, sizing, and player lifetime.

Terminology note: when the user says "Discord native" or "RustCord's native
player", they mean the attachment player that RustCord's own UI uses for native
attachments, not Discord's proprietary client code. That native path is
`VideoPlayer` over Media Foundation on Windows (GStreamer on Linux). Do not
claim parity with Discord internals or build another player on that basis; use
the host pipeline already in the tree.

## 2. Local image URI: the loader does not percent-decode

`egui_extras`' `FileLoader` strips `file://` and, on Windows, the leading slash.
It then passes the remainder to `std::fs::read` **without percent-decoding**.
`url::Url::from_file_path` encodes spaces as `%20`, so a file such as
`V1 Early Years.png` was looked up literally as `V1%20Early%20Years.png` and
the native viewer showed its red warning placeholder.

`local_file_uri` therefore canonicalizes the path, removes the Windows verbatim
prefix, replaces backslashes with slashes, and returns a raw `file:///C:/...`
URI (or `file:///...` on Unix). The `file` feature of `egui_extras` must remain
enabled. There is a regression test for a filename containing spaces in
`crocshare/preview.rs`.

Unverified edge: `MediaView` passes its image URI through `anim_if`, which
rewrites `.gif` URLs to an animated clip key/video frame path. The static-image
fix above was verified for PNG/JPEG-style attachments; a local `file://` GIF in
the focus viewer was not manually verified. If one fails, inspect that
rewrite before blaming `FileLoader` or the URI encoding again.

## 3. Video performance: GPU decode was working, then deliberately rejected

After switching to the native UI, playback still ran at roughly 3 FPS. The
answer was not in the controls. The active app log contained:

```text
video: the graphics card doesn't decode it (colours only Windows' converter has right)
```

The recording was H.264, `2560x1440`, 120 fps, `yuvj420p` (full range), BT.709.
`video::mp4_frames_ctl` first opens the decoder on the graphics card. It then
required `YuvToRgb::exact`, which was defined as limited-range BT.601/BT.709
only. Full-range video set `exact = false`, so the code threw away the working
GPU-decoded NV12 frame and retried with the CPU decoder. The CPU path is what
ran at 3 FPS.

The renderer already receives colour-matrix coefficients from `YuvToRgb` for
every supported matrix and range. The GPU path now accepts its NV12 output
even when it is not bit-exact with Windows' converter; exactness is still
required only when choosing converter colours for the software decoder. This
keeps the GPU path for full-range and BT.2020 files. Slight rounding parity with
the old converter is less important than hardware decoding.

How to diagnose this class of bug next time:

1. Read the active session's log at
   `%APPDATA%\RustCord\RustCord\config\rustcord.log` (previous session is
   `rustcord-previous.log`).
2. Look for `video: the graphics card doesn't decode it` and the reason in
   parentheses.
3. Inspect the actual file with `ffprobe`: codec, resolution, frame rate,
   `pix_fmt`, `color_range`, `color_space`.
4. Trace the fallback in `video.rs`; confirm whether the decoder or the
   presentation/repaint layer is slow.

Do not tell someone "we use the GPU" merely because the code tries a GPU
decoder. The fallback is intentional and silent in the UI. Also do not claim a
visual performance fix from code alone; ask for confirmation after the user
tests the real recording. The mechanism above was confirmed by logs and
`ffprobe`, and the user confirmed the result after release 0.4.63.10.

## 4. `Completed` does not mean the file still exists

A receiver can delete a downloaded file while its transfer job remains
`Completed`. The same is true for a sender's source. Rendering by status alone
showed a green, available card with dead Open/Show actions.

Current behavior in `crocshare/ui.rs`:

- A completed job whose local path no longer exists returns
  `draw_missing_file_card` before any image/video/generic card logic.
- Receivers see an amber **"File no longer on this device"** card with
  **Ask for re-transfer**. The note in `job.last_error` explains a pending
  request or an unavailable sender.
- Senders see **"Original file moved or deleted"** and must restore the source;
  they do not get a button that cannot work.
- There is no filesystem watcher. The path is checked on repaint, so the card
  updates on the next interaction/frame, not at the exact instant Explorer
  deletes something. A watcher would be a separate improvement.

### Re-transfer uses the same message and `tx_id`

A new transfer would create another chat message and leave the warning card
stale. The recovery protocol therefore reuses the existing timeline item:

1. Receiver `request_retransfer(tx_id)` sends control kind `retransfer` and
   records a waiting note. It only acts on a `Receive` job that is `Completed`
   and whose `final_path` is missing.
2. Sender handles `retransfer` only for a `Completed` `Send` job whose source is
   intact (`!source_changed()` and path exists). It bumps `attempt_id`, makes a
   fresh secret, resets bytes/errors, sets the job non-terminal, and calls
   `start_staged_send`. If the source is gone or changed it replies
   `retransfer_unavailable`; the receiver shows why.
3. `start_staged_send` sets `Preparing`. This matters because worker/control
   events ignore jobs whose status is terminal, so a `Completed` job must be
   reset before launching a worker.
4. On the receiver, an incoming `offer`/`attempt` for a `Completed` job must
   check whether `final_path` still exists:
   - exists: call `notify_already_have` and transfer no bytes;
   - missing: clear `final_path`, `bytes_done`, retry/bps state, and fall
     through to the normal offer path so a fresh worker can start.
5. The old `status.is_terminal()` guard must exempt `Completed` for that
   missing-file branch; otherwise the fresh attempt returns immediately.
6. The missing card is rendered from status + path, not from a new persisted
   `Missing` status. No store schema migration was needed. `last_error` carries
   the waiting/unavailable note.

Both peers need a version that understands `retransfer` and
`retransfer_unavailable`. Older peers ignore them. The regression test
`receiver_accepts_fresh_attempt_after_its_copy_was_deleted` covers the reset.

## 5. UI lessons that cost iterations

- **Per-message state is mandatory.** Same file sent twice produces two
  messages; both must be independent. Key by `tx_id`, never by path or file
  name.
- **File pickers steal focus.** After `pick_files` / `pick_folder`, explicitly
  set `compose.focus_composer = true`. Native dialogs do not restore egui focus.
- **Keep host chrome clean.** Use the icon plus short label (`Upload a Folder`),
  not promotional copy such as "with hyv-share". The user explicitly disliked
  self-promotion inside Discord-like controls.
- **Preserve the small file footer.** On completed media, keep the subtle
  filename, Open/Open externally, and Show file actions revealed on hover. The
  main surface should look and behave like the host's attachment, not like a
  separate product card.
- **`CrocUiEvent` is matched exhaustively in several places.** Adding a variant
  requires handling it in all three chat-side matches (message attachments,
  DM footer, inline card loop) and in `ui/plugin_page.rs`, in addition to the
  `UiAction` enum/handler. Let the compiler point at any new match sites, and
  test the plugin-page path if the action is emitted from a card it renders.

## 6. Build and release discipline

- User-facing feature version is `crocshare::VERSION` in
  `crocshare/mod.rs`; RustCord stays `0.4.63`; internal signed release tags use
  the next `v0.4.63.N`.
- **Build releases only with `build-installer.cmd`.** It sets `CFLAGS`,
  `ASM_NASM`, LLVM/CMake environment, remap flags, and version together. A
  hand-written `cargo build --release` with an incomplete environment changes
  Cargo build-script fingerprints and rebuilds many dependencies. This happened
  during a diagnostic and was mistaken for a cold cache.
- Dependency artifacts do cache. The long part is compiling `rustcord` and its
  thin-LTO link. `sccache` is not installed. Do not reintroduce ad-hoc release
  commands into the regular flow just to "warm" the cache.
- Tests are run in the test profile with the MSVC environment, Ninja, the
  BoringSSL toolchain file, and `LIBCLANG_PATH`. The `crocshare` test filter had
  18 passing tests at 1.3.7.

  Focused test command from the repository root, after entering the MSVC
  `vcvars64` environment (adjust tool paths if this machine changes):

  ```cmd
  set "CMAKE_TOOLCHAIN_FILE=%CD%\packaging\boringssl-mt-toolchain.cmake"
  set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
  set "CMAKE_GENERATOR=Ninja"
  cargo test --locked -p rustcord --bin rustcord crocshare -- --quiet
  ```
- Before committing: `git diff --check`, `gitleaks git --config .gitleaks.toml
  --redact=100 --no-banner --exit-code 1 --log-level warn .`.
- Signing/release verification uses the public Ed25519 key embedded in
  `UPDATE_KEY`, the message `RustCordSetup <version> <sha256>`, and the `.sig`
  file. Verify the signature before publishing.
- **Tag workflow race:** `.github/workflows/windows.yml` uploads release assets
  with `--clobber`. If a signed local build is published manually while the tag
  workflow is still running, the workflow can replace it with a different
  build and invalidate the hash you reported. Cancel the superseded tag
  workflow (and stale older tag workflows that could later create/overwrite a
  release), then download the published asset and compare its SHA-256 to the
  local verified build. Keep only the artifact you actually verified.
- Cancel redundant tag Linux/macOS and main builds, but never assume a cancel
  request finished; inspect `gh run view` until the old run is completed.
- Do not copy installers into the user's VM. They update through the app's
  in-app update button. Only the published release and manifest belong in the
  release flow.

## 7. Research notes are not implemented features

`docs/hyv-share-html-preview.md` is a proposed design for an isolated local
HTML + JavaScript viewer. It was deliberately **not implemented** on
2026-12-30. Read it as a design and threat model, not as code that exists.
The same applies to any future "plausibility" answer: label it proposed until
the code and tests exist.

## 8. Working method that found these causes

1. Reproduce from the user's exact file or log, not from what the code appears
   to do.
2. Read the active log before inventing another UI layer.
3. Inspect the actual bytes/metadata (`ffprobe`, `image::image_dimensions`, the
   native loader source) when a render fails.
4. Fix the narrow condition that caused the fallback, then add a regression
   test where the state machine allows it.
5. Report what is verified and what still needs the user's visual confirmation.
