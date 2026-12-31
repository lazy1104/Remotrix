# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] - 2026-12-31

### Changed

- 系统通过 `magnet:` / `ed2k://` / `thunder://` / `remotrix://open?url=...` 唤起 Remotrix 时，不再只是唤醒窗口，而是解析链接并自动打开「新建下载」对话框填入 URL（重复启动通过应用数据目录下的交接文件传参；`thunder://` 会先解码为真实 HTTP(S) 地址）。
- 浏览器扩展 API 的 `/ping` 响应新增 `product: "remotrix"`，便于扩展识别当前连接的应用。
- 浏览器扩展 `/add` 的保存路径改为白名单限制：默认仅允许下载目录及其子目录，可在设置 → 高级 → 浏览器接管中额外添加允许目录；超出白名单或无效路径会安全回落到默认下载目录，且写入对话框时会正确应用目录与输出文件名。

### Fixed

- 修复设置 → 通用页的应用更新下载进度不显示的问题：应用更新下载期间现在实时展示已下载/总大小，并正确处理下载结束时的 EOF 标记，不再出现异常大的 MB 数值。
- 修复无效的 `thunder://` 链接会被原样交给下载引擎的问题：剪贴板、浏览器扩展和系统链接唤起统一解码 thunder 链接，无法解码或解码后不是 HTTP(S) 的链接会被拒绝。

## [0.6.0-beta.8] - 2026-12-28

### Added

- 新增 aria2-next 上游契约测试（`tests/aria2_contract.rs`）：用本机模拟 WebSocket JSON-RPC 服务喂入 3.x 代表性 `tellStatus`/`tellActive` 响应（含 BT `announceList`）以捕获严格反序列化漂移，并校验 `Settings::to_aria2_task_options()` 的全部选项键与维护的允许列表一致。
- 新增 CI 工作流（`.github/workflows/ci.yml`）：自动执行格式检查、Clippy、全量测试，并在校验上游 SHA-256 后使用固定版本 `aria2-next 3.1.5` 运行真实下载回归套件。

### Changed

- aria2-next 侧车的状态目录改为应用数据目录下的 `aria2/state`（`--state-dir`），不再写入全局用户状态目录；同时启用此前因会话回放、超时重试与本地 BT 造种问题而跳过的 6 个端到端测试，下载回归覆盖率不再留空。
- 降低隐藏到托盘后的资源占用：隐藏时暂停非必要订阅（窗口几何持久化、详情刷新、toast/滚动/边框/主题动画 tick），跳过 UI 构建，并清理临时动画与 toast 等缓存；数据库进度仍按较低频率落盘。
- 降低引擎轮询开销：`poll_loop` 不再额外请求 `getGlobalStat`，改由活动任务速度汇总（变化时才上报）；10 秒慢扫描复用最近一次活动任务快照，并在空闲时降频到 30 秒，减少空闲与多任务时的 RPC 往返。

### Fixed

- 修复应用更新时「正在下载更新…」toast 在下载完成后不会消失、与「准备更新」toast 同时残留的问题：现在记录下载中 toast 的 id，并在更新就绪、失败或重新开始时主动关闭它。
- 修复 Windows 资源管理器重启后系统托盘图标不再恢复的问题：托盘守护窗口从收不到 `TaskbarCreated` 广播的 message-only 窗口（`HWND_MESSAGE`）改为隐藏的顶层窗口，并移到守护线程自身创建与泵消息，确保 Explorer 重启后能收到广播并重建托盘；重建后还会做健康检查，失败时自动重试数次。
- 修复 aria2-next 3.x 部分 `tellStatus` 响应省略已废弃字段（如 `pieceLength`/`numPieces`）时解析失败、导致进度轮询与启动同步中断的问题：在 `vendor/aria2-ws` 为响应结构补充缺省值，并用模拟 WebSocket 契约测试锁定 3.x 代表性响应。
- 修复 aria2-next 全局选项下发被单个未知选项整体打断的问题：启动时读取并记录引擎版本与启用特性，按能力过滤不支持的选项；`changeGlobalOption` 遇到 `Unknown option` 时自动剔除该键重试并缓存，其余限速、代理等全局设置不会再丢失，部分失败会在界面提示。
- 修复 aria2-next 待更新二进制校验通过但无法运行时替换掉可用版本的问题：应用待更新前先执行 `--version` 冒烟校验（5 秒超时），失败则保留当前版本并清理损坏的暂存文件；成功替换时保留旧二进制，新版本启动失败会自动回滚到上一可用版本。
- 修复 aria2-next 3.x 下「仅获取 BT 元数据」模式会静默下载完整种子内容的问题：按引擎版本切换策略，旧版继续使用 `bt-metadata-only` / `bt-save-metadata`，3.x 改用 `pause-metadata` 让内容下载保持暂停；并补充对应单测。
- 移除 aria2-next 3.x 已不支持的 FTP 链接识别与浏览器接管协议放行：剪贴板不再识别 `ftp://`，扩展 API 拒绝 FTP URL，设置页移除 FTP 链接类型选项，旧配置中的该字段会被安全忽略。
- 恢复 ED2K 搜索界面并修正与 aria2-next 3.x 的 `ed2kSearch` 选项契约：只发送搜索参数（`fileType` / `minSourceCount` / `timeout` 等白名单字段），超时同时用于 RPC 与轮询截止；bootstrap 服务器/节点列表继续通过引擎启动参数传入，不再注入搜索 RPC。
- 修复详情面板编辑高级选项时丢失浏览器扩展自定义请求头、且清空 Cookie 无法真正移除旧 Cookie 的问题：保存前读取当前 header 列表，仅替换其中的 Cookie 条目并保留其余 headers；清空 Cookie 会发送空 header 数组，回读时合并所有 Cookie 行。
- 清理与真实行为不一致或无引用的界面文案：修正扩展密钥提示（留空不会关闭鉴权，而是自动生成并持久化），移除过期的「应用自动更新暂不可用」等未使用文案。

## [0.6.0-beta.7] - 2026-12-28

### Changed

- 降低空闲时的资源占用：不再每 100 毫秒唤醒一次界面，鼠标移动也不再触发整页重绘；剪贴板识别会复用 HTTP 客户端连接，减少重复握手开销。
- 增强本地配置与扩展接口的安全性：浏览器扩展 API 改为在内存中缓存配置与密钥并做常量时间比对，不再每次请求都读取磁盘；配置文件（含扩展密钥、Cookie 与代理密码）在类 Unix 系统上以仅当前用户可读写的权限保存。
- 优化任务列表渲染：筛选、排序、搜索与侧栏计数改为缓存，列表改为按可视区域虚拟渲染（只构建可见卡片），并为界面文案查询增加缓存，大量任务时滚动与交互更流畅。
- 优化数据库与进度更新开销：引擎端跳过内容未变化的重复进度事件，界面端按任务合并积压的进度事件；进度落盘复用预编译语句并跳过未变化行，清空记录改为单事务批量删除，减少大量任务时的磁盘写入与界面干扰。
- 改进内部结构与异常稳定性：拆分应用状态、引擎与主题样式的大文件为按职责划分的子模块，并清理生产代码中的硬性 `unwrap`/`expect`（锁毒化、布局缺失、系统关机与更新目标路径等改为降级处理），减少异常场景下的崩溃风险。

## [0.6.0-beta.6] - 2026-11-29

### Changed

- 浏览器接管添加任务的系统通知不再显示文件名：此前通知正文用的是从下载链接推导出的名字，遇到链接末段是 UUID 的下载站会显示一串 UUID（任务列表随后会显示响应头里的真实文件名）。现在通知只提示下载已开始，文件名以任务列表为准。

### Fixed

- 修复触摸屏（Surface 等）上无法拖动窗口的问题：此前标题栏拖拽走的是系统「按住左键拖动窗口」这一接口，手指按下虽然能触发，但该接口只跟随鼠标，窗口完全不动（也会让随后的一次鼠标拖拽失灵）。现在触摸按下改由应用按手指位移移动窗口，鼠标拖拽仍走系统原生路径（保留窗口贴靠与双击最大化），最大化时用触摸拖动会先把窗口还原并放到手指下方。Wayland 下系统不允许应用自行移动窗口，该路径仍然失效（已在 `docs/07-behavior-gotchas.md` 记录）。

## [0.6.0-beta.5] - 2026-10-26

### Added

- 下载完成的应用内 toast 新增「打开」与「在文件夹中显示」两个动作按钮:前者用系统默认程序打开下载文件,后者打开下载所在目录,行为与系统通知完全一致。
- 系统通知上的「定位」按钮改名为「在文件夹中显示」,与应用内任务卡片工具栏的既有措辞统一。

### Changed

- 依赖升级:浏览器接管 API 的 HTTP 框架 `salvo` 升到 1.0(端点 API 无变化),测试用 `rand` 升到 0.10,另有一批兼容范围内的依赖补丁版本更新;不改变用户可见行为。

### Fixed

- 修复「重新下载」丢失重命名与高级选项的问题:此前重新下载只带 URL 与保存目录,新建任务时填的「重命名」文件名以及 User-Agent / Referer / Cookie / 代理全部丢失,下载结果会退回按链接推导的文件名,需要防盗链的站点更是必然失败。现在重新下载会复用该任务的重命名文件名与高级选项;没有填过重命名时,会沿用上一次下载实际得到的文件名(仅限单文件、非 BT / 磁力任务)。目标文件已存在时沿用 aria2 原有行为,生成 `custom.1.zip` 并保留原文件。重命名会跨重启保留(本地任务库新增 `out` 列并自动迁移,老库升级后无需手动处理),在详情面板里修改并「应用」高级选项也不会再把它清空。
- 修复应用内提示卡片宽度上限不一致的问题:此前带动作按钮的提示会比不带按钮的提示更宽,两者上限不同;而且文字过长时会把后面的按钮挤没。现在整个提示共用同一个最大宽度,短文字仍然按内容收缩,长文字自动截断成省略号(鼠标悬停仍可查看全文),动作按钮与关闭按钮始终完整可见。
- 修复下载完成后应用内 toast 与系统通知都不弹的问题:此前完成通知被「引擎启动同步已完成」这一内部状态卡住,一次 RPC 失败就会让该状态永久停在中途,此后所有下载的完成通知全部失效。现在改为按「任务是否在本次会话中由用户发起」判定,会话内新建的任务下载完成即弹 toast 与系统通知,重启应用时从上次会话同步过来的历史任务不再误弹。
- 修复引擎启动时同步失败会导致后续所有下载都收不到完成通知的问题:启动同步与「引擎就绪」现在在同一个任务里按固定顺序发出,同步即使失败也会正常结束,不会再把应用卡在「一直在同步中」的状态。
- 修复「引擎已就绪」提示早于全局下载选项生效的问题:此前引擎一连上就立即广播就绪,用户设置的全局选项(如全局速度限制、默认 User-Agent 等)可能还没下发就被后续任务抢跑覆盖;现在改为等全局选项应用完成后再宣布就绪。
- 多行文本框现在会正确自动换行:此前 iced `text_editor` 的默认换行策略是「按单词换行」,遇到单个比输入框还宽的词(典型就是长 URL、磁力链接、BT Tracker 地址)不会从中间断开,导致内容横向溢出、被裁切。现在改为「按单词换行,放不下时回退到按字符换行」,受影响的「新建任务 → URL」「设置 → 网络 → User-Agent」「设置 → BT → Tracker 列表」三处均已修复。
- 剪贴板识别下载链接时不再把链接截断:此前 `)` `]` `}` 被当作链接终止符,导致文件名带括号的链接(例如 Nexus CDN 的 `…Screens%20(NSFW)%20….7z?md5=…&expires=…`)只识别出前半段,扩展名与 `md5`/`expires` 签名参数一起丢失、下载必然 404。现在括号、方括号、撇号与文件名中的空格都会原样保留;剪贴板内容改为**按行判断**,整行以链接开头即整行取用(直到下一个链接),行内夹在正文中的链接仍按空白切分。顺带修复了 IPv6 字面量主机(`http://[::1]:8080/f.zip`)被截成 `http://[::1` 的问题。
- 修复 Windows 上 `remotrix://` / `magnet:` / `ed2k:` 点击后提示「需要使用新应用以打开此链接」、应用根本不被调起的问题:协议注册补写 Windows 10 1809+ / Win11 派发协议时强制校验的 `URL Protocol` 空值标记,并新增 `DefaultIcon` 图标键;取消勾选注册时同步清理 `DefaultIcon`,避免注册表残留导致删不掉根键。三个协议此前共用同一处注册逻辑,均受影响,现已一并修复。

## [0.6.0-beta.4] - 2026-10-14

### Added

- 高级设置新增「默认程序」分组,提供 `remotrix://` / `magnet:` / `ed2k://` 三个独立开关(分别显示为 `remotrix链接` / `磁力链接` / `ed2k链接`);Apply 后立即重写 Linux 用户级 `.desktop`(`MimeType=`)与 Windows `HKCU\Software\Classes\<scheme>`,并跑 `xdg-mime default`;默认全部关闭。`thunder://` / `ftp://` 暂未纳入(thunder 需 base64 解码,ftp 不是 OS URL handler)。
- 扩展 API:`GET /ping` 响应新增 `remotrixProtocol: bool` 字段,同步「默认程序 → `remotrix链接`」开关状态,让浏览器拓展判断走 `remotrix://` 协议还是 fallback。新增 `GET /wake`(同样需 `Authorization: Bearer <密钥>` 鉴权):通过 `extension_msg_tx` 通道发送 `Message::ShowRequested`,复用既有的「恢复窗口 + 抬升聚焦」逻辑(同时覆盖托盘隐藏 / autostart-hidden 启动 / 可见被遮挡;`window.closing` 早退),仅作用于运行中实例——未运行时返回 `connection refused`,不会启动新进程。`thunder://` / `ftp://` 不在协议注册范围内,仍走 HTTP `/add`。

### Fixed

- Windows 上 `remotrix://` 协议注册从 `HKEY_CLASSES_ROOT` 降级到 `HKEY_CURRENT_USER\Software\Classes\remotrix\shell\open\command`，普通用户首次启动即生效，不再依赖管理员权限；`start remotrix://open` 在普通用户上下文下能稳定调起应用。
- Linux 写入用户级 `.desktop` 时同步修正文件权限为 `0755`,并在 `MimeType=` 变更后调用 `update-desktop-database`,避免 GNOME / KDE 上协议 handler 注册后桌面数据库不同步导致关联不刷新。

## [0.6.0-beta.3] - 2026-10-01

### Fixed

- 浏览器接管、添加对话框与「编辑高级选项」中携带 Cookie 的任务不再因 aria2 报 `Unknown option: cookie` 而整批添加失败：Cookie 现通过 aria2 的 `header: Cookie: …` 下发，详情面板的 Cookie 字段也能正确从 `header` 回读。
- 失败任务不再跨重启被 aria2 会话缓存复活并反复触发 `download failed` 警告：启动时先按 DB 中 `status='error'` 的 GID 把对应条目从 `session.txt` 中剔除，再交给 `--input-file`，与既有的 RPC `tell_stopped` 兜底清理互补。
- 浏览器插件（motrix-next-extension 兼容协议）提交下载时扩展端传入的保存路径会被原样作为该任务的 `save_dir`：`POST /add` 现接受可选 `dir`（或 `path`）字段，目录作为 `save_dir`、完整文件路径自动拆分为父目录 + `out`，未传入时仍回退到 `settings.download_dir`；`referer` / `cookie` / `userAgent` / `requestHeaders` 继续走既有链路透传给 aria2。响应里新增 `received` 回显，让扩展可即时确认服务端是否真收到这些字段（便于排查 CDN 防盗链）。
- 任务进入 `error` 状态时，aria2 的 `error_code` / `error_message` 会同步在应用内 toast 上展示（之前仅在系统通知中），CDN 防盗链 / Referer 缺失导致的下载失败可直接在 UI 看到原因。

### Changed

- 浏览器接管 API 改为强制密钥鉴权：未配置时自动生成随机密钥并持久化，**所有接口（`/ping`、`/stat`、`/add`、`/pause-all`、`/resume-all`）** 均要求 `Authorization: Bearer <密钥>`。已升级用户需在设置 → 高级 → 浏览器接管查看新密钥并更新浏览器扩展配置；浏览器扩展 "checkConnection" 在未配置密钥时会直接失败，避免显示虚假的"连接成功"。

## [0.6.0-beta.2] - 2026-09-30

### Added

- 支持 `remotrix://` 自定义协议：配套扩展「打开应用」按钮可从 OS 调起桌面窗口——关闭时启动并显示窗口、运行中（含托盘隐藏与 autostart-hidden 启动态）聚焦已有窗口。Linux 在用户级 `.desktop` 写入 `MimeType=x-scheme-handler/remotrix;` 与 `Exec="<exe>" %u`，并 `xdg-mime default` 注册为协议处理器；Windows 在 `HKEY_CLASSES_ROOT\remotrix\shell\open\command` 写入 `"<exe>" "%1"`；macOS 由未来的 `.app` 打包注入 `CFBundleURLTypes`（片段见 `assets/macos-info.plist.fragment.xml`，当前 release 流水线不产 macOS 包）。运行中实例走现有 `notify_if_running → Message::ShowRequested` → `handle_activate_window`，将窗口恢复并抬升聚焦。

### Fixed

- 任务列表行内的「重新下载」「在文件夹中显示」「复制链接」按钮在不可用时（无来源 URL / 无保存目录）图标改为更弱的灰色，与可点击状态明显区分，避免误以为是 bug。
- 修复安装 deb 后在 GNOME 中应用无图标、显示为通用齿轮的问题：运行时写入的用户级 `.desktop` 现在携带 `Icon=remotrix` 并在用户作用域回退安装 256x256 应用图标，覆盖包内/裸跑两种场景。
- 修复启动时误弹「更新已就绪，点击应用」提示的问题：不再把下载目录中任意 `.deb` 或解析不出版本的安装包当作待应用更新；同版本预发布残留也不会被再次提示，只有真正更新的包才会提示应用。
- 修复多次点击触发按钮时弹层先关闭又立刻重开、且无法用触发按钮关闭的问题：速度限制、关闭卡片、自定义颜色三个弹层在其打开时，触发按钮改为不响应点击，关闭交由弹层外区域点击处理。

### Changed

- 设置 → 路径界面的三个路径项改为「应用缓存目录」排最前；更改任一路径后不再立刻生效，而是作为待保存更改显示重启提示，需点「保存并重启应用」才生效，避免误触发自动重启。
- 路径「重置默认」与「放弃更改」现在会同步恢复输入框中显示的默认路径，不再只清除设置而界面仍显示旧值。
- 只修改「应用缓存目录」时，默认内嵌其中的 aria2 目录与日志目录现在会跟随迁移到新缓存目录，避免数据被拆到两处；单独设置 aria2/日志目录时仍以显式设置为准。

## [0.6.0-beta.1] - 2026-09-25

### Added

- 设置 → 主题新增「跟随系统主题色」开关：开启后应用强调色跟随 macOS 14+ / Windows 11 / GNOME 的系统强调色实时变化，关闭后恢复手动色板；不支持的系统（macOS < 14、Windows 10、其他 Linux 桌面）会自动隐藏该开关。
- 主题强调色与明暗切换增加平滑过渡动画，不再是瞬间硬切。

### Changed

- 替换 `dark-light` 依赖为 `mundy` 以统一系统偏好接口，同时支持 OS 强调色读取。
- 弹窗背景遮罩现在跟随内容一起淡入/淡出：打开时从透明平滑过渡到 0.55 黑色，关闭时反向播放，与原有的对话框缩放/淡出动画同步。
- Toast 通知增加进入与退出缩放动画：新弹出时从 0 平滑放大至 100%（220 ms ease-out），用户关闭或自动到期时反向从 100% 缩回 0（160 ms ease-out）后移除。
- 弹窗与 Toast 通知统一使用同一组进入/退出动画时长（进入 220 ms、退出 160 ms，均为 ease-out cubic），视觉上属于同一族动画；之前弹窗为 240/240 ms 对称、Toast 为 200/160 ms 不对称。
- 弹窗（Add / About / Close / Confirm / Update / Details）现在与 Toast 通知一起使用 0 → 100% 缩放过渡（220 ms 进入、160 ms 退出，均为 ease-out cubic），与背景遮罩同步淡入淡出。
- 弹窗移除内部「高度展开/收缩」动画（expand_pinned），仅保留与 Toast 一致的整体缩放过渡（220 ms 进入、160 ms 退出，均为 ease-out cubic），每次打开都播放缩放进入动画，与背景遮罩同步淡入淡出。Toast 通知仍每次都播放缩放进出动画。
- 动画时长常量统一为 7 个 token（`ANIM_HEAVY_/STANDARD_/LIGHT_/_ENTER_MS` + `_EXIT_MS` + `ANIM_THEME_MS`），命名与 Microsoft Fluent 的 `ControlNormal/Fast/Faster` 对齐；删除无引用的 SWAP_* 死代码；3 处实际生效的数值微调（顶部进度边框 240→220、任务进度条 250→220、侧栏 filter pill 200→180），差异均在不可察觉范围内。AGENTS.md 新增「Animation」一节，强制新动画只能复用现有 token，禁止新增本地常量。
- 右键菜单 / 关机卡片 / 速度限制 popover / 自定义颜色选择器等所有 popover 的卡片外区域现在会穿透到下层 UI：点击空白处仍然关闭 popover，但同时点击会落到被点的控件；之前会把整屏 pointer 事件吞掉，导致打开 popover 后似乎无法操作任务列表、按钮等。

## [0.5.2] - 2026-09-23

### Added

- 重新开放「包含应用预发布更新 (Beta)」设置项（此前在 v0.4.0 被隐藏），可在【设置 → 自动更新】中开启以接收 Remotrix 应用的预发布版本更新（仅影响应用，aria2-next 仍只更新正式版）。

### Changed

- 设置页所有开关现在垂直居中对齐（左侧标签 + 右侧开关共用容器居中线），修复部分分类中开关明显高于或低于标签基线的问题。

### Fixed

- 「立即检查」在 GitHub release 记录内嵌 `assets` 数组为空时（GitHub 已知 snapshot 不一致，例如发布后再补传资产的 release），回退到该 release 的 `assets_url` 拉取权威资产清单再匹配；之前会让 beta 通道或类似情况下的「最新」漏报。
- 任务筛选（All / Downloading / Completed / Failed）右侧计数胶囊内边距改为左右对称，去掉原先「上 2px 补偿数字基线」的偏移，让数字视觉中心与左侧图标+文字中心同高。
- aria2 sidecar 子进程日志中，相邻完全相同的行（包括仅时间戳前缀不同的条目）现在只输出一行并以 `<repeated N times>` 标注次数；空行直接丢弃，日志面板可读性显著提升。

## [0.5.1] - 2026-09-23

### Changed

- 任务列表每张卡片增加 hover 反馈：鼠标移入时边框切换为主题主色并显示轻微投影，背景保持不变。

### Fixed

- 修复 Windows 设置页「网络」「高级」等分类中，行内控件文字比左侧标签字符略高的基线偏移问题（统一通过 `setting_row` 的容器居中标签实现）。

## [0.5.0] - 2026-09-22

### Added

- 后台下载补齐进度节流（~5Hz）、有限次数重试加退避（500ms/1s/2s）、流式 sha256 校验与 `{dest}.part` Range 断点续传；同时被 aria2 更新和应用更新两条路径共享。
- 应用更新独立于 aria2 sidecar，直接在 UI 任务中通过共享下载器拉取，下载完成后弹带「更新」动作按钮的粘性 toast，由用户点击后再 apply；「立即检查」与启动检查会识别磁盘上已下载但未应用的更新包，复用同一 toast，不重复下载。
- aria2 更新完成后的应用内 toast 也加上「重启引擎」动作按钮，复用 `EngineMsg::RestartEngine` 确认流程；系统通知按钮和设置页入口保留。
- 新文案 `update-apply`（应用）、`update-ready-click-to-apply`（更新已就绪，点击应用）。

### Changed

- 移除应用更新走 aria2 sidecar 的整套通道（`EngineCmd::DownloadAppUpdate` / `EngineEvent::AppUpdateDownloaded/Failed` / `download_via_engine` / `handle_download_app_update_via_engine`），改用 app 层共享后台下载；不再依赖 engine 处于可用状态。
- 应用更新的「Apply」由原来的下载完成即自动触发（deb 打开目录、AppImage 立即替换、Windows 立即启动安装器）改为弹 toast 等待用户点击，避免磁盘上残留 `.deb` 时应用后无法定位包。
- 设置面板移除单独的「aria2-next 静默更新」开关；新增「静默更新范围」下拉（关闭 / 引擎 / 应用 / 应用 + 引擎，4 选项），决定哪个组件在检查到更新时跳过对话框直接后台下载；应用静默只下载，应用动作仍需用户点击 toast 上的「更新」按钮触发（与 aria2 静默「不自动重启引擎」语义一致）。原有 `aria2_silent_update=true` 的旧字段通过一次性迁移映射为「引擎」，`false` 映射为「关闭」。
- 系统深色模式检测依赖升级到 `dark-light 3`，新版本的 `Mode::Unspecified` 与旧版「无法确定」语义一致，统一回退到浅色主题。
- 主题模式为「跟随系统」时，OS 深色 / 浅色切换（macOS / Windows / XDG Desktop Portal 支持的桌面环境）现在会在运行时即时应用到 UI，无需重启应用；手动选择「深色」/「浅色」时仍以用户设置为准。
- 默认字体改为跟随系统 UI 字体；当 `Settings.font_family` 为空（「系统默认」或首次启动）时，每次启动按平台调 OS-native API 重新解析（Linux 走 `fc-match`、macOS 走 `defaults read -g AppleSystemUIFont`、Windows 走 `SPI_GETNONCLIENTMETRICS.lfMessageFont`），结果仅作内存值不入盘；任一平台 OS-native 查询失败时回退到 `system_fonts::find_for_system_locale`（fontdb locale-aware 枚举）。用户在设置中选了具体族名则被锁定到该族。

### Fixed

- 顶部进度条在 BitTorrent tracker 同步和 ED2K bootstrap（server.met / nodes.dat）同步进行时也会显示，与 aria2 启动、升级下载、立即检查等后台任务一致。
- 引擎处于降级 / 失败态时，顶部动画进度条不再无限转动；改由静态错误 toast 提示。瞬时忙碌（启动、下载、立即检查等）仍会触发动画条。
- ED2K 设置页中 server.met 与 nodes.dat 的文件选择组件，路径未填写时「复制」「在文件夹中显示」两个图标按钮现在仍显示为可点击（hover 变手指、点击有响应），并以 35% 透明度的图标呈现禁用态；其余下载路径 / 应用路径 / 日志路径选择器以及数字步进器的「-」「+」按钮沿用同一禁用态风格。
- 设置/ED2K/添加任务面板中所有「选择文件夹」「选择 .torrent」「选择 .metalink」「选择 server.met」「选择 nodes.dat」文件对话框现在通过 `iced::window::run` 拿到主窗口原生句柄并以 `set_parent` 绑定，定位与 z 序跟随主窗口；主窗口尚未就绪时仍以未绑定形式打开。

### Removed

- 移除 release workflow 中的 cargo-deny 检查任务及其 `deny.toml` 配置；`bans licenses sources` 的默认配置在大量合法依赖下误报，advisories 路径本来就 `continue-on-error`，整体收益不抵维护成本。
- 移除内置 HarmonyOS Sans SC 字体（~8 MB），二进制不再随包分发 CJK 字体文件。

## [0.4.0] - 2026-09-20

### Added

- 任务筛选侧栏新增「失败」分类，可快速查看 aria2 报告为 error 的任务。
- 导航切换引入 Swap 组件、SwapTarget 状态机与缩放浮出动画；分类栏内容在页面切换时跟随动画同步出现。

### Changed

- 任务列表分类栏数量改为右对齐胶囊徽标显示，封顶 "99+"，零计数时隐藏；胶囊字体使用 FONT_TINY 以弱化视觉权重。
- 顶部边框在后台任务（aria2 启动 / 升级二进制下载 / 远端更新检查 / 应用自更新下载 / 引擎重启）期间显示为以主题 primary 为主色、向两侧渐变到普通边框色并循环位移的 2px 横条；其他时段保持原 1px 静态边框。
- 工具栏「全部开始 / 全部暂停 / 删除全部 / 移除记录」改为按当前筛选范围生效：默认「全部」/「下载中」标签下仅作用于 Active / Waiting / Paused 子集；「已完成」「失败」标签下移除这三个按钮，仅保留新建、刷新、排序、清空记录；「清空记录」在「失败」标签下仅清理失败任务。
- 字体选择器（已有）改为可搜索列表，并按当前界面语言显示本地化字体名称。
- 颜色选择器（已有）重构为弹出浮层，移除 Alpha 通道支持；新增色板图标组件替换默认图标；Hex 输入支持实时校验与错误提示。
- 设置页「最小分片大小」「重试等待」「自动下载磁力与种子内容」「日志管理」等标签措辞优化；隐藏「包含预发布版本更新 (Beta)」选项（后端字段保留，默认关）。

### Fixed

- 启动时改为基于 aria2 RPC 主动剔除 session 中处于 error 状态的任务，止住跨重启重试循环（aria2 自身的 `--input-file` 在 `--save-session` 重写时若不带 `pause=true` 会反复复活失败任务）。
- 中间筛选栏宽度加宽至 216 px，防止英文文本在紧凑窗口下换行。

### Removed