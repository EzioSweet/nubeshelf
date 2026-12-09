# Yew Frontend Migration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 将 nubeshelf 前端完整迁移到 Yew + stylist + 原生媒体元素，移除 Node/npm、SolidJS、SCSS 和 xgplayer，同时保留现有 API、页面行为与单二进制部署。

**Architecture:** `frontend/` 成为独立 Rust crate，Yew 提供 SPA 组件和路由，stylist 在编译期生成 scoped CSS，Trunk 构建 WASM 到 `frontend/dist/`。后端 Actix API 与 `rust-embed` 边界保持不变；纯逻辑在 host Rust 测试中验证，DOM/WASM 与真实浏览器验证组件和完整流程。

**Tech Stack:** Rust 1.99.1（完整构建）、Yew 0.23、yew-router 0.23、stylist 0.15.1 (`yew_integration`)、Trunk 0.22.2、wasm-bindgen、web-sys、gloo-net、Serde、wasm-bindgen-test、wasm-pack（测试工具）、原生 HTML video/audio。

**Spec:** 本文件“附录 A：已批准设计”。Task 1 将其写入 `docs/superpowers/specs/2026-12-09-yew-frontend-migration-design.md`。本计划已保存为 `docs/superpowers/plans/2026-12-09-yew-frontend-migration.md`。

## Global Constraints

- 采用用户选择的**原地一次性重写**，不保留 SolidJS/Yew 混合运行层；接受迁移中间态暂时不可运行。
- 完整移除 npm、Node.js、Rsbuild、TypeScript、SCSS、`xgplayer` 及其构建/运行依赖；生成 WASM 所需的 Trunk JS loader 不属于 Node 依赖。
- 后端 crate 的 `rust-version = "1.82"` 不变；前端独立 crate 的 MSRV 为 1.84，完整构建文档和 Docker 使用 Rust 1.99.1。
- 使用 `stylist = "0.15.1"` 的编译期宏和 `yew_integration`，不启用运行时 `parser` feature。
- 视频采用 `<video controls playsinline preload="metadata" controlslist="nodownload">`，音频保留当前底部播放条；不自动播放。
- 保持全部 API 路径、JSON 字段、错误 code、同源 Cookie、访问控制和中文文案；未知错误 code 必须原样保留。
- 保持 `/setup`、`/admin`、`/admin/recover`、`/authorize`、`/login`、`/*path` 及 `?preview=` 的导航语义。
- 保持 `frontend/dist/.gitkeep`、哈希资源 immutable、HTML no-cache、SPA fallback、未知 API JSON 404 与 release embed 验证。
- 每个任务遵循 TDD，先运行失败测试，再实现并运行通过测试；每个任务单独提交。
- 执行前通过 `superpowers:using-git-worktrees` 建立隔离环境；不触碰当前未跟踪的 `.agents/`、`data/`、`docs/superpowers/reviews/` 与 `probe.pid`。
- 所有 UI 改动必须真实浏览器验证，截图不能替代点击、输入、提交、导航与边缘状态检查。
- host/WASM 测试不隐式依赖真实 API；网络副作用由纯状态测试和 Task 12 的真实后端验收分别覆盖。

## Review Focus

1. **特殊 URL 与深链：** 裸 `%`、`%2F`、中文、`# ? ' % 空格 emoji` 不得改变目录层级、丢失 preview query 或使路由崩溃；Task 2 纯测试和 Task 12 浏览器深链覆盖。
2. **异步竞态：** 快速切换目录、重复打开面板和组件 unmount 后，旧响应不得覆盖新状态；Task 4–6 的请求序号测试和 Task 12 快速导航覆盖。
3. **认证恢复：** 错误动态码、重放、限速、绑定过期、刷新二维码、旧口令迁移和本机恢复必须走到可操作状态；Task 9–10 状态测试和 Task 12 全流程覆盖。
4. **媒体数据安全：** resume seek 未落地时不得写入 0；关闭/切换/隐藏页先上报再清理；ended 才发送完成位置；Task 8 单元/WASM 测试和 Task 12 实际播放覆盖。
5. **共享 UI 状态与布局：** 收藏心形与面板必须一致，主题/视图偏好好刷新后保留，topbar/panel/overlay 层级与移动布局不得回归；Task 4、6、7 WASM 测试和 Task 12 双视口 computed-style/交互覆盖。
6. **异常上游响应：** 非 JSON 代理错误、空响应、未来新增错误 code 不得变成解析崩溃；Task 3 transport 测试覆盖。

---

### Task 1: 建立独立 Yew/Trunk/stylist 工程骨架

**Files:**
- Create: `docs/superpowers/specs/2026-12-09-yew-frontend-migration-design.md`
- Use: `docs/superpowers/plans/2026-12-09-yew-frontend-migration.md`
- Create: `frontend/Cargo.toml`
- Create: `frontend/Cargo.lock`
- Create: `frontend/Trunk.toml`
- Create: `frontend/index.html`
- Create: `frontend/src/lib.rs`
- Create: `frontend/src/main.rs`
- Create: `frontend/src/app.rs`
- Create: `frontend/tests/build_contract.rs`
- Modify: `frontend/.gitignore`

**Interfaces:**
- Consumes: 附录 A 的已批准设计；现有 `frontend/dist/.gitkeep`。
- Produces: crate 名 `nubeshelf_frontend`；`App` 函数组件；Trunk release/debug 构建入口；后续任务共享的 manifest 与测试目录。

- [ ] **Step 1: 写构建契约失败测试**

先创建仅含空 `lib.rs`、最小 `main.rs` 和依赖声明的可编译 manifest，再写 `build_contract.rs`。测试用运行时 `fs::read_to_string` 读取配置，避免文件缺失导致测试本身无法编译：

```rust
#[test]
fn trunk_preserves_embed_contract() {
    let root = env!("CARGO_MANIFEST_DIR");
    let config = std::fs::read_to_string(format!("{root}/Trunk.toml")).expect("Trunk.toml");
    assert!(config.contains("trunk-version = \"0.22.2\""));
    assert!(config.contains("preserve = [\".gitkeep\"]"));
    assert!(config.contains("http://127.0.0.1:8080/api/"));
    let html = std::fs::read_to_string(format!("{root}/index.html")).expect("index.html");
    assert!(html.contains("data-trunk"));
    assert!(html.contains("data-target-path=\"static\""));
    assert!(html.contains("nubeshelf:theme"));
}
```

- [ ] **Step 2: 运行测试并确认因缺少 Trunk/index 失败**

Run: `cargo test --manifest-path frontend/Cargo.toml --test build_contract`
Expected: FAIL，`expect("Trunk.toml")` 或 `expect("index.html")` 报错。

- [ ] **Step 3: 实现最小工程与构建配置**

根据附录 A 写入批准设计；本计划已经位于 `docs/superpowers/plans/`。配置 Yew 0.23、yew-router 0.23、stylist 0.15.1、Serde、gloo、wasm-bindgen、futures-util、url、percent-encoding、unicode-normalization、time。`Trunk.toml` 固定版本、端口 3000、`public_url = "/"`、hash、`locked`、`[clean] preserve` 和 `/api/` proxy。`index.html` 保留中文 lang、viewport、color-scheme、提前应用主题的 inline script，并以 `data-wasm-opt="z"` 输出 Rust 资产到 `static/`。最小 `App` 只渲染“迁移中”，后续任务替换。`.gitignore` 删除 `node_modules/`，增加 `target/`。

- [ ] **Step 4: 验证 host 测试和真实 WASM 构建**

Run: `cargo test --manifest-path frontend/Cargo.toml`
Expected: PASS，包括 `trunk_preserves_embed_contract`。

Run: `rustup toolchain install 1.84.0 && cargo +1.84.0 check --manifest-path frontend/Cargo.toml`
Expected: PASS；若依赖解析提高了 MSRV，调整并锁定兼容版本，不修改后端 MSRV。

Run: `rustup target add wasm32-unknown-unknown && cargo install --locked trunk --version 0.22.2 && (cd frontend && trunk build --release --locked)`
Expected: `dist/index.html`、`dist/static/*.js`、`dist/static/*.wasm` 存在，`dist/.gitkeep` 仍存在，无 npm/Node 调用。

- [ ] **Step 5: Commit**

```bash
git add docs/superpowers/specs/2026-12-09-yew-frontend-migration-design.md docs/superpowers/plans/2026-12-09-yew-frontend-migration.md frontend/Cargo.toml frontend/Cargo.lock frontend/Trunk.toml frontend/index.html frontend/src frontend/tests/build_contract.rs frontend/.gitignore
git commit -m "build: scaffold yew frontend with trunk"
```

### Task 2: 移植线协议类型与纯 Rust 领域逻辑

**Files:**
- Create: `frontend/src/types.rs`
- Create: `frontend/src/lib/mod.rs`
- Create: `frontend/src/lib/path.rs`
- Create: `frontend/src/lib/format.rs`
- Create: `frontend/src/lib/sort.rs`
- Create: `frontend/src/lib/theme.rs`
- Create: `frontend/src/lib/view_mode.rs`
- Create: `frontend/src/lib/totp_code.rs`
- Modify: `frontend/src/lib.rs`

**Interfaces:**
- Consumes: 现有 `frontend/src/types.ts` 和 `frontend/src/lib/*.ts` 的行为与测试矩阵。
- Produces: Serde 类型 `Config`、`MeResponse`、`Item`、`ItemKind`、`Progress`、`ListResponse`、`SettingsView`、`Enrollment`、`ItemSnapshot`、`Favorite`、`Recent`；以及后续任务使用的纯函数：

```rust
pub fn encode_api_path(path: &str) -> String;
pub fn decode_splat_param(raw: Option<&str>) -> String;
pub fn canonical_pathname(path: &str) -> String;
pub fn same_name(a: &str, b: &str) -> bool;
pub fn spell_like(requested: &str, normalized: &str) -> String;
pub fn sort_items(items: &[Item], by: SortBy, dir: SortDir) -> Vec<Item>;
pub fn format_size(bytes: Option<u64>) -> String;
pub fn format_clock(seconds: Option<f64>) -> String;
pub fn format_date_at(iso: &str, east_offset_minutes: i32) -> String;
pub fn format_ago(epoch_ms: i64, now_ms: i64, east_offset_minutes: i32) -> String;
pub fn normalize_code(raw: &str) -> String;
pub fn is_six_digits(code: &str) -> bool;
```

`Progress` 使用 `u64` 的 `position_ms`/`duration_ms` 并派生 `Clone + Copy + PartialEq`；`Item`、`Config` 等 props/state 类型派生 `Clone + PartialEq`。`ItemKind` 使用小写 serde 名称；`Favorite.kind`/`Recent.kind` 保持 `String`。主题与视图存储解析接受可选字符串，浏览器 Storage 适配与纯决策分离。

- [ ] **Step 1: 写领域逻辑失败测试**

在各模块 `#[cfg(test)]` 中移植现有有效案例，至少包含：

```rust
assert_eq!(encode_api_path("/相册/100% #1"), "/%E7%9B%B8%E5%86%8C/100%25%20%231");
assert_eq!(decode_splat_param(Some("a%2Fb")), "/a%2Fb");
assert_eq!(canonical_pathname("/100%?preview=x"), "/100%25?preview=x");
assert!(same_name("ＡＢＣ.JPG", "ａｂｃ.jpg"));
assert_eq!(normalize_code("１２３ ４５６７"), "123456");
assert!(is_six_digits("123456"));
assert!(!is_six_digits("12345"));
assert_eq!(format_clock(Some(3661.9)), "1:01:01");
assert_eq!(format_clock(Some(f64::NAN)), "");
assert_eq!(format_date_at("2024-06-01T00:33:00Z", 480), "2024-06-01 08:33");
```

排序测试断言 folder 永远优先、名称忽略大小写、null size/modified 在两种方向都最后、相等元素保持服务器顺序。路径测试覆盖 NFC/case fold、`spell_like`、breadcrumb、parent/child 与重复 canonical 不循环。Storage 测试覆盖非法值和读写异常。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml`
Expected: FAIL，模块/函数尚未定义。

- [ ] **Step 3: 实现类型和纯函数**

路径 percent-encode 集合匹配 `encodeURIComponent`（保留 `-_.!~*'()`），查询编码留给 Task 3 的 `form_urlencoded`。`decode_utf8` 失败或解出 `/` 时保留原 segment。排序使用稳定 `sort_by`。日期用 `time` 解析 RFC3339 并转换到明确偏移；浏览器当前偏移适配留给组件层。

- [ ] **Step 4: 运行全部 host 测试并确认通过**

Run: `cargo test --manifest-path frontend/Cargo.toml`
Expected: PASS，Task 1 构建契约保持通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/types.rs frontend/src/lib.rs frontend/src/lib
git commit -m "feat: port frontend domain logic to rust"
```

### Task 3: 实现 HTTP transport、全部 API endpoint 与设置 payload

**Files:**
- Create: `frontend/src/api/mod.rs`
- Create: `frontend/src/api/client.rs`
- Create: `frontend/src/api/browser.rs`
- Create: `frontend/src/api/preview.rs`
- Create: `frontend/src/api/settings.rs`
- Create: `frontend/src/api/setup.rs`
- Create: `frontend/src/api/admin.rs`
- Create: `frontend/src/api/state.rs`
- Modify: `frontend/src/lib.rs`

**Interfaces:**
- Consumes: Task 2 的线协议类型和 URL 纯函数；现有 `src/web/api.rs` 的 endpoint 契约。
- Produces:

```rust
pub enum Method { Get, Post, Put, Delete }
#[derive(Debug, Clone, PartialEq)]
pub struct ApiError { pub code: String, pub message: String, pub status: u16 }
pub fn api_url(path: &str, params: &[(&str, Option<String>)]) -> String;
pub fn parse_error_body(status: u16, body: &str) -> ApiError;
pub async fn request<T: DeserializeOwned>(method: Method, path: &str, body: Option<String>) -> Result<T, ApiError>;
pub async fn request_text(method: Method, path: &str) -> Result<String, ApiError>;
pub async fn get_config() -> Result<Config, ApiError>;
pub async fn get_me() -> Result<MeResponse, ApiError>;
```

实现现有 endpoint 的 snake_case 对应函数：`list_path`、`post_unlock`、`stream_url`、`download_url`、`preview_url`、`thumb_url`、`raw_text`、`get_settings`、`put_settings`、`post_setup`、`get_setup_qr`、`confirm_setup`、`cancel_setup`、`post_logout`、`post_admin_login`、`migrate_legacy`、`recover_admin`、`get_admin_enrollment`、`confirm_admin_enrollment`、`start_otp_reset`、`list_favorites`、`add_favorite`、`remove_favorite`、`list_recent`、`add_recent`、`put_progress`。

设置接口固定为：

```rust
pub fn settings_form_from_view(view: &SettingsView) -> SettingsForm;
pub fn build_settings_payload(form: &SettingsForm, view: &SettingsView) -> SettingsPayload;
pub fn credential_changes(form: &SettingsForm, view: &SettingsView) -> Vec<CredentialField>;
pub fn split_tenant(value: &str) -> TenantField;
pub fn join_tenant(value: &TenantField) -> String;
pub fn setup_payload_from_form(form: &SetupForm) -> SetupPayload;
pub fn keeps_qr_on_failure(code: &str) -> bool;
```

- [ ] **Step 1: 写 transport 和 payload 失败测试**

```rust
let url = api_url("/api/list", &[("path", Some("/相册/100% #1.mp4".into()))]);
assert_eq!(url, "/api/list?path=%2F%E7%9B%B8%E5%86%8C%2F100%25+%231.mp4");
let error = parse_error_body(409, r#"{"error":{"code":"future_code","message":"新错误"}}"#);
assert_eq!((error.code.as_str(), error.status), ("future_code", 409));
let proxy = parse_error_body(502, "<html>Bad Gateway</html>");
assert_eq!((proxy.code.as_str(), proxy.status), ("upstream", 502));
```

设置测试逐项覆盖七字段 diff、blank-means-keep、`publicAccess` bool、四个 credential 字段、无变化 payload 为空、tenant custom、初始化七字段无站点口令。`keeps_qr_on_failure` 覆盖普通错误码保留 QR、`enrollment_expired`/需要重新开始的错误码丢弃 QR。preview URL 覆盖特殊字符与 `download=1`。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml api::`
Expected: FAIL，API 模块和函数尚未定义。

- [ ] **Step 3: 实现 transport 与 endpoint**

用 `gloo_net::http::Request` 设置 method、JSON body、`credentials: same-origin`；非 2xx 先读取 text 再调用 `parse_error_body`，网络错误映射为 status 0/`upstream`，成功空体/204 返回 `Option` 或单位响应适配。JSON 序列化失败映射为 `internal`。`parse_error_body` 优先服务器 envelope，status fallback 与当前 `CODE_BY_STATUS` 完全一致。

- [ ] **Step 4: 运行全部 host 测试并确认通过**

Run: `cargo test --manifest-path frontend/Cargo.toml`
Expected: PASS；特殊字符、payload 与错误 envelope 测试全部通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/api frontend/src/lib.rs frontend/Cargo.toml frontend/Cargo.lock
git commit -m "feat: rewrite frontend api client in rust"
```

### Task 4: 实现全局 stylist 主题、路由 shell 与站点状态

**Files:**
- Create: `frontend/src/styles.rs`
- Create: `frontend/src/route.rs`
- Create: `frontend/src/state/mod.rs`
- Create: `frontend/src/state/request_seq.rs`
- Create: `frontend/src/state/site.rs`
- Create: `frontend/tests/theme.rs`
- Create: `frontend/tests/shell.rs`
- Modify: `frontend/src/app.rs`
- Modify: `frontend/src/main.rs`
- Modify: `frontend/src/lib.rs`

**Interfaces:**
- Consumes: Task 3 `get_config/get_me/post_logout`；Task 2 路径和 theme 纯函数。
- Produces:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landing { Setup, Admin, Authorize, Browser }
pub fn resolve_landing(config: &Config, admin_authenticated: bool) -> Landing;
pub fn landing_redirect(landing: Landing, path: &str) -> Option<String>;

#[derive(Clone, PartialEq)] pub struct SiteState { pub config: Option<Config>, pub admin_authenticated: bool, pub load_error: String }
#[derive(Clone, PartialEq)] pub struct SiteStore { /* UseStateHandle + RequestSeq；按 store 身份实现 PartialEq */ }
impl SiteStore {
    pub fn state(&self) -> SiteState;
    pub fn refresh_config(&self) -> LocalBoxFuture<'static, ()>;
}
#[hook] pub fn use_site_store() -> SiteStore;

#[derive(Clone, Default)]
pub struct RequestSeq(Rc<Cell<u64>>);
impl RequestSeq { pub fn next(&self) -> u64; pub fn is_current(&self, seq: u64) -> bool; }
```

`Route` 包含 Root、Setup、Admin、AdminRecover、Login、Authorize、`Browser { path: String }`。shell 通过 Context 提供 `SiteStore`；后续任务复用 `RequestSeq`。

- [ ] **Step 1: 写 guard、请求序号和主题失败测试**

Host 测试：

```rust
assert_eq!(resolve_landing(&config(true, true, false, false), true), Landing::Setup);
assert_eq!(resolve_landing(&config(false, false, false, true), false), Landing::Admin);
assert_eq!(resolve_landing(&config(false, false, false, true), true), Landing::Authorize);
assert_eq!(landing_redirect(Landing::Browser, "/admin"), Some("/".into()));
assert_eq!(landing_redirect(Landing::Setup, "/admin/recover"), None);
let seq = RequestSeq::default();
let first = seq.next();
let second = seq.next();
assert!(!seq.is_current(first));
assert!(seq.is_current(second));
```

WASM `theme.rs` 挂载全局样式后断言 `:root` 和 `[data-theme="light"]` 均有非空 `--bg/--surface/--text/--muted/--accent/--radius/--font-sans/--font-mono/--topbar-h`，body 使用 `var(--font-sans)` 对应的计算字体，切换属性后背景色变化。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml route::`
Expected: FAIL，guard 和 SiteStore 未实现。

Run: `cargo install --locked wasm-pack && wasm-pack test --headless --chrome frontend`
Expected: FAIL，全局 style 和 token 尚未生成。

- [ ] **Step 3: 实现全局样式、guard、路由和 SiteStore**

用 `global_style!` 完整移植两套 token 与基础规则，共享 listing 几何变量也在这里定义。`main.rs` 在 Renderer 前 canonicalize pathname 并注册优先 popstate 修复。shell 首次并发请求 Config/Me，在 guard 决定前不挂载 Browser；`/admin` 和 recover 不被重定向，`/login` replace 到 Admin，logout 后刷新并回根路由。

- [ ] **Step 4: 运行 host/WASM 测试和 Trunk build**

Run: `cargo test --manifest-path frontend/Cargo.toml && wasm-pack test --headless --chrome frontend && (cd frontend && trunk build --release --locked)`
Expected: 全部 PASS；WASM 中双主题 token 存在且可切换，构建成功。

- [ ] **Step 5: Commit**

```bash
git add frontend/src frontend/tests/theme.rs frontend/tests/shell.rs frontend/Cargo.toml frontend/Cargo.lock
git commit -m "feat: add yew router shell and stylist theme"
```

### Task 5: 实现文件浏览、排序、目录锁与列表组件

**Files:**
- Create: `frontend/src/state/browser.rs`
- Create: `frontend/src/views/browser_view.rs`
- Create: `frontend/src/components/breadcrumb.rs`
- Create: `frontend/src/components/file_card.rs`
- Create: `frontend/src/components/file_list.rs`
- Create: `frontend/src/components/lock_modal.rs`
- Create: `frontend/tests/browser.rs`
- Modify: `frontend/src/route.rs`
- Modify: `frontend/src/state/mod.rs`

**Interfaces:**
- Consumes: Task 3 browser/preview API；Task 4 SiteStore/RequestSeq；Task 2 路径、排序和格式化。
- Produces:

```rust
#[derive(Clone, PartialEq)]
pub struct BrowserState { pub path: String, pub items: Vec<Item>, pub truncated: bool, pub loading: bool, pub error: String, pub failure: Option<FailureKind>, pub locked_at: Option<String> }
pub fn list_state(response: ListResponse, requested: &str, by: SortBy, dir: SortDir) -> BrowserState;
pub fn describe_failure(error: &ApiError) -> (FailureKind, String);
#[derive(Clone)] pub struct BrowserStore { /* UseStateHandle + RequestSeq + sort */ }
impl BrowserStore {
    pub fn state(&self) -> BrowserState;
    pub fn load(&self, path: String) -> LocalBoxFuture<'static, ()>;
    pub fn reload(&self) -> LocalBoxFuture<'static, ()>;
    pub fn unlock(&self, locked_at: String, password: String) -> LocalBoxFuture<'static, Result<String, ApiError>>;
    pub fn set_sort(&self, by: SortBy, dir: SortDir);
}
#[hook] pub fn use_browser_store() -> BrowserStore;
```

- [ ] **Step 1: 写浏览状态与组件失败测试**

Host 测试断言 locked 200 使用 `locked_at` 且保留请求路径大小写；401/reauthorize/unconfigured/generic 映射正确；load 期间旧 items 保留；旧 request seq 不得替换新列表；sort 只重排本地数据。WASM `browser.rs` 渲染 FileList 后断言网格/列表切换的 `aria-pressed`、特殊名称卡片文本、空态、2000 项提示；LockModal 的提交回调收到原 `locked_at` 和输入口令，失败结果保留弹窗。真实解锁与重载由 Task 12 验证。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml state::browser && wasm-pack test --headless --chrome frontend`
Expected: FAIL，BrowserStore 和组件未实现。

- [ ] **Step 3: 实现浏览状态、路由查询和组件**

`BrowserView` 以 route splat 为唯一加载来源；folder 导航 push path，文件预览 push `?preview=`，close/图片切换 replace query。generic failure 仍允许预览；login/reauthorize/unconfigured/locked 抑制预览。实现 stale listing、排序方向、面包屑、锁退出到父级和全部中文状态页。组件样式使用 stylist scoped style，文件头/行读取共享几何变量。

- [ ] **Step 4: 运行回归测试与构建**

Run: `cargo test --manifest-path frontend/Cargo.toml && wasm-pack test --headless --chrome frontend && (cd frontend && trunk build --release --locked)`
Expected: PASS；WASM 组件交互与构建均通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/state frontend/src/views/browser_view.rs frontend/src/components frontend/src/route.rs frontend/tests/browser.rs
git commit -m "feat: implement yew drive browser"
```

### Task 6: 实现收藏、最近访问和共享 panel 状态

**Files:**
- Create: `frontend/src/state/favorites.rs`
- Create: `frontend/src/state/recent.rs`
- Create: `frontend/src/state/panel.rs`
- Create: `frontend/src/state/snapshot.rs`
- Create: `frontend/src/components/favorite_button.rs`
- Create: `frontend/src/components/state_panel.rs`
- Create: `frontend/src/components/favorites_panel.rs`
- Create: `frontend/src/components/recent_panel.rs`
- Create: `frontend/tests/panels.rs`
- Modify: `frontend/src/app.rs`
- Modify: `frontend/src/state/mod.rs`

**Interfaces:**
- Consumes: Task 3 state API；Task 2 snapshot/path/format；Task 4 shell Context。
- Produces:

```rust
pub fn with_favorite(items: &[Favorite], snapshot: &ItemSnapshot, added_at: u64) -> Vec<Favorite>;
pub fn without_favorite(items: &[Favorite], item_id: &str) -> Vec<Favorite>;
pub fn heart_state(loaded: bool, saved: bool) -> HeartState;
pub fn should_touch_recent(seen: &HashMap<String, i64>, item_id: &str, now_ms: i64) -> bool;
pub fn panel_target(path: &str, kind: &str) -> PanelTarget;

#[derive(Clone, PartialEq)] pub struct FavoritesStore { /* shared UseStateHandle；按 store 身份比较 */ }
impl FavoritesStore {
    pub fn state(&self) -> FavoritesState;
    pub fn refresh(&self) -> LocalBoxFuture<'static, ()>;
    pub fn ensure_loaded(&self) -> LocalBoxFuture<'static, ()>;
    pub fn toggle(&self, snapshot: ItemSnapshot) -> LocalBoxFuture<'static, ()>;
    pub fn has(&self, item_id: &str) -> bool;
}
#[derive(Clone, PartialEq)] pub struct RecentStore { /* panel-local UseStateHandle */ }
impl RecentStore {
    pub fn state(&self) -> RecentState;
    pub fn refresh(&self) -> LocalBoxFuture<'static, ()>;
}
pub fn touch_recent(snapshot: ItemSnapshot) -> LocalBoxFuture<'static, ()>;
#[derive(Clone, PartialEq)] pub struct PanelStore { /* shared UseStateHandle；按 store 身份比较 */ }
impl PanelStore {
    pub fn current(&self) -> Option<PanelKind>;
    pub fn is_open(&self, kind: PanelKind) -> bool;
    pub fn toggle(&self, kind: PanelKind);
    pub fn close(&self);
    pub fn request(&self, target: PanelTarget);
    pub fn pending(&self) -> Option<PanelTarget>;
    pub fn consume(&self);
}
```

- [ ] **Step 1: 写共享状态失败测试**

Host 测试覆盖重复收藏保留原 `addedAt`、写失败仅回滚本次 write、空 id 不产生行、loaded 未知时 heart 不可点击、Recent 五分钟边界/未来时钟/失败释放 claim、Panel 同项 toggle 关闭/异项切换、folder 与 file 的 target、pending 只消费一次。WASM `panels.rs` 用预载列表和测试 state action 渲染共享 FavoritesContext 的 heart + panel，断言一处添加/删除后另一处同步，Esc 只关闭最上层 panel，topbar 计算 z-index 高于 backdrop 且 panel 低于 preview overlay；真实 API 写入由 Task 12 验证。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml state:: && wasm-pack test --headless --chrome frontend`
Expected: FAIL，共享 store 和 panel 组件未实现。

- [ ] **Step 3: 实现共享 stores 与 panel UI**

FavoritesStore/PanelStore 在 App 根部创建并经 Context 共享；RecentStore 局部于 panel，但 recent dedup tracker 在 WASM 实例级存活。`ensure_loaded` 在 loaded/loading 时不重复请求；toggle 成功后 refresh，refresh 失败不得撤销已成功的 write。panel row 只写 pending，由 BrowserView 原子导航 dir + preview 并先 consume。

- [ ] **Step 4: 运行回归测试与构建**

Run: `cargo test --manifest-path frontend/Cargo.toml && wasm-pack test --headless --chrome frontend && (cd frontend && trunk build --release --locked)`
Expected: PASS；共享状态和计算层级测试通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/state frontend/src/components frontend/src/app.rs frontend/tests/panels.rs
git commit -m "feat: add shared favorites recent and panels"
```

### Task 7: 实现图片、文本、PDF 预览与 overlay 生命周期

**Files:**
- Create: `frontend/src/components/viewer/mod.rs`
- Create: `frontend/src/components/viewer/preview.rs`
- Create: `frontend/src/components/viewer/image_nav.rs`
- Create: `frontend/src/components/viewer/image_lightbox.rs`
- Create: `frontend/src/components/viewer/text_preview.rs`
- Create: `frontend/src/components/viewer/pdf_preview.rs`
- Create: `frontend/src/components/viewer/viewer_overlay.rs`
- Create: `frontend/tests/viewer.rs`
- Modify: `frontend/src/views/browser_view.rs`

**Interfaces:**
- Consumes: Task 3 preview API；Task 5 BrowserView；Task 6 favorites/panel。
- Produces:

```rust
pub enum ViewerKind { Image, Video, Audio, Pdf, Text }
pub fn viewer_for(item: &Item) -> Option<ViewerKind>;
pub fn viewer_for_path(path: &str) -> ViewerKind;
pub fn find_item(items: &[Item], path: &str) -> Option<Item>;
pub fn image_sequence(items: &[Item]) -> Vec<Item>;
pub fn next_image(items: &[Item], path: &str, delta: isize) -> Option<Item>;

#[derive(Properties, PartialEq)]
pub struct ViewerOverlayProps {
    pub path: String,
    pub dir: String,
    pub items: Vec<Item>,
    pub admin_authenticated: bool,
    pub on_navigate: Callback<String>,
    pub on_close: Callback<()>,
}
```

视频和音频先保留明确占位组件，Task 8 替换；本任务不引入动态 chunk。

- [ ] **Step 1: 写预览选择、图片序列和 overlay 失败测试**

Host 测试覆盖大小写扩展名、无 listing item 时按 suffix fallback、隐藏文件、循环/边界图片序列、无 id snapshot，以及 admin/item id 条件是否允许 recent/favorite/progress 副作用。WASM `viewer.rs` 断言无 item id 时 heart 禁用、图片左右按钮与键盘 replace 同一文件序列、Esc 关闭、scrim 关闭、body overflow 在 unmount 后恢复、audio 模式不锁滚动。真实私有写入由 Task 12 验证。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml components::viewer && wasm-pack test --headless --chrome frontend`
Expected: FAIL，viewer 组件未实现。

- [ ] **Step 3: 实现 overlay 和非媒体预览**

保留 listing item 为 caption/progress/snapshot 的唯一来源；`?preview=` 为打开状态唯一来源。图片用 `/api/preview`，PDF iframe 用 preview URL，文本通过 `raw_text` 处理 loading/error/413。window capture keydown、scroll lock、fullscreen 检查和所有 listener 均以 RAII 清理。

- [ ] **Step 4: 运行回归测试与构建**

Run: `cargo test --manifest-path frontend/Cargo.toml && wasm-pack test --headless --chrome frontend && (cd frontend && trunk build --release --locked)`
Expected: PASS；overlay 键盘和清理测试通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/components/viewer frontend/src/views/browser_view.rs frontend/tests/viewer.rs
git commit -m "feat: implement yew preview overlay"
```

### Task 8: 用原生 video/audio 完成播放、续播与进度上报

**Files:**
- Create: `frontend/src/state/progress.rs`
- Create: `frontend/src/components/viewer/media.rs`
- Create: `frontend/src/components/viewer/video_player.rs`
- Create: `frontend/src/components/viewer/audio_bar.rs`
- Create: `frontend/tests/media.rs`
- Modify: `frontend/src/components/viewer/viewer_overlay.rs`
- Modify: `frontend/src/state/mod.rs`

**Interfaces:**
- Consumes: Task 3 `put_progress/stream_url/download_url`；Task 7 overlay；Task 2 Progress。
- Produces:

```rust
pub fn media_position_ms(seconds: f64) -> Option<u64>;
pub fn media_duration_ms(seconds: f64) -> u64;
pub fn resume_seek_target_seconds(start_ms: u64, duration_seconds: f64) -> f64;
pub fn report_gate(previous_ms: Option<u64>, position_ms: u64, force: bool) -> bool;
pub fn progress_percent(progress: Option<Progress>) -> u8;
pub fn progress_label(progress: Option<Progress>) -> String;
pub fn watched_label(progress: Option<Progress>) -> String;

pub struct MediaProgress { start_ms: u64, last_reported_ms: Option<u64>, awaiting_resume: bool }
impl MediaProgress {
    pub fn new(progress: Option<Progress>) -> Self;
    pub fn report(&mut self, position_ms: Option<u64>, duration_ms: u64, force: bool, seeked: bool) -> Option<Progress>;
    pub fn finish(&mut self, duration_ms: u64) -> Option<Progress>;
    pub fn clear_resume(&mut self);
}
pub async fn report_progress(item_id: &str, progress: Progress);
```

`VideoPlayerProps` 和 `AudioBarProps` 接收 `path`、`item_id`、`progress`、`admin_authenticated`；Audio 另接收 `name`、`snapshot`、`on_close`。

- [ ] **Step 1: 写进度边界和媒体 DOM 失败测试**

Host 测试必须包含：

```rust
let mut session = MediaProgress::new(Some(Progress { position_ms: 30_000, duration_ms: 100_000 }));
assert_eq!(session.report(Some(0), 100_000, true, false), None);
assert_eq!(session.report(Some(30_000), 100_000, false, true), None);
assert_eq!(session.report(Some(40_000), 100_000, false, false), Some(Progress { position_ms: 40_000, duration_ms: 100_000 }));
assert_eq!(MediaProgress::new(None).report(Some(0), 0, true, false), None);
assert_eq!(MediaProgress::new(None).finish(0), None);
assert_eq!(MediaProgress::new(None).finish(20_000), Some(Progress { position_ms: 20_000, duration_ms: 20_000 }));
assert_eq!(resume_seek_target_seconds(30_000, 20.0), 20.0);
```

另测十秒门限、倒退 seek、pause force、相同位置去重、NaN/Infinity、100% clamp、未知 duration 不显示完成。WASM `media.rs` 断言 video 有 controls/playsinline/nodownload 且无 autoplay；loadedmetadata 只执行一次 resume seek；path 改变只留一个 media element；关闭时 pause 并移除 visibility/key listeners；视频左右键不被图片导航占用。上报先于 pause 的实际请求顺序、匿名/无 item id 不发请求由 Task 12 的后端请求记录验证。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml state::progress && wasm-pack test --headless --chrome frontend`
Expected: FAIL，MediaProgress 和原生播放器未实现。

- [ ] **Step 3: 实现共享进度控制器与原生媒体组件**

音视频共用 `MediaProgress`，分别用 `HtmlVideoElement`/`HtmlAudioElement` 读取时钟。`loadedmetadata` clamp 并 seek；`timeupdate/pause/seeked/ended/error` 接入；主动 seek 调 `clear_resume`；hidden 时 flush；teardown 在 pause 前取最后位置。视频使用原生 controls 和现有 overlay 下载/收藏/关闭；音频保留自定义 seek、时间和底部 bar。媒体错误显示中文说明。

- [ ] **Step 4: 运行全部自动化与构建**

Run: `cargo test --manifest-path frontend/Cargo.toml && wasm-pack test --headless --chrome frontend && (cd frontend && trunk build --release --locked)`
Expected: PASS；无 xgplayer 代码或资产，媒体测试和构建通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/state/progress.rs frontend/src/state/mod.rs frontend/src/components/viewer frontend/tests/media.rs
git commit -m "feat: replace xgplayer with native yew media"
```

### Task 9: 实现初始化向导与共享认证器绑定表单

**Files:**
- Create: `frontend/src/components/enrollment_form.rs`
- Create: `frontend/src/views/setup_view.rs`
- Create: `frontend/src/views/authorize_view.rs`
- Create: `frontend/tests/setup.rs`
- Modify: `frontend/src/route.rs`

**Interfaces:**
- Consumes: Task 3 setup API；Task 4 SiteStore；Task 2 TOTP 规则。
- Produces:

```rust
#[derive(Properties, PartialEq)]
pub struct EnrollmentFormProps {
    pub enrollment: Enrollment,
    pub busy: bool,
    pub error: String,
    pub on_confirm: Callback<String>,
    pub on_cancel: Option<Callback<()>>,
}

#[derive(Properties, PartialEq)]
pub struct SetupViewProps { pub config: Config, pub site: SiteStore }
```

SetupView 内部阶段为 `Form`、`Enrollment(Enrollment)`、`Confirmed`；异步提交由父组件持有，busy/error 由父组件更新。

- [ ] **Step 1: 写初始化状态与绑定表单失败测试**

Host 测试以 SetupView 状态转换输入覆盖默认表单 origin/redirect、client id 空值拒绝、409 后恢复已有 QR、expired 提示、cancel 失败保留 QR、confirm 成功后进入 refresh。WASM `setup.rs` 对 EnrollmentForm 断言全角码规范化、六位前 submit 禁用、busy 防重复、确认后清空输入、仅提供 cancel 时显示按钮、QR 只有 data URL 和 expiry 出现在 DOM；真实 endpoint 顺序由 Task 12 验证。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml api::setup && wasm-pack test --headless --chrome frontend`
Expected: FAIL，向导和 EnrollmentForm 未实现。

- [ ] **Step 3: 实现初始化、QR 恢复和授权引导**

挂载时 `get_setup_qr`；submit 先 stage 再 refresh；409 调 recover；confirm 成功清 enrollment、设 confirmed、await refresh 后由 guard 导航；start over 仅在 DELETE 成功后返回表单。AuthorizeView 仅管理员显示登录 Microsoft，公开访客看到管理员尚未连接的说明。

- [ ] **Step 4: 运行回归测试与构建**

Run: `cargo test --manifest-path frontend/Cargo.toml && wasm-pack test --headless --chrome frontend && (cd frontend && trunk build --release --locked)`
Expected: PASS；初始化状态测试通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/components/enrollment_form.rs frontend/src/views frontend/src/route.rs frontend/tests/setup.rs
git commit -m "feat: implement yew setup and enrollment"
```

### Task 10: 实现管理员登录、迁移、恢复、设置与 OTP 重置

**Files:**
- Create: `frontend/src/views/admin_view.rs`
- Create: `frontend/src/views/admin_login.rs`
- Create: `frontend/src/views/admin_settings.rs`
- Create: `frontend/tests/admin.rs`
- Modify: `frontend/src/route.rs`

**Interfaces:**
- Consumes: Task 3 admin/settings API；Task 4 SiteStore；Task 9 EnrollmentForm。
- Produces:

```rust
pub enum LoginMode { Migrate, Recover, Login }
pub fn login_mode(recover: bool, migration_required: bool, admin_authenticated: bool) -> LoginMode;

#[derive(Properties, PartialEq)]
pub struct AdminViewProps {
    pub config: Config,
    pub admin_authenticated: bool,
    pub site: SiteStore,
    pub recover: bool,
}
#[derive(Properties, PartialEq)]
pub struct AdminSettingsProps { pub authorized: bool, pub site: SiteStore }
```

- [ ] **Step 1: 写管理员分支和表单失败测试**

Host 测试覆盖 recover 优先、migration 次之、已登录显示 settings；`otp_replayed` 和 `rate_limited` 专用文案；迁移/恢复成功后清空敏感输入；普通确认失败保留 QR，过期后返回入口；空 clientSecret 保持不变。WASM `admin.rs` 用固定状态/fixture 断言未登录/已登录分支、三个入口、pending enrollment 显示、busy 防重复、凭据变更必须勾选确认、OTP reset 二维码流程和重新授权链接；保存后的 refresh 与真实 API 顺序由 Task 12 验证。

- [ ] **Step 2: 运行测试并确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml views::admin && wasm-pack test --headless --chrome frontend`
Expected: FAIL，管理员页面未实现。

- [ ] **Step 3: 实现全部管理员页面**

AdminLogin 挂载恢复 pending；login/migrate/recover/confirm 共用 busy/error；成功后 await SiteStore refresh。AdminSettings 挂载读取设置，以单个 Loaded struct 保持 view/form/tenant 原子一致；保存前计算 credential changes，保存后重填表单、标记 reauth、await refresh；重置认证器复用 EnrollmentForm。所有 Azure/公开访问提示和布局沿用现有文案。

- [ ] **Step 4: 运行回归测试与构建**

Run: `cargo test --manifest-path frontend/Cargo.toml && wasm-pack test --headless --chrome frontend && (cd frontend && trunk build --release --locked)`
Expected: PASS；管理员全流程组件测试通过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/views frontend/src/route.rs frontend/tests/admin.rs
git commit -m "feat: implement yew admin and settings"
```

### Task 11: 删除旧栈并切换静态嵌入、Docker 与文档

**Files:**
- Delete: `frontend/package.json`
- Delete: `frontend/package-lock.json`
- Delete: `frontend/rsbuild.config.ts`
- Delete: `frontend/tsconfig.json`
- Delete: `frontend/src/**/*.ts`
- Delete: `frontend/src/**/*.tsx`
- Delete: `frontend/src/**/*.scss`
- Modify: `Dockerfile`
- Modify: `README.md`
- Modify: `build.rs`
- Modify: `src/web/static.rs`
- Modify: `tests/api_static.rs`
- Modify: `frontend/.gitignore`

**Interfaces:**
- Consumes: Task 1–10 的 Rust 前端和 Trunk 产物。
- Produces: 无 Node 的三阶段 Docker；README 的完整构建/开发/测试命令；后端对 Trunk JS/WASM 的 MIME/cache 验证。

- [ ] **Step 1: 写旧栈清除和 WASM 静态契约失败检查**

Run:

```bash
test ! -e frontend/package.json && test ! -e frontend/rsbuild.config.ts
! find frontend/src -type f \( -name '*.ts' -o -name '*.tsx' -o -name '*.scss' \) | grep .
! git grep -n -E 'npm run|npm ci|node:|Rsbuild|SolidJS|xgplayer' -- Dockerfile build.rs README.md frontend/src src/web/static.rs tests/api_static.rs
```

Expected: FAIL，旧 manifest、源码和文档引用仍存在。扩展 `tests/api_static.rs`：从 shell 分别提取 `.js` 与 `.wasm` URL，断言 JS 为 JavaScript MIME、WASM 为 `application/wasm`，二者 immutable，HTML no-cache，deep route 和 traversal 测试不变。

- [ ] **Step 2: 运行后端静态测试并确认缺少 WASM 断言时失败**

Run: `cargo test --test api_static`
Expected: FAIL，当前测试只识别 Rsbuild JS 资产或新 WASM 断言未满足。

- [ ] **Step 3: 删除旧栈并更新构建/静态实现**

Docker frontend stage 改为 `rust:1.99.1-slim-bookworm`，安装 wasm target 与 Trunk 0.22.2，复制 frontend lock/config/source 后执行 `trunk build --release --locked`；backend/runtime 保持原契约。README 改为 `trunk build`/`trunk serve`/Cargo 测试，区分后端 MSRV 1.82 与完整构建 Rust 1.99.1。更新 `build.rs` 和 static 注释、未构建提示；移除 Solid hash 限制前必须由 Task 12 验证，未验证则保留为待确认项。

- [ ] **Step 4: 验证无旧栈、release embed 和后端回归**

Run:

```bash
(cd frontend && trunk build --release --locked)
cargo test
cargo test --release --test api_static
test ! -e frontend/package.json && test ! -e frontend/package-lock.json
! find frontend/src -type f \( -name '*.ts' -o -name '*.tsx' -o -name '*.scss' \) | grep .
```

Expected: 全部命令退出 0；release 测试实际请求嵌入 JS 和 WASM 成功。

- [ ] **Step 5: Commit**

```bash
git add -A frontend Dockerfile README.md build.rs src/web/static.rs tests/api_static.rs
git commit -m "build: remove node toolchain and embed yew assets"
```

### Task 12: 全量验证、真实浏览器验收与最终审查

**Files:**
- Modify: 仅修复验证发现的问题所涉及的文件
- Modify: `README.md`（仅在浏览器结果要求调整说明时）

**Interfaces:**
- Consumes: Task 1–11 的完整分支。
- Produces: 可审查、可部署的 Yew 前端；所有验证结果与未验证限制明确记录。

- [ ] **Step 1: 运行完整自动化套件**

Run:

```bash
rustup toolchain install 1.84.0
cargo +1.84.0 check --manifest-path frontend/Cargo.toml
cargo test --manifest-path frontend/Cargo.toml
wasm-pack test --headless --chrome frontend
(cd frontend && trunk build --release --locked)
cargo test
cargo test --release --test api_static
docker build -t nubeshelf .
```

Expected: 全部退出 0；Dockerfile 无 Node stage，运行时页面来自嵌入的 Yew/WASM 产物。

- [ ] **Step 2: 在浏览器执行公开浏览与跨页面状态验收**

用 Trunk dev server 和 release 二进制各验证受影响路径，实际点击、输入、提交、导航：目录/面包屑/排序/网格列表、特殊字符深链、back/forward、锁目录成功与失败、图片/文本/PDF、收藏与最近访问同步、主题和视图刷新保留、空/加载/错误/未授权/2000 项状态。检查桌面与移动视口及 topbar/panel/overlay 层级。

Expected: 全部行为与现有产品契约一致；发现失败时先添加回归测试，再修复并重跑 Step 1 和本步骤。

- [ ] **Step 3: 在浏览器执行管理员和初始化验收**

覆盖 setup 两阶段、QR 刷新恢复、错误码/重放/限速/过期、Microsoft 授权落地、登录/退出、公开访问切换、设置保存与重新授权、旧口令迁移、本机恢复、OTP 重置及另一会话失效。公开/匿名会话不得出现收藏、最近、进度入口或私有写入。

Expected: 所有入口均可达且状态一致；真实 Microsoft/TOTP 条件若不可用，明确列出未验证项，不声称已完成这些项目。

- [ ] **Step 4: 在浏览器执行原生媒体验收**

对音频和视频实际播放、pause、seek、ended、close、切换文件、hidden tab、fullscreen/Esc、格式错误、无 item id 深链；检查十秒/暂停/关闭上报、重开续播、播完清除、匿名不上报、页面只留一个活动媒体元素。验证 release 二进制下 redirect/proxy 两种可用模式。

Expected: 生命周期和进度数据正确，无后台声音、0 覆盖或重复监听；失败项回归测试后修复并复测。

- [ ] **Step 5: 运行最终代码审查与分支收尾**

使用 `superpowers:requesting-code-review` 做全分支审查，处理所有 blocker/major 后重跑相关测试；随后使用 `superpowers:verification-before-completion` 核对每条完成声明，再按 `superpowers:finishing-a-development-branch` 让用户选择集成方式。未经用户批准不 merge、不 push。

- [ ] **Step 6: Commit 验证修复**

```bash
git add frontend Dockerfile README.md build.rs src tests docs/superpowers/specs/2026-12-09-yew-frontend-migration-design.md docs/superpowers/plans/2026-12-09-yew-frontend-migration.md
git commit -m "test: verify yew frontend migration"
```

若验证未发现需修改的问题，本步骤允许无提交，并在最终结果中说明。

---

## 附录 A：已批准设计

### 决策与范围

- 用户选择原地一次性重写，主要目标是移除 npm/Node，由 Rust 统一构建。
- Yew 0.23 + yew-router；`frontend/` 为独立 crate 和 lockfile，后端 MSRV 与业务代码保持不变。
- `stylist 0.15.1` 对应 Yew 0.23，使用 `css!`、`global_style!`、`<Global />` 和 `yew_integration`；不启用运行时 parser。
- 原生 video/audio 替代 xgplayer；原生 controls 外观可随浏览器变化，不另写一套播放器皮肤。
- 保留全部页面、API、访问控制、中文文案、主题、浏览/预览、TOTP、收藏、最近和续播行为；不增加新功能或 SSR。
- Trunk 0.22.2 输出 hash JS/WASM 到 `dist/static/`，保留 `.gitkeep`，dev proxy 原样转发 `/api`；Docker 完全移除 Node。

### 状态与异步约束

- Config/Me 由 shell 统一刷新；setup → private admin → admin reauthorize → browser 的 guard 顺序不变。
- Browser latest-wins 且加载时保留旧列表；Favorites 全局共享、乐观更新、写失败回滚；Recent 五分钟去重；Panel 单槽和一次性 pending handoff。
- 所有认证变更 await Config refresh；所有监听器和异步回调在 unmount 后不得留下副作用。
- 未知 API 错误 code 原样保留；非 JSON/空响应使用 status fallback。

### 样式约束

- 深色 `:root` 和亮色 `[data-theme="light"]` 的 token 集合保持一致。
- `_listing.scss` 的共享几何变成 CSS 自定义属性；组件 scoped style 使用编译期 stylist 宏。
- 保留 index.html 提前读取 `nubeshelf:theme` 的 inline script，避免 WASM 启动前闪烁。
- 原 SCSS 文本扫描改为 computed-style、响应式和真实交互测试。

### 媒体约束

- 不自动播放；`loadedmetadata` 后一次性恢复并按实际 duration clamp。
- timeupdate 十秒门限，pause/seek/close flush，ended 发送 `{position_ms: duration_ms, duration_ms}`。
- resume 未落地不得写 0；主动 seek 解除保护；零/未知 duration 不视为完成。
- 仅管理员且有 item id 时写进度；后台失败不阻断播放；关闭/切换时先上报再 pause。
- 视频全屏 Esc 先退出全屏；方向键仅图片导航；audio bar 不锁滚动。

### 风险接受

- 原地重写期间可能暂时不可运行。
- WASM 首包和编译时间可能增加，release 使用 wasm-opt，本次不引入复杂拆分。
- 完整构建使用较新 Rust/Trunk，后端单独构建仍保留 1.82 MSRV。
- 现有 594 个测试以行为矩阵替换，不追求机械保持数量。
- 真实 Microsoft/TOTP/媒体条件不可用时必须报告未验证项，不能用截图或单元测试冒充端到端通过。

### 官方资料

- Yew 0.23 入门与 MSRV: https://yew.rs/docs/getting-started/introduction
- Yew Router: https://yew.rs/docs/concepts/router
- Yew 测试: https://yew.rs/docs/more/testing
- stylist 文档: https://docs.rs/stylist/latest/stylist/
- stylist Yew 集成: https://docs.rs/stylist/latest/stylist/yew/index.html
- Trunk 资产: https://trunk-rs.github.io/trunk/guide/assets
- Trunk 配置: https://trunk-rs.github.io/trunk/guide/configuration/
- Trunk proxy: https://trunk-rs.github.io/trunk/guide/advanced/proxy.html
