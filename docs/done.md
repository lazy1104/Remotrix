# Remotrix — Done (implemented as of 0.6.0)

Progress tracking: [`goal.md`](goal.md) (target) · [`todo.md`](todo.md) (remaining work).
Baseline: `0.6.0` (2026-12-31). Entries below are **present in the codebase**;
"implemented" does not always mean "fully regression-tested" — see the verification column and
`todo.md` for gaps.

---

## Engine & downloads

| Delivered | Where / notes |
|---|---|
| `aria2-next` sidecar supervisor | `src/engine/{mod,runtime,sidecar,session,install}.rs`: runtime fetch from `AnInsomniacy/aria2-next` Releases, sha256 check, `.installed` cache, directory-scan self-heal, `ARIA2_BIN` override, stale-process cleanup (`/proc/<pid>/exe` + `--stop-with-process`), `CREATE_NO_WINDOW` on Windows. |
| Double event loop & RPC bridge | `iced` main loop + tokio supervisor; `EngineCmd` / `EngineEvent` over `mpsc`; `aria2-ws 0.5` (`ws://127.0.0.1:<port>/jsonrpc`, random per-session `--rpc-secret`); 1 s fast poll + 10 s slow scan + WebSocket notifications; configurable RPC port with conflict fallback. |
| Task lifecycle | `addUri` (single/multi-URL), `addTorrent` (file / `.torrent` URL / magnet), `addMetalink`, `pause`/`unpause`/`remove`/`forceRemove`/`removeDownloadResult`, `saveSession`, `shutdown`/`forceShutdown`, `changeOption`/`changeGlobalOption`, `getOption`; filter-scoped bulk actions, re-download reusing GID + rename + advanced options, missing-file cleanup. |
| Persistence | SQLite (`src/storage/db.rs`, `rusqlite` bundled) for task metadata/progress; `session.txt` as `--input-file` + `--save-session` (5 s); sidecar `--state-dir=<aria2 dir>/state` isolates resume state; double startup cleanup of `error` tasks (`strip_error_tasks_from_session` + `prune_error_tasks_in_aria2`) to stop cross-restart retry loops. |
| Protocol extras | ED2K `server.met` / `nodes.dat` embedded defaults + cache + sync (`src/storage/ed2k_bootstrap.rs`, `src/engine/ed2k.rs`), BT tracker presets/custom list/sync, `select-file` CSV + tri-state file tree, BT piece map; ED2K Search UI wired into Settings → ED2K (`docs/06-ed2k.md`). |
| Proxy & network | Global HTTP/SOCKS5 proxy + per-task proxy with Basic Auth, global/per-task upload/download limits, speed-limit time windows + weekday schedule, UA / Referer / Cookie (via `header`) / custom headers, retry-wait / connect-timeout / max-tries. |

## UI & UX

- `iced 0.14` custom frameless window, title bar, resize frame, remember geometry, touch drag
  workaround for winit's mouse-only `drag_window` (`docs/07-behavior-gotchas.md`).
- Sidebar / category bar (All / Downloading / Completed / Failed with count badges), task cards
  with hover feedback, sort menu, search filter, right-click context menu, drag-and-drop overlay,
  details dialog (Summary / Activity / Files / Advanced tabs).
- Add dialog with URL / torrent / metalink tabs, multi-line URL editor, rename & advanced options,
  path picker with history, number steppers, speed-unit input, color/font/secret pickers.
- Accent-color theme (`Theme::custom` + `palette 0.7`, HCT-derived light/dark surface), system
  dark/light & OS accent following via `mundy`, smooth theme transitions, 7 unified `ANIM_*` tokens
  covering dialogs, toasts, popovers, task cards, top-border progress bar, sidebar swaps.
- i18n `zh-CN` / `en-US` via `fluent-templates`; system-UI font auto-detection per platform with
  locale-aware fallback (no bundled CJK font).

## Desktop & integration

- System tray (`ldtray` 0.1.2, X11 full, Wayland minimize-only, Windows `TaskbarCreated` watchdog),
  single-instance wake + `remotrix://` / `magnet:` / `ed2k://` OS URL handler registration
  (`.desktop` + `xdg-mime` on Linux, HKCU `URL Protocol` layout on Windows), login autostart.
- Cross-platform system notifications (`notify-rust` + Windows `win_toast` AUMID), in-app toasts
  with action buttons (Open / Show in folder / Update / Restart engine), session-scoped completion
  notices (`docs/07-behavior-gotchas.md`).
- Clipboard link watcher with Smart webpage HEAD probe, whole-line URL extraction preserving
  parentheses/spaces, link-type filters.
- Browser takeover HTTP API (Salvo 1.0 on `127.0.0.1:<port>`, default 29110, hot restart):
  `/ping`, `/stat`, `/add`, `/pause-all`, `/resume-all`, `/wake`; mandatory `Bearer <secret>`;
  compatible with upstream `motrix-next-extension` and consumed by the in-house browser extension
  (https://github.com/lazy1104/remotrix-extension, Chrome / Firefox MV3, WXT + TypeScript);
  optional `dir`/`path`, `received` echo, custom headers.
- Scheduled shutdown / shutdown-on-complete, prevent-system-sleep while downloading, log
  management (daily rolling file, runtime level, sidecar log dedup), graceful shutdown.
- Configurable path overrides (aria2 bin dir / app cache dir / log dir) staged via "Save & restart"
  with automatic data migration on next launch.

## Updates & distribution

- Unified background downloader (`src/updaters/download.rs`): ~5 Hz progress throttle, bounded
  retry + backoff, streaming sha256, `{dest}.part` Range resume; shared by aria2 and app updates.
- aria2-next silent/dialog updates with `.pending-update` staging applied on engine/app restart;
  app self-update (deb / AppImage / NSIS) independent of engine state, sticky toast apply.
  "Silent update scope" 4-way setting; beta channel for app updates (engine stable-only).
- `cargo-packager` releases: Linux `.deb` / `.AppImage`, Windows NSIS `.exe`
  (`.github/workflows/release.yml`), hand-maintained `CHANGELOG.md` as release body.

## Verification status

- `cargo clippy --workspace` and `cargo fmt --check` are the project's pre-commit gates;
  unit tests exist for engine helpers, settings/updater version logic, task options, scheduler,
  clipboard parsing, UI state and extension API.
- `tests/download_e2e.rs` (14 tests) exercises HTTP (resume, retries, TLS, SHA-256), pause/resume,
  graceful partial restart, session replay, `/hang` timeout, BT torrent/magnet/file-selection, and
  failure flows. All are enabled (no `#[ignore]`); unit/contract runs skip them without `ARIA2_BIN`,
  while `.github/workflows/ci.yml` runs them live against pinned `aria2-next 3.1.5`.
- `tests/aria2_contract.rs` drives a mock WebSocket JSON-RPC server with representative
  `aria2-next` 3.x payloads (including BT `announceList`) and asserts the exact option key set from
  `Settings::to_aria2_task_options()` against a pinned allow-list.
- `.github/workflows/ci.yml` runs `cargo fmt --check`, `cargo clippy --workspace --all-targets`,
  `cargo test --workspace --locked`, and the live `download-e2e` job.
