# Remotrix — Cross-Cutting Behavior Gotchas

Part of the AI context doc set; index in `AGENTS.md`. Read this before changing the engine spawn
path, the top-border UI, clipboard handling, the toolbar / task filter, the system font picker,
or the config-path resolvers.

---

## Auto-retrying error tasks across restarts
aria2's `--input-file`/`--save-session` (`src/engine/sidecar.rs`) restore every
saved entry on startup and rewrite it every 5 s. When a task transitions to `Error` *without* being
paused, aria2's session write omits `pause=true`, so the next startup re-adds the same dead task →
it errors again → written again. The per-session `max-tries` / `retry-wait` settings
(`src/ui/settings/download.rs` max-tries / retry-wait fields) do **not** cap cross-restart retries — each engine lifetime gets
its own 5-tries budget.

To stop the loop, two complementary cleanups run on every spawn:

1. `strip_error_tasks_from_session` (`src/engine/session.rs`, called from `Sidecar::spawn` in `src/engine/sidecar.rs` right after
   the `session.txt` file is ensured to exist and *before* `--input-file` is passed to aria2) reads
   the DB's error-state GIDs via `crate::db::error_gids` (`src/storage/db.rs`) and rewrites
   `session.txt` to drop every download entry whose `gid=` is in that set — byte-preserving for the
   rest, so `pause=true`, the URI's trailing tab, blank-line separators and all other options are
   kept intact. After the rewrite aria2 never sees the dead task in the first place.

2. `prune_error_tasks_in_aria2` (`src/engine/sidecar.rs`, called from `Sidecar::spawn` after the
   WebSocket `Client` is connected and before `Ok(Sidecar { .. })` is returned) calls
   `aria2.tell_stopped(-1, 1000)` and runs `force_remove` + `remove_download_result` on every
   entry whose status is `error` — using aria2 itself as the source of truth for the cases the DB
   missed (e.g. the SQLite status may lag by up to ~1 s, or stay stuck at `waiting` if the previous
   process was killed mid-flush). After removal the GID is gone from aria2's session save, so
   subsequent `--input-file` replays do not resurrect it.

The two paths cover each other's blind spots: the DB strip is deterministic but only knows what the
SQLite row already says, while the RPC prune is authoritative but runs only once before
`--input-file`-restored tasks finish their first re-attempt — either alone leaves a gap the other
fills. Together the cross-restart retry loop is closed for every `Error`-state task the DB has
ever recorded, plus any error tasks the DB hadn't yet flushed when the previous process died.

The DB row is intentionally kept (the UI still shows the task as `Error`, so the user can
right-click → Delete or hit "重新下载", which issues a fresh `aria2.addUri` **reusing the original
GID** via `options.gid`).
Any failure in either prune path (DB read/parse glitch, RPC error, individual `force_remove` /
`remove_download_result` failure) logs `warn!` and is a no-op, so neither path can block engine
spawn.

## Top border as background progress
The non-maximized outer frame swaps the static 1px hairline for a 2px `iced::widget::canvas` gradient
bar whenever any of `engine_ui.update_check_in_flight`, `engine_ui.aria2_downloading`,
`app_update_in_flight`, `restart.engine_restart_in_progress`, `settings_ui.syncing_trackers` (BT
tracker sync), `settings_ui.syncing_bootstrap` (ED2K bootstrap sync), or an `aria2_status` stage
other than `ready` is true (`is_background_busy` in `src/app/mod.rs`; renderer in
`src/ui/border_bar.rs`). A terminal engine failure (`aria2_fetch_error.is_some()`) **does not**
drive the bar — the bar animates only while work is genuinely in progress; terminal degraded state
surfaces via the sticky error toast and the optional system notification instead.

The bar uses `theme::primary` and `theme::border_color` so it tracks theme changes for free. A
60 fps `BorderAnimTick` subscription (`src/app/subscriptions.rs`) is mounted **only while busy** — once all signals
clear it drops to `Subscription::none()`, so CPU returns to idle immediately. Maximized windows still
draw no border at all. Phase is derived from `crate::ui::animation::cycle` with `PERIOD = 1500 ms`;
the gradient itself is drawn at 2× window width and shifted left by `phase * width`, giving a
seamless left-to-right loop.

## Clipboard "Smart" webpage filter
`src/integration/clipboard_watch.rs::probe_url` + `apply_webpage_filter` issues a single HEAD/Range
request per **extension-less** http/https URL the user copies, using the configured proxy + UA with
a 5 s per-leg timeout (HEAD and the ranged-GET fallback are independent; worst-case ~10 s per URL).
Network failures collapse to `Ambiguous` (we keep the URL and offer it — better than silently
dropping a real download). Switching focus to the window no longer re-triggers the probe because
`last_clipboard_hash` is now updated on every clipboard read regardless of filter outcome
(`src/update/window.rs`).

Existing installs upgrade silently into `Smart`; users who don't want probing can switch to
`Off`/`Static` in Settings → Clipboard. Logging: every invocation emits an
`info!("clipboard: filter done", mode, kept, dropped, elapsed_ms)` summary; per-URL probes are at
`debug!`; timeouts at `warn!`. Raise verbosity with `RUST_LOG=remotrix=debug` (or `=trace`) when
troubleshooting "why was my clipboard dialog slow / empty".

## Clipboard link extraction rules
`src/integration/clipboard_watch.rs::extract_links` extracts links **line by line**, with two
modes per line:

- **Whole-line mode** — the trimmed line *starts* with a known scheme (`http://` `https://`
  `magnet:?` `ed2k://` `thunder://` `metalink://` `meta4://`, filtered by `ClipboardLinkTypes`;
  FTP was dropped because aria2-next 3.x does not provide it). The line is then split at every *subsequent* scheme occurrence, and
  each segment is one link. **Whitespace inside a segment belongs to the link**, so a file name
  with spaces (`/down/w ww`) survives. The segment ends at the first character that cannot be
  part of a URL: CJK text / CJK punctuation, `"` `<` `>`, or a `(` that starts a new word
  (prose such as `… /a.zip (mirror)`). A `(` glued to the file name (`Screens%20(NSFW)`) is
  part of the link.
- **Embedded mode** — any other line is scanned character by character; whitespace, quotes and
  CJK text separate links, so a link inside a sentence is still found.

`)` `]` `}` are **never** link terminators: RFC 3986 `pchar ⊃ sub-delims` allows them in a path
segment and real CDNs put them in file names. They used to be terminators
(`is_link_terminator`), which truncated every such URL at its first `)` — a regression
introduced in `0e280f5` when the parser moved from line-based to character-based scanning.
The same commit's `trim_trailing_punct` also stripped a trailing `)` unconditionally, so
`…/file(1)` lost its parenthesis; trailing brackets are now removed **only when they are not
matched** by an opening bracket inside the token (`trailing_closer_unmatched`).

Gotchas that follow from this:

- Losing the file extension also breaks the offline "is this a download?" check
  (`looks_like_download`), so the Smart webpage filter falls back to a HEAD probe instead of
  recognising the link statically.
- Losing the query string is worse than a wrong file name: signed CDN URLs
  (`?md5=…&expires=…&user_id=…`) are rejected by the server even when the path is correct.
- A line that starts with a link and continues with English prose is taken as one link
  ("one link per line"). The Add dialog shows the URL in an editable field, so the user can
  correct it; narrowing this would need a stop-word heuristic and is deliberately not done.
- `'` is still a terminator in embedded mode (but not in whole-line mode), and a magnet link
  whose `dn=` parameter contains raw spaces is still cut at the space — proper magnet links
  percent-encode it.

## Toolbar bulk actions are filter-scoped
The `All` / `Downloading` toolbar's `StartAll` / `PauseAll` / `DeleteAll` / `RemoveAllRecords`
handlers in `src/update/task.rs` no longer call aria2's `*All` RPC variants (which are truly global
and would nuke completed/failed tasks). They iterate `state.tasks` for `Active | Waiting | Paused`
gids and send per-gid `EngineCmd::Pause / Resume / Remove { delete_files }`, then call
`clear_specific_local` (`src/app/tasks.rs`) to remove only those gids from the local DB.

The `Completed` / `Failed` filter tabs only render Refresh + Sort + Clear Records — `StartAll` /
`PauseAll` / `DeleteAll` / `RemoveAllRecords` still short-circuit as a defence-in-depth against
message injection (extension API, clipboard, etc.). `ClearCompleted` (`Tr::ClearList` /
"清空记录") picks the predicate by filter: `Failed` → only `Error`, others → `Completed | Removed`.
**If the global aria2 `PauseAll` / `ResumeAll` / `RemoveAll` RPC ever needs to be wired up again, do
not bypass `task_filter` here.**

## No bundled CJK font
The binary does **not** embed a CJK fallback font (`fonts/HarmonyOS_Sans_SC_Regular.ttf` removed,
`src/main.rs` no longer `include_bytes!`s it). When `Settings.font_family` is empty (the picker
option 「系统默认」, or first launch with no config) `src/main.rs` resolves `effective_font_family`
transiently per boot via `src/ui/system_default_font::query()`, which calls the platform-native
API: Linux `fc-match -f "%{family}\n" sans-serif`, macOS `/usr/bin/defaults read -g
AppleSystemUIFont`, Windows `SystemParametersInfoW(SPI_GETNONCLIENTMETRICS).lfMessageFont` (via the
existing `windows` crate with the `Win32_UI_WindowsAndMessaging` feature).

The resolved name is **not** persisted to `settings.json`, so OS font changes (Linux fontconfig user
prefs, GNOME Tweaks, Windows control panel, macOS System Settings) take effect on next launch
without an app upgrade. `config::migrate_font_family` (`src/config/migrations.rs`) is only
responsible for the one-time legacy `"HarmonyOS Sans SC"` → `""` rewrite so upgrade users land on
the OS-following branch. Users who picked a specific family in the picker stay locked to that name
until they re-select 「系统默认」.

Linux and macOS `native_query` falls back to `font_autopick::pick_default_family`
(`system_fonts::find_for_system_locale`, locale-aware fontdb enumeration) when the OS-native path
fails; Windows has no fallback because `SPI_GETNONCLIENTMETRICS` is the source of truth. Linux on
minimal containers (e.g. `scmilinux`, Alpine, `debian:slim`) may not ship `fc-match`; the fallback
log line `fc-match not found on PATH; falling back to font_autopick` lets users trace it.

On a system without any installed sans-serif the chosen family may not cover CJK glyphs and tasks
render as `.notdef` (tofu); users can install `fonts-noto-cjk` or pick a CJK family in
Settings → Appearance → Font. Verify the binary shrank with
`strings target/release/remotrix | grep -c HarmonyOSSansSC` — should be 0 (was nonzero before this
change).

## Engine ready timing
`EngineReady` is emitted by `src/engine/runtime.rs::on_sidecar_ready` **after** the
boot-time `apply_global_options` completes (the `changeGlobalOption` spawned at
sidecar start-up). Tests must wait for `EngineReady` before sending
`ApplyAria2Options` or starting downloads that depend on global limits; applying
options earlier may be reverted by the boot apply. The integration harness
(`tests/common/mod.rs`) reflects this ordering and sends a single apply after
ready.

## Path overrides: `aria2/` and `logs/` nest under the effective app data dir
The effective path resolvers (`resolved_paths()` / `resolve_from_settings()` in
`src/config/paths.rs`) default `aria2` and `logs` to sub-directories of the *effective*
app data dir — i.e. the user `app_data_dir` override if set, otherwise the ProjectDirs
default. This means changing only 应用缓存目录 re-homes the aria2 binary/session cache and
the logs along with it; `migrate_paths` (`src/config/migrations.rs`) copies them over on
the next boot. An explicit `aria2_bin_dir` / `log_dir` override still wins over the nested
default. Path changes are staged as a pending change and only take effect after restart
via 保存并重启; the per-row 重置默认 restores the draft to the last-resolved value.

The aria2 sidecar is also spawned with `--state-dir=<aria2 dir>/state`, so aria2-next's
resume-state / BT bitfields stay inside the app data directory (honouring path overrides and
`$HOME` redirection in tests) instead of the global per-user state directory. Do not remove this
flag: without it `aria2-next` resolves state via the real home and e2e tests must wipe/mutate the
user's global state.

Gotcha: if the app data dir is placed on a `noexec` mount, the nested `aria2-next` binary
can no longer be executed. Point `aria2_bin_dir` at an exec-capable location as an escape
hatch.

## `remotrix://` OS custom URL scheme

The companion browser extension's popup "Open Application" button navigates to
`remotrix://open`. The URL is delivered to the desktop app by the OS handler
that each platform registers at first launch:

| Platform | Registration site | Effect |
|---|---|---|
| Linux   | `src/config/install.rs::install_desktop_file` rewrites `~/.local/share/applications/remotrix.desktop` with `MimeType=x-scheme-handler/<scheme>;` (one or more of `remotrix` / `magnet` / `ed2k`, depending on `Settings::url_schemes`) and `Exec="<exe>" %u`, then runs `xdg-mime default remotrix.desktop x-scheme-handler/<scheme>` for every enabled scheme. AppImage runtime ships its own entry, so the function no-ops there. All failures are `warn!`-logged and never block startup. | `xdg-open remotrix://open` (or `magnet:?xt=…`, `ed2k://…`) launches the binary with the URL as `argv[1]`. |
| Windows | `src/config/install.rs::apply_url_scheme_registration` (called from `apply_settings` in `src/app/actions.rs`) and the start-up `install_url_scheme` keep `HKCU\Software\Classes\<scheme>` in sync with `Settings::url_schemes`. For each enabled scheme it writes the URL-Protocol layout (`(Default) = URL:<Scheme>`, a **`URL Protocol` empty-string value**, `DefaultIcon\(Default) = "<exe>",1`, `shell\open\command\(Default) = "<exe>" "%1"`) via `RegCreateKeyExW` + `RegSetValueExW`. Disabled schemes whose root default value starts with `URL:` are removed via `RegDeleteKeyW` (leaf `DefaultIcon` first, then the `shell` subtree, then the root). Writes target HKCU so ordinary users do not need elevation; system-wide registration (HKLM) is left to installer-level flows. | `start remotrix://open` (or `magnet:`, `ed2k:`) launches the binary with the URL as `argv[1]`. |
| macOS   | Bundle `Info.plist` must declare `CFBundleURLTypes` with `CFBundleURLSchemes = ["remotrix"]`. The repo currently ships **no macOS bundle** (release pipeline is deb/AppImage/NSIS only); the exact fragment is committed at `assets/macos-info.plist.fragment.xml` for future packaging integration. | When `.app` packaging lands, LaunchServices routes the URL via the `kAEGetURL` AppleEvent. |

The CLI parser in `src/integration/url_handoff.rs` accepts
`magnet:?...`, `ed2k://...`, `thunder://...` (base64-decoded to the inner
`http(s)://` URL) and `remotrix://open?url=...` (percent-decoded, then
normalized with the same scheme check used by the extension API). Invalid or
unrelated arguments are ignored. Because `app-single-instance` only sends a
bare wake payload with no data, every invocation first appends its normalized
URLs as per-request files under `<app data dir>/url-handoff/`, then calls
`app_single_instance::notify_if_running` (`src/main.rs`). A secondary process
exits after waking the primary via `Message::ShowRequested`; the handler in
`src/update/misc.rs::handle_show_requested` consumes the handoff files and
opens the Add dialog with the URLs before delegating to
`handle_activate_window`, which calls `restore_window_from_tray`
(restoring any hidden-to-tray or autostart-hidden window) and chains
`iced::window::request_user_attention(..., Critical)` + `gain_focus`.
A first launch consumes its own handoff files during `app::init` and opens the
Add dialog; `hidden_start` / `hidden_to_tray` are disabled whenever pending or
actionable URLs exist, so the window appears even if
`start_hidden_on_autostart` is set. Handoff files are validated on read and
removed after consumption; write uses a temp file + rename so the primary
never reads a partial payload. Note `app-single-instance` still only wakes the
primary, so the file queue is the actual URL transport — do not replace it
with argv-on-the-primary assumptions.

`install_desktop_file`'s content-equality short-circuit auto-rewrites the
file the first time it sees the new `MimeType`/`%u` lines — users do not need
to delete `~/.local/share/applications/remotrix.desktop` manually. Existing
installs upgrade silently on the next boot.

**Gotchas:**

- **A value named `URL Protocol` is mandatory on Windows.** Win10 1809+ / Win11
  validate that marker before dispatching a custom scheme. A registration that
  has a correct `(Default) = URL:<Scheme>` **and** a correct
  `shell\open\command` but no `URL Protocol` value is treated as *no handler
  at all*: clicking the link pops "需要使用新应用以打开此 … 链接" (an
  "how do you want to open this?" chooser) and the binary never launches.
  Always verify with `reg query "HKCU\Software\Classes\<scheme>" /s` — the
  `URL Protocol` row must be present with an empty data column. `HKCR` is the
  merged HKCU+HKLM view and is the more reliable place to look.
- **`(Default)` text is intentionally kept as `URL:<Scheme>`, not
  `URL:<Scheme> Protocol`.** The exact string is the ownership marker
  `remove_windows_scheme` compares against so a foreign handler (e.g. `magnet`
  owned by qBittorrent) is never deleted. Changing the written text would make
  every pre-existing install fail the equality check and leave keys behind on
  disable.
- `xdg-mime` may be missing on minimal containers; the failure is logged at
  `warn!` and the URL handler simply won't be the system-wide default until
  the user (or distro) sets it. The desktop file's `MimeType` line is still
  written, so desktop-environment browsers that honour per-file MIME still
  resolve the scheme.
- macOS `.app` bundles receive URL handoff via AppleEvent, **not** via
  `argv`; the current `argv[1]` parser in `src/main.rs` will not see the URL
  until macOS bundle packaging + an `NSApplication` URL handler are wired up.
  This is tracked as out-of-scope of the current task; the plist fragment is
  pre-committed so the macOS side only needs packaging integration.
- `HKEY_CURRENT_USER\Software\Classes` writes are unprivileged and succeed
  for any signed-in user, so the registration is reliable in everyday use.
  Only certain enterprise policies (SRP / AppLocker) can still block the
  write, in which case `apply_url_scheme_registration` logs a `warn!` and
  the OS-handoff path is degraded (manual launch still works). System-wide
  registration under `HKEY_LOCAL_MACHINE\Software\Classes` is intentionally
  not done at runtime; if needed, the installer (NSIS) should drop the same
  keys there during install / upgrade.
- `apply_url_scheme_registration` only deletes scheme keys under HKCU whose
  default value matches the `URL:<scheme>` marker that this app wrote, so
  pointing `magnet` at qBittorrent (or any other handler) is preserved
  across Remotrix upgrades.

## Extension API `/add` uses a `save_dir` allow-list and forwards headers

The browser extension HTTP API (`src/integration/extension_api.rs`) is bound to
`127.0.0.1` and gated by a per-install `Bearer <secret>` (`settings.extension.secret`),
so the only reachable client is the locally-installed browser extension. `/add`
still forwards `referer` / `cookie` / `userAgent` / `requestHeaders` straight to
aria2, but optional `dir` / `path` values must resolve inside an allow-listed
directory: `settings.download_dir` (and its subdirectories) plus the extra
folders in `settings.extension.allowed_dirs` (Settings → Advanced → Browser
Takeover → Allowed directories). Paths are checked lexically and via
canonicalization so `..` escapes and symlink tricks are rejected. An outside,
relative or otherwise invalid path is ignored (with a `warn!` log) and the task
falls back to `settings.download_dir` / the Add dialog default instead of
failing the request. `dir` is a directory target; `path` is a file or
directory (existing directory → save dir, file or trailing-slash-missing path →
parent dir + basename as `out`); `dir` wins when both are present. For
`auto_submit = false`, `/add` opens the Add dialog with the accepted `dir` and
`out` prefilled.

Operator-visible side-effects:

- The task detail's "保存位置" mirrors the accepted path. If the extension posts
  `dir=/home/<user>/Pictures` and that folder is allow-listed, the task writes
  there; if it posts nothing or the path is rejected, the task falls back to
  `settings.download_dir`. The allow-list is deliberately enforced server-side
  (see `.kilo/plans/1790761084217-savedir-reconcile-plan.md`).
- The `/add` response echoes a `received` map (`dir`, `filename`, `referer`,
  `cookie`, `userAgent`, `requestHeaders: <n>`) so the extension can diagnose
  "I sent it, server dropped it" cases without log-diving. `received.dir` is
  `true` only when the posted path passed the allow-list.
- Tasks whose `dir` came from a sandboxed Save-As (Chromium / Firefox via
  XDG Document Portal → `/run/user/1000/doc/<id>/`) will fail with
  `Failed to open the file ... No such file or directory` because the portal
  mount is gone by the time aria2 writes. That is a browser-side limitation
  — Remotrix cannot resolve portal paths to durable directories. Self-built
  extension UX that lets the user pick a real folder is tracked separately in
  `.kilo/plans/1789268216072-extension-save-path.md`.
- `GET /ping` includes `"product": "remotrix"` so the extension can distinguish
  this app from other protocol-compatible servers. Invalid/undecodable
  `thunder://` payloads are rejected with `400` + `unsupported URL scheme`,
  matching the decoded-URL contract rather than forwarding raw thunder links.
- CDN hotlink-protected assets (Referer / Cookie / Signed-URL) need the
  extension to forward the relevant headers; otherwise aria2's request gets
  403/302 and the task ends in `error`. When that happens the GUI now shows
  a toast containing the aria2 `error_code` / `error_message`, so the
  diagnostic no longer lives only in the system notification / engine log.
- The "added from browser" **system notification deliberately carries no file
  name**. `EngineEvent::Added` derives its `name` from the URL basename (until
  aria2's first `tellStatus` replaces it with the real `files[0].path` name), so
  download endpoints whose last path segment is a UUID / `download` would put
  that placeholder in the OS notification, where it cannot be corrected after
  the fact. The in-app toast keeps showing the name (transient, and the task
  card refreshes within a tick); the notification only says the download
  started. Do not "fix" this by re-adding `{ $name }` to `download-added`.

## Multi-line text boxes need `Wrapping::WordOrGlyph`
The multi-line editors (Add dialog URL box, Settings → Network → User-Agent, Settings → BT →
Tracker list) are `iced::widget::text_editor` widgets. iced's default wrapping strategy is
`Wrapping::Word` (`iced_core::text::Wrapping`), which only breaks at **word** boundaries — a single
token wider than the widget (a long URL, a magnet link, a tracker address) is *not* split and
overflows horizontally instead of wrapping. The underlying cosmic-text `Wrap::Word` path
(`cosmic-text/src/shape.rs`) only falls back to glyph-level breaking for `Wrap::Glyph` /
`Wrap::WordOrGlyph`.

Every `text_editor` in this repo therefore sets `.wrapping(Wrapping::WordOrGlyph)`:

- `theme::editor_layout()` (`src/ui/color/theme/mod.rs`) — shared helper used by `labeled_editor`
  (`src/ui/settings/mod.rs`), which covers the User-Agent and BT Tracker boxes.
- The Add dialog URL box (`src/ui/add_dialog.rs`) — it does **not** go through `editor_layout()`
  because it uses its own `PADDING_EDITOR` / `FONT_BODY` metrics, so it sets the wrapping inline.

Gotcha: `TextEditor::width()` takes `impl Into<Pixels>`, **not** `Length` — passing
`Length::Fill` fails to compile. The editor's default width is already `Length::Fill`.

If a new multi-line box is added, route it through `theme::editor_layout()` or set `.wrapping(..)`
explicitly, otherwise long URLs will overflow again.

## Anchored popovers toggle via their anchor button only when closed
The speed-limit / shutdown / custom-color popovers (`src/ui/components/popover.rs`) are
`Length::Fill` layers above the UI. Clicking their anchor button while open fires both the
popover's outside-click close AND the button's toggle, which net close-then-reopen and make
the button unable to close it. The anchor buttons are therefore made inert (`on_press = None`)
while their popover is open (`src/ui/components/speed_hud.rs`, `src/ui/sidebar.rs`,
`src/ui/settings/general.rs`); closing is handled by the popover's outside-click handler. Keep
this contract: an open popover's anchor button must not publish a toggle. The right-click context
menu has no persistent anchor button and is unaffected.

## Window drag on touch screens has to bypass `window::drag`
The custom title bar (`src/ui/title_bar.rs`) suppresses OS decorations, so dragging it goes through
`WindowMsg::DragWindow` → `iced::window::drag` → `winit::Window::drag_window()`. That winit call is
mouse-only on every backend: Windows posts `WM_NCLBUTTONDOWN(HTCAPTION)` and lets the system modal
loop track the mouse (`ReleaseCapture` + `GetKeyState(VK_LBUTTON)`), Wayland reuses the last
**pointer** button serial (`// TODO handle touch serials`), X11 grabs the virtual core pointer.
winit also registers the window for touch input (`RegisterTouchWindow`), so Windows never promotes
touch to legacy mouse messages, while `iced_widget::mouse_area` maps `Touch::FingerPressed` onto the
same `on_press` callback as a left click — the press fires, the drag does nothing.

Title bar hit areas therefore use `components::drag_area::DragArea`
(`src/ui/components/drag_area.rs`): left button presses still publish `DragWindow` (native drag keeps
Aero Snap and double-click/maximize), while touch presses are tracked by finger id and turned into
`TouchDragStart/Move/End`. The app then moves the window itself with `window::move_to`, using
incremental finger deltas (`advance_origin` in `src/update/window.rs`). Deltas are mandatory: the
finger's client position is measured against the window we keep moving, so "start position + total
delta" arithmetic oscillates instead of following the finger. `TouchDragRestore` first restores a
maximized window and re-centres it under the finger.

Constraints to keep in mind:
- Wayland offers no way to move a window programmatically (`window::Action::Move` is unsupported), so
  `TouchDragStart` is ignored when `state.window.wayland` is true. Fixing it needs upstream winit
  touch serials.
- The resize frame (`src/ui/resize_frame.rs`) still calls `window::drag_resize`, which is just as
  mouse-only; touch resize is not implemented.
- Do not go back to `mouse_area` for the title bar: it cannot tell a finger from a mouse button, and
  a touch-initiated native drag may latch winit's internal `dragging` flag.

## Toast action buttons: `Toast.actions` is a list, and the card truncates its message
`Toast` (`src/ui/components/toast.rs`) carries `actions: Vec<(ToastAction, String)>` — a **list**,
not a single optional action. `Toast::action(..)` *appends*; calling it twice renders two buttons.
`ToastMsg::ToastActionPressed(u64, usize)` therefore carries the toast id **and** the action
index, and the handler (`src/update/misc.rs`) looks the action up by index — it must not assume
`actions[0]`.

The first action renders with `button::primary()`, the rest with `button::secondary()` so a
multi-button toast does not show two competing filled buttons. `theme::style::button::primary()`
and `::secondary()` return **distinct opaque types** (`impl Fn(..)`), so they cannot be
selected through an `if`/`else` on the style value — build the whole `button(..)` inside each
branch instead.

The card is a single row (icon + message + buttons + close) and has **one** width cap:
`CARD_MAX_WIDTH` (440 px, padding included). The card still shrinks to its content, and the
message is the only flexible part — it takes whatever the icon and the trailing controls left
over and is rendered through `truncated_text` (ellipsis) with a tooltip that carries the full
text, so a long file name in "下载完成：{name}" cannot push the card past the cap.

The layout is **not** a plain `row![..]`, it goes through the private `ToastBody` widget
(`src/ui/components/toast.rs`) because iced cannot express this with stock widgets:

- The card is a `Length::Shrink` container. `Limits::width(Shrink)` sets `compression.width =
  true` on the whole subtree (`iced_core/src/layout/limits.rs`), and a compressed `Length::Fill`
  resolves to the *intrinsic* width instead of the leftover space
  (`Limits::resolve`) while iced's flex skips its third pass, which is the one that hands the
  remaining space to the fluid child (`iced_core/src/layout/flex.rs`).
- With compression on, the flex first pass measures the row children **in order**. A `Fill`
  message sitting before the buttons takes the whole width and squeezes them — measured on a
  real toast card the buttons dropped from 188 px to 29 px, i.e. they stop being usable. That is
  why a message cap on its own (the old `MSG_MAX_WIDTH = 140`) produced a different card width
  with and without buttons.

`ToastBody` therefore measures in two passes: it lays out the leading icon and the trailing
controls first, then gives the message exactly the remaining budget with
`Limits::with_compression(.., Size::new(true, false))` so the message still hugs a short text and
only truncates when it has to. Card geometry lives in `CARD_MAX_WIDTH` /
`CARD_CONTENT_MAX_WIDTH` (440 minus the card padding) at the top of
`src/ui/components/toast.rs`; adjust both together. `message_budget` is the pure helper that
computes the leftover width and is covered by unit tests.

The download-complete toast carries "打开" (`OpenFile` → `Message::OpenFile`) and "在文件夹中显示"
(`RevealDir` → `Message::RevealDir`) — the same semantics as the system notification buttons, which
use `notify::NotifyAction::OpenFile` / `::RevealDir`. The notification's "定位" label was renamed to
"在文件夹中显示" (`Tr::ShowInFolder`) to match the wording already used by the task-card toolbar and
the path picker. The toast still auto-dismisses after 4 s (hovering pauses the countdown), and
because `ToastManager::push` evicts same-position/same-group toasts that have a `close_after`,
only the most recent completion toast stays actionable.

## `sync_done` gates ghost-task reconciliation, NOT download notifications
`state.tracking.sync_done` exists for one purpose: the startup sync of pre-existing aria2 state
finished, so the UI may re-submit tasks that the DB knows about but aria2 lost
(`EngineEvent::SyncComplete` → `src/update/engine.rs`). It was **never** a "the app is ready to
notify" signal, yet it was used as one from commit `e4c1fbc` onward, and `db846fd` moved the gate
from the notification call down to the toast call and added a branch that swallowed the completion
silently:

```rust
} else if !state.tracking.sync_done {
    state.tracking.completion_toasted.insert(gid.clone());   // marked, never notified
}
```

Because `SyncComplete` was only sent when `sync_existing_tasks` returned `Ok`, a single failed RPC
(`fetch_all_tasks_strict` fails if any of `tell_active` / `tell_waiting` / `tell_stopped` fails) left
`sync_done == false` **forever** — every later download lost its completion toast *and* its system
notification until the app was restarted. Keep `sync_done` for reconciliation; do not gate
notifications on it.

Two independent races fed the same failure:

- `EngineReady` and `SyncComplete` were emitted from two separate `tokio::spawn` tasks with no
  ordering guarantee. `EngineReady` sets `sync_done = false` and `SyncComplete` sets it to `true`,
  so a late `EngineReady` undid an earlier `SyncComplete` (and vice versa). They are now emitted
  from **one** task in a fixed order — `EngineReady` first, then the sync, then `SyncComplete` — and
  `SyncComplete` is sent unconditionally (a failed sync means "nothing to reconcile", not "still
  reconciling").
- The completion was detected via `is_download_complete` (which includes `active` + `is_seeding`),
  so a seeding BitTorrent task — aria2 reports `active` for the whole seeding window and never
  reports `complete` — was judged "not complete" forever and the `completion_toasted` flag could
  never be cleared. The transition is still detected with `is_download_complete`, but the flag is
  now cleared by a session-scoped rule instead of a global one.

## Download-completion notices are scoped to the current session
`TaskTracking.session_gids` holds the gids the user started **in this session**. Only those raise
the "download complete" toast and system notification; a task surfaced by the startup sync of
pre-existing aria2 state is skipped so a restart does not replay a flood of stale notices.

`EngineEvent::Added` carries `from_sync: bool` to make that distinction at the source:

| `from_sync` | Emitted by | Session task? |
|---|---|---|
| `true` | `sync_existing_tasks` (startup sync), `poll_loop` slow scan, `EngineCmd::ReaddTask` (ghost re-add) | no |
| `false` | `add_download_internal` (add dialog / browser extension), `add_torrent_and_emit`, `add_metalink_and_emit`, `EngineCmd::Redownload` | yes |

Do not infer this from "is the gid already in `state.tasks`" — a re-download reuses the original gid
and the task is already known, so `TaskMsg::RedownloadTask` tags `session_gids` explicitly.

`poll_loop` and `sync_existing_tasks` keep separate `seen` sets, so the same gid can produce two
`Added` events (one per path). That is harmless, but it means "the first `Added` for this gid" is
not a reliable signal — use the `from_sync` flag, which is set per emitting path.

The completion transition is judged by `is_download_complete` (not the raw `status` string): aria2
keeps reporting `active` for a seeding BitTorrent task, so keying on `status == "complete"` alone
would delay the notice until seeding stops. The `shutdown.after_complete` check still runs for
non-session tasks — only the *notices* are session-scoped.

## Re-download reuses the task's rename and advanced options
"重新下载" (`TaskMsg::RedownloadTask` → `EngineCmd::Redownload`) re-issues the task **with the
original GID** (`options.gid = Some(gid)`), after `remove_download_result` drops the finished
result. The command now carries a `TaskAdvancedOptions` bag so the re-download reuses what the
user configured for the task:

- `out` (the Add dialog's "重命名") — the explicit rename wins. If the task has no rename, the
  file name produced by the **previous** download is reused (e.g. a server-driven
  `Content-Disposition` name). The fallback only applies to single-file, non-BitTorrent tasks:
  BT (`info_hash.is_some()`), magnet URLs and the `[METADATA]` / `magnet:` / gid placeholder
  names are rejected, because aria2's `out` is meaningless for them and a placeholder would
  otherwise be written to disk as a file name.
- User-Agent / HTTP basic auth / Referer / Cookie / proxy — copied verbatim, so a
  referer-protected site can be re-downloaded.

Consequences to keep in mind:

- The output file name is **not** overwritten. `auto_file_renaming` stays `true` and
  `allow_overwrite` is untouched, so an existing `custom.zip` becomes `custom.1.zip` — the same
  behaviour a non-renamed task has always had (aria2 inserts the counter *before* the extension).
- The rename survives restarts: `out` is a real column in the `tasks` table (added through the
  existing `ALTER TABLE` migration loop) and is loaded back into `TaskAdvancedOptions.out`.
- The resolved name is **pinned** on the first re-download (`Db::update_out` + the in-memory
  `advanced.out`), so repeated re-downloads produce `foo.1.zip`, `foo.2.zip` instead of drifting
  to `foo.1.1.zip`.
- The details panel has no rename field, so `TaskAdvancedApplied` merges an empty `out` from the
  panel with the task's existing `out` instead of wiping it. The panel still never sends `out` to
  aria2, so a running task's file name cannot be changed from the UI.
- `is_safe_out` (in `src/core/task.rs`) is applied on the re-download path only. The Add dialog
  keeps its historic behaviour of forwarding the raw "重命名" value, so a value that is accepted
  when creating a task may be dropped when re-downloading — deliberate, since the re-download
  value can come from a server-provided file name.

## Windows tray watchdog must be a hidden top-level window on its own thread
The Explorer-restart recovery path (`src/platform/tray_watchdog.rs`) listens for the
`TaskbarCreated` broadcast and asks the UI to recreate the `ldtray` tray. Two Win32 details are
mandatory:

- The watchdog window must **not** use `HWND_MESSAGE`: message-only windows do not receive
  `HWND_BROADCAST` messages such as `TaskbarCreated`. It is created as a hidden top-level window
  (`WS_EX_TOOLWINDOW`, no `WS_VISIBLE`, null parent).
- The window must be created **inside the watchdog thread** that owns the `GetMessage` loop.
  Creating it on the iced/main thread puts its message queue on the main thread (while the watchdog
  thread blocks on an empty queue) and makes `PostMessage(hwnd, WM_QUIT)` on shutdown post to the
  wrong queue. The watchdog thread sends the created `HWND` back to the caller so `stop()` can post
  `WM_QUIT` and join cleanly.

After `WatchdogReaddRequested`, `TrayManager::recreate` builds a fresh `ldtray` tray; because
`ldtray` starts lazily in its pump thread, the UI schedules `WatchdogRetry` health checks (via
`TrayManager::is_alive`) and retries the recreate up to a few times if Explorer was not ready yet.

## Hidden-to-tray mode pauses UI work
`WindowState.hidden_to_tray` is not only a close-flow flag: while it is true, `app::view` returns an
empty `Space` (so Iced does not rebuild the full task list/settings tree on background events), and
`app::subscription` drops non-essential timers (`PersistWindowGeometry`, details refresh, toast /
scroll / border / theme animation ticks) while keeping engine/wake/tray/extension streams,
background update checks, tracker/ED2K sync, speed-limit deadlines and shutdown timers alive. The
DB dirty flush drops from 1 s to 5 s instead of stopping completely.

`hide_to_tray` flushes dirty rows, finalizes pending removals, clears `progress_anim` / `card_anim`,
transient toasts, hover/context-menu state and the `Fluent` lookup cache, then refreshes the tray.
When a window gains focus while `hidden_to_tray` is set (the Wayland minimize-restore path can do
this without going through the tray menu), `WindowMsg::WindowFocused` clears the flag and refreshes
the tray so the full view is rendered again.

Note: this reduces hidden CPU and some widget-cache memory, but Iced/WGPU still keeps the hidden
window surface/renderer/device alive; a real background memory drop would require closing/recreating
the window or choosing a lighter renderer.

## Advanced-option edits merge Cookie without dropping other headers
Saving the details panel's Advanced tab (`EngineCmd::ChangeTaskAdvanced` in
`src/engine/commands.rs`) first calls `getOption` to read the task's current `header` array, then
`TaskAdvancedOptions::apply_change` removes every `Cookie:` entry (case-insensitive) and appends
one fresh `Cookie: <value>` when the field is non-empty. Non-Cookie entries (e.g. browser-extension
`requestHeaders`) are preserved verbatim, and the `header` key is always sent in `changeOption` —
including as an empty array when Cookie is cleared — otherwise aria2 would keep the old header.
`cookie_from_get_option` joins all `Cookie:` entries (with `; `) instead of returning only the
first line. Do not go back to sending only a Cookie header from `apply_change`; that wipes
extension headers and cannot clear a cookie.
