# nubeshelf Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 构建一个只服务单个 OneDrive 账户的个人在线网盘（Rust + Actix Web 后端，SolidJS SPA 前端，单二进制部署）。

**Architecture:** 后端提供 JSON API，封装 Microsoft Graph（OAuth 授权码流程、目录列表、直链签发、流式代理），所有持久状态进 sled；前端 SolidJS 构建产物经 rust-embed 嵌入二进制。无配置文件、无外部服务。

**Tech Stack:** Rust：actix-web 4、reqwest（rustls）、sled 0.34、moka、clap 4、rust-embed 8、hmac/sha2/base64、mime_guess、unicode-normalization、percent-encoding、wiremock（测试）、tempfile（测试）。前端：SolidJS、Rsbuild、TypeScript、SCSS/CSS Modules、@solidjs/router、xgplayer、lucide-solid、vitest。

**Spec:** `docs/superpowers/specs/2026-12-01-onedrive-drive-design.md`

## Global Constraints

- 后端 Rust + Actix Web；前端 SolidJS + Rsbuild + TS + SCSS（CSS Modules）；前端 `dist` 用 rust-embed 嵌入二进制。
- 无配置文件、无环境变量覆盖。CLI 只有 `--listen`（默认 `0.0.0.0:8080`）与 `--data-dir`（默认 `./data`）。
- 持久化只用 sled：`{data-dir}/app.db/`。不引入其它可写路径。
- 单 OneDrive 账户；Graph 委托权限仅 `Files.Read offline_access`；应用只读。
- 路径规范化：拒绝 `.`/`..`/空段（尾部单个 `/` 可去掉）；Unicode NFC；转小写；以 `/` 开头；根为 `/`。percent-decode 由 HTTP 层（query 解析）完成一次，规范化函数接受已解码的路径，绝不二次解码。
- 目录锁：每个含 `.password` 的祖先都必须单独解锁；`lockedAt` 为最近的未解锁加锁祖先；点文件一律隐藏；锁校验先于缓存；锁探测缓存 TTL 5 分钟。
- `stream_mode`：`redirect`（默认）/`proxy`。预览（PDF/文本）与下载固定走代理；下载强制 `Content-Disposition: attachment`（UTF-8 文件名）。
- 上限：单目录列表最多 2000 项（`truncated` 标记，且防止 nextLink 环）；文本预览 ≤ 1 MiB（超出 413）；最近访问保留 200 条。
- 缓存 TTL：目录列表 60s、下载直链 45min、缩略图 JSON 30min、锁探测 5min；只在内存。
- Cookie：HMAC-SHA256 签名，`session` 与 `unlocked` 各 7 天，HttpOnly、SameSite=Lax，HTTPS 时 Secure。
- 统一错误体：`{"error":{"code":"unauthorized|locked|not_found|upstream|internal|too_large","message":"..."}}`（camelCase 不影响）。
- 界面文案中文；只读（无上传/重命名/删除/移动）。

## Review Focus

- **特殊文件名**：含 `#`、`?`、`'`、`%`、`+`、emoji、组合/分解 Unicode、空格的 OneDrive 文件名——路径在 URL query、规范化、Graph 编码之间的往返必须一致（Task 3 覆盖测试；后续任务复用 `normalize_path`/`graph_escape`）。
- **锁绕行**：未解锁子树的 stream/thumb/raw/preview，大小写变体，`%2e%2e` 编码的上级路径，伪造/过期解锁 Cookie，父锁不覆盖子锁——Task 4/7/11 的测试必须覆盖。
- **并发 token 刷新**：access token 过期瞬间两个并发请求同时刷新，微软轮换 refresh token，只有最后一次写入有效——Task 5 断言并发只发一次刷新且新 refresh token 落库。
- **响应头注入与 Range 变体**：下载文件名含引号/CRLF 时 `Content-Disposition` 不得被注入；proxy 模式需处理无 Range、开区间 `bytes=0-`、后缀区间、上游 416——Task 11 覆盖。
- **分页保护**：Graph `@odata.nextLink` 指向自身/重复时，列表必须在 2000 项上限处停止并标 `truncated`，不能死循环——Task 6 覆盖。

## File Structure

```
nubeshelf/
├── Cargo.toml
├── src/
│   ├── main.rs            # 进程入口：解析 CLI、打开 sled、启动 actix
│   ├── lib.rs             # 模块导出 + AppState + configure_app（供集成测试）
│   ├── cli.rs             # Cli 结构、parse()
│   ├── store.rs           # sled 封装、Settings、session secret、进度/收藏/最近
│   ├── util.rs            # normalize_path、graph_escape、is_under、parent_dirs
│   ├── cache.rs           # Caches（moka TTL）
│   ├── graph/
│   │   ├── mod.rs         # 模块导出 + Graph 客户端（跨 items/auth）
│   │   ├── items.rs       # 列表/直链/内容/缩略图/锁探测
│   │   ├── auth.rs        # TokenManager：刷新、轮换持久化、授权 URL、code 交换
│   │   └── error.rs       # GraphError → HTTP 错误映射
│   └── web/
│       ├── mod.rs         # 路由注册
│       ├── api.rs         # 全部 /api/* handler
│       ├── cookies.rs     # sign/verify、session/unlock payload
│       ├── guard.rs       # Guard：锁祖先校验（含 5min 探测缓存）
│       ├── stream.rs      # 代理转发与响应头处理
│       └── static.rs      # rust-embed + SPA fallback
├── frontend/
│   ├── package.json / rsbuild.config.ts / tsconfig.json
│   └── src/（见 Task 14 起）
├── tests/                 # 后端集成测试（actix_web::test + wiremock）
├── Dockerfile
└── README.md
```

---

### Task 1: Rust 骨架、CLI 与 health 接口

**Files:**
- Create: `Cargo.toml`, `src/main.rs`, `src/lib.rs`, `src/cli.rs`
- Test: `src/cli.rs`（内联单测）、`tests/api_health.rs`

**Interfaces:**
- Produces: `cli::Cli { listen: String, data_dir: PathBuf }`；`cli::parse(iter) -> Result<Cli, clap::Error>`；`lib::configure_app(cfg: &mut actix_web::web::ServiceConfig)`（本任务只注册 health；Task 8 把签名改为带 `state` 参数）。
- Produces: `GET /api/health → 200 {"ok":true}`。

- [ ] **Step 1: 写失败测试（CLI）**

`src/cli.rs`：
```rust
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults() {
        let c = parse(["nubeshelf".to_string()]).unwrap();
        assert_eq!(c.listen, "0.0.0.0:8080");
        assert_eq!(c.data_dir, PathBuf::from("./data"));
    }
    #[test]
    fn overrides() {
        let c = parse(["nubeshelf".into(), "--listen".into(), "127.0.0.1:9000".into(),
                       "--data-dir".into(), "/tmp/x".into()]).unwrap();
        assert_eq!(c.listen, "127.0.0.1:9000");
        assert_eq!(c.data_dir, PathBuf::from("/tmp/x"));
    }
}
```

- [ ] **Step 2: 写失败测试（health）**

`tests/api_health.rs`：
```rust
use actix_web::{test, App};
#[actix_web::test]
async fn health_ok() {
    let app = test::init_service(App::new().configure(nubeshelf::configure_app)).await;
    let req = test::TestRequest::get().uri("/api/health").to_request();
    let resp = test::call_service(&app, req).await;
    assert!(resp.status().is_success());
    let body = test::read_body(resp).await;
    assert_eq!(body, "{\"ok\":true}");
}
```

- [ ] **Step 3: 运行确认失败**

Run: `cargo test --test api_health` → FAIL（crate 尚未建立）。随后 `cargo test` → FAIL（`parse` 不存在）。

- [ ] **Step 4: 实现**

`Cargo.toml`：package `nubeshelf`，edition 2021；deps：`actix-web = "4"`、`tokio = { version = "1", features = ["full"] }`、`serde = { version = "1", features = ["derive"] }`、`serde_json = "1"`、`clap = { version = "4", features = ["derive"] }`、`sled = "0.34"`、`anyhow = "1"`；dev-deps：`tempfile = "3"`、`wiremock = "0.6"`、`actix-rt = "2"`。
`src/cli.rs`：clap derive，`#[arg(long, default_value = "0.0.0.0:8080")] listen`、`#[arg(long, default_value = "./data")] data_dir`。
`src/lib.rs`：`pub mod cli;` + `pub fn configure_app(cfg: &mut actix_web::web::ServiceConfig)`，注册 `/api/health` 返回 `{"ok":true}`（`Content-Type: application/json`）。
`src/main.rs`：调用 `cli::parse(std::env::args())`，本任务只打印参数后 `std::process::exit(0)`（Task 8 起接入 actix）。

- [ ] **Step 5: 运行确认通过并提交**

Run: `cargo test` → 全部 PASS。
```bash
git add Cargo.toml src tests
git commit -m "feat: scaffold rust crate with cli and health endpoint"
```

---

### Task 2: sled 存储、Settings 与会话密钥

**Files:**
- Create: `src/store.rs`, `src/lib.rs`（导出 store）
- Test: `src/store.rs`（内联单测，`tempfile::tempdir()`）

**Interfaces:**
- Produces:
  - `StreamMode { Redirect, Proxy }`（serde，字符串 "redirect"/"proxy"）
  - `Settings { site_title: String, site_password: String, stream_mode: StreamMode, site_logo: String, tenant: String, client_id: String, client_secret: String, redirect_uri: String }`，默认值：`"我的网盘"`、`""`、`Redirect`、`""`、`"organizations"`、`""`、`""`、`""`
  - `Store { db: sled::Db }`：`open(dir: &Path) -> anyhow::Result<Store>`（打开 `dir/app.db`）、`get_str(&str) -> anyhow::Result<Option<String>>`、`set_str(&str, &str) -> anyhow::Result<()>`、`del(&str) -> anyhow::Result<()>`、`scan_prefix(&str) -> anyhow::Result<Vec<(String, String)>>`
  - `Settings::load(&Store) -> anyhow::Result<Settings>` / `save(&Store) -> anyhow::Result<()>`（键：`meta:site_title`、`meta:site_password`、`meta:stream_mode`、`meta:site_logo`、`meta:azure_tenant`、`meta:azure_client_id`、`meta:azure_client_secret`、`meta:azure_redirect_uri`）
  - `Store::ensure_session_secret(&self) -> anyhow::Result<Vec<u8>>`：`meta:session_secret` 存 base64(32 随机字节)，稳定复用
- Progress/Favorites/Recent 方法在 Task 13 追加到本文件。

- [ ] **Step 1: 写失败单测**

```rust
#[test]
fn defaults_when_empty() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let st = Settings::load(&s).unwrap();
    assert_eq!(st.site_title, "我的网盘");
    assert_eq!(st.tenant, "organizations");
    assert!(matches!(st.stream_mode, StreamMode::Redirect));
}
#[test]
fn settings_roundtrip() {
    /* 修改字段 → save → 新建 Store 打开同一目录 → load 相等 */
}
#[test]
fn session_secret_stable_and_32_bytes() {
    let secret = s.ensure_session_secret().unwrap();
    assert_eq!(secret.len(), 32);
    assert_eq!(s.ensure_session_secret().unwrap(), secret);
}
```

- [ ] **Step 2: 运行确认失败**：`cargo test store::` → FAIL（`Store` 未定义）。

- [ ] **Step 3: 实现**：`Store` 持有 `sled::Db`；`Settings::load` 逐键读、缺省用默认值；`save` 逐键写并 `flush()`；`ensure_session_secret` 读 `meta:session_secret`（base64 解码），缺则 `rand::random::<[u8;32]>()` 写回。新增依赖 `base64 = "0.22"`、`rand = "0.8"`。

- [ ] **Step 4: 运行确认通过**：`cargo test store::` → PASS。

- [ ] **Step 5: 提交**
```bash
git add src/store.rs src/lib.rs Cargo.toml
git commit -m "feat: sled store with settings and session secret"
```

---

### Task 3: 路径规范化与 Graph 转义

**Files:**
- Create: `src/util.rs`（`pub mod util;` 加入 `src/lib.rs`）
- Test: `src/util.rs` 内联单测

**Interfaces:**
- Produces:
  - `normalize_path(raw: &str) -> Result<String, InvalidPath>`：输入为 HTTP 层已解码的路径；规则见 Global Constraints；根 `/` 合法；`InvalidPath` 为 `thiserror` 枚举（`DotSegment`/`EmptySegment`）
  - `graph_escape(path: &str) -> String`：逐段 percent-encode（保留 `-._~`，其余含中文全部编码），段间 `/`
  - `parent_dirs(path: &str) -> Vec<String>`：返回从根到父级（不含自身），如 `/a/b` → `["/", "/a"]`
  - `is_under(path: &str, ancestor: &str) -> bool`：`/` 覆盖一切；`/a` 仅覆盖 `/a` 与 `/a/...`（`/ab` 不覆盖）
- Test 覆盖 Review Focus：`normalize_path` 不做 percent-decode（`/a/My%20Photos` 里 `%20` 是字面名称；真正的 URL 解码已由 HTTP query 层完成一次）；`/a/../b`、`/a//b` → Err；`/A/B/` → `/a/b`；NFC 等价；`graph_escape` 断言（含中文/空格/`#`/`%`/emoji/引号）。`%2e%2e` 编码的穿越在 HTTP 层解码成 `..` 后由 handler 测试断言 400（Task 9）。

- [ ] **Step 1: 写失败单测（含上述断言与 emoji/引号文件名）**

```rust
#[test]
fn normalizes_case_and_trailing_slash() {
    assert_eq!(normalize_path("/A/B/").unwrap(), "/a/b");
}
#[test]
fn rejects_dot_and_empty_segments() {
    assert!(normalize_path("/a/../b").is_err());
    assert!(normalize_path("/a//b").is_err());
}
#[test]
fn nfc_equivalence() {
    assert_eq!(normalize_path("/cafe\u{301}").unwrap(), normalize_path("/caf\u{e9}").unwrap());
}
#[test]
fn escapes_for_graph() {
    assert_eq!(graph_escape("/a b/100%/#1"), "/a%20b/100%25/%231");
}
#[test]
fn under_boundaries() {
    assert!(is_under("/a/b", "/a"));
    assert!(!is_under("/ab", "/a"));
    assert!(is_under("/x", "/"));
}
```

- [ ] **Step 2: 运行确认失败**：`cargo test util::` → FAIL。
- [ ] **Step 3: 实现**：`normalize_path` 去尾斜杠、`split('/')` 跳过首空段、拒绝中间空段与 `.`/`..`，`unicode_normalization::UnicodeNormalization::nfc` 后 `to_lowercase()`，重组；`graph_escape` 用 `percent_encoding::utf8_percent_encode(seg, NON_ALPHANUMERIC)` 后把 `%2D/%2E/%5F/%7E` 转回字面更简单：自定义 `AsciiSet = NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~')`。新增依赖 `thiserror`、`unicode-normalization`、`percent-encoding`。
- [ ] **Step 4: 运行确认通过**：`cargo test util::` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/util.rs src/lib.rs Cargo.toml
git commit -m "feat: path normalization and graph escaping"
```

---

### Task 4: Cookie 签名（session / unlock）

**Files:**
- Create: `src/web/mod.rs`, `src/web/cookies.rs`；`pub mod web;` 加入 `src/lib.rs`
- Test: `src/web/cookies.rs` 内联单测

**Interfaces:**
- Produces（`web::cookies`）：
  - `sign(secret: &[u8], payload: &str) -> String`（`base64url(payload).base64url(hmac_sha256)`，payload 为 JSON）
  - `verify(secret: &[u8], token: &str) -> Option<String>`
  - `SessionPayload { exp: i64 }`；`UnlockPayload { exp: i64, paths: Vec<String> }`
  - `sign_session(secret, exp) -> String`、`verify_session(secret, token, now: i64) -> Option<SessionPayload>`
  - `sign_unlock(secret, exp, paths) -> String`、`verify_unlock(secret, token, now) -> Option<UnlockPayload>`
  - 常量 `COOKIE_TTL_SECS: i64 = 7*24*3600`；Cookie 名常量 `SESSION_COOKIE = "session"`、`UNLOCK_COOKIE = "unlocked"`
- 新增依赖：`hmac = "0.12"`、`sha2 = "0.10"`。

- [ ] **Step 1: 写失败单测**

```rust
#[test]
fn roundtrip_and_tamper() {
    let t = sign_session(b"k", 1000);
    assert_eq!(verify_session(b"k", &t, 999).unwrap().exp, 1000);
    assert!(verify_session(b"k", &t, 1001).is_none());      // 过期
    assert!(verify_session(b"other", &t, 999).is_none());   // 篡改密钥
    assert!(verify_session(b"k", "garbage", 999).is_none());
}
#[test]
fn unlock_roundtrip() {
    let t = sign_unlock(b"k", 1000, &["/a".into(), "/b".into()]);
    assert_eq!(verify_unlock(b"k", &t, 999).unwrap().paths, vec!["/a", "/b"]);
}
```

- [ ] **Step 2: 运行确认失败**：`cargo test cookies::` → FAIL。
- [ ] **Step 3: 实现**：HMAC-SHA256 → base64url 无填充；`verify` 常量时间比较（`hmac::Mac::verify_slice`）；payload 用 `serde_json` 序列化。
- [ ] **Step 4: 运行确认通过**：`cargo test cookies::` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/web Cargo.toml
git commit -m "feat: signed session and unlock cookies"
```

---

### Task 5: TokenManager（刷新、轮换持久化、授权 URL、code 交换）

**Files:**
- Create: `src/graph/mod.rs`（`pub mod auth; pub mod error;`）、`src/graph/error.rs`、`src/graph/auth.rs`；`pub mod graph;` 加入 `src/lib.rs`
- Test: `tests/graph_auth.rs`（wiremock）

**Interfaces:**
- Produces：
  - `GraphError { NotFound, Unauthorized, NotConfigured, Upstream(String) }`（thiserror；HTTP 映射在 Task 8 用 `ResponseError` 或手动映射）
  - `OAuthEndpoints { base: String }`；`OAuthEndpoints::microsoft() -> Self`（base = `https://login.microsoftonline.com`；请求 URL 在调用时拼 `{base}/{settings.tenant}/oauth2/v2.0/{authorize|token}`，tenant 可随设置修改而变；测试注入 wiremock base）
  - `CachedToken { access_token: String, expires_at: i64 }`
  - `TokenManager::new(http: reqwest::Client, store: Arc<Store>, settings: Arc<tokio::sync::RwLock<Settings>>, endpoints: OAuthEndpoints)`（settings 来自 Task 2；测试中用临时 sled + 预先 `save()` 的 Settings）
  - `authorize_url(&self, redirect_uri: &str, state: &str) -> String`：`login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize?client_id=…&response_type=code&redirect_uri=…&scope=Files.Read%20offline_access&state=…`
  - `async exchange_code(&self, code: &str, redirect_uri: &str) -> Result<(), GraphError>`：form `grant_type=authorization_code`，成功后把 `refresh_token` 写入 `meta:refresh_token`
  - `async access_token(&self) -> Result<String, GraphError>`：无缓存或距过期 <300s 时用 refresh_token 刷新；表单 `grant_type=refresh_token`；响应中的新 refresh_token 立即写回 sled；用 `tokio::sync::Mutex` 串行化，二次进入先复查缓存
  - `TokenManager` 接受注入的 `endpoints`，单测用 wiremock URL 构造。

- [ ] **Step 1: 写失败测试（wiremock）**

```rust
// tests/graph_auth.rs 要点
// 1) 刷新成功：MockServer 返回 {"access_token":"at","refresh_token":"rt2","expires_in":3600}
//    → access_token() == "at"；store.get_str("meta:refresh_token") == Some("rt2")
// 2) 并发刷新只发一次请求：mock.expect(1)；tokio::join!(tm.access_token(), tm.access_token())
//    → 两个都 Ok("at")
// 3) exchange_code 存储 refresh_token
// 4) authorize_url 含 client_id/redirect_uri/scope/state（用 url::Url::parse 后断言 query 参数）
```

- [ ] **Step 2: 运行确认失败**：`cargo test --test graph_auth` → FAIL。
- [ ] **Step 3: 实现**：`access_token` 先查 `Mutex<Option<CachedToken>>`（时间用 `SystemTime::now().duration_since(UNIX_EPOCH)`）；刷新失败 401 → `GraphError::Unauthorized`，网络/5xx → `Upstream`。`client_id`/`client_secret`/`tenant` 每次从 `RwLock<Settings>` 读（支持设置页修改）。新增依赖 `url = "2"`。
- [ ] **Step 4: 运行确认通过**：`cargo test --test graph_auth` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/graph Cargo.toml tests/graph_auth.rs
git commit -m "feat: graph token manager with rotation"
```

---

### Task 6: Graph 客户端（列表/直链/内容/缩略图/锁探测）

**Files:**
- Create: `src/graph/mod.rs` 追加 `Graph`、`Item`、`ItemKind`、`ListResult`；可拆 `src/graph/items.rs` 并由 `mod.rs` 重导出
- Test: `tests/graph_items.rs`（wiremock）

**Interfaces:**
- Produces：
  - `ItemKind { Folder, Image, Video, Audio, File }`（serde 序列化为小写字符串）
  - `Item { id: String, name: String, kind: ItemKind, size: Option<u64>, modified: Option<String> }`
  - `ListResult { items: Vec<Item>, truncated: bool }`
  - `Graph::new(http: reqwest::Client, tokens: Arc<TokenManager>, base: String, max_items: usize)`；生产 `base = "https://graph.microsoft.com/v1.0"`、`max_items = 2000`；测试注入 mock URL 与小上限
  - `async list_children(&self, dir: &str) -> Result<ListResult, GraphError>`：`GET {base}/root:{graph_escape(dir)}:/children?$select=id,name,size,folder,file,image,video,audio,lastModifiedDateTime`；跟随 `@odata.nextLink`；去重已见 URL（防环）；最多 `max_items` 项；之后按「文件夹优先、名称小写 `to_lowercase()` 比较」排序
  - `async download_url(&self, path: &str) -> Result<String, GraphError>`：`$select=@microsoft.graph.downloadUrl,size`
  - `async fetch_content(&self, path: &str, limit: usize) -> Result<Vec<u8>, GraphError>`：`GET {base}/root:{…}:/content`（reqwest 自动跟随 302）；超过 `limit` 返回 `Upstream("too_large")`（调用方映射 413）
  - `async thumbnail_url(&self, path: &str) -> Result<Option<String>, GraphError>`：`GET …:/thumbnails`，依次取 `large`、`medium`、`small`
  - `async has_password_file(&self, dir: &str) -> Result<bool, GraphError>`：`GET {base}/root:{escaped(dir)}/.password?$select=id`（省略根时直接 `/.password`）→ 200 true、404 false
  - 所有请求带 `Authorization: Bearer {tokens.access_token()?}`

- [ ] **Step 1: 写失败测试（wiremock）**

覆盖：两页 nextLink 合并排序（文件夹优先、大小写不敏感）；`max_items=5` + 每页 3 项 → `len==5, truncated==true`；nextLink 指回自身 → 不挂死且 `truncated`；404 → `NotFound`；`fetch_content` 超限 → `Upstream("too_large")`；thumbnails 优先 large；`has_password_file` 200→true、404→false。

- [ ] **Step 2: 运行确认失败**：`cargo test --test graph_items` → FAIL。
- [ ] **Step 3: 实现**：reqwest `get` + bearer；列表解析 `serde_json::Value`（`folder` 键存在即文件夹；`image/video/audio` 判 kind）；`nextLink` 去重集合 `HashSet<String>`；`fetch_content` 用 `resp.bytes()` 后判长度（.password/1MiB 场景可接受整读）。
- [ ] **Step 4: 运行确认通过**：`cargo test --test graph_items` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/graph tests/graph_items.rs Cargo.toml
git commit -m "feat: graph client for items and content"
```

---

### Task 7: 内存缓存与目录锁服务

**Files:**
- Create: `src/cache.rs`（`pub mod cache;`）、`src/web/guard.rs`
- Test: `tests/locks.rs`（wiremock + 真实 moka 缓存）

**Interfaces:**
- Produces：
  - `Caches { lists: moka::future::Cache<String, Arc<ListResult>>, urls: moka::future::Cache<String, String>, thumbs: moka::future::Cache<String, Option<String>> }`，`Caches::new()`（TTL 60s/45min/30min）
  - `web::guard::Guard::new(graph: Arc<Graph>)`，内部 `moka::future::Cache<String, bool>`（锁探测，TTL 5min）
  - `async locked_at(&self, path: &str, unlocked: &[String]) -> Result<Option<String>, GraphError>`：对 `parent_dirs(path)` 从深到浅，找第一个 `has_password_file(dir)==true` 且 `dir` 不在 `unlocked` 中的目录；没有则 `None`。**不使用 is_under/前缀推断**——解锁必须是精确路径命中。
  - `pub fn filter_hidden(items: Vec<Item>) -> Vec<Item>`：过滤 `.` 开头
- 语义测试（Review Focus）：
  1. `/a` 有锁、未解锁、请求 `/a/b` → `Some("/a")`（stream 等端点复用同一函数）
  2. `/a`、`/a/b` 都有锁，`unlocked=["/a"]`，请求 `/a/b/x` → `Some("/a/b")`（父锁不覆盖子锁）
  3. 两次调用只触发一次 `.password` 探测请求（wiremock `expect(1)`）
  4. `unlocked` 里放 `/a/b` 不解除 `/a`（`Some("/a")`）

- [ ] **Step 1: 写失败测试**：上述 4 个用例 + `filter_hidden`。
- [ ] **Step 2: 运行确认失败**：`cargo test --test locks` → FAIL。
- [ ] **Step 3: 实现**：`Guard::locked_at` 遍历 `parent_dirs(path).into_iter().rev()`；缓存读写用 `moka` async API；空 `unlocked` 直接逐级探测。新增依赖 `moka = { version = "0.12", features = ["future"] }`。
- [ ] **Step 4: 运行确认通过**：`cargo test --test locks` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/cache.rs src/web/guard.rs tests/locks.rs Cargo.toml
git commit -m "feat: lock guard with ancestor checks and cache"
```

---

### Task 8: AppState 组装、站点会话与 setup/config/login 接口

**Files:**
- Modify: `src/lib.rs`（`AppState`、`configure_app`）、`src/web/mod.rs`、`src/web/api.rs`
- Test: `tests/api_setup.rs`

**Interfaces:**
- Produces：
  - `AppState { settings: Arc<tokio::sync::RwLock<Settings>>, store: Arc<Store>, secret: Vec<u8>, http: reqwest::Client, tokens: Arc<TokenManager>, graph: Arc<Graph>, guard: Arc<Guard>, caches: Arc<Caches> }`（Task 9 起使用后五项）
  - `pub fn build_app_state(data_dir: &Path) -> anyhow::Result<AppState>` 与测试用 `pub fn build_app_state_with(data_dir: &Path, endpoints: OAuthEndpoints, graph_base: String, max_items: usize) -> anyhow::Result<AppState>`：打开 sled、`ensure_session_secret`、`Settings::load`、构造 TokenManager/Graph/Guard/Caches
  - `pub fn configure_app(cfg: &mut ServiceConfig, state: Data<AppState>)`：把 Task 1 的 `configure_app(cfg)` 改为带 `state`，注册全部路由
  - 会话判定：`fn session_ok(req: &HttpRequest, state: &AppState) -> bool`——`site_password` 为空 → true；否则校验 `session` Cookie
  - `GET /api/config → 200`，体：
    ```json
    {"siteTitle":"我的网盘","siteAuthRequired":false,"authorized":false,"setupRequired":true,
     "prefill":{"tenant":"organizations","clientId":"","redirectUri":"","hasClientSecret":false,
                "siteTitle":"我的网盘","siteLogo":"","streamMode":"redirect"}}
    ```
    `authorized == store.get_str("meta:refresh_token").is_some()`；`setupRequired == !authorized`
  - `POST /api/setup`：体 `{tenant, clientId, clientSecret, redirectUri, siteTitle, sitePassword, siteLogo, streamMode}`；仅 `setupRequired || session_ok` 时可用（否则 403）；保存 Settings 到 sled；若 `sitePassword` 非空则下发 `session` Cookie（`sign_session`，`exp = now+7d`），Secure 当请求 scheme https 或 `X-Forwarded-Proto: https`
  - `POST /api/login {password}`：无口令 400；口令错 401；正确下发 `session` Cookie
  - `POST /api/logout` → 清除 Cookie，200
  - `GET /api/me → {"authenticated": bool, "siteAuthRequired": bool}`
  - 错误结构：`ApiError { code, message }` 实现 `actix_web::ResponseError`（403/401/404/413/502/500）

- [ ] **Step 1: 写失败测试（actix_web::test + tempdir + wiremock）**

覆盖：fresh config 各字段默认值；`POST /api/setup` 写库（读取 sled 断言 tenant/siteTitle/streamMode）；缺 clientId → 400；有口令后无会话访问 `GET /api/settings`（Task 12 实现，本任务先测 `/api/me` 与受保护占位路由）→ 401；`POST /api/login` 正确/错误口令；`GET /api/config` 在 setup 后 `siteTitle` 变化、`setupRequired` 仍为 true。

- [ ] **Step 2: 运行确认失败**：`cargo test --test api_setup` → FAIL。
- [ ] **Step 3: 实现**：`api.rs` handler，`actix_web::cookie::CookieBuilder`（`http_only`、`same_site=Lax`、`secure`、`max_age`）；`build_app_state` 内部用 `OAuthEndpoints::microsoft()` 与生产 Graph base；测试用 `build_app_state_with(data_dir, endpoints, graph_base, max_items)`。
- [ ] **Step 4: 运行确认通过**：`cargo test --test api_setup` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/lib.rs src/web tests/api_setup.rs
git commit -m "feat: app state, site session and setup api"
```

---

### Task 9: 列表接口（锁拦截、隐藏文件、缓存）

**Files:**
- Modify: `src/web/api.rs`
- Test: `tests/api_list.rs`

**Interfaces:**
- Consumes：Task 6 `Graph::list_children`、Task 7 `Guard::locked_at`、`filter_hidden`、Task 8 `AppState`、`session_ok`
- Produces：`GET /api/list?path=/`：
  ```json
  {"path":"/","locked":false,"lockedAt":null,"truncated":false,
   "items":[{"id":"…","name":"文件夹","kind":"folder","size":null,"modified":"2025-01-01T00:00:00Z","progress":null}]}
  ```
  被锁时 `{"path":"/a/b","locked":true,"lockedAt":"/a","truncated":false,"items":[]}`，HTTP 200。
  `progress` 字段本任务恒为 `null`（Task 13 填充）。

- [ ] **Step 1: 写失败测试（wiremock 伪 Graph）**

覆盖：正常列表过滤 `.password`/`.hidden`；`lockedAt` 传递（mock 祖先 `.password` 200）；同名文件夹/文件排序；列表 60s 缓存（连续两次请求 mock 只收到一次 children 请求）；`truncated` 透传；query `path=/a/%2e%2e/b`（HTTP 解码后为 `..`）→ 400；无会话（设了口令）→ 401；未授权（无 refresh token）→ 502 `not_configured`。

- [ ] **Step 2: 运行确认失败**：`cargo test --test api_list` → FAIL。
- [ ] **Step 3: 实现**：handler 先 `session_ok` → 401；`normalize_path` 校验 400；`guard.locked_at`（**先于缓存查询**）；缓存键为规范化路径；锁定响应不写缓存。
- [ ] **Step 4: 运行确认通过**：`cargo test --test api_list` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/web/api.rs tests/api_list.rs
git commit -m "feat: list api with lock enforcement and cache"
```

---

### Task 10: 解锁接口

**Files:**
- Modify: `src/web/api.rs`
- Test: `tests/api_unlock.rs`

**Interfaces:**
- 本任务为 `Guard` 新增 `async nearest_lock(&self, path: &str) -> Result<Option<String>, GraphError>`：返回路径上最深（最接近自身）且含 `.password` 的祖先目录，**忽略 unlocked 过滤**（`locked_at` 则跳过已解锁者）；探测复用同一 5 分钟缓存。
- `POST /api/unlock` 体 `{path, password}`：
  - 服务端用 `nearest_lock(path)` 解析目标目录（不信任客户端传来的任意未加锁路径）；
  - 下载该目录的 `.password` 内容（`fetch_content(locked_dir + "/.password", 4096)`），`trim_end_matches(['\r','\n'])` 后与口令逐字节比较；
  - 正确：把该目录路径加入现有 `unlocked` 列表（保留未过期旧条目），下发新 `unlocked` Cookie（7 天），200 `{"path":"/a"}`；
  - 错误：403 `{"error":{"code":"unauthorized"}}`；无锁祖先：404 `not_found`。

- [ ] **Step 1: 写失败测试**：错误口令 403；正确口令后同一路径 `GET /api/list` 返回子项（cookie 自动带上）；父目录锁不因解锁子路径而解除；`.password` 内容带尾随换行仍匹配。
- [ ] **Step 2: 运行确认失败**：`cargo test --test api_unlock` → FAIL。
- [ ] **Step 3: 实现**：新增 `Guard::nearest_lock(&self, path) -> Result<Option<String>, GraphError>`（忽略 unlocked 过滤）；unlock handler 合并旧 Cookie 路径（去重）。
- [ ] **Step 4: 运行确认通过**：`cargo test --test api_unlock` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/web/api.rs src/web/guard.rs tests/api_unlock.rs
git commit -m "feat: unlock endpoint for password folders"
```

---

### Task 11: 流式接口（stream/download/preview/raw/thumb）

**Files:**
- Modify: `src/web/api.rs`；Create: `src/web/stream.rs`（代理与头处理，便于单测）
- Test: `tests/api_stream.rs`

**Interfaces:**
- `GET /api/stream?path=…`：锁校验 → `download_url`（缓存 45min）→ `stream_mode == redirect` 时 `302 Location`；`proxy` 时透传 `Range` 到直链、回传状态码与 `Content-Range/Content-Length/Accept-Ranges/Content-Type`、字节流式响应。
- `GET /api/stream?path=…&download=1`：始终代理；`Content-Disposition: attachment; filename*=UTF-8''<percent-encoded name>`（文件名先过滤 `"`、`\r`、`\n`）。
- `GET /api/preview?path=…`：始终代理；`Content-Type` 由扩展名决定（`mime_guess`，缺省 `application/octet-stream`）；`Content-Disposition: inline; filename*=…`。
- `GET /api/raw?path=…`：`fetch_content(path, 1MiB)`；超限 413 `too_large`；返回 `text/plain; charset=utf-8`。
- `GET /api/thumb?path=…`：`thumbnail_url` 缓存 30min → 302；None → 404。
- 全部先过 `session_ok` 与 `guard.locked_at`。
- Stream forwarding helper（`web/stream.rs`）：`pub async fn proxy(upstream: reqwest::Response, req_range: Option<&str>, disposition: &str, content_type: Option<&str>) -> HttpResponse`（测试针对 helper 可独立写，但本任务的测试走完整路由更真实）。

- [ ] **Step 1: 写失败测试（Review Focus 全覆盖）**

覆盖：redirect 302 Location；proxy Range 转发（mock 收到 `Range: bytes=0-1`、回 206 + `Content-Range`，客户端拿到同头与 body）；无 Range 200；开区间与后缀区间原样转发；上游 416 透传；`download=1` 头为 attachment 且文件名 `a"\r\nb.mp4` 被清洗（断言响应头无 CR/LF 与裸 `"`）；preview 强制 `application/pdf` + inline；raw 超限 413；thumb 302/404；锁定路径的 stream 返回 403 `locked`。

- [ ] **Step 2: 运行确认失败**：`cargo test --test api_stream` → FAIL。
- [ ] **Step 3: 实现**：moka 缓存直链；reqwest 请求直链时显式拷贝 Range；`bytes_stream()` → `actix_web::web::Bytes` 流（`futures-util::TryStreamExt`）。新增依赖 `futures-util`、`mime_guess`。
- [ ] **Step 4: 运行确认通过**：`cargo test --test api_stream` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/web tests/api_stream.rs Cargo.toml
git commit -m "feat: streaming endpoints with proxy and preview headers"
```

---

### Task 12: OAuth 端点与设置接口

**Files:**
- Modify: `src/web/api.rs`
- Test: `tests/api_auth.rs`

**Interfaces:**
- `GET /api/auth/start`：要求 `session_ok` 当站点口令非空（否则 401）；生成 32 字节随机 state（hex），下发短期 Cookie `oauth_state`（10min，HttpOnly），`302` 到 `tokens.authorize_url(redirect_uri, state)`；`redirect_uri` 来源：Settings 非空用它，否则 `https?://{Host}/api/auth/callback`（scheme 取 `X-Forwarded-Proto` 或请求连接 scheme）。
- `GET /api/auth/callback?code=…&state=…`：state Cookie 不存在或不等于 query → 400；`tokens.exchange_code(code, redirect_uri)` → 清除 state Cookie，`302` 到 `/`；失败 → 502。
- `GET /api/settings`（会话）：`{siteTitle, siteLogo, siteAuthRequired, streamMode, tenant, clientId, hasClientSecret, redirectUri}`
- `PUT /api/settings`（会话）：同字段可部分提供；`clientSecret` 缺省或空串 = 保持原值；修改 `tenant/clientId/clientSecret/redirectUri` 且值有变化时删除 `meta:refresh_token`（触发重新授权）。返回更新后的 GET 视图。

- [ ] **Step 1: 写失败测试**：start 无会话 401 / 有会话 302 且 Location 含 state；callback state 不匹配 400；exchange 成功落库且 302 `/`（wiremock token 端点）；settings GET 不含 client_secret 字段；PUT 空 clientSecret 不改库；PUT 改 clientId 清空 refresh_token；无会话访问 settings 401。
- [ ] **Step 2: 运行确认失败**：`cargo test --test api_auth` → FAIL。
- [ ] **Step 3: 实现**：`state` 用 `rand::random::<[u8;32]>()` hex；callback 复算 `redirect_uri`（与 start 完全一致）。
- [ ] **Step 4: 运行确认通过**：`cargo test --test api_auth` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/web/api.rs tests/api_auth.rs
git commit -m "feat: oauth start/callback and settings api"
```

---

### Task 13: 进度/收藏/最近访问 + 列表附带 progress

**Files:**
- Modify: `src/store.rs`（追加方法）、`src/web/api.rs`
- Test: `tests/api_state.rs`、`src/store.rs` 内联单测

**Interfaces:**
- `Store` 追加：
  - `set_progress(&self, item_id: &str, position_ms: u64, duration_ms: u64) -> anyhow::Result<()>`（`progress:{id}` JSON）
  - `get_progress(&self, item_id) -> anyhow::Result<Option<Progress>>`；`del_progress(&self, item_id)`
  - `list_progress(&self, ids: &[String]) -> anyhow::Result<HashMap<String, Progress>>`
  - `add_favorite(&self, fav: Favorite) -> anyhow::Result<()>`（`fav:{id}`，幂等 upsert）、`remove_favorite(&self, id)`、`list_favorites(&self) -> Vec<Favorite>`（按 added_at 倒序）
  - `touch_recent(&self, r: Recent) -> anyhow::Result<()>`（`recent:{id}` upsert）；`list_recent()`；写入后若键数 > 200，删除最旧的（`opened_at` 最小）
  - `Progress { position_ms, duration_ms }`；`Favorite { item_id, name, path, kind, added_at }`；`Recent { item_id, name, path, kind, opened_at }`（均 serde）
- API：
  - `GET /api/progress?itemId=…` → `{positionMs, durationMs}` 或 404
  - `PUT /api/progress {itemId, positionMs, durationMs}`：`positionMs >= durationMs` 时删除记录（视为播完）→ 200
  - `GET /api/favorites` → `[{itemId,name,path,kind,addedAt}]`；`POST /api/favorites` 同上幂等；`DELETE /api/favorites?itemId=…`
  - `GET /api/recent` → 同上；`POST /api/recent`
- 列表响应：媒体项（image/video/audio）带 `progress`（`{"positionMs":…, "durationMs":…}`），其余 `null`。

- [ ] **Step 1: 写失败测试**：store 单测（progress 读写/删除、收藏幂等、最近 205 条裁剪到 200 且淘汰最旧）；API 测试（PUT/GET progress、播完删除、收藏列表倒序、最近列表、list 附带 progress 仅媒体项）。
- [ ] **Step 2: 运行确认失败**：`cargo test` → FAIL。
- [ ] **Step 3: 实现**：时间戳用 `SystemTime::now()` 毫秒；最近淘汰扫描 prefix 后按 `opened_at` 排序截断。
- [ ] **Step 4: 运行确认通过**：`cargo test` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/store.rs src/web/api.rs tests/api_state.rs
git commit -m "feat: progress favorites and recent api"
```

---

### Task 14: 前端骨架（Rsbuild + Solid + SCSS Modules + 主题 tokens）

**Files:**
- Create: `frontend/package.json`、`frontend/rsbuild.config.ts`、`frontend/tsconfig.json`、`frontend/src/index.html`、`frontend/src/index.tsx`、`frontend/src/App.tsx`、`frontend/src/router.ts`、`frontend/src/styles/theme.scss`、`frontend/src/api/client.ts`、`frontend/src/types.ts`

**Interfaces:**
- `api/client.ts`：`getConfig(): Promise<Config>`、`request<T>(path, init?): Promise<T>`（401/403 抛 `ApiError`），`apiUrl(path, params)`（query 用 `URLSearchParams`，自动 `encodeURIComponent`）。
- `types.ts`：`Config { siteTitle, siteAuthRequired, authorized, setupRequired, prefill: Prefill }`；`Prefill { tenant, clientId, redirectUri, hasClientSecret, siteTitle, siteLogo, streamMode }`；`StreamMode = "redirect" | "proxy"`；`Item { id, name, kind: "folder"|"image"|"video"|"audio"|"file", size: number|null, modified: string|null, progress: Progress|null }`；`Progress { positionMs, durationMs }`；`ListResponse { path, locked, lockedAt, truncated, items }`；`Favorite { itemId, name, path, kind, addedAt }`；`Recent { itemId, name, path, kind, openedAt }`。
- `router.ts`：`resolveLanding(cfg: Config, authenticated: boolean): "setup" | "authorize" | "login" | "browser"`，规则：`setupRequired` 优先 → `setup`；`siteAuthRequired && !authenticated` → `login`；`!authorized` → `authorize`；否则 `browser`。
- `theme.scss`：CSS 变量 `--bg --surface --text --muted --accent --radius --font-*`；`[data-theme="light"]` 覆盖；组件用 `*.module.scss`。

- [ ] **Step 1: 初始化前端工程并写失败测试**：创建 package.json（scripts：`dev`=rsbuild dev、`build`=rsbuild build、`typecheck`=tsc --noEmit、`test`=vitest run），安装 `solid-js`、`@solidjs/router`、`@rsbuild/core`、`@rsbuild/plugin-solid`、`sass`、`typescript`、`vitest`。写 `src/router.test.ts`：
  ```ts
  import { resolveLanding } from "./router";
  // setupRequired 优先；其次 login（siteAuthRequired && !authenticated）；再 authorize；否则 browser
  ```
- [ ] **Step 2: 运行确认失败**：`npm --prefix frontend test` → FAIL。
- [ ] **Step 3: 实现**：`index.html` 含 `<div id="app"></div>`；`router.ts` 纯函数；`theme.scss`；`App.tsx` 占位路由（`/setup`、`/login`、`/*` 暂输出占位）；`index.tsx` 挂载。
- [ ] **Step 4: 运行确认通过**：`npm --prefix frontend test` PASS；`npm --prefix frontend run typecheck` PASS；`npm --prefix frontend run build` 生成 `frontend/dist/index.html`。
- [ ] **Step 5: 提交**
```bash
git add frontend
git commit -m "feat: solidjs frontend scaffold with theme tokens"
```

---

### Task 15: 静态资源嵌入与 SPA fallback

**Files:**
- Create: `src/web/static.rs`、`frontend/dist/.gitkeep`；Modify: `src/web/mod.rs`、`src/lib.rs`
- Test: `tests/api_static.rs`

**Interfaces:**
- `#[derive(rust_embed::RustEmbed)] #[folder = "frontend/dist/"] struct Assets;`
- `configure_app` 末尾注册 `cfg.service(web::resource("/{tail:.*}").to(web::static_assets()))` 或用 `actix_web_static_files`？——不引入额外 crate：`GET /{tail:.*}` handler：先查 `Assets::get(tail)`；命中 → 200 + `Content-Type: mime_guess`（`/assets/` 前缀加 `Cache-Control: public, max-age=31536000, immutable`）；文件不存在且路径不以 `/api/` 开头 → 返回 `index.html` 200；`/api/` 未匹配 → 404 JSON `{"error":{"code":"not_found",...}}`。
- rust-embed 在编译期要求 `frontend/dist/` 存在：仓库提交 `frontend/dist/.gitkeep` 占位；未构建前端时 `Assets::get` 为空，页面路由返回 503 文本提示，`/api/*` 不受影响。

- [ ] **Step 1: 写失败测试**：`GET /` 返回 `text/html` 且 body 含 `<div id="app">`；`GET /some/deep/route` 返回 index.html（SPA fallback）；`GET /api/nope` 返回 404 JSON 而非 HTML；`GET /api/health` 不受影响。
- [ ] **Step 2: 运行确认失败**：`cargo test --test api_static` → FAIL。
- [ ] **Step 3: 实现**：`Assets::get`；`Response::Ok(index).content_type("text/html").body`；`rust-embed = { version = "8", features = ["interpolate-folder-path"] }`；确保 `frontend/dist/index.html` 存在（Task 14 产物，CI 先 build 前端）；若 `frontend/.gitignore` 忽略 dist，需加 `!dist/.gitkeep` 放行占位文件。
- [ ] **Step 4: 运行确认通过**：`(cd frontend && npm run build) && cargo test --test api_static` → PASS。
- [ ] **Step 5: 提交**
```bash
git add src/web/static.rs src/web/mod.rs src/lib.rs Cargo.toml tests/api_static.rs
git commit -m "feat: embed spa assets with fallback"
```

---

### Task 16: 前端首次设置向导与登录页

**Files:**
- Create: `frontend/src/views/SetupView.tsx`、`frontend/src/views/LoginView.tsx`、`frontend/src/views/AuthorizeView.tsx`、`frontend/src/api/setup.ts`
- Modify: `frontend/src/App.tsx`、`frontend/src/router.ts`

**Interfaces:**
- `SetupView`：字段 tenant（select：organizations/consumers + 自定义输入）、clientId、clientSecret、redirectUri（默认 `location.origin + "/api/auth/callback"`，展示"先到 Azure 应用注册登记"）、siteTitle、siteLogo、sitePassword（可选）、streamMode（select）；提交 `POST /api/setup`；成功后若 `authorized` 为 false 显示"登录 Microsoft"按钮 → `location.href = "/api/auth/start"`；成功保存后 `location` 状态刷新 config。
- `AuthorizeView`：已保存设置但未授权时的引导页——一个"登录 Microsoft"按钮（`location.href = "/api/auth/start"`）和"返回设置"链接。
- `LoginView`：`POST /api/login`，成功跳 `/`；错误显示"口令错误"。
- `App.tsx` 根路由：`onMount` 拉 `/api/config` + `/api/me`，按 `resolveLanding` 重定向（`authorize` → `/authorize`）。

- [ ] **Step 1: 写失败测试**：`router.test.ts` 增加 `resolveLanding` 组合矩阵（4 状态 × authenticated true/false），以及 `defaultRedirectUri(origin)` 纯函数测试（`https://x` → `https://x/api/auth/callback`）——在 `api/setup.ts` 导出该函数。
- [ ] **Step 2: 运行确认失败**：`npm --prefix frontend test` → FAIL。
- [ ] **Step 3: 实现**：表单用 `createSignal`；提交按钮 loading/禁用；错误区显示后端 message；成功后调用父级 `refreshConfig()`。
- [ ] **Step 4: 验证**：`npm --prefix frontend test && npm --prefix frontend run typecheck && npm --prefix frontend run build` → PASS；手工：空 data-dir 起后端，打开 `/` 应见向导，保存后见"登录 Microsoft"。
- [ ] **Step 5: 提交**
```bash
git add frontend
git commit -m "feat: setup wizard and login views"
```

---

### Task 17: 文件浏览器（列表/网格、面包屑、锁弹窗）

**Files:**
- Create: `frontend/src/views/BrowserView.tsx`、`frontend/src/components/FileCard.tsx`、`frontend/src/components/FileList.tsx`、`frontend/src/components/Breadcrumb.tsx`、`frontend/src/components/LockModal.tsx`、`frontend/src/components/ThemeToggle.tsx`、`frontend/src/stores/browser.ts`、`frontend/src/lib/sort.ts`、`frontend/src/lib/path.ts`
- Modify: `frontend/src/App.tsx`（`/:path(.*)*` → BrowserView）

**Interfaces:**
- `ThemeToggle`：在 `<html data-theme>` 上切换 `dark`（默认）/`light`，状态写 localStorage、启动时读取。
- `path.ts`：`splitPath(p: string): string[]`、`joinPath(...)`、`encodeApiPath(p)`（`encodeURIComponent` 分段拼接）
- `sort.ts`：`sortItems(items: Item[], by: "name"|"size"|"modified")`：始终文件夹优先，名称比较 `a.name.toLocaleLowerCase()`，稳定
- `browser.ts` store：`{ path, items, truncated, loading, error, lockedAt }`；`load(path)` 调 `/api/list`；`locked` 响应设置 `lockedAt` 并清空 items
- `LockModal`：请求口令 → `POST /api/unlock {path: lockedAt, password}` → 成功后 `load(原路径)`；错误提示
- `BrowserView`：网格/列表切换（localStorage 记忆）、排序下拉、`truncated` 顶部提示、卡片点击：文件夹进入（`history.pushState` 或 router navigate），文件打开预览（Task 18 接线前先 console 占位）

- [ ] **Step 1: 写失败测试**：`sort.test.ts`（文件夹优先、大小写、中文排序稳定）、`path.test.ts`（编码 `相册/100% #1.mp4` 的 query 往返）。
- [ ] **Step 2: 运行确认失败**：`npm --prefix frontend test` → FAIL。
- [ ] **Step 3: 实现**：组件与 store；SCSS Modules 样式（卡片/列表/面包屑/弹窗）。
- [ ] **Step 4: 验证**：typecheck/build PASS；手工连真实 OneDrive：浏览目录、进入/返回、锁目录弹口令、错误口令提示、`truncated` 场景可造（mock 数据手测可选）。
- [ ] **Step 5: 提交**
```bash
git add frontend
git commit -m "feat: file browser with list grid and lock modal"
```

---

### Task 18: 预览与播放（图片灯箱、xgplayer、音频条、文本/PDF）

**Files:**
- Create: `frontend/src/components/viewer/ViewerOverlay.tsx`、`ImageLightbox.tsx`、`VideoPlayer.tsx`、`AudioBar.tsx`、`TextPreview.tsx`、`PdfPreview.tsx`
- Modify: `BrowserView.tsx`（`?preview=` query 同步，打开/关闭逻辑）

**Interfaces:**
- 打开：`openPreview(item)` → `setSearchParams({preview: item.path})`；关闭移除参数；刷新时按 query 恢复（从当前目录 items 找）。
- `ImageLightbox`：`<img src={apiUrl("/api/stream",{path})}>`，左右箭头切换同目录图片序列（按当前排序）。
- `VideoPlayer`：`new Player({ url: apiUrl("/api/stream",{path}), container, ... })`（xgplayer），`onCleanup` 调用 `player.destroy()`；容器 `*.module.scss` 用 tokens 覆盖皮肤色。
- `AudioBar`：底部固定条，`<audio>` + 自定义播放/暂停/进度/时间；关闭按钮。
- `TextPreview`：`fetch("/api/raw?...")` → `<pre>`；413 显示"文件过大"。
- `PdfPreview`：`<iframe src={apiUrl("/api/preview",{path})}>`。

- [ ] **Step 1: 写失败测试**：`imageNav.test.ts`——`nextImage(items, currentPath, +1)` 纯函数（同目录图片循环切换）。
- [ ] **Step 2: 运行确认失败**：`npm --prefix frontend test` → FAIL。
- [ ] **Step 3: 实现**：各 viewer；URL 参数同步；xgplayer 生命周期。
- [ ] **Step 4: 验证**：build/typecheck；手工：图片左右切换、视频播放/拖动、音频条、文本、PDF 内嵌、关闭恢复列表。
- [ ] **Step 5: 提交**
```bash
git add frontend
git commit -m "feat: media viewers and previews"
```

---

### Task 19: 进度、收藏、最近访问（前端）

**Files:**
- Create: `frontend/src/stores/progress.ts`、`frontend/src/components/FavoritesPanel.tsx`、`frontend/src/components/RecentPanel.tsx`
- Modify: `FileCard.tsx`（进度条）、`VideoPlayer.tsx` / `AudioBar.tsx`（上报与续播）、`BrowserView.tsx`（打开预览时上报 recent）、导航栏入口

**Interfaces:**
- `progress.ts`：`reportProgress(itemId, positionMs, durationMs)`（`PUT /api/progress`）；`shouldReport(prev, next): boolean`（间隔 ≥10s 或暂停/关闭）；`progressPercent(p): number`（0–100，clamp）；`isFinished(p)`（position ≥ duration）。
- 播放器打开：用列表里该 item 的 `progress.positionMs` 作为起始位置（xgplayer `startTime` 或 `loadedmetadata` 时 `currentTime =`）；播放中每 10 秒 + pause + 关闭时上报；达到结尾上报 `positionMs = durationMs`（服务端删除记录）。
- `FavoritesPanel`：导航栏"收藏"浮层；条目点击跳转 `item.path` 所在目录并打开预览；卡片/预览浮层提供心形按钮 `POST/DELETE /api/favorites`。
- `RecentPanel`：与收藏同构；`POST /api/recent` 在打开任意预览时调用；客户端 5 分钟内同一 itemId 去重（模块级 `Map`）。

- [ ] **Step 1: 写失败测试**：`progress.test.ts`（shouldReport 边界、progressPercent clamp 0/100、isFinished 等号）、`recent.test.ts`（5 分钟去重）。
- [ ] **Step 2: 运行确认失败**：`npm --prefix frontend test` → FAIL。
- [ ] **Step 3: 实现**：播放器接线、面板组件、卡片进度条（`▓` 样式条 + "已看 xx%"）。
- [ ] **Step 4: 验证**：build/typecheck；手工：看一半关闭再打开续播；收藏/取消；最近访问顺序；列表进度条出现。
- [ ] **Step 5: 提交**
```bash
git add frontend
git commit -m "feat: progress favorites and recent ui"
```

---

### Task 20: 设置浮层、Dockerfile、README 与端到端验收

**Files:**
- Create: `frontend/src/components/SettingsPanel.tsx`、`Dockerfile`、`README.md`
- Modify: `frontend/src/App.tsx`（⚙入口）

**Interfaces:**
- `SettingsPanel`（需登录）：GET `/api/settings` 预填；字段 siteTitle、siteLogo、sitePassword（留空=不改）、streamMode、tenant、clientId、clientSecret（留空=不改）、redirectUri；PUT 保存；保存成功后刷新站点标题；"重新授权"按钮 → `/api/auth/start`；"已连接/未连接"状态来自 `/api/config.authorized`。
- `Dockerfile` 多阶段：`node:22-alpine` build frontend → `rust:slim-bookworm` build backend → `debian:bookworm-slim` 运行时（`EXPOSE 8080`，`VOLUME /data`，`CMD ["nubeshelf","--listen","0.0.0.0:8080","--data-dir","/data"]`）。
- `README.md`：Azure 应用注册步骤（单租户、Web 回调 `https://域名/api/auth/callback`、委托权限 `Files.Read`+`offline_access`、管理员同意）、启动方式、Docker、反代（`X-Forwarded-Proto`）、初始化向导、已知限制。

- [ ] **Step 1: 写失败测试**：无纯逻辑可测（UI 组合）；改为写 `settingsValidation.test.ts`：`buildSettingsPayload(form)` 纯函数——空白字段被省略、空白 clientSecret 不提交、未知 streamMode 被拒绝。
- [ ] **Step 2: 运行确认失败**：`npm --prefix frontend test` → FAIL。
- [ ] **Step 3: 实现**：SettingsPanel + Dockerfile + README。
- [ ] **Step 4: 端到端验证（手工清单）**

  1. `(cd frontend && npm run build) && cargo build --release`
  2. 空目录启动 `./target/release/nubeshelf --listen 127.0.0.1:8080 --data-dir /tmp/nubeshelf-e2e`
  3. 浏览器打开 → 初始化向导 → 填真实 Azure 凭据 → 保存 → 登录 Microsoft → 看到文件列表
  4. 浏览/面包屑/排序/网格切换；图片灯箱；视频播放并拖动；音频条；文本与 PDF 预览
  5. 含特殊字符文件（`# ? ' % 空格 中文 emoji`）能打开与下载，下载名正确
  6. `.password` 目录：未解锁时 list 返回 `lockedAt` 弹窗；口令正确进入；直接访问深层 URL 仍被拦；解锁 Cookie 过期后重新要求口令
  7. 进度：播放中途关闭再开 → 续播；列表显示"已看 xx%"；收藏/取消；最近访问
  8. 设置：改站点标题、切换 stream_mode 为 proxy 后视频仍可播；改凭据此项触发重新授权流程
  9. Docker：`docker build -t nubeshelf . && docker run -p 8080:8080 -v nubeshelf:/data nubeshelf` → 重复步骤 3-8 的关键项

- [ ] **Step 5: 提交**
```bash
git add frontend/src/components/SettingsPanel.tsx Dockerfile README.md
git commit -m "feat: settings panel, docker image and docs"
```

---

## Self-Review

- **Spec coverage**：Goals 1–10 均覆盖：Graph/单账户（T5–6）、浏览（T9,17）、预览（T11,18）、播放（T11,18）、记忆功能（T13,19）、下载（T11）、口令与目录锁（T4,7,9,10）、界面定制（T14,17–20）、部署（T15,20）、零配置初始化（T8,12,16）、设置与 sled（T2,12,20）。非目标无任务（正确）。
- **Review Focus 对应**：特殊文件名 → T3 测试 + T11 下载名清洗 + T17 query 编码测试；锁绕行 → T7/T11 测试；并发刷新 → T5；头注入与 Range → T11；分页环 → T6。
- **类型一致性**：`Settings`/`StreamMode`（T2）跨 T5/T8/T12；`normalize_path`/`graph_escape`（T3）供 T6/T9；`ListResult`/`Item`（T6）供 T7/T9/T13；`locked_at`/`nearest_lock`（T7/T10）供 T9/T11；前端 `resolveLanding`（T14/T16）、`Item`/`ListResponse`（T14）供 T17–T20。
- **比例**：任务均给出签名与测试断言，正文交由实现者；未包含完整实现代码。
