# Remotrix — Candidate Engine: Embedded `gosh-dl`

Plan / evaluation note, recorded 2026-12-28. **Status update (same day): on hold — keep the
`aria2-next` sidecar.** After seeing the spike results, the user reconsidered because a sidecar can
update the engine independently of the app package/release: shipping a new `aria2-next` does not
require rebuilding/re-packaging Remotrix. The `gosh-dl` spike and migration prototype remain on
`spike/gosh-dl` and `feat/engine-gosh-dl` (unmerged) for possible future reuse; `main` stays on the
sidecar engine. The dependency upgrades (`rusqlite 0.43`, `rfd 0.18`, etc.) on `main` are independent
and stay.
Companion to `docs/todo.md` §"Engine dependency decision: keep or replace `aria2-next`?".

---

## Context

`gosh-dl` (github.com/goshitsarch-eng/gosh-dl, crates.io `gosh-dl`, MIT) is a native Rust
download engine meant to be **embedded as a library** (not a sidecar, not Go). It is the first
pure-Rust candidate that covers the HTTP + BitTorrent core, so it reopens the "replace
`aria2-next`" discussion from `todo.md`.

Facts checked 2026-12-28:

- Latest crates.io version: `0.7.0` (published 2026-11-27); project started 2026-01; ~37 stars,
  79 commits, 6 forks; requires Rust 1.89+.
- API: `DownloadEngine::new(EngineConfig)` / `with_storage(...)`, `add_http`, `add_torrent`,
  `add_magnet`, `add_metalink_file`, `pause`/`resume`/`cancel`, `pause_all`/`resume_all`/
  `cancel_all`, `status`/`list`/`active`/`waiting`/`stopped`/`global_stats`, `verify`/`repair`,
  `open_reader`, `subscribe()` (`DownloadEvent` broadcast) and `subscribe_recursive_jobs()`.
- `DownloadStatus::gid()` exists as a frontend-compatibility GID string; status also exposes
  `torrent_info: Option<TorrentStatusInfo>` and `peers: Option<Vec<PeerInfo>>`.
- Persistence: built-in SQLite (`database_path`), `FileStorage` JSON sidecars, `MemoryStorage`,
  or a custom `Storage` trait impl.

## Product decision input (from user, 2026-12-28)

ED2K and Metalink have never been used by the user after this long, so **dropping ED2K/Kad and
degrading Metalink support is acceptable** when weighing a gosh-dl switch. This is the main
capability blocker lifted; treat it as design direction, not yet a shipped removal.

Implication: if gosh-dl is adopted, plan to also remove the ED2K surface (`src/engine/ed2k.rs`,
`src/storage/ed2k_bootstrap.rs`, hidden search UI, `ed2k://` scheme, README claims — supersedes
P0-4 / P1-4 / P1-5) and downgrade/remove Metalink 4 adds, updating `docs/goal.md` and `docs/06-ed2k.md`.

## Capability comparison vs current aria2-next integration

### Covered (HTTP / BT core)

- Multi-connection HTTP/HTTPS (up to 16), ETag/Last-Modified resume, retries/backoff.
- Custom headers / UA / Referer / Cookie per task; SHA-256 / MD5 checksum; mirrors/failover.
- Pause / resume (incl. retry from Error) / cancel with optional file deletion; batch controls.
- Global + per-download byte-rate limits; time-of-day schedule rules; priority queue.
- BT: `.torrent` / magnet, DHT / PEX / LPD, outgoing MSE, uTP (opt-in), WebSeeds, file selection,
  sequential mode, seed ratio, crash recovery. DHT/PEX/LPD are documented "lightly tested" with CI
  disabled.
- Event stream (`DownloadEvent`), streaming read (`open_reader`), recursive HTTP (feature-gated),
  `verify`/`repair`.

### Missing / weaker (gaps to accept or bridge)

| Gap | Notes / action if proceeding |
|---|---|
| ED2K / Kad + ED2K search | Not supported at all. User accepts dropping. Remove surface and docs claims. |
| HLS / DASH / SFTP | Not listed in README. `aria2-next` 3.x also dropped FTP; confirm whether SFTP/HLS are actually relied on. |
| Metalink 4 | `metalink` feature only expands `.meta4` HTTP/HTTPS mirrors + SHA-256/MD5; ignores torrent `metaurl` and piece hashes. User accepts downgrade/removal. |
| BT v2 (BEP 52) | Not listed. Check current `aria2-next` usage; likely drop claim. |
| Per-task `changeOption` / `getOption` (edit headers/cookies/UA/limits/filename on a live task) | `DownloadOptions` is fixed at add time; only `set_priority` exists. Rework details-panel editing or remove (P0-5 becomes a redesign, not a bug fix). |
| Per-task proxy (with Basic Auth) | Only global `HttpConfig::proxy_url`; WebSeeds ignore it; proxy interop tests thin. Drop per-task proxy setting and document. |
| Per-task retry / timeout / retry delay | Global `HttpConfig` only; HTTP client config and `database_path` are fixed at engine creation (runtime `set_config` only updates concurrency, global limits, schedule, and future downloads' defaults). Map settings to "restart required" or drop. |
| Global file-conflict policy | `FileConflictPolicy::{Rename,Fail,Overwrite?}` global, not per-task; check parity with `auto-file-renaming` / `allow-overwrite`. |
| BT metadata-only / follow-torrent flow | No `pause-metadata` equivalent observed; verify magnet metadata timing and redesign "metadata-only then choose files". |
| BT custom tracker list / piece map / tracker status | `TorrentConfig` has DHT bootstrap, port range, encryption, uTP, webseed, tracker update interval; verify whether full `bt-tracker` list replacement and per-torrent piece bitfield are exposed. `piece_map.rs` / torrent details UI may need to shrink. |
| JSON-RPC / CLI parity | No RPC in the library; Remotrix's own Salvo extension API is unaffected. External aria2-RPC tooling would be lost (not a public promise). |

## Risks

- **Maturity / bus factor**: 0.x, small project, breaking changes between minor versions; BT swarm
  interoperability and NAT/proxy edge cases unproven outside fixtures. Keep a pinned version and a
  parity test suite.
- **Process isolation lost**: releasing with `panic = "abort"` means an in-process engine panic
  aborts the whole UI; the current sidecar can crash and restart independently. Revisit release
  profile or accept the risk (also affects any future in-process workers).
- **Build footprint**: bundled SQLite and more crates increase binary size/compile time; Rust 1.89+
  MSRV applies to the app.
- **Persistence migration**: existing `session.txt` / SQLite task rows / GID identity need a
  migration or clean-start policy; avoid two competing state stores (consider custom `Storage`
  adapter over Remotrix's SQLite, or deliberately start with gosh-dl persistence as source of truth).
- **Dependency churn**: pin `<0.8` style range and re-run e2e before bumping.

## Benefits

- MIT license; single binary; no runtime fetch, no GPL sidecar distribution question.
- Deletes `aria2_fetcher`, engine update staging/promotion (P0-1), sidecar supervisor, RPC port/secret
  guards, `session.txt` cleanup, `ARIA2_BIN`.
- Eliminates upstream RPC contract drift (P0-2/P0-3/P0-4/P0-6 categories) by compile-time typing.
- New product capabilities: streaming read (`open_reader`), recursive HTTP mirroring,
  `verify`/`repair`, pluggable storage, native event stream.

## Official aria2 → gosh-dl migration guide (reviewed 2026-12-28)

Upstream publishes a short migration guide: README §"Comparison with aria2 → Migration Guide" and
docs.goshapps.com `/2/gosh-dl/26/migration-from-aria2`. It is an **API-level RPC → library call
table only**; it does not cover app state, persistence, or Remotrix-specific flows. Mapping it onto
the RPC surface Remotrix actually calls (`src/engine/mod.rs`):

| aria2 RPC used by Remotrix | Official gosh-dl mapping | Notes / caveats |
|---|---|---|
| `addUri(urls, options)` | `add_http(url, options)` | Per URL; multi-URL add loops. `compat`: `DownloadOptions` has no per-task proxy/retry/timeout; `filename` rejected path traversal; `selected_files` index base differs from aria2's 1-based `select-file`. |
| `addTorrent(bytes)` | `add_torrent(bytes, options)` | Same in-memory bytes path; verify magnet metadata-only flow separately. |
| `addMetalink(bytes)` | `add_metalink_file(path, options)` (feature `metalink`) | The docs page's `addMetalink → add_magnet` row is inaccurate. Upstream only expands `.meta4` HTTP/HTTPS mirrors + hashes; no torrent metaurl/piece hashes. User accepts degradation/removal. |
| `pause` / `unpause` / `pauseAll` / `unpauseAll` | `pause` / `resume` / `pause_all` / `resume_all` | `resume` also retries `Error`; `resume_all` leaves failed downloads alone. `pause` waits for worker stop. |
| `remove` / `forceRemove` / `removeDownloadResult` | `cancel(id, delete_files)` | `cancel` is the terminal remove; no separate `removeDownloadResult`. `delete_files=true` re-validates output path before deleting. `cancel_all` available. |
| `tellStatus` | `status(id)` | Returns typed `DownloadStatus` with `gid()` compat helper, `torrent_info`, `peers`. No async call needed; still need UI polling or `DownloadEvent`. |
| `tellActive` / `tellWaiting` / `tellStopped` | `active()` / `waiting()` / `stopped()` / `list()` | Synchronous snapshots; `list()` covers all. |
| `getGlobalStat` | `global_stats()` | Typed aggregate stats. |
| `subscribe_notifications()` (WS `aria2.on*`) | `subscribe()` → `DownloadEvent` | Broadcast buffer 1024; handle `Lagged` by re-querying `status()`. Event set: `Added/Started/Progress/StateChanged/Completed/Failed/Paused/Resumed/Removed`; seeding vs completed semantics: `Seeding` is reported separately, `Completed` follows only when seeding stops (or map `Seeding` → finished as needed). |
| `changeOption(gid, {priority})` | `set_priority(id, priority)` | **Only priority** is mutable after add. `getOption` and arbitrary `changeOption` (headers/cookies/proxy/UA) have no equivalent → details-panel editing needs redesign or removal. |
| `getOption(gid)` | none | Read back from `DownloadOptions` stored in Remotrix DB; details-panel advanced load must use local metadata. |
| `changeGlobalOption(options)` | `set_config(config)` (partial) | Runtime-applied: `max_concurrent_downloads`, global DL/UL limits, `schedule_rules`, and defaults for future downloads. Fixed at engine creation: `HttpConfig` (UA/timeouts/proxy/retries), `database_path`, seed defaults? Verify. No per-key tolerance issue: typed struct, no unknown-key RPC failure. |
| `saveSession()` / `--input-file` / `--save-session` | built-in SQLite / `FileStorage` / custom `Storage` | No explicit save call; `shutdown()` flushes. Restored Downloads that were `connecting/downloading/seeding` come back **paused** and need `resume`/`resume_all` (plan startup sync accordingly). |
| `shutdown()` / `forceShutdown()` | `engine.shutdown().await` | Single graceful API; after shutdown `add_*`/`resume` return `EngineError::Shutdown`. Process-level `--stop-with-process` guard is obsolete in-process. |
| `getVersion()` capability probing | none needed (compile-time) | `EngineCapabilities`/option allow-list hardening (P0-6) becomes unnecessary; version pinning is a Cargo dependency. |
| `ed2kSearch` (hidden) | none | Removed with ED2K surface (accepted). |
| `aria2.getOption` cookie/header readback | none | Stop reading Cookie from engine; keep authoritative task advanced options in Remotrix SQLite (fixes P0-5 by construction). |
| `getUris`/`getServers` etc. unused | n/a | Not called by Remotrix. |

Side note: upstream also ships a standalone `gosh-dl-cli` (TUI/CLI, "aria2-style workflow")
separate from the library; it is useful as a manual probe/oracle during the spike, not as an
embedded engine.

Takeaway: the official guide confirms the core control-plane mapping is straightforward and that
**no JSON-RPC shim is needed**; the real migration work is the parts the guide omits — settings
options outside `DownloadOptions`, per-task live editing, persistence/ID migration, startup
restore-paused semantics, event-lag handling, and removing ED2K/Metalink UI/doc claims.

## Spike results (2026-12-28, branch `spike/gosh-dl`, commit `355c32b`)

Setup: `gosh-dl 0.7.0` added as a **dev-dependency** in the spike worktree, with a self-contained
local HTTP server harness in `examples/gosh_spike.rs` (`cargo run --example gosh_spike`; `cargo fmt
--check` and `cargo clippy --example gosh_spike -- -D warnings` pass). No production code touched.

Observed:

- **Dependency conflict with built-in SQLite storage (resolved)**: gosh-dl's default `storage`
  feature pulls `rusqlite ^0.43` → `libsqlite3-sys 0.40`, which conflicted with Remotrix's old
  `rusqlite 0.40` → `libsqlite3-sys 0.38` (both `links = "sqlite3"`). Resolved on `main` by
  upgrading Remotrix to `rusqlite 0.43` (`fd7ca3e`); the spike branch was rebased and now runs with
  gosh-dl's default `storage` feature enabled (single `libsqlite3-sys 0.40` in the graph) while the
  example still exercises `FileStorage`. `SqliteStorage` itself is not exercised yet; a custom
  `Storage` adapter over Remotrix's own DB remains an option.
- **Dependency audit (2026-12-28, `main` `fd7ca3e`)**: bumped `rusqlite 0.40 → 0.43` (aligns with
  gosh-dl; 0.44 uses `libsqlite3-sys 0.41` and would re-conflict until gosh-dl bumps), `rfd 0.17 →
  0.18`, `windows 0.62 → 0.101`, `axum-server 0.8 → 0.9`, plus `cargo update` compatible updates
  (`salvo 1.0.1 → 1.3.0`, `tokio 1.54 → 1.55`, `reqwest 0.13.5`, `notify-rust 4.19.1`, etc.).
  Skipped `system-fonts 0.2.1` — it is a full API rewrite (`SystemFonts`/`FontQuery`, old
  `FoundFont`/`find_for_system_locale`/`system_locale` removed) and needs its own migration.
  `cargo check --workspace --all-targets`, `cargo test --workspace` (370 unit + e2e skips pass),
  `cargo clippy --workspace --all-targets`, `cargo fmt --check`, and
  `cargo check --workspace --target x86_64-pc-windows-gnu` all pass.
- **HTTP multi-connection + auth header + SHA-256 checksum**: PASS — 4 MiB local file, peak 4
  simultaneous connections, required `X-Spike: ok` header enforced by server, checksum verified,
  output bytes identical, final state `Completed`, `status.gid()` populated.
- **Events**: `Progress` + `Completed` delivered; only 1 progress event for a fast 4 MiB transfer, so
  the UI must not rely on progress events for smooth bars (poll `status()` / coalesce, same as
  current polling model).
- **`start_paused` + `resume`**: PASS — `add_http` with `start_paused: true` reports `Paused`, then
  `resume` downloads and completes.
- **Torrent (BEP 19 HTTP webseed, single-file, SHA-1 piece verification)**: PASS —
  `add_torrent(bytes, opts)` parses a hand-built single-file torrent, fetches pieces from the local
  HTTP webseed, verifies piece hashes, final state `Seeding`. Confirms the documented semantics:
  `Seeding` is reported before `Completed`; `Completed` only follows when seeding stops/ratio is hit.
  Product decision needed for Remotrix UI: treat `Seeding` as download-finished when seeding is not
  configured, or keep seeding state.
- **Persistence via `FileStorage`**: PASS — after `shutdown()` and reopening with the same storage
  dir, 3 downloads restored; HTTP completed tasks remain `Completed`. **Caveat**: a task that was
  `Seeding` at shutdown was restored as `Completed`, whereas README says seeding tasks restore as
  `Paused`. Verify crash-restart (no graceful shutdown) and report/confirm upstream; don't rely on
  restored state being `Paused` for torrents until checked.
- **Build**: +37 crates in `Cargo.lock` (with storage disabled), Rust 1.96 builds fine (MSRV 1.89).
  `gosh-dl` links `reqwest 0.13` already used by Remotrix (same major), so no duplicate HTTP stack.
### Extended spike (`examples/gosh_spike_extra.rs`, commit `463af41`, 2026-12-28)

- **Built-in `SqliteStorage`** (`EngineConfig::database_path`, default `storage` feature): PASS after
  rusqlite 0.43 alignment — download completes, `verify(id)` reports valid, restart restores the
  task as `Completed` from SQLite. `FileStorage` still used elsewhere; custom `Storage` adapter not
  tested.
- **Global HTTP proxy**: PASS — minimal local HTTP proxy (absolute-URI requests) configured via
  `HttpConfig::proxy_url` received all requests (5 hits) for an `upstream.invalid` URL and the
  downloaded bytes + checksum matched. Per-task proxy remains unsupported.
- **Per-download speed limit**: PASS — 512 KiB at 256 KiB/s took ~1.02s, matching the limiter's
  debt-based bucket with a 1-second initial burst (`burst_for(rate) = max(rate, 8 KiB)`). Limits
  below ~1s transfers can therefore finish within the burst; UI/expectations must account for it.
- **Multi-file torrent via BEP 19 WebSeed**: PASS — 2-file torrent (2.5 MiB + 1.5 MiB) with pieces
  spanning the file boundary downloaded via `<url>/<name>/<path>` requests; both files byte-exact;
  `status.torrent_info.files` exposes `index/path/size/selected/completed`.
- **Torrent `selected_files`**: PASS — selecting only index 1 wrote `b.bin` only and skipped `a.bin`
  entirely (0-based indices; verify 1-based→0-based conversion against aria2's `select-file`).
- **Still not covered**: magnet metadata fetch / real DHT-PEX swarm interoperability, TLS/HTTPS
  custom CA, `set_config` runtime limit/schedule changes, `repair` after corruption, `open_reader`,
  Windows/macOS runtime behavior, and whether hooks exist for aria2-specific flows. Also
  `TorrentStatusInfo` exposes only files/piece length/piece count/private — **no piece bitfield and
  no tracker/announce status**, so `piece_map.rs` / tracker rows in details UI cannot be preserved
  as-is.

## Staged plan

1. **Confirm product trade-offs** (start here): accept dropping ED2K / Metalink / per-task proxy /
   dynamic per-task options / BT v2; confirm SFTP/HLS need.
2. **Spike (throwaway branch, no merge)**: add `gosh-dl` as a dependency, exercise HTTP
   multi-connection/resume/limits/headers/checksum + magnet/torrent select-files/seed + event
   stream; mirror `tests/download_e2e.rs` scenarios; inventory exact missing APIs (piece map,
   tracker list, metadata-only, proxy auth, `set_config` limits).
3. **Backend boundary** (valuable even if gosh-dl is rejected): extract `EngineBackend` /
   `EngineCmd` / `EngineEvent` contract from `src/engine/mod.rs`; implement an aria2 adapter and a
   gosh-dl adapter behind a feature flag or env selector. Keep UI/task DB untouched.
4. **Settings & persistence mapping**: tabulate every current `Settings` option → gosh-dl field or
   drop/restart-required; adapt `Storage` or migrate state; map `DownloadId` ↔ GID/DB ids.
5. **UI / integration adaptation**: remove ED2K/Metalink/per-task-proxy/per-task-option surfaces;
   adapt details panel, torrent file tree, piece map, notifications, `EngineDegraded` semantics;
   update README, `docs/goal.md`, `docs/06-ed2k.md`, `docs/07-behavior-gotchas.md`.
6. **Testing & rollout**: make `download_e2e` engine-agnostic and wire live HTTP+BT cases into CI
   against the pinned gosh-dl; ship behind an opt-in "experimental engine" if possible, then flip
   default once parity suite is green.

Rough effort: **1–2 weeks spike**, **6–10 weeks full migration** (assuming gaps above are accepted
and no new protocol work is needed).

## Current recommendation

Do **not** switch the default engine today. Proceed with the spike + backend abstraction now that
ED2K/Metalink are accepted as droppable; switch default only after the spike confirms HTTP/BT
parity, the parity e2e runs in CI, and a gosh-dl release is pinned. Keep `aria2-next` as fallback
until then.

Revisit triggers to add to `todo.md` when/if this becomes an active project:
- gosh-dl covers the accepted feature set and HTTP/BT parity suite is green;
- or `aria2-next` becomes unmaintained/breaks further (existing triggers still apply).

## Files likely touched when executing

`Cargo.toml` (`gosh-dl` dep, remove `aria2-ws`), `src/engine/**`, `src/updaters/aria2_fetcher.rs`
& engine-update paths in `src/app/update_check.rs` / `src/updaters/updater.rs`, `src/config/settings.rs` + `src/config/paths.rs`,
`src/ui/settings/*`, `src/ui/components/{piece_map,torrent_file_list}.rs`, `src/core/task.rs`,
`src/storage/{db,ed2k_bootstrap,torrent_meta}.rs`, `tests/download_e2e.rs`, `README*.md`,
`docs/{00-overview,01-architecture,05-update-flow,06-ed2k,07-behavior-gotchas}.md`, `CHANGELOG.md`.
