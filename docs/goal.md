# Remotrix — Goal & Vision

Progress tracking: [`done.md`](done.md) (implemented) · [`todo.md`](todo.md) (remaining work).
Baseline: `0.6.0` (2026-12-31). This file describes **where the project is
headed**, not what is already shipped.

---

## Product goal

A Rust-native desktop download manager for Linux / Windows / macOS that feels like Motrix, is
lightweight and responsive on modest hardware, and covers the everyday download workflows that
browser extensions and power users actually need — without the Tauri/Electron runtime overhead.

Remotrix is explicitly an **AI-assisted learning project** in beta: correctness and honesty about
coverage matter more than claiming feature parity. The README warns that critical-file downloads
are not yet recommended, and that warning stays until the regression-test gap is closed.

## Design principles

1. **Native & low-overhead** — `iced` GUI on the main thread, `tokio` runtime for I/O, no webview;
   no bundled CJK font, no bundled engine binary (runtime fetch with sha256 verification).
2. **Engine as a replaceable boundary** — `aria2-next` runs as a sidecar behind `EngineCmd` /
   `EngineEvent` channels and a JSON-RPC client. The UI knows nothing about aria2 processes;
   capability detection belongs at the engine boundary, not in view/update code.
3. **Local-first & private** — loopback-only extension API with mandatory Bearer secret, random
   per-session RPC secret, local SQLite metadata, no telemetry or cloud account.
4. **Polish as a first-class feature** — unified animation tokens (`docs/02-conventions.md`),
   accent-derived light/dark palettes, system font/locale/theme following, consistent i18n
   (zh-CN / en-US) and accessible feedback (toasts + system notifications).
5. **Honest documentation** — docs in `docs/NN-*.md` record gotchas and known limitations in the
   same PR as the code that introduces them; `CHANGELOG.md` records user-visible changes.

## Target capability set

| Area | Goal |
|---|---|
| Transfer protocols | HTTP/HTTPS (multi-connection, resume, integrity check), BitTorrent & magnet (file selection, seeding), Metalink 4, ED2K/Kad, HLS/DASH if upstream exposes it reliably. FTP only if the engine actually supports it — otherwise remove the claim from UI/docs. |
| Task lifecycle | Add (URL / multi-URL / torrent / metalink / file drop / clipboard / browser takeover / OS URL handler), pause/resume, remove with or without files, re-download with options preserved, details & file tree, sorting/filtering/search. |
| Reliability | Crash-safe progress + session restore, no cross-restart error-task retry loops, resume with validated length, retry/backoff with clear error reporting, silent corruption-free engine/app updates (smoke test before promoting a binary). |
| Automation | Speed-limit schedules, shutdown-on-complete / scheduled shutdown, prevent sleep while downloading, autostart, per-task and global proxy, per-task advanced headers/auth/rename. |
| Desktop integration | Tray (X11/Windows full, Wayland best-effort), native notifications with actions, single-instance wake, custom URL schemes, extension protocol compatibility, file association for `.torrent` / `.metalink`. |
| Quality | Live `download_e2e` coverage of the whole download pipeline (not silently skipped), unit tests for DB / UI state / extension API / tray, clean `clippy` + `fmt`, CI that actually validates the engine contract. |
| Upstream compatibility | Track `aria2-next` releases without breaking on strict unknown-option errors, retired options, or RPC schema drift; capability-gate optional features via `getVersion`. |

## Explicit non-goals (current scope)

- Bundling `aria2-next` into installers (licensing: GPL-2.0-or-later vs Remotrix MIT; also keeps
  packages small and lets `ARIA2_BIN` override).
- Reimplementing a download engine in Rust **unless** upstream `aria2-next` becomes unmaintained or
  incompatible beyond the cost of maintaining the sidecar. See `todo.md` §"Engine dependency
  decision" for the analysis and trigger conditions.
- macOS `.app` / DMG packaging (a `CFBundleURLTypes` fragment is committed, but the release
  workflow currently produces deb / AppImage / NSIS only).
- Bundling the browser extension into desktop installers (the in-house extension lives at https://github.com/lazy1104/remotrix-extension and is installed separately).
- Full Wayland tray / global-hotkey parity where the desktop protocol does not permit it.

## Release posture

Versioning follows SemVer with `-beta.N` pre-releases (`docs/04-versioning-release.md`).
`0.6.0` is the current baseline (still `0.x`, initial development); new changes accumulate under
`## [Unreleased]` in `CHANGELOG.md`. Moving to `1.0.0` requires closing the open items in
`todo.md` — mainly upstream-compatibility hardening, download regression coverage, and removing
or fixing advertised-but-broken protocol claims.
