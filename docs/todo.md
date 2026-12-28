# Remotrix — Todo & Known Gaps

Progress tracking: [`goal.md`](goal.md) (target) · [`done.md`](done.md) (implemented).
Baseline: `0.6.0-beta.6` (`547bb82`, 2026-11-29); the working tree has pending entries under `## [Unreleased]` in `CHANGELOG.md`.

Status legend: **MISSING** = not implemented · **HIDDEN** = implemented but unreachable/inert ·
**BROKEN** = advertised or wired but fails against current upstream · **BUG** = known defect ·
**UNTESTED** = code exists without regression coverage · **DOC** = code/doc mismatch.

---

## P0 — Correctness, safety, upstream compatibility

| # | Status | Item | Evidence / action |
|---|---|---|---|
| P0-5 | **BUG** | Cookie / header editing in details panel is lossy. `push_cookie_header` returns when cookie is empty, so clearing Cookie never removes the `Cookie:` header in aria2; `changeOption` with `header` can wipe browser-extension `requestHeaders`; `cookie_from_get_option` reads only the first `Cookie:` line. | `src/core/task.rs` (`push_cookie_header`); `src/engine/ops.rs` (`cookie_from_get_option`) and `src/engine/commands.rs`. Design a header-array merge/remove policy. |
| P0-7 | **BROKEN** | Docs/FTL claims inconsistent with the code: `extension-setup-hint` tells users to leave the secret empty to disable auth while all endpoints require Bearer; `app-update-unavailable` contradicts app self-update; ~11 FTL keys have no source references. | `i18n/locales/{zh-CN,en}/main.ftl`; `src/integration/extension_api.rs`; remaining FTL/trigger cleanup. |
| P0-8 | **UNTESTED** | Live download regression suite is not wired into CI and skips silently without `ARIA2_BIN`; 6 e2e tests are `#[ignore]`d (session replay, `/hang` timeout, graceful partial restart, 3 BT seeder/announce tests). | `docs/08-testing.md:15-26`; `tests/download_e2e.rs:425,702,894,1273,1330,1419`; `.github/workflows/release.yml`. Add a CI job with a pinned `aria2-next` version and resolve the 6 ignores (some need upstream `--state-dir=<temp>` / session-replay fixes). |

### aria2-next 3.x compatibility snapshot (checked 2026-12-26)

Upstream `AnInsomniacy/aria2-next` is **actively maintained**: v3.1.5 published 2026-12-15, ~40
releases in the previous four months, 933 stars, GPL-2.0-or-later. Current Remotrix integration is
**mostly compatible** with 3.1.5, but with concrete drift:

- **Compatible**: all CLI flags Remotrix passes (`--stop-with-process`, `--log`, `--log-level`,
  `--enable-rpc`, `--rpc-listen-all`, `--rpc-listen-port`, `--rpc-secret`, `--input-file`,
  `--save-session`, `--save-session-interval`, `--dir`, `--continue`, `--auto-file-renaming`,
  `--allow-overwrite`, `--ed2k-*`); the `/jsonrpc` WebSocket endpoint and `token:<secret>` auth;
  standard `aria2.*` RPC methods and notification names; all ~35 option keys Remotrix sends are
  either in upstream `src/options/Catalog.cc` or explicitly mapped/ignored in
  `src/options/Options.cc` (`bt-require-crypto` → `bt-encryption=required`, `disk-cache` → ignored).
- **Incompatible / degraded**: FTP removed; Metalink 3 removed (`.meta4` / Metalink 4 still works);
  `bt-metadata-only` / `bt-save-metadata` retired (use `--pause-metadata`); `ed2kSearch` options
  differ from the injected bootstrap keys; `aria2-ws 0.5.1` deserializes `Status` /
  `BittorrentStatus` / `File` / `GlobalStat` with **no `#[serde(default)]`** and string-encoded
  numbers, so any upstream field rename/omission breaks the entire poll/sync chain.
- **Release/asset contract**: upstream ships exactly
  `aria2-next-<version>-{linux-x86_64,linux-aarch64,macos-arm64,macos-x86_64,windows-x86_64.exe,windows-arm64.exe,android-arm64}` +
  `aria2-next-<version>-checksums.sha256`, matching `platform_slug()` and
  `fetch_latest_release` (`src/updaters/updater.rs:36-91,399-422`, `src/updaters/aria2_fetcher.rs:152-160`).
  `fetch_latest_release` hardcodes `beta=false` for aria2 (stable-only), which is desired.
- **Frequent releases are an operational risk**: weekly upstream releases make auto-updating to
  `latest` risky without a pinned, regression-tested version range or staged canary. Note also
  `getVersion` is only logged, not used for capability negotiation.

---

## P1 — Roadmap features & integration completeness

| # | Status | Item | Evidence |
|---|---|---|---|
| P1-1 | **MISSING** | File associations: register `.torrent` / `.metalink` / `.meta4` as default Open With handler (Linux `.desktop` MIME + Windows HKCU `UserDefinedClass` / OpenWith). | `README.md`; `src/config/install.rs:40-52` currently registers URL schemes only. |
| P1-2 | **MISSING** | Consume URL bodies delivered by OS handlers: `magnet:?...`, `ed2k://...`, `remotrix://open?url=...` should open/queue the Add dialog, not merely wake the window. | `src/main.rs:52-54` only inspects prefix to suppress hidden start; `docs/07-behavior-gotchas.md:187-245`. |
| P1-3 | **MISSING** | `motrixnext://` deep-link protocol (extension "Open motrix-next" button when app is not running). Partial substitute: `/wake` (running instance only) + `remotrix://`. | `README.md`; `src/integration/extension_api.rs` `/wake`. |
| P1-5 | **HIDDEN** | `TaskKind` badges for ED2K/Metalink sources are implemented but never rendered. | `src/core/task.rs:334-345`; `i18n/locales/zh-CN/main.ftl:459-460`. |
| P1-6 | **MISSING** | macOS packaging + integration: `.app` bundle with `CFBundleURLTypes`, AppleEvent URL handoff, autostart, self-update, `/wake` wake-up. | `assets/macos-info.plist.fragment.xml`; `docs/07-behavior-gotchas.md:197,241-245`; `src/platform/autostart.rs:10-14`; `src/updaters/app_updater.rs:57-59`; `.github/workflows/release.yml`. |
| P1-7 | **MISSING** | Wayland parity: real hide-to-tray, touch window drag, touch resize. Current Wayland path minimizes only and ignores `TouchDragStart`; `resize_frame.rs` is mouse-only. | `src/app/` + `src/update/window.rs`; `src/ui/resize_frame.rs`; `docs/07-behavior-gotchas.md` (window drag on touch screens). |
| P1-8 | **MISSING** | Extension API v1 (`/api/v1/capabilities`, batch add, per-gid control, event stream, HMAC) and self-built extension with a `save_dir` allow-list. Currently `/add` accepts arbitrary absolute paths from the trusted extension. | `.kilo/plans/1787302416673-extension-api-v1-plan.md`; `.kilo/plans/1789268216072-extension-save-path.md`; `docs/07-behavior-gotchas.md:259-297`. |
| P1-9 | **BUG** | `thunder://` is allowed through `url_scheme_allowed` but not base64-decoded before being sent to the engine (upstream 3.0.4+ accepts `thunder://` natively, so verify actual behaviour before wiring decode). | `src/integration/extension_api.rs:120-156,333-343`; `README.md`; upstream `docs/rpc-extensions.md`. |
| P1-10 | **BUG** | `SettingsMsg::AppUpdateProgress` / `engine_ui.app_update_progress` are inert (no emitter, no view reader). | `src/core/message.rs`; `src/app/state.rs` (`EngineUiState`); `src/update/settings/mod.rs`. |
| P1-11 | **MISSING** | Batch retry for failed tasks; global reduced-motion switch; Esc closes popovers; page-level switch animation; task-type badges. | `README.md`; `.kilo/plans/1789885783384-task-list-toolbar-filter-aware.md:30`; `.kilo/plans/1790253812863-mundy-replace-and-accent-toggle.md:295`. |

## P2 — Quality, test debt & hygiene

1. **Unit-test coverage** (`README.md`): `src/app/`, `src/update/{add,engine,misc,settings,task}.rs`, `src/ui/view.rs` + `src/ui/settings/*`, `src/platform/*`, `src/engine/{ed2k,install}.rs`, `src/config/paths.rs`, `src/storage/db.rs` have little or no coverage.
2. **Extension API e2e**: 15 tests in `src/integration/extension_api.rs:436-638` only cover pure helpers; no real HTTP request test (`tests/extension_e2e.rs` was planned but not landed).
3. **aria2_fetcher filesystem tests**: `apply_pending_update`, `stage_pending`, `sha256_file`, `scan_for_binary` need `tempfile`-isolated tests.
4. **Upstream option/response contract tests**: add a mock JSON-RPC/WebSocket test that feeds representative `tellStatus` payloads (including BT `announceList`) to catch `aria2-ws` strict deserialization drift; assert every option key in `to_aria2_task_options()` against a maintained allow-list.
5. **CI**: `.github/workflows/release.yml` only packages; add `cargo test --workspace`, `cargo clippy --workspace`, `cargo fmt --check`, and a live `download_e2e` job with pinned `ARIA2_BIN`.
6. **Metadata edge cases**: clear-completed only clears local DB, not aria2 stopped queue (restart may resync); paused/waiting tasks snapshot 0% progress in DB; DB `upsert_meta` hardcodes `waiting`; torrent ghost tasks cannot be rebuilt because `.torrent` bytes/path are not persisted (`docs/07-behavior-gotchas.md:9-45`; `.kilo/plans/1785468632206-ghost-task-resume-reconcile.md:79-81`).
7. **UI/known trade-offs**: popover has no Esc-to-close; details panel cannot change output file name of a running task; `is_safe_out` is stricter on re-download than on Add (`docs/07-behavior-gotchas.md:321-329,491-497`); clipboard Smart filter can take ~10 s/URL and whole-line mode can merge prose into a URL (`docs/07-behavior-gotchas.md:64-114`).
8. **Docs hygiene**: `README.md` / `README_EN.md` 截图占位仍待补；新增/调整模块时同步更新 `docs/02-conventions.md` 的模块列表与 `README` 的代码结构图。

---

## Engine dependency decision: keep or replace `aria2-next`?

> **Update 2026-12-28**: a pure-Rust embedded candidate, `gosh-dl` (MIT crate, `0.7.0`), was
> evaluated and a spike + migration prototype built on `spike/gosh-dl` / `feat/engine-gosh-dl`
> (unmerged). **Decision after review: keep the `aria2-next` sidecar for now** — independent engine
> updates avoid re-packaging/re-releasing the app; ED2K/Metalink were unused but not required to
> drop. See [`09-engine-gosh-dl.md`](09-engine-gosh-dl.md); revisit only if the existing triggers
> below fire.

**Recommendation: keep the sidecar; do NOT implement a separate Rust download engine now.**
Instead, harden the boundary (P0-5/P0-6 residual items) and pin a tested upstream version range.

### Why keeping is cheaper and safer

| Dimension | `aria2-next` sidecar | Native Rust engine from scratch |
|---|---|---|
| Protocol coverage | HTTP(S) adaptive ranges / endgame / ETag resume, BitTorrent v1+v2 via libtorrent 2.1, ED2K+Kad native, Metalink 4, HLS/DASH, SFTP, proxies, TLS trust stores — already delivered and actively fixed weekly | Would need mature crates for each; HTTP multi-range/resume can be built on `reqwest`, but **ED2K/Kad has no comparable Rust crate**, BitTorrent requires binding `libtorrent` (C++) or `librqbit`, Metalink 4 / HLS / DASH / SFTP are separate projects. Effectively re-implementing aria2-next. |
| Effort | ~4k LOC engine bridge (`src/engine/{mod,runtime,sidecar,commands,ops,progress,session,ed2k,install}.rs`) plus ~41.5k LOC total app; maintenance is compatibility-driven | Multi-year, multi-thousand-LOC effort with correctness risk on resume, piece hashing, seeding, DHT, NAT, and disk I/O — exactly the areas README warns are not yet regression-tested. |
| Licensing / distribution | GPL-2.0-or-later binary fetched at runtime, **not bundled** — keeps Remotrix MIT and installers small | Pure-Rust/MIT stack would avoid GPL attribution, but only if every protocol dependency is MIT/Apache/BSD-compatible. |
| Operational risk | Weekly upstream releases can introduce option/RPC drift; auto-update to `latest` is the main hazard | Full control over breaking changes, but all bugs become the project's own. |

### Why the dependency is worth keeping specifically here

- Upstream is **alive and improving** (v3.1.5 on 2026-12-15, 933 stars, CI, transfer/benchmark
  suites, Homebrew tap, container images), directly fixing the transfer edge cases (open
  `Content-Range`, redirect naming, UTF-8 torrent names, resume integrity, failed-download
  persistence) that a hand-rolled engine would have to rediscover.
- Remotrix's differentiator is the `iced` UI, desktop integration, and extension protocol — not a
  new transfer core. Rewriting the core would consume the effort needed to close the P0/P1 test
  and integration gaps.
- The `EngineCmd` / `EngineEvent` boundary already isolates the UI from aria2; adding
  `getVersion`-based capability detection + option allow-listing makes future swaps possible
  without touching views.

### Revisit triggers

Only reconsider replacing or vendoring the engine if **any** of these becomes true:

1. `AnInsomniacy/aria2-next` is archived / stops releasing for >6 months, or a 3.x/4.x release
   removes a core feature (ED2K, BitTorrent, JSON-RPC compatibility) with no workaround.
2. Compliance requires bundling the engine in the installer, and GPL-2.0-or-later distribution
   becomes unacceptable — in that case prefer shipping the upstream GPL binary alongside proper
   license notices over writing a new engine.
3. A pure-Rust ecosystem option matures enough to cover HTTP + BitTorrent + ED2K + Metalink with
   compatible licenses; even then, keep `EngineCmd`/`EngineEvent` and migrate behind the bridge.

### Concrete near-term hardening (independent of the decision)

1. Call `aria2.getVersion` at spawn and parse `version` / `enabledFeatures` / `downloadFeatures`
   into an `EngineCapabilities` struct; gate `ed2kSearch`, `bt-metadata-only`, `follow-metalink`,
   and FTP scheme advertising on it.
2. Validate `to_aria2_task_options()` keys against a versioned allow-list; submit
   `changeGlobalOption` in tolerant groups so one retired/unknown key cannot drop global limits or
   proxy settings.
3. Pin the default auto-update target to a tested upstream version (e.g. `<= 3.1.5` verified by
   `download_e2e`), surfacing newer versions via dialog rather than silent promotion; keep the
   `ARIA2_BIN` override for power users.
4. Add `spawn --version` smoke test + backup/rollback to `apply_pending_update`.
