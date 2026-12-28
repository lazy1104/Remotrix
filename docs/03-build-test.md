# Remotrix — Build, Test & Verification

Part of the AI context doc set; index in `AGENTS.md`. Read this before changing build flags, CI, or
running the integration tests.

## Build / Check Commands
```bash
cargo build                    # debug build (no network; aria2-next fetched at runtime)
cargo build --release          # release build
cargo run --                   # run app
cargo clippy --workspace       # lint (no warnings allowed)
cargo fmt --check              # formatting check
cargo packager --release --config packager.toml --formats deb,appimage   # local Linux packaging
cargo test --workspace --locked                 # unit + contract tests (e2e skips without ARIA2_BIN)
cargo test --test aria2_contract -- --nocapture # mock WebSocket payload + option allow-list checks
cargo test --test download_e2e -- --nocapture   # live integration tests for the download pipeline
# Refresh ED2K default bootstrap: re-download assets/ed2k-bootstrap/{server.met,nodes.dat}
# (e.g. from https://upd.emule-security.org/) and rebuild — files go through
# `include_bytes!` at compile time (src/storage/ed2k_bootstrap.rs).
```
The `download_e2e` binary needs a real `aria2-next` binary on disk (set
`ARIA2_BIN=/path/to/aria2-next` or have it on `$PATH`); without one, every
test logs `skip: ARIA2_BIN not set` and returns `Ok(())` on fresh dev boxes.
CI (`.github/workflows/ci.yml`) always runs the live suite in the
`download-e2e` job with `aria2-next` pinned to **3.1.5** and verified
against the upstream SHA-256 checksum before use. Tests are serialised via
`#[serial(aria2)]` and require **Linux or macOS** — Windows isn't supported
because the `directories` crate reads `SHGetKnownFolderPath` there, ignoring
the `$HOME` redirect the harness uses for temp-dir isolation. No e2e tests are
`#[ignore]`d today; the sidecar's `--state-dir` lives under the harness temp
`$HOME`, so BT tests are isolated without touching the real home directory.

The harness shuts aria2 down via `EngineCmd::Shutdown` and kills any
remaining sidecar by matching the **executable path** (`/proc` exe link on
Linux, or `pkill -x` on macOS/others). Never use `pkill -f <pattern>` that
matches the command line — it can misidentify the parent shell/test runner.
Run `/check-docs` (Kilo command) to audit README.md, AGENTS.md, and the
`docs/*.md` files against the codebase.