# Remotrix — Architecture & Dependencies

Part of the AI context doc set; index in `AGENTS.md`. Read this before touching the engine layer,
the RPC protocol, build/runtime fetch, or the release profile.

---

## Architecture: aria2-next sidecar

- **iced UI loop** runs on the main thread (`src/app/`): `state.rs` holds `Remotrix`, `init.rs`
  boots state + engine, `subscriptions.rs` wires engine/wake/extension/tray/time streams,
  `update_check.rs` orchestrates update checks, and `src/update/*` contains message handlers.
- **tokio runtime** manages the aria2-next subprocess + WebSocket RPC + progress polling
  (`src/engine/`):
  - `mod.rs` — channel/command/event types (`EngineCmd`, `EngineEvent`) and `spawn_engine()`
  - `runtime.rs` — supervisor (`run_supervisor`), `boot`, 1 Hz `poll_loop` (global speed summed
    from active tasks; slow scan reuses the last active snapshot and backs off 10s → 30s when idle),
    notification task, `on_sidecar_ready`
  - `sidecar.rs` — `Sidecar::spawn`, RPC port selection, `--state-dir` (under `<data_dir>/aria2/state`)
    plus `--input-file` / `--save-session` args, post-spawn error-task pruning
  - `session.rs` — `session.txt` parsing/rewriting (`strip_error_tasks_from_session`)
  - `commands.rs` — command dispatch (`handle_client_cmd`), global options, speed limits
  - `ops.rs` — task add/remove/select-files helpers and URL/option helpers
  - `progress.rs` — status mapping, `ProgressSignature` dedupe, `emit_progress`
  - `capabilities.rs` — `EngineCapabilities` parsed from `getVersion` (version/enabled features),
    feature/retired-option filtering and cached unsupported option keys
  - `install.rs` — engine binary fetch/cache/verify helpers; `ed2k.rs` — ED2K hooks
- Communication uses unbounded `tokio::sync::mpsc` channels:
  - **GUI → Engine**: `EngineCmd` via `CmdTx`
  - **Engine → GUI**: `EngineEvent` via `EventTx`; the app's `engine_stream` drains queued events
    and coalesces same-gid `Progress` updates (latest-wins) before dispatching
- `aria2_fetcher::ensure_aria2_next()` (`src/updaters/aria2_fetcher.rs`) fetches the aria2-next
  binary at runtime from GitHub Releases (first launch) into `<data_dir>/aria2/`; an
  `ARIA2_BIN` override skips fetching entirely. Engine failures degrade gracefully (UI toast +
  `RetryAria2Fetch` / `RestartEngine`).
- Engine capabilities parsed from `getVersion` drive option selection: 3.x uses `pause-metadata`
  instead of the retired `bt-metadata-only` / `bt-save-metadata`, and global option pushes filter
  unsupported/retired keys with per-key fallback.
- Update check is **app-layer orchestrated** (`src/app/update_check.rs::check_updates`): fetch
  releases via `src/updaters/updater.rs` (`fetch_latest_release` / `fetch_releases_since`) → non-silent
  or app offers open a dialog; silent aria2 updates auto-stage via `EngineCmd::DownloadAria2Update`
  → `.pending-update` → applied on next restart/engine restart. App self-update stages a raw binary
  (`src/updaters/app_updater.rs`) and swaps on relaunch.
- Task persistence: SQLite (`src/storage/db.rs`, task metadata + throttled progress writes with a
  per-row skip-unchanged cache) plus aria2 `--save-session` / `--input-file` (`session.txt` diffed
  on startup to avoid re-adding errored tasks).
- `src/integration/extension_api.rs` runs a Salvo HTTP server on `127.0.0.1:<port>` (default
  `29110`) implementing the extension protocol consumed by the in-house browser extension
  (https://github.com/lazy1104/remotrix-extension, also compatible with upstream
  `motrix-next-extension`): `/ping`, `/stat`, `/add`, `/pause-all`, `/resume-all`, `/wake`, all
  requiring `Authorization: Bearer <secret>` (constant-time compare).
  The secret/config is cached in memory (`update_runtime_settings` on boot/settings apply) instead
  of reading `settings.json` per request. `/add` auto-submits via `EngineCmd::AddExternalDownload`
  (from_browser=true → toast + optional notification) or, when auto-submit is off, routes into the
  Add dialog via `Message::Extension(ExtensionMsg::ShowAddDialog)`. Shared `GlobalStatCache` is
  refreshed by the app on `GlobalSpeed`/task changes. `/ping` includes `product: "remotrix"`;
  `/add` validates `dir`/`path` against `settings.download_dir` + `settings.extension.allowed_dirs`
  (falls back to the default download dir on invalid/outside paths).
- `src/integration/url_handoff.rs` parses OS-delivered `magnet:`, `ed2k://`, `thunder://` (shared
  decode helper) and `remotrix://open?url=` payloads, queues them as per-request files under
  `<app data dir>/url-handoff/` before `app-single-instance::notify_if_running`, and is consumed on
  `ShowRequested` / startup into the Add dialog. Clipboard link normalization shares
  `decode_thunder_url`/`normalize_download_url`.
- `src/ui/task_list.rs` renders the task list through `TaskListCache` (cached counts + filtered/sorted
  gids) and a fixed-height virtual window; `Fluent::get` memoizes formatted strings per locale.

## Channel protocol

The authoritative definitions live in `src/engine/mod.rs` (`EngineCmd`, `EngineEvent`). In
summary:

- `EngineCmd`: add/download variants (`AddDownload`, `AddExternalDownload`, `AddTorrent`,
  `FollowTorrent`, `ReaddTask`, `Redownload`), task control (`Pause`/`Resume`, `PauseAll`/`ResumeAll`,
  `Remove`, `RemoveAll`, `PurgeResults`, `SelectFiles`, `ChangeTaskAdvanced`, `FetchTaskDetails`),
  global settings (`ApplyAria2Options`, `ReloadSchedules`), engine lifecycle (`RestartEngine`,
  `RetryAria2Fetch`, `DownloadAria2Update`, `Shutdown`, `ForceKill`), and maintenance
  (`Snapshot`, `CheckMissingFiles`, `ResumeGids`).
- `EngineEvent`: task updates (`Added`, `Progress`, `Removed`, `TorrentAdded`, `TaskDetails*`,
  `TaskAdvanced*`, `SelectFilesFailed`), engine/update state (`EngineReady`, `SyncComplete`,
  `EngineStopped`, `Aria2Status`, `Aria2Version`, `Aria2Update*`, `EngineDegraded`),
  `GlobalSpeed`, `FilesMissing`, and ED2K search/bootstrap events.

## Dependencies (source of truth: `Cargo.toml`)

- GUI/UI: `iced 0.14` (tokio, advanced, canvas, svg, markdown), `iced_aw 0.14`,
  `iced_anim =0.3.1`, `palette 0.7`, `mundy 0.2`, `rfd 0.17`, `image 0.25` (png).
- Engine/IPC: `aria2-ws 0.5` (locally patched at `vendor/aria2-ws` with tolerant `serde(default)`
  for aria2-next 3.x status payloads; see `vendor/aria2-ws/PATCHES.md`), `tokio 1` (full),
  `salvo 1.0` (cors/server/http1/server-handle), `reqwest 0.13` (rustls/json/socks), `sha2 0.11`,
  `base64 0.23`, `hex 0.4`, `libc 0.2`.
- Data/config/i18n: `rusqlite 0.40` (bundled/fallible_uint), `serde`/`serde_json`,
  `directories 6`, `chrono 0.4` (clock), `fluent-templates 0.15.1`, `fontdb 0.24`,
  `system-fonts 0.1`.
- System integration: `notify-rust 4.17` (tokio), `ldtray =0.1.2`, `app-single-instance 0.1`,
  `open 5`, `tracing`/`tracing-subscriber`/`tracing-appender`, and target-specific `windows 0.62`
  / `libloading 0.9`.
- Build: `iced_lucide 0.1` (icon font module generation), Windows resource metadata via `winres`.

## Build process (`build.rs`)

- Build-time only generates the lucide icon module (`iced_lucide::build`); **no network access** is
  required for an offline `cargo build`.
- aria2-next binary is fetched at **runtime** by `src/updaters/aria2_fetcher.rs`:
  - first launch downloads from `AnInsomniacy/aria2-next` Releases into `<data_dir>/aria2/`
  - cached across runs with `.installed` version/sha256 tracking; directory self-heal
  - `ARIA2_BIN` env var skips the fetch; Windows spawns with `CREATE_NO_WINDOW`
- Update workflow: app layer fetches releases (`src/updaters/updater.rs`) → non-silent/dialog selects
  → `EngineCmd::DownloadAria2Update` → `aria2_fetcher::stage_update_from` writes `.pending-update`
  → next engine restart applies. App self-update: `app_updater::stage_app_update` →
  `.pending-update` → `apply_pending_app_update` swaps on relaunch.

## Release profile

- `[profile.release]` (Cargo.toml) is aggressive: `lto="fat"`, `codegen-units=1`, `panic="abort"`,
  `strip="symbols"`, `debug=false`, `overflow-checks=true`.
- Tradeoffs: `panic="abort"` removes Rust panic backtraces; `strip="symbols"` removes debug symbols;
  fat LTO increases build time for a smaller binary. `[profile.dist]` inherits release but uses
  `lto="thin"` and `codegen-units=16` for CI packaging builds.
