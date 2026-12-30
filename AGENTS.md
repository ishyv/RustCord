# RustCord agent notes

## Knowledge base

- [docs/hyv-share-lessons.md](docs/hyv-share-lessons.md) — read before changing
  hyv-share media cards, transfer state, or the Windows release flow. It records
  verified root causes for the image focus failure, the GPU video decode
  fallback behind the 3 FPS report, deleted-file re-transfer, UI conventions,
  and release hazards.
- [docs/hyv-share-html-preview.md](docs/hyv-share-html-preview.md) — approved
  design and security contract for a local HTML + JavaScript preview. This is a
  design only; the feature is not implemented.
- [docs/hyv-share-html-preview-handoff.md](docs/hyv-share-html-preview-handoff.md)
  — self-contained prompt for an agent asked to implement that design.
- Repository-wide references: `README.md`, `CONTRIBUTING.md`,
  `docs/wasm-plugins.md`.

## Guardrails

- Build signed releases through `build-installer.cmd` with
  `RUSTCORD_RELEASE_VERSION` set. Do not run ad-hoc `cargo build --release`
  commands against this checkout with a different environment: they invalidate
  Cargo fingerprints and rebuild dependencies.
- Tag workflows upload release assets with `--clobber`; cancel
  duplicate/superseded runs before trusting a published SHA-256, and verify the
  downloaded asset against the local signed installer.
- Do not copy installers into the user's VM; they update through the app's
  in-app update button.
