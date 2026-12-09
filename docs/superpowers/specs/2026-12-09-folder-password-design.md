# nubeshelf 管理面板文件夹密码（统一口令）设计

日期：2026-12-09
状态：已批准（2026-12-09；方案 A 文本清单 + 全局解锁，用户选定）

## 1. 意图与 why

当前目录锁靠 OneDrive 里每个文件夹自带的 `.password` 文件：Guard 沿祖先链逐个向 Graph 探测该文件是否存在（5 分钟缓存），解锁时把文件内容下载下来和用户输入比对。问题是锁定对象不在管理员掌控之下：改一个文件夹的口令要去改盘里的文件、每个文件夹口令各不相同、探测要多打 Graph 请求、`.password` 文件本身还得在界面里特殊隐藏。

改成：管理员在 `/admin` 设置页维护一份**受保护文件夹清单**（文本，一行一个路径）和**一个统一口令**。命中清单的目录及其子树需要输入这一个口令；输一次，7 天内所有受保护文件夹都打开。OneDrive 里的 `.password` 文件从此不再有任何作用。

## 2. 目标与非目标

### 目标

1. 新增两项管理员设置：受保护文件夹清单（虚拟路径，相对根文件夹，和根文件夹同一个视角）、统一口令（只存哈希）。
2. 删除 `.password` 机制：删 Graph 探测（`has_password_file`）、删 Guard 的 Graph 探测与缓存、删解锁时下载口令文件比对的逻辑。锁判定改为本地内存里的纯函数。
3. 解锁语义改为**全局**：口令校验通过后签发解锁 Cookie，7 天内所有受保护目录放行；Cookie 带口令版本号，改口令即让旧 Cookie 失效。
4. 拦截面保持不变：列表（`lockedAt`）、文件直达（403 `locked`）、搜索过滤都走同一套“最近的受保护祖先”判定；公开访问不绕过锁（与现状一致）。
5. 解锁接口加限速（复用现有 `RateLimiter`）：同一 IP 5 次失败 / 全局 30 次失败（5 分钟窗）后 429。
6. 口令未设置时清单不生效（fail-safe 方向是“不锁”，因为没有口令可解锁，锁了也没人能进）；清单为空等于没有锁。

### 非目标

- 不做文件夹选择器（从 Graph 浏览勾选）；用户按浏览器里看到的路径手动填写，拼错的路径只是没保护上不报错（根文件夹先例：`rootPath` 同样不校验存在性）。
- 不保护单个文件；清单条目是目录，锁的是该目录子树。与现状一致。
- 不做多口令/按文件夹不同口令。
- 不改前端弹窗结构（`LockModal` 继续由 `lockedAt` 驱动），只改文案。
- `.password` 文件在界面里继续被隐藏（`filter_hidden` 对所有 `.` 开头文件的过滤保留），但它不再触发任何锁。
- 不新增 CLI 参数或环境变量；设置走 `/api/settings` 进 sled（项目约定）。

## 3. 约束与现有基础

- 设置统一走 `Settings`（`src/store.rs`），经 `Settings::load` / `write_batch` 一次 batch 写；`PUT /api/settings`（管理员）是唯一写入口。`Settings` 的 serde 只用于持久化暂存，不上 wire；`Debug` 手写脱敏（secret 只打 `<set:bool>`）。
- `Guard`（`src/web/guard.rs`）当前持有 `Arc<Graph>` + 5 分钟探测缓存，签名是 `locked_at(path, unlocked, root)` / `nearest_lock(path, root)`，内部做真实路径翻译。调用方只有 `src/web/api.rs`（list / search / file_path / unlock）和 `src/lib.rs` 组装。
- 解锁 Cookie（`src/web/cookies.rs`）当前载荷是 `{exp, paths: Vec<String>}`（真实路径列表，上限 64 条 LRU）。会话 Cookie 已有 `ver` 字段的先例（`SessionPayload`），解锁 Cookie 照此跟进。
- 限速器 `RateLimiter`（`src/web/rate_limit.rs`）已在 login、setup、migration、OTP 重置上使用，模式是“先问 allow_attempt、失败同记 IP 与 GLOBAL_SCOPE、成功只清 IP”。
- 路径统一经 `normalize_path`（NFC、lowercase、前导 `/`、拒绝 `.`/`..`/空段）；清单条目在 `PUT` 时逐个归一、去重排序，任一条目非法整单 400（与 `rootPath`、`redirectUri` 的校验风格一致）。
- 哈希原语已有 `sha2` + `hmac`（`hmac_sha256` 在 cookies.rs）。PBKDF2-HMAC-SHA256 用这两个原语手写约 30 行，不新增依赖（保持 MSRV 1.82 与依赖面最小）。
- 构建顺序与 MSRV 不变（后端 1.82）。

## 4. 方案选择

### 4.1 清单怎么填

**采用 A：文本清单，一行一个路径。** 和现有“根文件夹”填法一致（虚拟路径，如 `/photos/2024`），改动最小。缺点是靠手打，拼错则该目录实际未保护——管理员页的提示文案会写清写法：相对根、按浏览器地址栏里的路径填、改根文件夹后清单按新根重新解释。

备选 B：文件夹选择器（在 Admin 里浏览 Graph 目录树勾选）。不易选错，但要新建管理员浏览接口和树形 UI，工作量明显更大，本次不做（§2 非目标）。

### 4.2 一次解锁的范围

**采用全局：输一次，所有受保护文件夹打开。** 因为只有一个口令，按文件夹逐个拦截没有任何安全增益，只剩重复输入。和口令统一是同一件事。

备选：子树（解锁 `/a` 只开 `/a` 子树，`/b` 再输）；逐个（同现状）。既然口令只有一个，这两档只增加摩擦，弃。

### 4.3 口令存什么

**采用 PBKDF2-HMAC-SHA256 派生哈希 + 随机盐，只存派生值。** sled 里落盘的是 `pbkdf2:sha256$<iters>$<salt_b64>$<hash_b64>`，明文口令不进库、不上 wire（`SettingsView` 只给 `hasFolderPassword: bool`）、不进 `Debug`。

备选：明文存（与旧 `site_password` 一样）——简单但库泄露即口令泄露，弃；单次 HMAC（`constant_time_eq` 现用方式）——没有迭代成本，库泄露后可离线快速穷举，弃。

## 5. 详细设计

### 5.1 存储（`src/store.rs`）

`Settings` 新增三字段（serde 默认值保证旧 JSON 可解码）：

| 字段 | 类型 | sled 键 | 默认 |
|---|---|---|---|
| `protected_folders` | `Vec<String>` | `meta:protected_folders` | `[]`（JSON 编码） |
| `folder_password_hash` | `String` | `meta:folder_password_hash` | `""`（空 = 未设口令） |
| `folder_password_version` | `u64` | `meta:folder_password_version` | `0` |

- `load`：清单 JSON 解不出或条目归一失败 → 丢弃坏条目/整表回退 `[]`（宁可不锁也不报错起不来服务，与 `root_path` 回退 `/` 同风格）；版本号解析失败回退 `0`。
- `write_batch`：写三个新键（settings 键总数 10 → 13）。
- `Debug`：`folder_password_hash` 与 `site_password` 同样只打 `<set:bool>`；新字段不进 wire 的 `SettingsView`（只有派生出的 `hasFolderPassword`）。
- 助手函数：`hash_folder_password(pw) -> String`（随机 16 字节盐，200k 轮）、`verify_folder_password(pw, stored) -> bool`（常量时间比对派生值；损坏的存储格式返回 false）。放在 store.rs，与设置同层。

### 5.2 Guard 判定（`src/web/guard.rs` 重写为纯函数）

删掉持有 Graph 的 Guard struct 与探测缓存，改为两个纯函数（虚拟路径视角，与清单同视角，不再需要真实路径翻译）：

```rust
pub fn locked_at(path: &str, protected: &[String], unlocked: bool) -> Option<String>
pub fn nearest_protected(path: &str, protected: &[String]) -> Option<String>
pub const fn lock_active(hash_set: bool, protected_empty: bool) -> bool  // 放在 api 层也可
```

- 沿 `path` 的自身及祖先（深→浅）找第一个在清单中的目录，返回它（虚拟路径，与现状 `lockedAt` 语义一致）。
- `unlocked == true`（全局语义下 Cookie 有效）→ `locked_at` 直接 `None`；`nearest_protected` 忽略解锁态（解锁接口用它定目标目录）。
- `filter_hidden` 保留不变。
- `src/lib.rs`：删 `AppState.guard` 字段与构造。

### 5.3 锁是否生效

`locked_at` 的调用方先算 `active = !hash.is_empty() && !protected.is_empty()` 与 `unlocked = folder_unlocked(req, ...)（见 5.4）`；`!active` 时跳过判定（等价 `None`）。锁住的目录在父列表中照常显示名字（现状行为：锁的是内容不是名字），搜索过滤沿用 `lock_allows_file/folder`（签名不变，只是入参 `locked_parent` 的来源从“探测结果”变成“清单判定”）。

### 5.4 解锁 Cookie（`src/web/cookies.rs`）

载荷 `{exp, paths}` → `{exp, ver}`（`deny_unknown_fields` 已有，旧 Cookie 自动解不出 = 失败关闭，访客重新输一次口令）：

- `sign_unlock(secret, exp, ver)` / `verify_unlock(secret, token, now) -> Option<UnlockPayload{exp, ver}>`。
- `folder_unlocked`：Cookie 有效 **且** `ver == settings.folder_password_version` **且** 口令已设置。改口令（版本号 +1）即让全部旧 Cookie 失效；只改清单不动口令时版本号不变、Cookie 继续有效（全局语义下这正是期望）。
- 删 `merged_unlocks` / `UNLOCK_LIST_LIMIT`（api.rs），Cookie 体积恒定。

### 5.5 API 契约

- `SettingsView`（GET/PUT `/api/settings` 响应）新增：`protectedFolders: string[]`、`hasFolderPassword: bool`。
- `SettingsBody`（PUT）新增：`protectedFolders?: string[]`、`folderPassword?: string`。
  - `folderPassword` 沿用秘密字段“空 = 保持不变”（与 `clientSecret` 一致）：填非空 = 设置新口令（哈希落盘 + 版本号 +1）；不填/空 = 不动。停用保护的路径是删光清单（口令哈希留着无害）；管理员页文案写明。
  - `protectedFolders` 逐条 `normalize_path`，非法整单 400（中文消息点名坏条目）；归一后去重排序存入。不填 = 保持不变；填 `[]` = 清空。
  - 这两个字段都不是 Azure 凭据：不触发删 refresh token、不触发前端的重新授权确认。
- `POST /api/unlock {path, password}`：
  1. `require_read`（同现状：解锁是读能力，公开访问不绕锁）。
  2. 限速 `allow_attempt(peer_scope)`，不允许 → 429 `rate_limited`。
  3. 归一 `path`（非法 → 400，同现状）。
  4. 取设置快照：口令未设、或清单里没有覆盖 `path` 的受保护祖先 → 404 `not_found`“该目录没有设置密码”（无凭据被检查，不记失败）。
  5. 校验口令：错 → 同记 IP 与 GLOBAL_SCOPE 失败，403 `unauthorized`“密码错误”；对 → 只清 IP 失败（与 login 同规则，GLOBAL_SCOPE 永不由成功清除），签发 `ver = 当前口令版本` 的解锁 Cookie（7 天），响应 `{path: <命中的受保护目录>}`。
  6. 不再下载任何 `.password` 文件——解锁路径零 Graph 请求。

### 5.6 前端（Yew）

- `SettingsView` 加两字段；`SettingsForm` 加 `protected_folders_text: String`（多行文本原样）与 `folder_password: String`（空白 = 不变）。
- `build_settings_payload`：多行按行 trim、滤空行 → 与视图中的清单比较，不同才提交 `protectedFolders`；`folderPassword` 非空白才提交（原文，不 trim 两端——口令的空格有意义，与 `clientSecret` 同规则）。
- `/admin` 新增「目录保护」区（放在「公开访问」之后、「Azure 应用凭据」之前）：一个 textarea（一行一个路径，rows=4，mono 字体）+ 一个口令输入框。提示文案：相对根文件夹填写、按浏览器里看到的路径、留空保持不变、改口令后已解锁的浏览器需重新输入。
- `LockModal` 文案：标签「文件夹口令」→「口令」，doc 注释去 `.password` 表述；弹窗行为（失败清框、成功由父组件关）不变。
- `patch_resets_confirm` 的非凭据名单加 `protectedFolders`、`folderPassword`（同 `rootPath`）。

### 5.7 限速

复用 `auth_rate_limiter`（每 IP 5 次/5min、全局 30 次/5min）。挂在解锁的口令校验前：先 `allow_attempt` → 校验 → 失败记双 scope、成功只记 `record_success(scope)`。429 时口令根本不被校验——与 login 的顺序一致。

## 6. 兼容性与迁移

- **`.password` 立即失效**：升级后盘里现存的 `.password` 文件被忽略（界面里仍隐藏）。原来靠它锁的目录，升级后没被列入清单即公开——管理员要先在新设置里列好并设口令才有保护。README 的验收清单会写明这条。
- **旧解锁 Cookie 失效**：载荷结构变化，`deny_unknown_fields` 使其解码失败，访客重新输一次新口令（7 天内最多一次）。
- **根文件夹切换**：清单是虚拟路径，按新根重新解释（与根自身语义一致）；换根不 bumps 版本号，旧全局 Cookie 在新根下继续有效——因为它证明的是“知道口令”，与根无关。先前 `.password` 时代“换根不误放行”的 Review Focus #1 在新机制下不再是问题：放行条件是口令版本，不是路径。
- **回滚**：旧版本不识三个新键，启动后设置里其余字段不受影响；`.password` 机制恢复生效。

## 7. 测试计划

- `tests/locks.rs` 重写为纯函数单测：祖先锁命中、自身锁、根（`/`）保护全盘、最近祖先优先、兄弟前缀（`/a/b` 不锁 `/a/bc`）、大小写/尾斜杠归一、清单为空恒 `None`、已解锁恒 `None`。
- `tests/api_unlock.rs` 重写：错口令 403 无 Cookie；对口令解锁且 Cookie 标志正确（path=/、HttpOnly、SameSite=Lax、max-age=7d）；全局解锁（开 `/a` 后 `/b` 直接看）；深路径解锁返回最近受保护祖先；无锁路径 404；未设口令 404；公开开关（关 → 401，开 → 可解锁）；口令含尾随空格精确匹配；连续 5 次错后第 6 次 429；旧版本 Cookie 被拒；经 `PUT /api/settings` 设置清单+口令后解锁可用（走真实哈希路径）。
- `tests/api_list.rs` / `api_search.rs` / `api_stream.rs` / `api_state.rs`：锁 fixture 从 Graph 探测 mock 改为设置播种（清单+哈希直写 sled/内存设置），旧 Cookie 改签 `ver` 形态。
- `tests/graph_items.rs`：删 `has_password_file` 两条用例。
- `src/store.rs` 单测：键总数 12（+`session_secret` 前缀扫描口径）、新键往返、旧 JSON（无新字段）解码默认值、哈希格式与校验、损坏哈希恒 false、`Debug` 不泄漏哈希。
- `src/web/cookies.rs` 单测：新载荷往返、无 `ver` 旧载荷拒绝、`ver` 不符拒绝。
- 前端单测：payload diff（文本解析、去空行、未改动省略、口令空白省略）、`settings_form_from_view` 回填、wire 形状。
- 收尾：后端 `cargo test`、前端 host 单测、README 替换 `.password` 描述（简介、根文件夹注、公开访问注、功能表、验收 9/16）。

## 8. 手工验收清单

1. `/admin` 填两行（如 `/相册`、`/私密/文档`）+ 统一口令保存；未登录新开无痕窗口进 `/相册` → 弹窗；输对 → 进入；再进 `/私密/文档` 不再弹窗。
2. 输错 5 次 → 第 6 次 429；正确口令含空格时精确匹配。
3. 关公开访问 → 匿名进受保护目录先吃 401（登录页），口令照样有效（登录后输口令）。
4. 改口令保存后：之前已解锁的浏览器刷新受保护目录 → 重新弹窗；旧口令拒绝。
5. 删光清单保存 → 所有目录直接打开（无弹窗）。
6. 根文件夹改成 `/Photos` 后，清单 `/2024` 锁的是 Photos/2024（虚拟视角）。
7. 盘里放 `.password` 文件 → 任何目录不因此上锁。

## 9. 方案取舍一句话

以“本地配置 + 全局口令 + PBKDF2 哈希”替代“盘内文件 + 逐个口令 + Graph 探测”，砍掉所有锁定路径上的 Graph 往返，解锁判定从网络问题变成内存比较，代价是保护对象从“谁都能在盘里放文件锁”收回“只有管理员能设”。
