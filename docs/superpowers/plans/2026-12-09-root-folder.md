# Root Folder (rootPath) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 新增可设置的根文件夹 `rootPath`（默认 `/`，初始化向导与 `/admin` 均可填），浏览器以虚拟路径浏览，真实根仅在后端边界拼接，访客无法越出根。

**Architecture:** `Settings.root_path`（归一后存 sled `meta:root_path`）经 `/api/setup` 暂存与 `/api/settings` 进出；在 `src/web/api.rs` 的入口用 `join_root` 把虚拟路径拼成真实 Graph 路径，Guard 在真实层沿“自身→根”走锁、对外返回虚拟锁定目录；列表/直链/缩略图缓存与解锁 Cookie 一律用真实路径为键/内容。前端只改两处表单与设置类型，浏览器路径逻辑零改动。

**Tech Stack:** Rust 1.82+（后端 MSRV 1.82，不升）、Actix Web 4、sled 0.34、serde；前端 Yew 0.23 + Trunk；测试 wiremock（后端集成）与 `cargo test`（前端 host 测试）。

**Spec:** `docs/superpowers/specs/2026-12-09-root-folder-design.md`（实现者须同时读 spec；本计划只补充 spec 未定的签名、测试名与命令）

## Global Constraints

- 默认值与兼容：`rootPath` 默认 `/`；sled 缺键、`Settings` 的 serde 缺字段、存量解锁 Cookie（默认根下）都必须读成现行行为，见 spec §5.1/§5.4。
- 存储形态：`meta:root_path` 存**已归一**值——`normalize_path` 语义（NFC、小写、前导 `/`、无尾斜杠）且两端空白已 trim、空串存 `/`。
- Wire 名：JSON 字段 `rootPath`，仅管理员 `/api/settings`；`GET /api/config` 七字段不得增删。
- 不改 Graph 层签名（`src/graph/items.rs` 的 `list_children/download_url/fetch_content/thumbnail_url/has_password_file` 仍收绝对路径）；翻译只发生在 `src/web/api.rs` 与 `src/web/guard.rs`。
- 不查根存在性、不查是否文件夹（spec §4.3）：只做语法归一/拒绝，错误响应是 400 `bad_request`、中文消息以“根文件夹路径无效：”开头。
- 改根不是凭据变更：不进 `credentials_changed`、不删 refresh token、前端不弹重新授权确认。
- 构建顺序不变：后端集成测试前必须先有 `frontend/dist`（无则跑 `(cd frontend && trunk build --release --locked)`）；前端测试用 `cargo test --manifest-path frontend/Cargo.toml` 与后端分开跑。

## Review Focus

spec 未逐条写、但真实用户最可能踩中的输入/状态，每条都在所属任务里有测试钉住：

1. 管理员先在旧根下解锁了目录、之后改根——旧解锁 Cookie 不得放行**新根自身**的 `.password`（Cookie 存真实路径）。→ Task 6 测试 `old_unlock_cookie_does_not_open_the_new_root_lock`。
2. 根下某目录刚被加上内容并进了列表缓存，管理员立刻改根——访客必须立刻看到新根的列表，不能吃旧根缓存（缓存按真实路径键）。→ Task 5 测试 `listing_after_root_change_is_not_served_from_the_old_root_cache`。
3. 含非法根路径的保存请求整单拒绝：同 body 里若还带站点标题改动，该标题也不得落盘；初始化路径下非法根不得占用待绑定槽。→ Task 4 测试 `put_settings_rejects_an_invalid_root_path_without_writing_anything`、`setup_rejects_an_invalid_root_path_before_staging`。
4. 访客构造指向根兄弟目录/上层的路径（根 `/media` 时请求虚拟 `/media`，或带 `..`）不能看到根外内容：前者只会拼到 `/media/media`，后者被 `normalize_path` 拒绝。→ Task 5 测试 `a_virtual_path_cannot_name_a_sibling_of_the_root`。
5. `/admin` 把根字段清空必须真的改回 `/`（而不是被“留空=保持”吞掉），且根为 `/` 时清空再保存是无操作、不发送冗余键。→ Task 7 测试 `root_path_clearing_sends_slash_and_unchanged_root_is_omitted`。

## File Structure

| 文件 | 责任 | 变更任务 |
|---|---|---|
| `src/util.rs` | `normalize_root_path`、`join_root`、`strip_root` | 1 |
| `src/store.rs` | `Settings.root_path` 持久化（load 回退 `/`、10 键 batch、serde 默认） | 2 |
| `src/web/guard.rs` | 锁检查改“虚拟入参、真实层走根、虚拟锁定目录出参” | 3 |
| `src/web/api.rs` | 设置/初始化 wire、handler 入口的根拼接、解锁 Cookie 真实路径、脱敏传根 | 3、4、5 |
| `src/cache.rs`、`src/lib.rs` | 键语义与“九键”注释更正（逻辑在 api 层） | 2、5 |
| `tests/locks.rs` | Guard 新签名与根边界用例 | 3 |
| `tests/api_auth.rs` | 设置的 rootPath 接口测试 | 4 |
| `tests/api_setup.rs` | 初始化暂存/提交/拒绝的 rootPath 测试 | 4 |
| `tests/api_list.rs`、`tests/api_stream.rs` | 路径翻译与缓存集成测试 | 5 |
| `tests/api_unlock.rs`、`tests/api_state.rs` | 解锁真实路径与收藏脱敏集成测试 | 6 |
| `frontend/src/types.rs` | `SettingsView.root_path` | 7 |
| `frontend/src/api/setup.rs` | `SetupForm/SetupPayload.root_path` | 7 |
| `frontend/src/api/settings.rs` | `SettingsPayload/SettingsForm.root_path` 与“清空发 `/`”的 diff 例外 | 7 |
| `frontend/src/views/setup_view.rs` | 初始化向导根文件夹字段 | 8 |
| `frontend/src/views/admin_settings.rs` | `/admin` 站点区根文件夹字段、`patch_resets_confirm` 豁免 | 8 |
| `README.md` | 字段/验收/API 说明 | 9 |

---

### Task 1: 路径工具——归一、拼接、剥根

**Files:**
- Modify: `src/util.rs`（`normalize_path`/`parent_dirs` 之后新增三个函数 + 单测）

**Interfaces:**
- Consumes: 既有 `normalize_path(raw: &str) -> Result<String, InvalidPath>`
- Produces:
  - `pub fn normalize_root_path(raw: &str) -> Result<String, InvalidPath>`
  - `pub fn join_root(root: &str, path: &str) -> String`
  - `pub fn strip_root(root: &str, real: &str) -> Option<String>`

语义定版（spec §4.2/§4.3）：三者入参均假定已是归一形态（root 归一后无尾斜杠、`/` 例外；`path` 是归一虚拟路径），不做二次归一。

- [ ] **Step 1: Write the failing tests**

在 `src/util.rs` 的 `#[cfg(test)] mod tests` 末尾加：

```rust
#[test]
fn normalize_root_path_cases() {
    assert_eq!(normalize_root_path("").unwrap(), "/");
    assert_eq!(normalize_root_path("   ").unwrap(), "/");
    assert_eq!(normalize_root_path("Photos").unwrap(), "/photos");
    assert_eq!(normalize_root_path(" /Photos/2024/ ").unwrap(), "/photos/2024");
    assert_eq!(normalize_root_path("/").unwrap(), "/");
    assert_eq!(normalize_root_path("/a/../b").unwrap_err(), InvalidPath::DotSegment);
    assert_eq!(normalize_root_path("/a//b").unwrap_err(), InvalidPath::EmptySegment);
}

#[test]
fn join_and_strip_root_cases() {
    assert_eq!(join_root("/", "/a/b"), "/a/b");
    assert_eq!(join_root("/", "/"), "/");
    assert_eq!(join_root("/photos", "/"), "/photos");
    assert_eq!(join_root("/photos", "/2024/x.mp4"), "/photos/2024/x.mp4");
    // 往返：strip 是 join 在根下路径上的逆
    assert_eq!(strip_root("/photos", "/photos"), Some("/".to_string()));
    assert_eq!(strip_root("/photos", "/photos/2024"), Some("/2024".to_string()));
    assert_eq!(strip_root("/", "/a"), Some("/a".to_string()));
    assert_eq!(strip_root("/photos", "/other"), None);
    assert_eq!(strip_root("/photos", "/photos-other"), None);
}
```

注意 `strip_root("/photos", "/photos-other")` 须为 `None`：前缀剥离必须在段边界上——real 等于 root 或以 `root + "/"` 开头才算在根下（Guard 传进来的路径构造上总在根下，这个 None 只是防御性契约，写进测试钉住）。

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --lib normalize_root_path`
Expected: 编译失败（三个函数不存在）。

- [ ] **Step 3: Implement**

```rust
/// A configured root folder, as stored: trimmed, then normalized; blank means the drive root.
pub fn normalize_root_path(raw: &str) -> Result<String, InvalidPath> {
    normalize_path(raw.trim())
}

/// The real drive path of virtual `path` under configured `root` (both already normalized).
pub fn join_root(root: &str, path: &str) -> String {
    if root == "/" {
        path.to_string()
    } else if path == "/" {
        root.to_string()
    } else {
        format!("{root}{path}")
    }
}

/// The virtual path of `real` under `root`, or `None` when `real` is not at or below the root.
pub fn strip_root(root: &str, real: &str) -> Option<String> {
    if root == "/" {
        return Some(real.to_string());
    }
    if real == root {
        return Some("/".to_string());
    }
    real.strip_prefix(root)
        .filter(|rest| rest.starts_with('/'))
        .map(str::to_string)
}
```

- [ ] **Step 4: Run tests**

Run: `cargo test --lib util`
Expected: PASS（含既有 util 测试无回归）。

- [ ] **Step 5: Commit**

```bash
git add src/util.rs
git commit -m "feat: add root-path normalization and join/strip helpers"
```

### Task 2: `Settings.root_path` 持久化

**Files:**
- Modify: `src/store.rs`（结构体、Debug、Default、`load`、`write_batch` 注释 + 单测）
- Modify: `src/lib.rs:30` 注释中若有 “nine” 相关表述一并改成 ten

**Interfaces:**
- Consumes: Task 1 的 `normalize_root_path`
- Produces:
  - `pub(crate) const ROOT_PATH_KEY: &str = "meta:root_path";`（放 `PUBLIC_ACCESS_KEY` 附近，`load`/`write_batch` 都用它）
  - `Settings.root_path: String`（serde 默认 `/`，见 Step 3）

- [ ] **Step 1: Write the failing tests**

在 `src/store.rs` tests 中新增（既有字面量构造靠 `..Settings::default()` 兜底，只需给新用例显式写 `root_path`）：

```rust
#[test]
fn root_path_defaults_and_missing_key_is_slash() {
    assert_eq!(Settings::default().root_path, "/");
    let d = tempfile::tempdir().unwrap();
    let s = store(d.path());
    assert_eq!(Settings::load(&s).unwrap().root_path, "/");
    // 空串与损坏值同样回退 "/"，不能起不来服务
    s.set_str("meta:root_path", "").unwrap();
    assert_eq!(Settings::load(&s).unwrap().root_path, "/");
    s.set_str("meta:root_path", "/a/../b").unwrap();
    assert_eq!(Settings::load(&s).unwrap().root_path, "/");
    // 合法但未归一的存量值在读出时归一
    s.set_str("meta:root_path", "/Photos/2024/").unwrap();
    assert_eq!(Settings::load(&s).unwrap().root_path, "/photos/2024");
}

#[test]
fn root_path_roundtrips_through_save_load_and_json() {
    let saved = Settings { root_path: "/photos/2024".into(), ..Settings::default() };
    let d = tempfile::tempdir().unwrap();
    { let s = store(d.path()); saved.save(&s).unwrap(); }
    let s = store(d.path());
    assert_eq!(Settings::load(&s).unwrap(), saved);
    // 待绑定记录里的旧 JSON（无 root_path 字段）解码为 "/"
    let legacy: Settings = serde_json::from_str(
        r#"{"site_title":"t","site_password":"","public_access":true,"stream_mode":"redirect","site_logo":"","tenant":"organizations","client_id":"","client_secret":"","redirect_uri":""}"#,
    ).unwrap();
    assert_eq!(legacy.root_path, "/");
}
```

同时修订既有测试：`save_writes_all_nine_settings_keys` 改名为 `save_writes_all_ten_settings_keys`，期望键序在 `meta:public_access` 与 `meta:site_logo` 之间插入 `"meta:root_path"`；`defaults_when_empty` 断言补 `st.root_path == "/"`。

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --lib store::`
Expected: 编译失败（无 `root_path` 字段）。

- [ ] **Step 3: Implement**

- 结构体加字段与默认函数：

```rust
/// The folder the browser sees as its root, as a normalized drive path; "/" is the whole drive.
#[serde(default = "default_root_path")]
pub root_path: String,
```
模块级加 `fn default_root_path() -> String { "/".to_string() }`。
- `Default` 加 `root_path: "/".to_string()`；手写 `Debug` 加 `.field("root_path", &self.root_path)`。
- `load` 的 `Ok(Self { … })` 中加（`store.rs` 顶部加 `use crate::util::normalize_root_path;`，与现有 import 合并）：

```rust
root_path: match store.get_str(ROOT_PATH_KEY)? {
    Some(value) => normalize_root_path(&value)
        .unwrap_or_else(|_| default.root_path.clone()),
    None => default.root_path.clone(),
},
```
- `write_batch` 加 `batch.insert(ROOT_PATH_KEY.as_bytes(), self.root_path.as_bytes());`，doc 注释 “nine settings keys”→“ten settings keys”。`src/lib.rs` 中同类注释同步。

- [ ] **Step 4: Run tests**

Run: `cargo test --lib store::`
Expected: PASS。

- [ ] **Step 5: Commit**

```bash
git add src/store.rs src/lib.rs
git commit -m "feat: persist the configured root folder in Settings"
```

### Task 3: Guard 改为根内锁（虚拟入/出参、真实层行走）

**Files:**
- Modify: `src/web/guard.rs`（公开方法签名、内部行走、`self_and_ancestors` 改造）
- Modify: `src/web/api.rs`（调用点传 root：`list`、`file_path`、`unlock`、`locked_row_dirs` 及两个收藏/最近读取点；新增 `root_path(state)` 快照 helper，放 `stream_mode(state)` 旁）
- Test: `tests/locks.rs`（全部既有调用加根参，新增根边界用例）

**Interfaces:**
- Consumes: Task 1 的 `join_root`/`strip_root`
- Produces:
  - `pub async fn locked_at(&self, path: &str, unlocked: &[String], root: &str) -> Result<Option<String>, GraphError>`
  - `pub async fn nearest_lock(&self, path: &str, root: &str) -> Result<Option<String>, GraphError>`
  - `async fn root_path(state: &AppState) -> String`（api.rs 私有，后续 Task 4/5 复用）

语义定版（spec §4.2/§4.5）：`path` 与返回值是虚拟路径；`unlocked` 是**真实路径**集合（Cookie 内容，Task 6 起调用点保证）；探测只沿真实祖先走到 root 为止（含 root），返回值经 `strip_root` 转虚拟。root 入参在 Guard 内先过既有 `normalized()`，调用方传的已是归一存储值。

- [ ] **Step 1: Write the failing tests**

`tests/locks.rs` 既有调用全量改形：`.locked_at(X, Y)` → `.locked_at(X, Y, "/")`，`.nearest_lock(X)` → `.nearest_lock(X, "/")`（默认根下语义与行走序列逐字不变，既有期望不动）。再新增：

```rust
#[tokio::test]
async fn locks_stop_at_the_root_and_report_virtual_dirs() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/media", 1).await;
    // 虚拟 "/x" 的真实祖先是 /media/x（无锁）与 /media（有锁）：命中根自身，返回虚拟 "/"
    assert_eq!(
        fixture.guard.locked_at("/x", &[], "/media").await.unwrap(),
        Some("/".to_string())
    );
    // 盘根的 .password 从未被探测
    let requests = fixture.server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.url.path() != "/v1.0/me/drive/root:/.password"));
}

#[tokio::test]
async fn a_lock_above_the_root_does_not_lock_the_virtual_tree() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/", 0).await; // 盘根有锁，但根之下没有
    assert_eq!(fixture.guard.locked_at("/x", &[], "/media").await.unwrap(), None);
}

#[tokio::test]
async fn nearest_lock_returns_the_virtual_ancestor_under_the_root() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/media/sub", 1).await;
    assert_eq!(
        fixture.guard.nearest_lock("/sub/deep/file", "/media").await.unwrap(),
        Some("/sub".to_string())
    );
}

#[tokio::test]
async fn unlocked_entries_are_real_paths_not_virtual_ones() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/media/sub", 1).await;
    // 真实路径条目精确命中真实锁定目录
    assert_eq!(
        fixture.guard
            .locked_at("/sub/x", &unlocked(&["/media/sub"]), "/media")
            .await
            .unwrap(),
        None
    );
    // 虚拟拼写 "/sub" 不匹配真实目录 /media/sub 本身（探测结果已被缓存，第二次只比对集合）
    assert_eq!(
        fixture.guard
            .locked_at("/sub/x", &unlocked(&["/sub"]), "/media")
            .await
            .unwrap(),
        Some("/sub".to_string())
    );
}
```

注：`mount_locked("/", 0)` 依赖 wiremock 的 `expect(0..)`——若该夹具的 `expect(times)` 在 times=0 时行为不符预期（如立即校验），改用不断言次数的挂载方式（`Mock::given(...).respond_with(200)` 不设 `.expect`），以“结果为 `None`”本身为断言。

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --test locks`
Expected: 编译失败（签名不符）。

- [ ] **Step 3: Implement Guard**

```rust
pub async fn locked_at(
    &self,
    path: &str,
    unlocked: &[String],
    root: &str,
) -> Result<Option<String>, GraphError> {
    let unlocked: HashSet<String> = unlocked.iter().map(|entry| normalized(entry)).collect();
    self.first_lock(path, root, Some(&unlocked)).await
}

pub async fn nearest_lock(
    &self,
    path: &str,
    root: &str,
) -> Result<Option<String>, GraphError> {
    self.first_lock(path, root, None).await
}

async fn first_lock(
    &self,
    path: &str,
    root: &str,
    unlocked: Option<&HashSet<String>>,
) -> Result<Option<String>, GraphError> {
    let root = normalized(root);
    let virtual_path = normalized(path);
    let real_path = join_root(&root, &virtual_path);
    for dir in self_and_ancestors_under_root(&real_path, &root) {
        if self.locked(&dir).await? && !unlocked.is_some_and(|set| set.contains(&dir)) {
            // dir 构造上必在根下，strip_root 的 None 分支不可达；防御性回到根
            return Ok(Some(
                strip_root(&root, &dir).unwrap_or_else(|| "/".to_string()),
            ));
        }
    }
    Ok(None)
}
```

`self_and_ancestors_under_root(real_path, root)`：从自身起逐级 `parent_dirs(&current).pop()`（无则 `/`），**current 等于 root 时停**（含 root），返回真实目录序（自身在前）。保留 `normalized()` 与 `locked()`（缓存键即真实 dir）不变；删除旧 `self_and_ancestors`（其在虚拟层到 `/` 的语义被新行走取代，`parent_dirs` 的 util 单测不受影响）。

`src/web/api.rs` 同步改调用点（保持本提交整体可编译、根 `/` 时行为不变）：新增 helper

```rust
/// The configured root folder snapshot, read once per handler like `stream_mode`.
async fn root_path(state: &AppState) -> String {
    state.settings.read().await.root_path.clone()
}
```

`list`/`file_path` 在归一后各取一次 `let root = root_path(state).await;` 并以 `&root` 传 Guard；`unlock` 传给 `nearest_lock(&path, &root)`（口令文件路径的真实化留 Task 6）；`locked_row_dirs` 签名加 `root: &str` 参数并透传，`list_favorites`/`list_recent` 各取一次快照传入。`unlocked_paths` 本任务不动（Task 6 改其文档语义）。

- [ ] **Step 4: Run tests**

Run: `cargo test --test locks && cargo test --lib guard`
Expected: PASS（既有用例期望不变 + 4 个新用例）。

- [ ] **Step 5: Commit**

```bash
git add src/web/guard.rs src/web/api.rs tests/locks.rs
git commit -m "feat: bound directory-lock checks to the configured root"
```

### Task 4: 设置与初始化的 `rootPath` wire（校验、暂存、落盘、不触发重授权）

**Files:**
- Modify: `src/web/api.rs`（`SetupBody`、`staged_settings`、`setup` 校验、`SettingsView`、`SettingsBody`、`put_settings`、新增 `validated_root_path`）
- Test: `tests/api_auth.rs`、`tests/api_setup.rs`

**Interfaces:**
- Consumes: Task 2 的 `Settings.root_path`、Task 1 的 `normalize_root_path`
- Produces（私有签名，后续任务依赖其语义）:
  - `fn validated_root_path(value: &str) -> Result<String, ApiError>`
  - `SettingsView.root_path`（wire `rootPath`）、`SettingsBody.root_path: Option<String>`、`SetupBody.root_path: String`
  - `fn staged_settings(body: SetupBody, current: &Settings, root_path: String) -> Settings`

- [ ] **Step 1: Write the failing tests**

在 `tests/api_auth.rs`（复用其 `Fixture::configured/get_settings/put_settings/stored_settings`）新增：

```rust
#[actix_web::test]
async fn put_settings_root_path_normalizes_persists_and_keeps_the_token() {
    let fx = Fixture::new().await;
    fx.configured("").await;
    fx.seed_refresh_token();
    let session = fx.session();
    let res = fx.put_settings(Some(&session), json!({ "rootPath": " /Photos/2024/ " })).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["rootPath"], "/photos/2024");
    assert_eq!(fx.stored_settings().root_path, "/photos/2024");
    // 改根不是凭据变更：授权不掉
    assert_eq!(fx.stored_refresh_token().as_deref(), Some("rt1"));
    // 清空 = 改回全盘
    let res = fx.put_settings(Some(&session), json!({ "rootPath": "" })).await;
    assert_eq!(res.json()["rootPath"], "/");
    assert_eq!(fx.stored_settings().root_path, "/");
}

#[actix_web::test]
async fn put_settings_rejects_an_invalid_root_path_without_writing_anything() {
    let fx = Fixture::new().await;
    fx.configured("").await;
    let before = fx.stored_settings();
    let res = fx
        .put_settings(Some(&fx.session()), json!({ "siteTitle": "不应写入", "rootPath": "/a/../b" }))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(fx.stored_settings().site_title, before.site_title);
    assert_eq!(fx.stored_settings().root_path, before.root_path);
}

```

init 侧（`tests/api_setup.rs` 的 harness，`setup_body()`/`pending_exists()`/`code()`/`stored_settings()` 均为其既有成员）新增：

```rust
#[actix_web::test]
async fn setup_rejects_an_invalid_root_path_before_staging() {
    let f = Fixture::new().await;
    let mut bad = setup_body();
    bad["rootPath"] = json!("/a//b");
    let res = f.setup(bad).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(!f.pending_exists(), "rejected setup must not stage an enrollment");
}

#[actix_web::test]
async fn setup_stages_and_commits_the_root_path() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["rootPath"] = json!("/Media");
    let started = f.setup(body).await;
    assert!(started.status.is_success(), "start failed: {}", started.text());
    let cookie = started.cookie_value(SETUP_COOKIE);
    let confirmed = f.confirm(Some(&cookie), &f.code()).await;
    assert!(confirmed.status.is_success(), "confirm failed: {}", confirmed.text());
    assert_eq!(f.stored_settings().root_path, "/media");
}
```

另修订既有 settings 用例（`tests/api_auth.rs`）：`GET /api/settings` 的字段集合断言加入 `"rootPath"`，且默认值为 `"/"`。

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --test api_auth --test api_setup root_path`
Expected: 编译失败/断言失败（无 `rootPath` 字段）。

- [ ] **Step 3: Implement**

`src/web/api.rs`：

1. import 加 `normalize_root_path`；在 `validate_redirect_uri` 旁加：

```rust
/// A root folder must be a path the same normalization accepts; blank reads as the drive root.
fn validated_root_path(value: &str) -> Result<String, ApiError> {
    normalize_root_path(value)
        .map_err(|error| ApiError::bad_request(format!("根文件夹路径无效：{error}")))
}
```

2. `SetupBody` 在 `site_logo` 后加 `#[serde(default)] pub root_path: String`。`staged_settings` 签名加 `root_path: String` 参数，字面量里加 `root_path,`。`setup` handler 在现有 redirect 校验之后、清过期记录之前加（必须在暂存之前拒绝，Review Focus #3）：

```rust
let root_path = validated_root_path(&body.root_path)?;
```

并把 `staged_settings(body, &current)` 改为 `staged_settings(body, &current, root_path)`。

3. `SettingsView` 在 `site_logo` 后加 `root_path: String`，`new()` 里 `root_path: settings.root_path.clone()`。
4. `SettingsBody` 在 `site_logo` 后加 `#[serde(default)] root_path: Option<String>`。
5. `put_settings` 在取锁之前、与 redirect 校验同段加：

```rust
let root_path = match body.root_path.as_deref() {
    Some(value) => Some(validated_root_path(value)?),
    None => None,
};
```

写回时（`current` 快照之后）加 `if let Some(value) = root_path { settings.root_path = value; }`。`credentials_changed` 的表达式**原样不动**（不加 root 比较）。

- [ ] **Step 4: Run tests**

Run: `cargo test --test api_auth --test api_setup`
Expected: PASS（含修订后的既有 settings 用例与 api_setup 既有用例；按 Global Constraints 先确认 `frontend/dist` 存在）。

- [ ] **Step 5: Commit**

```bash
git add src/web/api.rs tests/api_auth.rs tests/api_setup.rs
git commit -m "feat: accept rootPath in setup and settings"
```

### Task 5: 列表与文件端点的路径翻译 + 缓存按真实路径键

**Files:**
- Modify: `src/web/api.rs`（`list`、`file_path`，import 增加 `join_root`）
- Modify: `src/cache.rs`（doc 注释改“keyed by real, root-joined path”）
- Test: `tests/api_list.rs`、`tests/api_stream.rs`

**Interfaces:**
- Consumes: Task 1 `join_root`、Task 3 `root_path(state)` 快照 helper、Task 3 的 Guard 新签名
- Produces: `file_path` 的返回值语义变为**真实路径**（`Ok(join_root(&root, &normalized))`）；其调用方（stream/preview/raw/thumb）签名与用法不变——它们只用返回值做 Graph 请求、扩展名与 basename。`ListResponse.path` 继续是虚拟路径。

- [ ] **Step 1: Write the failing tests**

`tests/api_list.rs` 的 `Fixture::authorized` 旁加一个同形 helper（不动既有调用）：

```rust
/// 如 authorized，但把根设为 `root`（直接写内存设置，镜像 put_settings 发布后的状态）。
async fn authorized_rooted(&self, root: &str) {
    let settings = Settings {
        tenant: TENANT.to_string(),
        client_id: "client-id".to_string(),
        client_secret: "client-secret".to_string(),
        public_access: true,
        root_path: root.to_string(),
        ..Settings::default()
    };
    self.state.store.set_str("meta:refresh_token", "rt1").expect("seed refresh token");
    *self.state.settings.write().await = settings.clone();
    self.state.tokens.update_settings(&settings);
}
```

新增用例（`mount_children(dir,…)` 的 dir 一律指**真实** Graph 目录）：

```rust
#[actix_web::test]
async fn the_virtual_root_lists_the_configured_folder() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.mount_children("/media", json!({"value": [folder("1", "sub"), file("2", "a.txt")]}), 1).await;
    let res = f.get("/api/list").await; // 前端根目录的发法：不带 path
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["path"], "/");
    assert_eq!(res.names(), ["sub".to_string(), "a.txt".to_string()]);

    f.mount_children("/media/sub", json!({"value": [file("3", "b.txt")]}), 1).await;
    let res = f.get("/api/list?path=/sub").await;
    assert_eq!(res.json()["path"], "/sub");
    assert_eq!(res.names(), ["b.txt".to_string()]);
}

#[actix_web::test]
async fn a_virtual_path_cannot_name_a_sibling_of_the_root() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    // 虚拟 "/media" 被拼到根之下，成为 /media/media；兄弟目录 /media-other 不可达
    f.mount_children("/media/media", json!({"value": [file("1", "x.txt")]}), 1).await;
    f.forbid_children("/media-other").await;
    let res = f.get("/api/list?path=/media").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["path"], "/media");
    assert_eq!(res.names(), ["x.txt".to_string()]);
}

#[actix_web::test]
async fn listing_after_root_change_is_not_served_from_the_old_root_cache() {
    let f = Fixture::new().await;
    f.authorized_rooted("/a").await;
    f.mount_children("/a", json!({"value": [file("1", "old.txt")]}), 1).await;
    assert_eq!(f.get("/api/list").await.names(), ["old.txt".to_string()]);
    // 管理员在 /admin 改根（内存发布即 put_settings 发布的那一步；落盘已在 Task 4 测）
    f.state.settings.write().await.root_path = "/b".to_string();
    f.mount_children("/b", json!({"value": [file("2", "new.txt")]}), 1).await;
    let res = f.get("/api/list").await;
    assert_eq!(res.names(), ["new.txt".to_string()]);
}
```

`tests/api_stream.rs` 同样加同形 `authorized_rooted(public, mode, root)`（在既有 `authorized(public_access, stream_mode)` 旁），并加：

```rust
#[actix_web::test]
async fn file_queries_are_joined_under_the_root() {
    let f = Fixture::new().await;
    f.authorized_rooted(true, StreamMode::Redirect, "/media").await;
    f.mount_download_url("/media/movie.mp4", 1).await;
    f.forbid_download_url("/movie.mp4").await;
    let res = f.get("/api/stream?path=/movie.mp4").await;
    assert_eq!(res.status, StatusCode::FOUND);
    assert_eq!(res.header("location"), f.cdn_url());
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --test api_list --test api_stream`
Expected: 新用例失败（列表请求落在盘根/旧根缓存、直链落在未拼根的路径而 404/500）。

- [ ] **Step 3: Implement**

`api.rs` import 改为 `use crate::util::{join_root, normalize_path, parent_dirs};`。`list` handler 在归一得到 `path` 之后：

```rust
let root = root_path(&state).await;
// Guard 检查保持传虚拟 path（Task 3 已改签名）；其下改：
let real = join_root(&root, &path);
let result = match state.caches.lists.get(&real).await {
    Some(cached) => cached,
    None => {
        let fetched = state.graph.list_children(&real).await.map_err(graph_error)?;
        let fetched = Arc::new(fetched);
        state.caches.lists.insert(real.clone(), Arc::clone(&fetched)).await;
        fetched
    }
};
Ok(HttpResponse::Ok().json(ListResponse::listed(path, &result, &state.store, is_admin)?))
```

注意：响应里的 `path` 与锁定响应的 `path`/`lockedAt` 保持虚拟（`ListResponse::listed(path, …)`、`ListResponse::locked(path, locked_at)` 不动参数）。

`file_path` 尾部改为：

```rust
let root = root_path(state).await; // 放在归一之后、Guard 检查之前取一次
// …… guard.locked_at(&path, &unlocked, &root) 之后：
Ok(join_root(&root, &path))
```

并把 `file_path` doc comment 末尾补一句：返回值是已拼接根的真实路径，调用方不得把它回显给前端（响应路径一律用归一后的虚拟值）。`download_url`/`thumb_url` 的缓存键无需改代码（入参从此是真实路径），把 `src/cache.rs` 顶部 doc 及 `download_url` 上方注释里的“normalized path”措辞改为“real, root-joined path”。

- [ ] **Step 4: Run tests**

Run: `cargo test --test api_list --test api_stream`
Expected: PASS（既有根 `/` 用例的 Graph 期望不变：`join_root("/", p) == p`）。

- [ ] **Step 5: Commit**

```bash
git add src/web/api.rs src/cache.rs tests/api_list.rs tests/api_stream.rs
git commit -m "feat: join virtual paths under the configured root for reads"
```

### Task 6: 解锁路径翻译 + Cookie 存真实路径（换根不绕锁）

**Files:**
- Modify: `src/web/api.rs`（`unlock` handler、`unlocked_paths` doc 注释）
- Test: `tests/api_unlock.rs`、`tests/api_state.rs`

**Interfaces:**
- Consumes: Task 3 的 `nearest_lock(virtual, root)` 与 `root_path(state)`、Task 5 的 `join_root`
- Produces: 解锁 Cookie 载荷（`UnlockPayload.paths`）的语义定版为**真实路径**；`POST /api/unlock` 响应 `{path}` 仍为虚拟锁定目录。签名算法与 7 天 TTL 不变。

- [ ] **Step 1: Write the failing tests**

`tests/api_unlock.rs` 的 `Fixture::authorized` 旁加同形 `async fn authorized_rooted(&self, root: &str)`（镜像 Task 5 的写法，`public_access: true`）。`mount_locked(dir, password)` 的 dir 指真实目录。新增：

```rust
#[actix_web::test]
async fn unlocking_under_a_root_stores_the_real_locked_dir_in_the_cookie() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.mount_locked("/media/sub", "pw").await;
    f.mount_children("/media/sub", json!({"value": [file("1", "a.txt")]}), 1).await;

    let unlocked = f.unlock("/sub/x.mp4", "pw").await;
    assert_eq!(unlocked.status, StatusCode::OK);
    // 响应给前端的仍是虚拟目录
    assert_eq!(unlocked.json(), json!({"path": "/sub"}));
    // Cookie 载荷是真实路径
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &unlocked.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("unlock cookie verifies");
    assert_eq!(payload.paths, ["/media/sub".to_string()]);

    let listed = f.list_with_cookie("/sub", &unlocked.unlock_token()).await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn old_unlock_cookie_does_not_open_the_new_root_lock() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.mount_locked("/media", "pw").await;
    f.forbid_children("/media").await;
    // 换根前（根为 "/" 时代）签发的 Cookie：条目是旧虚拟路径 "/"。按真实路径解释时
    // 它命中的是盘根 "/"，绝不能放行新根 "/media" 自身的锁（Review Focus #1）。
    let legacy = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 3600,
        &["/".to_string()],
    );
    let res = f.list_with_cookie("/", &legacy).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["locked"], true);
    assert_eq!(res.json()["lockedAt"], "/");
}
```

`tests/api_state.rs` 同样加 `async fn authorized_rooted(&self, root: &str)`（`public_access: true`，其余同既有 `authorized`），新增收藏脱敏在根下的用例：

```rust
#[actix_web::test]
async fn favorites_redact_rows_locked_under_the_root() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.mount_locked("/media/videos").await;
    let posted = f.post("/api/favorites", favorite_body("v1", "a.mp4")).await;
    assert_eq!(posted.status, StatusCode::OK);
    // favorite_body 的 path 是虚拟的 /videos/a.mp4；其真实父目录 /media/videos 有锁 → 脱敏
    let rows = f.get("/api/favorites").await;
    let body = rows.json();
    assert_eq!(body[0]["itemId"], "v1");
    assert_eq!(body[0]["name"], "");
    assert_eq!(body[0]["path"], "");
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --test api_unlock --test api_state`
Expected: 新用例失败（Cookie 里存虚拟路径、旧 Cookie 被误判已解锁、脱敏探测落在盘根路径）。

- [ ] **Step 3: Implement**

`unlock` handler：Task 3 已让它取 root 快照并传 `nearest_lock(&path, &root)`，本次把取口令文件与写 Cookie 的两处改为真实路径（单次快照复用，不重复读设置）：

```rust
let password_virtual = if locked == "/" {
    "/.password".to_string()
} else {
    format!("{locked}/.password")
};
let password_file = join_root(&root, &password_virtual);
let locked_real = join_root(&root, &locked);
```

`fetch_content(&password_file, …)` 不变；成功后 `merged_unlocks(unlocked_paths(&req, &state), &locked_real)`；响应 `json!({ "path": locked })` 不变（虚拟）。`unlocked_paths` 的 doc comment 补一行：载荷路径是真实（已拼根）路径；默认根为 `/` 的旧 Cookie 与其完全一致。`locked_row_dirs` 代码不动（Task 3 已传 root），仅确认其注释点明“行路径是虚拟的、unlocked 集合是真实的”。

- [ ] **Step 4: Run tests**

Run: `cargo test --test api_unlock --test api_state --test locks`
Expected: PASS（根 `/` 的既有解锁用例期望不变——真实路径与虚拟路径此时相同）。

- [ ] **Step 5: Commit**

```bash
git add src/web/api.rs tests/api_unlock.rs tests/api_state.rs
git commit -m "feat: store real paths in the unlock cookie under a configured root"
```

### Task 7: 前端类型与 setup/settings API 层

**Files:**
- Modify: `frontend/src/types.rs`（`SettingsView.root_path` + wire 测试）
- Modify: `frontend/src/api/setup.rs`（`SetupForm`、`SetupPayload`、`default_setup_form`、`setup_payload_from_form` + 测试）
- Modify: `frontend/src/api/settings.rs`（`SETTINGS_FIELDS`、`SettingsPayload`、`SettingsForm`、`build_settings_payload`、`settings_form_from_view` + 测试）

**Interfaces:**
- Consumes: Task 4 定版的 wire 名 `rootPath`（仅 `/api/settings` 与 `POST /api/setup` 出现）
- Produces: `SettingsView.root_path: String`、`SetupForm.root_path: String`、`SetupPayload.root_path: String`、`SettingsForm.root_path: String`、`SettingsPayload.root_path: Option<String>`（`skip_serializing_if = "Option::is_none"`）

- [ ] **Step 1: Write the failing tests**

`types.rs`：wire JSON 加 `"rootPath":"/photos"` 并断言 `view.root_path == "/photos"`（`settings_view_matches_wire_shape`）。

`api/setup.rs`：`default_setup_form` 断言补 `form.root_path == "/"`；`sample_form()` 加 `root_path: "/".into()`；全字段 wire 断言改为 8 键含 `"rootPath"`，整串期望为

```
{"tenant":"organizations","clientId":"cid","clientSecret":"","redirectUri":"https://x/api/auth/callback","siteTitle":"我的网盘","siteLogo":"","rootPath":"/","streamMode":"redirect"}
```

trim 用例里设 `form.root_path = " /Media ".into()`，断言 payload 为 `"/Media"`（只 trim、不改大小写——归一归后端）。

`api/settings.rs`：`stored()` 加 `root_path: "/".into()`（其余 `SettingsView { ..stored() }` 展开自动继承）；测试用的 `blank_form()` 显式设 `root_path: "/".into()` 作为中性值（`SettingsForm::default()` 给空串，它不是中性态，见 Step 3 规则）；新增：

```rust
#[test]
fn root_path_clearing_sends_slash_and_unchanged_root_is_omitted() {
    let view = SettingsView { root_path: "/photos".into(), ..stored() };
    // 不动 → 省略
    let form = settings_form_from_view(&view);
    assert!(build_settings_payload(&form, &view).root_path.is_none());
    // 清空 → 发送 "/"（改回全盘）
    let mut form = settings_form_from_view(&view);
    form.root_path = String::new();
    assert_eq!(
        build_settings_payload(&form, &view).root_path.as_deref(),
        Some("/")
    );
    // 视图本就是 "/" 时清空 → 归一后相同，省略
    let root_view = stored();
    let mut form = settings_form_from_view(&root_view);
    form.root_path = String::new();
    assert!(build_settings_payload(&form, &root_view).root_path.is_none());
    // 改成别的值 → 发送 trim 后的原样
    let mut form = settings_form_from_view(&root_view);
    form.root_path = " /Media ".into();
    assert_eq!(
        build_settings_payload(&form, &root_view).root_path.as_deref(),
        Some("/Media")
    );
}
```

`every_field_round_trips_by_its_wire_name` 的键集合随 `SETTINGS_FIELDS`（9 键，`rootPath`）自动更新，用例中设 `form.root_path = "/photos"` 使其发出新键；`settings_form_from_view_prefills_except_the_secret` 的期望 `SettingsForm` 字面量补 `root_path: "/".into()` 一行。

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --manifest-path frontend/Cargo.toml root_path`
Expected: 编译失败（无字段）。

- [ ] **Step 3: Implement**

- `types.rs`：`SettingsView` 在 `site_logo` 后加 `pub root_path: String,`。
- `api/setup.rs`：`SetupForm` 在 `site_logo` 后加 `pub root_path: String,`（`Default` 派生不再适用，该结构本就手动构造）；`default_setup_form` 加 `root_path: "/".to_string()`；`SetupPayload` 在 `site_logo` 后加 `pub root_path: String,`；`setup_payload_from_form` 加 `root_path: form.root_path.trim().to_string(),`。
- `api/settings.rs`：
  - `SETTINGS_FIELDS` 改 `[&str; 9]`，在 `"siteLogo"` 后插入 `"rootPath"`。
  - `SettingsPayload` 在 `site_logo` 后加字段，`is_empty()` 追加密度判断；`SettingsForm` 在 `site_logo` 后加 `pub root_path: String,`。
  - `build_settings_payload` 在 site_logo 的 diff 之后加（**归一后比较**，这是本字段唯一的例外规则，spec §6.1）：

```rust
let root = form.root_path.trim();
let root = if root.is_empty() { "/" } else { root };
if root != view.root_path.trim() {
    payload.root_path = Some(root.to_string());
}
```

  - `settings_form_from_view` 加 `root_path: view.root_path.clone(),`。`credential_changes` 不动（rootPath 不是凭据，前端测试可顺带断言改 root 时返回空，与既有 publicAccess 断言同排）。

- [ ] **Step 4: Run tests**

Run: `cargo test --manifest-path frontend/Cargo.toml`
Expected: PASS（`types`/`api::setup`/`api::settings` 全部用例）。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/types.rs frontend/src/api/setup.rs frontend/src/api/settings.rs
git commit -m "feat(fe): carry rootPath through setup and settings payloads"
```

### Task 8: 前端两个表单（setup 向导 + admin 站点区）

**Files:**
- Modify: `frontend/src/views/setup_view.rs`（字段、handler、默认表单断言）
- Modify: `frontend/src/views/admin_settings.rs`（字段、handler、`patch_resets_confirm` 豁免、测试替身补 `root_path`）

**Interfaces:**
- Consumes: Task 7 的 `SetupForm.root_path` / `SettingsForm.root_path`
- Produces: 无新公开签名；UI 控件 `id="rootPath"` 两处各一。

- [ ] **Step 1: Write the failing tests / 更新替身**

`setup_view.rs` tests 的 `default_form_uses_origin_redirect_and_documented_defaults` 加 `assert_eq!(form.root_path, "/");`。`admin_settings.rs` tests 的 `stored()` 加 `root_path: "/".into()`，并在 `only_credential_edits_withdraw_the_confirmation_tick` 的豁免清单断言追加 `"rootPath"`。

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --manifest-path frontend/Cargo.toml root_path`
Expected: 编译失败（`root_path` 字段不存在）或断言失败。

- [ ] **Step 3: Implement setup_view**

与 `on_site_logo` 并列加 handler：`let on_root_path = patch_text(|form, value| form.root_path = value);`。在站点标题/Logo 的 `.row` **之后**、公开访问提示段之前加全宽字段（文案定版）：

```rust
<div class="field">
    <label class="label" for="rootPath">{ "根文件夹" }</label>
    <input
        id="rootPath"
        class="input mono"
        type="text"
        value={current_form.root_path.clone()}
        oninput={on_root_path}
        placeholder="/（整个 OneDrive 根目录）"
        autocomplete="off"
        spellcheck="false"
    />
    <p class="hint">{ "OneDrive 中要作为根目录的文件夹路径，如 /Photos。留空或填 / 表示整个网盘；必须是已存在的文件夹，填错将无法浏览，之后可在管理页修改。" }</p>
</div>
```

不加本地校验：服务端 400 文案经既有 `error_block` 呈现（与回调地址一致）。

- [ ] **Step 4: Implement admin_settings**

handler：`let on_root_path = patch_text(|form, value| form.root_path = value, "rootPath");`，且 `patch_resets_confirm` 的 `matches!` 豁免清单从 `"siteTitle" | "siteLogo" | "publicAccess" | "streamMode"` 扩为再加 `| "rootPath"`（编辑根不撤销凭据确认勾选）。在“站点”section 的 grid **之后**加全宽字段（文案定版）：

```rust
{ field(
    "rootPath",
    "根文件夹",
    Some("OneDrive 中的文件夹路径，如 /Photos；填 / 表示整个网盘。改动立即生效，不需要重新授权；收藏/最近访问中的旧路径可能失效。".to_string()),
    html! {
        <input
            id="rootPath"
            class="input mono"
            type="text"
            value={current.form.root_path.clone()}
            oninput={on_root_path.clone()}
            placeholder="/（整个 OneDrive 根目录）"
            autocomplete="off"
            spellcheck="false"
        />
    },
) }
```

- [ ] **Step 5: Run tests**

Run: `cargo test --manifest-path frontend/Cargo.toml`
Expected: PASS。

- [ ] **Step 6: Commit**

```bash
git add frontend/src/views/setup_view.rs frontend/src/views/admin_settings.rs
git commit -m "feat(fe): add the root folder field to setup and admin pages"
```

### Task 9: README 与全量验证

**Files:**
- Modify: `README.md`

**Interfaces:**
- Consumes: 前面全部任务的最终形态
- Produces: 文档与 spec §7 手工验收对应条目；发布前验证记录。

- [ ] **Step 1: 更新 README**

- §4 初始化第一阶段字段列表加一条：根文件夹（`/Photos` 式路径，留空或 `/` 为整盘，必须是已存在文件夹，之后可在 `/admin` 改；根自身及其子目录的 `.password` 仍生效，根上层锁不适用）。
- §4 管理员页“设置”列举项里加“根文件夹”；“留空表示保持不变”一条注明例外：根文件夹清空表示改回 `/`。
- API 概览：`GET /api/settings` 的字段说明提及 `rootPath` 仅管理员可见（公开的 `/api/config` 仍七字段）。
- §7 功能速览表加一行“根文件夹”；§8 手工验收加：①初始化填 `/Photos` 后首页只见该目录、面包屑无上层；②`/admin` 改根即时生效且不要求重新授权；③根自身 `.password` 仍锁住虚拟 `/`、根上层 `.password` 不生效；④改回 `/` 恢复整盘；⑤填不存在路径时列表报错且改回有效路径即恢复。

- [ ] **Step 2: 全量构建与测试（按 README 顺序）**

```bash
(cd frontend && trunk build --release --locked)
cargo test
cargo test --manifest-path frontend/Cargo.toml
cargo test --release --test api_static
```

Expected: 全 PASS（含根 `/` 的存量期望——这是虚拟根“默认零行为变化”的回归锁）。

- [ ] **Step 3: Commit**

```bash
git add README.md
git commit -m "docs: document the configurable root folder"
```






