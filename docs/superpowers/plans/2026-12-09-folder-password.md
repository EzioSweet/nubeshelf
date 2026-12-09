# 管理面板文件夹密码（统一口令）实施计划

状态：已批准（见 `docs/superpowers/specs/2026-12-09-folder-password-design.md`）

- 分支：`feat/admin-folder-password`（基于 master 的重命名提交 `3c627ad`），完成后合并回 master。
- 路线：TDD，先改失败测试/期望，再改实现；每个任务可独立编译。

## Task 1: store 层 — 三个新设置字段 + PBKDF2

- 文件：`src/store.rs`
- `Settings` 加 `protected_folders: Vec<String>`（`#[serde(default)]`）、`folder_password_hash: String`（default）、`folder_password_version: u64`（default）。
- 新键常量：`PROTECTED_FOLDERS_KEY="meta:protected_folders"`、`FOLDER_PASSWORD_HASH_KEY="meta:folder_password_hash"`、`FOLDER_PASSWORD_VERSION_KEY="meta:folder_password_version"`。
- `load`：清单读 JSON Vec<String>，逐条 `normalize_path`，坏条目丢弃、整体坏回退 `[]`；hash 读字符串；version 解析失败回退 0。
- `write_batch`：写三键（清单 JSON 编码；版本号十进制字符串）。
- `Default` 补三字段；`Debug` 给 hash 打 `<set:bool>`。
- 助手：`pub fn hash_folder_password(pw:&str)->String`（16B 盐，PBKDF2-HMAC-SHA256，200_000 轮，格式 `pbkdf2:sha256$200000$<salt_b64>$<dk_b64>`）；`pub fn verify_folder_password(pw:&str, stored:&str)->bool`（解析失败=false；常量时间 XOR 比对）。
- 手写 PBKDF2：复用 `hmac_sha256` 还是直接 Hmac；dklen=32 单块即可（一个 block）。
- 测试更新：`save_writes_all_ten_settings_keys` → 12 键名单；`defaults_when_empty` 加三断言；`settings_roundtrip`/`json` 往返带新字段；新增哈希往返/错口令/损坏格式/`Debug` 脱敏用例；旧 JSON 无新字段解码为默认。

## Task 2: cookies — 解锁载荷改为 {exp, ver}

- 文件：`src/web/cookies.rs`
- `UnlockPayload { exp: i64, ver: u64 }`（保留 `deny_unknown_fields`）。
- `sign_unlock(secret, exp, ver)` / `verify_unlock(secret, token, now) -> Option<UnlockPayload>`。
- 测试：往返、旧 `{exp, paths}` 载荷拒绝、过期拒绝、`ver` 不符拒绝（在 api 层测，cookies 层只测形状）。

## Task 3: guard 重写为纯函数 + 删 Graph 探测

- 文件：`src/web/guard.rs`、`src/graph/items.rs`、`src/lib.rs`、`src/web/mod.rs`（如导出路径变）
- guard.rs：删 struct/Cache/probe；新增：
  - `pub fn locked_at(path:&str, protected:&[String], unlocked:bool) -> Option<String>`
  - `pub fn nearest_protected(path:&str, protected:&[String]) -> Option<String>`
  - 共用内部 `first_protected_ancestor(path, protected)`：`normalize` 后沿自身→祖先查集合，返回归一后的虚拟路径。
  - **不做 `active` 判断**（调用方负责：hash 非空且清单非空才调）。
  - `filter_hidden` 保留。
- items.rs：删 `has_password_file` 与 `password_of`；`grep` 确认引用清零后删。
- lib.rs：删 `AppState.guard` 字段、构造行、import。

## Task 4: api — 设置契约 + 新解锁端点 + 调用点改线

- 文件：`src/web/api.rs`
- `SettingsView` 加 `protected_folders: Vec<String>`、`has_folder_password: bool`；`new()` 从 settings 填（hash 非空）。
- `SettingsBody` 加 `protected_folders: Option<Vec<String>>`、`folder_password: Option<String>`。
- `put_settings`：`protected_folders` 逐条 `normalize_path`（非法 → 400 点名条目），去重排序；`folder_password` 非空（`keep_if_empty`）→ `hash_folder_password` + `folder_password_version = current+1`（checked_add，溢出 500）。禁止两字段以外的副作用：不删 refresh token。
- 新增助手：`folder_lock_active(settings)->bool`、`folder_unlocked(req,state,settings_snapshot)->bool`（verify_unlock + ver 相等 + active）。
- 删 `merged_unlocks`、`UNLOCK_LIST_LIMIT`、`PASSWORD_FILE_LIMIT`、`unlock_cookie` 改签名（`sign_unlock(secret, exp, ver)`）。
- `unlock` 重写：`require_read` → `allow_attempt` → normalize（400）→ 快照 → `!active` 或 `nearest_protected(path)==None` → 404 → `verify_folder_password`（错：`record_failure` 双 scope + 403；对：`record_success(scope)` + Cookie + `{path}`）。
  - 保持函数为 `pub async fn unlock`，路由不变。
- `list`：`let active=...; let unlocked=...; if active && !unlocked { if let Some(locked_at)=guard::locked_at(...) ... }` —— 折叠成一个 helper `check_lock(state, path, req) -> Result<Option<String>, ApiError>`？保持简单：快照一次 settings，算 active/unlocked，调纯函数。
- `search`：每 parent 的 `locked` 计算改纯判定（active 时 `locked_at(parent).is_some()`，inactive 时 false）；每请求算一次 active/unlocked，只读 settings 一次（注意 `root` 已有快照逻辑，顺路）。
- `file_path`：同 list。
- `staged_settings`：新字段从 `current` 继承（setup 重跑不清保护配置）。
- 编译收口：`grep -n "guard\." src/web/api.rs` 必须为空（改模块函数后如 `locked_at` 与 handler 同名冲突，用 `crate::web::guard::locked_at` 全路径或改名 `locked_ancestor`——定为 `guard::locked_at`，handler 内用全路径）。

## Task 5: 后端测试重写

- `tests/locks.rs`：整体重写为纯函数测试（无 MockServer）。保留 `filter_hidden` 与 `Caches` 用例。删对 `Guard`/`probe_path` 的全部引用。
- `tests/api_unlock.rs`：整体重写。fixture 的 `authorized` 增加参数播种：`protected_folders` + 口令 → 用 `hash_folder_password("pw")` 写内存 settings（`..Settings::default()` 带新字段），token manager 同步更新。删 `mount_locked/mount_probe/mount_content/probe_path/content_path`。
  - 用例：错口令 403 无 Cookie；对口令 200 + Cookie 标志；全局（unlock `/a` 后 list `/b` 亦开）；深路径返回最近祖先；无锁 404；未设口令 404；公开开关 401/200；尾随空格精确；429（连错 5 次第 6 次 429）；旧 shapes Cookie（sign 旧载荷）被拒；PUT 设置后解锁（admin session 铸造方式镜像 api_auth.rs 的 fixture：已登录会话 + PUT /api/settings）。
- `tests/api_list.rs`：`a_directory_with_its_own_password_is_locked` 改播种；`sign_unlock(secret, exp,&["/a"])` 调用点（546/574/600/629）改 `sign_unlock(secret, exp, ver)`，被测 settings 的 `folder_password_version` 与之对齐；删 probe mock（184-186 区段的 `mount_locked` 类 helper 与调用点）。
- `tests/api_search.rs`：删 probe_mock（181-183），锁场景改播种；搜索用例中若有 unlock cookie 构造同上改。
- `tests/api_stream.rs`：920 行附近 `sign_unlock` 改签；312-321 `probe` helper 与其调用点改播种。
- `tests/api_state.rs`：146 附近 probe helper 改播种（若其用例依赖锁常量）。
- `tests/graph_items.rs`：删 `password_file_probe_maps_200_to_true_and_404_to_false` 与 `root_password_probe_uses_the_bare_root_not_a_path_expression`，及 `password_of`/`mount` 残留。
- `tests/api_admin.rs`、`api_auth.rs`、`api_setup.rs`、`api_migration.rs`：扫 `Settings {` 字面量——凡是显式列全字段的补三字段（`folder_password_hash: String::new()` 等）或确认走了 `..Settings::default()`；`save_writes_all_ten_settings_keys` 在 api_admin 的对应断言同步 12 键；`stored_settings()` 期望对象补字段。
- `grep -rn "\.password" src tests` 只允许剩：`filter_hidden` 注释、README 旧描述（Task 7 处理）、search_index 注释。

## Task 6: 前端

- `frontend/src/types.rs`：`SettingsView` 加 `protected_folders: Vec<String>`、`has_folder_password: bool`。`settings_view_matches_wire_shape` 加字段断言。
- `frontend/src/api/settings.rs`：
  - `SETTINGS_FIELDS` 9→11，加 `"protectedFolders"`、`"folderPassword"`。
  - `SettingsPayload` 加两字段（Option，skip_none）；`is_empty` 同步。
  - `SettingsForm` 加 `protected_folders_text: String`、`folder_password: String`。
  - `settings_form_from_view`：`protected_folders_text = view.protected_folders.join("\n")`；`folder_password = ""`。
  - `build_settings_payload`：文本按行 trim 滤空 → Vec；与 `view.protected_folders` 比较（都归一？服务端归一后回显，视图里的已是归一值；前端按行 trim 后直接比，无尾斜杠等差由服务端去重排序兜底——但为免“未改动却提交”，前端也做小写+去尾斜杠的轻归一……定：前端只 trim 行与滤空行、原样比较，服务端归一是权威；差异仅在书写形式时清空列表再保存的边角可接受）。`folder_password` 非空白才提交原文。
- `frontend/src/views/admin_settings.rs`：
  - `patch_resets_confirm` 非凭据名单加 `"protectedFolders"`、`"folderPassword"`。
  - 新增「目录保护」section：textarea（id=protectedFolders，rows=4，mono）+ 口令输入（id=folderPassword，type=password，placeholder 随 has_folder_password 变「留空保持不变」）。提示文案见 spec §5.6。
  - `field()` helper 只支持单 control，textarea 直接内联或给 control 传入 html 即可（field 的 control 参数是 Html，可塞 textarea）。
  - 测试 fixture `stored()` 补两字段；`loaded_from_view...` 断言 unchanged payload 仍空（注意：form.protected_folders_text 由 view 拼出，parse 回 [] 应等于 view 的 []）。
- `frontend/src/components/lock_modal.rs`：标签「文件夹口令」→「口令」；doc 注释 `.password` 表述改「该目录被管理员设置为受保护目录」。
- `frontend/src/api/browser.rs`：doc 注释去掉 `.password` 张力描述（59-61 行）。
- `frontend/tests/*`：扫 `SettingsView {` 字面量补两字段；build_contract 若断言 embed 产物不变则无需动。

## Task 7: README + 文档收尾

- README：简介（行 3）、根文件夹条（118）、公开访问条（149）、功能表（255）、验收 9（272）与 16（279）、行 246 长句——替换为新机制表述（管面板清单 + 统一口令，`.password` 不再生效，升级注意条：先在新设置里列好再依赖）。
- 顺带把旧 specs/plans 里描述 `.password` 的当前状态描述不动（历史文档），仅 README 与本 spec/plan 为准。

## Task 8: 验证、提交、合并

- 后端：`cargo test`（含 doctest 无）、`cargo fmt --check`（仓库风格：仓库已有不 fmt 的部分？跑 `cargo fmt` 只在本次改动文件上格式化，若全仓 fmt 改动膨胀则手动对齐）。
- 前端：`cargo test`（frontend/Cargo.toml，host 侧；构建契约测试可能要求 wasm 产物——看其断言，若失败点与 embed 有关按既有命令处理：仓库里前端构建走 trunk？以 frontend README/build_contract 为准）。
- `git add` 本次文件（不带未跟踪杂文件），在 `feat/admin-folder-password` 上提交（commit 按任务拆 3-4 个：后端 / 后端测试 / 前端 / 文档）。
- 切回 master，`git merge --no-ff feat/admin-folder-password`，master 上再跑两套测试，删分支。

## 风险与注意

- `settings_round_trip_through_json`（store.rs 测试）字面量含新字段后，旧 JSON 解码用例（617 行那串）仍必须解出并断言新字段默认——保留并加断言。
- `PendingEnrollment.settings: Option<Settings>` 的 serde：旧 pending 记录（进行中绑定）在部署间隙解码时新字段取 default，安全。
- Search handler 每请求只多读一次 settings 快照（clone 含 hash 字符串，廉价）；判定纯内存，删掉 `locked_at` 的 await 后错误映射消失。
- `pub const UNLOCK_LIST_LIMIT` 被 tests/api_unlock 引用——重写时一并删除该用例文件里的引用。
