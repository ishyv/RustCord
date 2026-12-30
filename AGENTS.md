# RustCord agent notes

Before changing hyv-share's media cards, transfer state machine, or Windows
release flow, read [docs/hyv-share-lessons.md](docs/hyv-share-lessons.md). It
records the verified causes of the native image/viewer failures, the GPU video
fallback that produced 3 FPS, and the deleted-file re-transfer protocol.

For future local HTML preview work, read
[docs/hyv-share-html-preview.md](docs/hyv-share-html-preview.md). That document
is a design only; HTML preview is not implemented.
When another agent is asked to implement it, give them
[docs/hyv-share-html-preview-handoff.md](docs/hyv-share-html-preview-handoff.md).

Build signed releases through `build-installer.cmd` with
`RUSTCORD_RELEASE_VERSION` set. Do not run ad-hoc `cargo build --release`
commands against this checkout with a different environment: they invalidate
Cargo fingerprints and rebuild dependencies. Tag workflows upload release
assets with `--clobber`; cancel duplicate/superseded runs before trusting a
published SHA-256, and verify the downloaded asset against the local signed
installer.
