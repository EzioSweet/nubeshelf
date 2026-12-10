# nubeshelf 根文件夹（rootPath）设计

日期：2026-12-09
状态：已批准（2026-12-09，方案 A 虚拟根）

## 1. 意图与 why

当前 nubeshelf 只能把整个 OneDrive 盘根目录（`/`）作为可浏览的根。用户希望能指定一个文件夹作为根目录，例如把根设为 `/Photos` 或 `/Movies/2024`，站点从此只呈现这个文件夹及其子内容：

- **初始化时可设置**：首次初始化向导（`/setup`）多一个“根文件夹”字段，可以在绑定认证器之前就定好根。
- **管理员面板可修改**：已初始化实例的管理员在 `/admin` 里随时更改根文件夹，不必重新初始化、也不需要重新授权 Microsoft。
- **默认不变**：未设置或填 `/` 时行为与今天完全一致——整个盘根目录，现有实例升级后不受任何影响。

为什么需要它：个人网盘往往只想把某一个文件夹公开/呈现出来（例如只放照片的相册目录、只放影视的目录），把盘根的其他内容留在自己界面之外，而不是把整个盘挂出来。

## 2. 目标与非目标

### 目标

1. 新增一项设置 `rootPath`（完整 OneDrive 路径，如 `/Photos/2024`），默认 `/`，持久化进 sled，初始化向导与 `/admin` 均可填写/修改。
2. 浏览器的 URL、`?path=` 参数、面包屑、收藏/最近访问里存的路径**全部保持虚拟视角**（相对根文件夹）：根设为 `/Photos` 时，`/` 显示 Photos 的内容，`/2024` 显示 Photos/2024，面包屑仍是“根目录 > 2024”。真实前缀不出现在 URL 里。
3. 后端在**唯一一处路径边界**把虚拟路径拼上真实根再请求 Graph。任何虚拟路径都不可能指到根文件夹之外（一律解释为根之下），不需要在各端点补前缀检查。
4. `.password` 目录锁只认**根文件夹内部（含根自身）**的 `.password`；根上层目录的锁不再影响虚拟根内的浏览。
5. 改根不算凭据变更：不删除已保存的 refresh token、不触发重新授权确认。
6. 存量实例（sled 里没有这个键）和回滚（改回 `/`）都回到今天的盘根行为。

### 非目标

- 不做文件夹选择器（从 Graph 浏览选择），用户手动填写路径文本即可；选择器是后续增强。
- 不在线校验根文件夹是否存在、是否为文件夹（理由见 §4.3）。
- 不迁移收藏/最近访问快照：它们存的是虚拟路径快照，换根之后指向新根下的相对位置，可能失效（与现行“快照不追更”语义一致，§8）。
- 不对 `/api/config` 公开 `rootPath`；只管理员可见、只经 `/api/settings`。
- 不新增 CLI 参数或环境变量（项目约定是“无配置文件、无环境变量，设置走网页进 sled”）。
- 多根/多账户、按路径分权不在本次范围。

## 3. 约束与现有基础

- 单 Rust 二进制 + embed 前端、Actix Web、sled。设置统一走 `Settings`（`src/store.rs`），经 `Settings::load` / `write_batch`（当前 9 个 `meta:*` 键的一次 batch 写）读写，`PUT /api/settings` 与初始化暂存共用同一结构体。
- Graph 层（`src/graph/items.rs`）以绝对路径工作：`list_children(path)`、`download_url`、`fetch_content`、`.password` 探测都接收“真实盘路径”，拼到 `…/me/drive/root:{escaped}:…`。本次不改 Graph 层签名，翻译发生在 Web 层调用之前。
- Web 层今天把用户路径经 `normalize_path`（`src/util.rs`：NFC、小写、前导 `/`、拒 `.`/`..`/空段）归一后直接传给 Graph；Guard（`src/web/guard.rs`）沿虚拟路径从自身一路探到 `/`。锁响应里的 `lockedAt` 与解锁 Cookie 里的路径列表都用这同一套路径。
- 缓存（`src/cache.rs`）以归一后的路径为键：列表 60 秒、下载直链 45 分钟、缩略图 30 分钟；Guard 的 `.password` 探测缓存 5 分钟。
- 前端（Yew）以 URL `/*path` 为唯一数据源，面包屑、文件夹跳转、预览 `?preview=` 全由虚拟路径拼装；一个良好结果是方案 A 下**浏览器前端核心路径代码零改动**。
- 构建顺序与 MSRV 不变（后端 1.82）。

## 4. 方案选择

### 4.1 呈现方式

**采用 A：虚拟根。**

- 真实根只存在于管理员设置和后端的一次拼接里。访客 URL、收藏快照、锁提示看到的都是相对根的路径，看不出也改不出根之上。
- 前端浏览器、面包屑、预览深链、收藏跳转逻辑全部不动（它们本来就以“`/api/list` 给出的 path”为准，而该 path 仍是虚拟路径）。
- 越界在结构上不可能：请求路径不做前缀比对，只是被拼到根之后；`..` 段仍由 `normalize_path` 在拼之前拒绝。

备选 **B：绝对路径 + 服务端前缀过滤**（界面保留 `/Photos/2024`）：优点是路径透明；缺点是面包屑/首页链接必须知道根（`/api/config` 要新增公开字段）、每个读接口与锁检查都要加前缀拒绝、漏一处即越界，且“回到上一层”要多一层根的边界逻辑。用户已选 A，B 不再展开。

### 4.2 翻译边界

**采用：Web 层翻译，Graph 层不动。**

- `src/util.rs` 新增两个小函数（有单测）：
  - `join_root(root, virtual) -> String`：`root == "/"` 时原样返回 virtual；`virtual == "/"` 时返回 root；其余 `format!("{root}{virtual}")`（两者均已归一：root 无尾斜杠、virtual 前导 `/`）。如 `/photos` + `/2024/x.mp4` → `/photos/2024/x.mp4`。
  - `strip_root(root, real) -> Option<String>`：逆操作，仅 Guard 内部生成过、保证在根下的路径会调用——`/` 原样；等于 root 得 `"/"`；否则去掉 root 前缀。
- `src/web/api.rs`：
  - 新增 `root_path(state)` 快照 helper（与已有 `stream_mode(state)` 同形）：每个 handler 在入口读**一次**并在本次请求内全程使用，避免同请求内根被并发修改时出现一半虚拟一半真实。
  - `list`：归一得到虚拟路径 → Guard 用虚拟路径检查（见 §5.3）→ `join_root` 得真实路径 → 列表缓存与 `list_children` 都用真实路径；响应 `path` / `lockedAt` 维持虚拟。
  - `file_path`（stream/preview/raw/thumb 共用）：归一、Guard 检查后返回**真实路径**；调用方只拿它做 Graph 请求、扩展名（mime）与 basename（下载文件名），三者都不受前缀影响，行为不变。
  - `unlock`：见 §5.3。
  - 收藏/最近访问的保存（POST）原样存前端给的虚拟路径，不翻译；读取时的锁脱敏（`locked_row_dirs`）把虚拟父目录交给 Guard，Guard 内部翻译（§5.3）。
- `src/web/guard.rs`：Guard 的公开方法入参增加 `root: &str`（每请求传入，不把设置藏进 Guard 内部，避免“锁一读设置”的隐形依赖与锁顺序问题）。`locked_at(virtual, unlocked_real_paths, root) -> Option<virtual>`、`nearest_lock(virtual, root) -> Option<virtual>`：内部把虚拟路径拼成真实路径，沿真实祖先从自身走**到根为止（含根，不再上行）**逐个探测，首个命中且未解锁的真实目录经 `strip_root` 转回虚拟返回。探测缓存仍以真实目录为键。

### 4.3 校验策略

**采用：只做语法归一与拒绝，不查 Graph 存在性。**

- 归一规则复用现行 `normalize_path`，外加一条：值先 `trim` 两端空白，空串即 `/`。即：`""`→`/`、`Photos`→`/photos`、` /Photos/2024/ `→`/photos/2024`、小写/NFC 与全站路径一致；含 `.`/`..` 段或空段（`//`）→ 400。归一函数放 `src/util.rs`（`normalize_root_path`，返回 `Result<String, InvalidPath>`），`Settings::load` 的兜底与 Web 层的 400 文案共用它（§5.1、§5.2）。
- 不查存在性/文件夹类型的原因：初始化暂存发生在拿到 refresh token 之前，服务端根本没有可用凭据去查 Graph；`/admin` 保存时虽有 token，但同一规则不行会导致两条写路径语义分叉，且文件夹随时可能被改名。根不存在或指向文件时，列表由 Graph 返回 404/错误，界面按既有错误处理呈现，管理员改对路径即可。两个表单的提示文案都写明“OneDrive 中的文件夹路径，不存在或不是文件夹时将无法浏览”。
- 初始化与 `PUT /api/settings` 都在**任何写入之前**校验（与现有 `redirectUri`、`streamMode` 的前置校验同位）：非法根路径使整个请求 400、不做部分写入、不占用初始化暂存槽。

### 4.4 缓存键

**采用：全部改用真实路径为键，不做显式失效。**

- 列表、下载直链、缩略图三级缓存的键由虚拟路径改为 `join_root` 后的真实路径（`download_url`、`thumb_url`、`list` 处传入的已经是真实路径）。
- Guard 探测本就以真实目录为键（§5.3 内部拼好后探测）。
- 理由（这是正确性而非洁癖）：根在运行时可被管理员修改、缓存不可见。若仍按虚拟路径键，换根后 `/` 会命中旧根 60 秒内的列表、直链最长 45 分钟——等于把旧根的文件名甚至下载直链继续发给访客。按真实路径键后旧条目只是不可达地躺到过期，换回去还能复用，无需在 `put_settings` 里清缓存。

### 4.5 解锁 Cookie

**采用：Cookie 里存真实路径（本次唯一的 wire 语义变更）。**

- 现行 `sign_unlock` 的 payload 是目录路径列表。今天列表里是绝对盘路径；本次改为存**真实路径**（join_root 之后）。根为默认 `/` 时两者完全相同，存量 Cookie 在升级后无缝继续有效。
- 理由：Cookie 是 7 天签名的状态，不可由服务端撤销。换根后若 Cookie 存虚拟路径，旧浏览器携带的 `[\"/\"]` 会让**新根自身**的 `.password` 被误判“已解锁”，等于换根即绕锁。存真实路径则新根的真实目录不在旧列表中，必然要求重新输口令；同一真实文件夹的既有解锁在换根后仍 honoured，这正是期望语义。
- Guard 比对在真实层进行：`unlocked` 参数改为真实路径集（§4.2）。前端无感知——它永远只传 `lockedAt`（虚拟）给解锁接口、也永远只看响应中的虚拟路径。
- `POST /api/unlock` 流程：归一请求路径（虚拟）→ `nearest_lock(virtual, root)` 得虚拟锁定目录 → 口令文件真实路径 = `join_root(root, virtual==\"/\" ? \"/.password\" : locked/\".password\")` → 取文件比口令 → Cookie 追加**真实**锁定目录（`join_root(root, locked_virtual)`）→ 响应 `{path: locked_virtual}` 不变。

## 5. 后端设计

### 5.1 持久化（`src/store.rs`）

- `Settings` 新增字段 `pub root_path: String`：
  - `Default` 为 `"/"`。
  - 手写 `Debug` 增加该字段（非凭据，如实打印）。
  - 因 `Settings` 还要经 serde 暂存进待绑定记录（`PendingEnrollment`），字段加 `#[serde(default = \"default_root_path\")]`（小函数返回 `"/"`），使升级窗口内删行前已暂存的旧 JSON 仍能解码（否则会被 `read_pending` 当作损坏记录整单丢弃，第一个访问者需从头再填一次）。
- `load` 新增读键 `meta:root_path`：缺失 → `"/"`；存在但归一失败（如手工改库写入的 `/a/../b`）→ 回退 `"/"` 而不是让服务起不来（与 `stream_mode` 未知值回退 `redirect` 同一容错风格）；空串 → `"/"`。
- `write_batch` 多写一键 `meta:root_path`（共 10 个设置键），注释里“nine keys”同步更正。`save` 与初始化提交 batch 自动带上，无额外代码路径。

### 5.2 初始化与设置接口（`src/web/api.rs`）

- `SetupBody` 增加 `root_path: String`（`#[serde(default)]`，缺失按空 → `/`，旧客户端兼容）。
- `staged_settings` 用归一结果填 `root_path`；`setup` handler 在 `validate_redirect_uri` 同侧加根路径校验，失败在暂存之前返回 400（口令风格文案：“根文件夹路径无效：…”）。
- `SettingsView` 增加 `root_path`（wire：`rootPath`）——仅管理员的 `GET/PUT /api/settings` 出现，`GET /api/config` 维持七字段不变。
- `SettingsBody` 增加 `root_path: Option<String>`，`put_settings` 语义定版：
  - `None` = 保持现状（前端未改动时不发该键）。
  - `Some(v)` = 先归一校验（`""` → `"/"`，即 API 层清空 = 回全盘），再写入；与 `redirectUri` 的显式空值同位，非“留空保持”。
  - 校验在取 `settings_write` 锁之前、任何 sled 写之前完成；非法值整单 400。
  - `credentials_changed` **不包含 root_path**：改根不删 refresh token，前端也不弹重新授权确认（§3 目标 5）。
- 迁移/恢复/重置（`admin_enrollment_confirm` 非 reset 分支）不触及根：该分支本就只写 `public_access` 并删旧口令/票据，`Settings::load` 带出的 `root_path` 随发布快照自动保留。reset 分支不发布设置、不受影响。

### 5.3 路径与锁触点清单（逐 handler）

| 触点 | 改造 |
|---|---|
| `GET /api/list` | 快照 root 一次；Guard 检查虚拟路径；真实路径查列表缓存 + `list_children`；响应 `path`/`lockedAt` 为虚拟 |
| `file_path`（stream/preview/raw/thumb） | 返回值改为真实路径（上层用法见 §4.2） |
| `download_url` / `thumb_url` 缓存 | 键自然变为真实路径（入参已真实），文案注释更正 |
| `POST /api/unlock` | §4.5 |
| `list_favorites` / `list_recent` 的 `locked_row_dirs` | 传入 root；行内路径仍按虚拟存储路径做父目录检查，脱敏逻辑不变 |
| `POST /api/favorites`、`POST /api/recent`、`PUT /api/progress` | 不变（虚拟快照 / 按 itemId） |
| `Guard` | §4.2 签名与内部走根；`filter_hidden` 不变 |
| Graph 层、`path` 的其余前端拼装 | 不变 |

锁语义定版（方案 A + §4.5 的组合）：

- 只探根及根之下目录的 `.password`。根**上层**（含盘根 `/`）的 `.password` 在根非 `/` 时被忽略——它锁的是虚拟根之外的世界。例外只有根 `/` 本身：此时与现行一致，盘根 `.password` 锁虚拟根 `/`。
- 根自身的 `.password` 锁虚拟 `/`；锁模态在 `/` 没有“返回上级”出口（现行对盘根锁的行为），保持。
- 解锁祖先解析（`nearest_lock`）同样止于根。

### 5.4 兼容性

- 存量数据库无此键：`load` 回退 `/`，行为逐字节同旧版；`write_batch` 是整体重写，首次任意设置保存就会把 `/` 写进键，之后一切照常。
- 旧版二进制若读到含 `meta:root_path` 的数据库：旧 `load` 不认识该键即跳过，无副作用（可回滚）。
- 升级窗口内未确认的待绑定记录：靠 §5.1 的 serde 默认回退 `/`。
- 升级前签发的解锁 Cookie：默认根下真实==虚拟，无感；一旦改了根，旧条目按“真实路径”解释（§4.5），不会绕过新根的锁。

## 6. 前端设计

### 6.1 类型与两处 API 层

- `frontend/src/types.rs`：`SettingsView` 增加 `root_path: String`（wire `rootPath`）。后端与前端同二进制一起发布，故按既有字段风格设为必填并更新全部 fixture（两 crate 内的测试替身）。
- `frontend/src/api/setup.rs`：`SetupForm` 加 `root_path`（默认 `"/"`），`SetupPayload` 加 `rootPath`（现 7 字段 → 8 字段，全量发送规则不变）；`setup_payload_from_form` 对根路径用 `trim`（与 tenant/clientId/redirectUri 一位），不做小写——归一归后端。
- `frontend/src/api/settings.rs`：
  - `SETTINGS_FIELDS` 8 → 9 字段，`rootPath` 排在 `siteLogo` 后（与后端 `SettingsBody` 声明位序一致，不重要但求一致）。
  - `SettingsForm`、`settings_form_from_view` 透传；表单预填显示后端的归一值（如 `/photos`），不是空白。
  - `build_settings_payload` 对 `rootPath` 是**例外规则**：这个字段的“留空保现状”不成立（留空的语义被定为“改回 `/`”）。规则定版：取表单值 `trim` 后与视图值比较，不同才发送，空串发送字面量 `"/"`；相同（含视图为 `/` 时把字段清空再填回 `/`）不发送。注意：字段清空但视图是 `/photos` 时必须真的发出 `/`，否则改不回去。
  - `credential_changes` 不动（`rootPath` 不在四凭据内），`is_empty`/其余 diff 规则随新字段更新。
- 浏览器侧（`api/browser.rs`、各视图的路径代码）：**零改动**（方案 A 的收益点，写进验收清单防回归检查）。

### 6.2 两个表单

- **初始化**（`views/setup_view.rs`）：在“站点标题 / 站点 Logo”一行下方加全宽字段“根文件夹”，`id="rootPath"`，占位提示 `/（整个 OneDrive 根目录）`，hint 写明：如 `/Photos`；留空按 `/`；必须是已存在的文件夹，不存在将无法浏览。`oninput` 沿用 `patch_text` 模式。本地不做第二套校验，服务端 400 文案经既有 error 区呈现（与回调地址一致）。
- **管理员**（`views/admin_settings.rs`）：设置页“站点”区与站点标题/Logo/播放模式同区加全宽字段“根文件夹”，hint 写明：OneDrive 中的文件夹路径，如 `/Photos`；填 `/` 表示整个网盘；改动立即生效、无需重新授权；收藏/最近访问里的旧路径可能失效。`on_root_path` 走既有 `patch_text`；`patch_resets_confirm` 的豁免清单增加 `"rootPath"`（编辑根不撤销凭据确认勾选）。该字段与 `Loaded` 原子状态一同往返，保存成功后由响应视图刷新（归一后的小写值会回填，即用户填 `/Photos` 保存后看到 `/photos`，与全站路径归一风格一致）。
- 两处表单的既有纯函数测试（默认表单、payload 形状、diff、confirm 豁免）各补根路径用例。

## 7. 测试计划

### 后端单元

- `util`：`join_root` 五例（根 `/` × 虚拟 `/`、根 `/photos` × `/`、根 `/photos` × `/a/b`、根身份性）；`normalize_root_path`（空/无前导/大小写/尾斜杠/空白/`..`/空段）；`strip_root` 往返。
- `store`：默认 `/`、缺键 `/`、空串 `/`、损坏值（`/a/../b`）回退 `/`；含根的 `Settings` save/load 往返；`write_batch` 键集合变为 10（含 `meta:root_path` 排序位）；旧 JSON（手工拼一条无 `root_path` 的 Settings JSON）serde 解出 `/`；Debug 含 `root_path`。

### 后端集成（wiremock 既有 harness）

- 设置接口（`tests/api_auth.rs` 域）：`GET /api/settings` 带 `rootPath`；`PUT rootPath` 归一落盘、后续 `load` 读出归一值；`PUT \"\"` 回 `/`；PUT 非法根（`/a/../b`、`/a//b`）400 且同 body 里其他字段（如站点标题）**不**被写入；改根后 refresh token 仍在（`authorized` 不变）。初始化：`POST /api/setup` 带根路径经确认后提交落盘；非法根在暂存前 400、无待绑定记录残留。
- 路径翻译（`tests/api_list.rs` / `tests/api_stream.rs` 或新档）：根 `/media` 时 `GET /api/list`（无参）请求 Graph `…/root:/media:/children`、响应 `path==\"/\"`；`?path=/sub` 请求 `/media/sub`；文件端点抽测一条：`?path=/a.mp4` 的下载直链请求落在 `/media/a.mp4`，而非 `/a.mp4`。越界形状断言：根 `/media` 下请求虚拟 `/media` 只会拼到 `/media/media`（兄弟目录 `/media-other` 不可命名）。
- 锁（`tests/locks.rs` + 一条 unlock 集成）：根 `/media` 且只有盘根 `/.password`、无 `/media/.password` 时不锁（且不探盘根）；`/media/.password` 存在时虚拟 `/` 被锁、`lockedAt==\"/\"`；深层虚拟路径的 `nearest_lock` 返回虚拟祖先；解锁成功后 Cookie 载荷含**真实**锁定目录；改根后旧 Cookie 不解锁新根的同名虚拟目录。
- 缓存：根 `/a` 列表入缓存后经 `PUT /api/settings` 改根 `/b`，立即请求 `/` 得到 `/b` 的列表而非缓存的 `/a`（证明真实路径键）；可只覆盖列表一层，直链层同机制在代码审查中点名。
- 默认根回归：现行全部集成测试（根 `/`）不改期望即应全绿——枚举仍是整盘路径。

### 前端单元（纯函数层，host 测试）

- `types`：`SettingsView` wire 含 `rootPath`。
- `api/setup`：默认表单根 `/`；payload 8 键形状与 trim。
- `api/settings`：9 字段往返；根不变省略、根变化发送、清空发送 `/`、视图为 `/` 时清空省略；`credential_changes` 对根改动返回空。
- `views/admin_settings`：`patch_resets_confirm("rootPath")==false`；`Loaded::from_view` 带根往返、空 payload 仍为空。
- `views/setup_view`：默认表单断言补根 `/`。

### 手工验收（写入 README 清单）

1. 初始化填 `/Photos` → 授权后首页只见 Photos 内容，面包屑“根目录”下无 Photos 一层。
2. `/admin` 改根到 `/Movies`（显示已保存 `/movies`）→ 立即生效且不跳重新授权；收藏条目点进新根下的同名相对路径（可能 404，符合快照语义）。
3. 根自身放 `.password` → 首页虚拟 `/` 上锁，口令解锁后正常；根上层放 `.password` 不影响。
4. 改回 `/` → 整盘恢复。
5. 填不存在的路径 → 列表给出错误提示而非白屏/500 堆栈，改回有效路径即恢复。

### 构建校验

- 前端先 `trunk build --release --locked`，后端 `cargo test`（注意 README 的顺序与 `--release` 静态校验）；前端 crate `cargo test`。

## 8. 风险与取舍记录

- **换根后收藏/最近访问失效**：快照存虚拟路径，换根即指向别的相对位置。取舍：不迁移、不清空（清空会丢用户数据；迁移需要知道旧/新根的差集且无可靠映射）。管理员字段 hint 明示。续播进度按 itemId 存，不受影响。
- **填错路径没有预检**：初始化时技术上查不了；admin 保存时理论可查（有 token）但会让两条写路径规则分叉且文件夹可被改名作废预检。统一只在语法层拒绝，运行时由列表错误呈现并发给管理员在 `/admin` 修。
- **根路径归一小写**：管理员填 `/Photos` 保存后回显 `/photos`。与全站既有路径归一（列表查目录本就小写化）一致，Graph 路径寻址大小写不敏感，不影响可用性。
- **解锁 Cookie 语义变更**：仅 payload 内容从虚拟变真实；签名算法/版本不变，默认根下无差异。未来若再引入“根指纹进 Cookie”类需求，再动签名版本。
- **根上层 `.password` 被忽略**：与“根之下才是本实例世界”一致；若用户想用盘根锁保护全盘，把根设为 `/` 即可（默认行为）。

## 9. 文档更新（随实现一起）

- `README.md`：§4 初始化字段列表、§4 admin 设置项、§7 功能表加一行“根文件夹”，§8 验收清单补 §7 的手工项，API 概览的公开/管理员字段说明注明 `rootPath` 仅管理员可见；“留空表示保持不变”一条注明 `rootPath` 例外（空=改回 `/`）。
- 本设计文档状态在批准后更新为已批准。
