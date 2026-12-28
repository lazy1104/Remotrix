# Remotrix — Testing: Hard Landmines Only

Part of the AI context doc set; index in `AGENTS.md`. Read this **before writing or modifying any
test** (unit or integration) so you don't produce a green-but-wrong suite.

This page deliberately holds ONLY the non-obvious rules that are easy to break and costly to debug.
Common-sense Rust test practice (where `#[cfg(test)] mod tests` lives, temp-dir uniqueness, no
magic literals) is covered by tooling + review, not repeated here. `docs/03-build-test.md` has the
run commands.

## Unit tests (in `src/`)
- No hard rules beyond general Rust practice. Cross-cutting invariants for the engine / updater /
  ED2K / UI state live in their own `docs/` chapter — read it before testing that area.

## Integration tests (in `tests/`)
- **Live aria2 is required.** `download_e2e` skips (logs `skip: ARIA2_BIN not set`, returns `Ok`)
  locally when `$ARIA2_BIN` is unset. CI's `.github/workflows/ci.yml` `download-e2e` job downloads
  the pinned `aria2-next` **3.1.5** Linux binary, verifies its SHA-256 against the upstream
  `aria2-next-3.1.5-checksums.sha256`, and runs the live suite, so CI exercises every e2e path
  rather than green-skipping. When bumping the pinned version, update
  `ARIA2_NEXT_VERSION`/URLs in `ci.yml` and the allow-list/test payloads in
  `tests/aria2_contract.rs`.
- **Serialise with `#[serial(aria2)]`** — tests share the `$HOME` env redirect and one aria2
  sidecar; running in parallel flakes. Each test's `$HOME` is a temp dir and the sidecar writes
  its `--state-dir` under `<data_dir>/aria2/state`, so no test touches the real home directory or
  requires a global state wipe.
- **Linux/macOS only.** Isolated via redirecting `$HOME` to a temp dir. Windows unsupported because
  `directories` reads `SHGetKnownFolderPath` there (ignores `$HOME`).
- **`#[ignore]`d tests are tracked follow-ups**, not dead weight: keep the attribute AND an inline
  comment naming the reason. There are currently none in `download_e2e`; all six former ignores
  (session replay, `/hang` timeout, graceful partial restart, 3 BT tests) are enabled.
- **Reuse `tests/common/` fixtures first.** `common/http.rs` (axum HTTP/HTTPS + flaky/hang/500
  endpoints) and `common/bt.rs` (`BtSeeder` + `magnet_for_torrent`) exist exactly to avoid
  hand-rolled server boilerplate. `BtSeeder` generates a small deterministic `media_pack/` tree
  and `.torrent` in a temp dir, runs an in-process tracker on a free port (excluding the caller
  from its compact peer list so libtorrent dials the seeder), and gives the seeder its own temp
  `--state-dir` — no ignored `testdata/` files are required.

## Upstream contract tests (`tests/aria2_contract.rs`)
- A mock in-process WebSocket JSON-RPC server feeds representative aria2-next 3.x `getVersion`,
  `tellStatus`/`tellActive` (HTTP active without `pieceLength`/`numPieces`, BT complete with
  `bittorrent.announceList` + extra 3.x fields), `tellWaiting`/`tellStopped`, and `getGlobalStat`
  payloads through the real `aria2_ws::Client`. This catches strict-deserialization drift —
  `aria2-ws 0.5.1` is vendored at `vendor/aria2-ws` with `serde(default)` additions for that
  reason (`vendor/aria2-ws/PATCHES.md`). Add a representative payload whenever upstream adds or
  renames a field the UI reads.
- `to_aria2_task_options_keys_match_pinned_allowlist` serialises a `Settings` that exercises the
  conditional keys (`bt-tracker`, `seed-time`) and asserts the exact key set equals the maintained
  allow-list pinned to aria2-next 3.1.5. Update the list in the same change as any new option key.

## Update / aria2 fixture rule
- Pending-update fixtures **must be real, executable binaries** (or sandbox paths that don't shadow
  an installed build). Promotion now runs a pre-promote `--version` smoke test, so a non-working
  placeholder is rejected and the current install stays intact. Full detail:
  `docs/05-update-flow.md` ("Pending-update promotion is smoke-tested and rollback-safe").