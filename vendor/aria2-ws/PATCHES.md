# Local aria2-ws patch

`aria2-ws 0.5.1` (MIT, upstream <https://github.com/WOo0W/aria2-ws-rs>) is vendored here because its
`response.rs` deserializes aria2 RPC status payloads strictly. `aria2-next 3.x` can omit keys such
as `pieceLength` / `numPieces` on active downloads, and a single missing key makes
`Status::deserialize` fail — breaking the whole status/poll/sync chain.

Local changes (only `src/response.rs`; `Cargo.toml` additionally drops upstream test targets that
are not vendored):

- `#[serde(default)]` on optional/omittable fields of `Version`, `Status`, `BittorrentStatus`, and
  `File`.
- No wire-format changes.

Keep this patch until `aria2-ws` ships equivalent tolerant deserialization; when upgrading, rerun
`cargo test --test aria2_contract --test download_e2e` (the contract test feeds representative
aria2-next 3.x payloads through a mock WebSocket server).
