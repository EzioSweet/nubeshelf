# nubeshelf 管理员 TOTP 与公开只读访问 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用单管理员 TOTP 替换站点口令，默认公开完整只读访问，并把所有设置和私人状态迁入受保护的 `/admin`。

**Architecture:** 初始化、迁移、恢复和 OTP 重置共用“服务端暂存绑定 → 二维码 → 6 位码确认 → sled batch 提交”的状态机。文件读取由 `publicAccess || adminAuthenticated` 控制；设置、OAuth、收藏、最近访问和进度始终要求带版本号的管理员会话。

**Tech Stack:** Rust 1.82+、Actix Web、sled、`totp-rs 5.2`、`qrcode 0.14.1`、SolidJS、TypeScript、Vitest。

**Spec:** `docs/superpowers/specs/2026-12-08-admin-totp-design.md`

## Global Constraints

- 保持 Rust 最低版本 `1.82`；使用 `totp-rs = "5.2"`（MSRV 1.61）与 `qrcode = "0.14.1"`（MSRV 1.67.1）。
- TOTP 固定为 RFC 6238、SHA-1、6 位、30 秒，接受当前步及前后各一步。
- 绑定 Cookie 和恢复令牌有效期均为 15 分钟；管理员会话 7 天。
- 新安装 `publicAccess = true`；旧实例按旧口令是否为空迁移。
- 设置、OAuth、收藏、最近访问、进度始终要求管理员；不得恢复“无口令匿名可写”分支。
- API、日志、错误信息不得返回 TOTP secret 或 `otpauth://` URI；二维码响应带 `Cache-Control: no-store`。
- 每个直接连接 IP 每 5 分钟最多 5 次认证失败，实例全局每 5 分钟最多 30 次；不信任 `X-Forwarded-For`。
- 已接受的 TOTP 时间步不得重放；重置验证当前码成功后立即消费该时间步。
- 保持 `.password` 目录锁语义不变；公开访问不绕过目录锁。
- 所有用户可见中文文案以新 spec 为准；旧“站点口令”文案不得残留在产品 UI 中。

## Review Focus

- 服务重启或页面刷新发生在待绑定期间：原 Cookie 仍能查询/确认，过期后必须失败关闭且不写正式配置（Task 3）。
- 两个浏览器同时初始化、迁移或恢复：后到者不能替换现有绑定；有效本机恢复令牌则必须能原子取代旧绑定（Task 3、Task 5）。
- 公开/私有开关与并发读取、设置写失败同时发生：读取必须 fail closed，失败写不得改变开关（Task 4）。
- 公开 list 泄露管理员播放进度，或公众仍能调用私人写接口：响应字段必须为 `null`，写接口必须 401（Task 4）。
- 反代共享 IP 触发全局限流，以及 Microsoft 授权返回时管理员会话已过期：不得无限放行，也不得用公众会话覆盖 token（Task 1、Task 4）。

## File Structure

### New backend files

- `src/admin.rs`：TOTP secret/校验/二维码、绑定与恢复记录类型、错误类型。
- `src/web/rate_limit.rs`：进程内认证失败滑动窗口。
- `tests/api_admin.rs`：管理员登录、设置、公开/私有矩阵、OTP 重置集成测试。
- `tests/api_migration.rs`：旧口令迁移、无口令恢复、CLI 恢复令牌集成测试。

### Modified backend files

- `Cargo.toml`：新增 TOTP/二维码依赖。
- `src/lib.rs`：注册 `admin`、在 `AppState` 增加认证限流器。
- `src/store.rs`：`public_access`、JSON/batch 持久化、管理员 meta 读写辅助。
- `src/web/cookies.rs`：会话 payload 增加 `ver`。
- `src/web/api.rs`：setup 绑定、管理员认证、访问矩阵、迁移/恢复/重置端点。
- `src/web/mod.rs`：注册新路由。
- `src/cli.rs`、`src/main.rs`：`admin recovery` 子命令。
- `tests/api_setup.rs`、`tests/api_auth.rs`、`tests/api_list.rs`、`tests/api_stream.rs`、`tests/api_unlock.rs`、`tests/api_state.rs`：fixture 与鉴权矩阵改为管理员/公开语义。

### New frontend files

- `frontend/src/api/admin.ts`：TOTP 登录、迁移、恢复、绑定确认、重置 API。
- `frontend/src/components/EnrollmentForm.tsx`：二维码 + 6 位码确认组件。
- `frontend/src/views/AdminView.tsx`：`/admin` 状态机。
- `frontend/src/views/AdminLogin.tsx`：TOTP 登录、旧口令迁移、恢复 token 入口。
- `frontend/src/views/AdminSettings.tsx`：独立管理设置页。
- `frontend/src/api/admin.test.ts`：新 API 契约测试。

### Modified/removed frontend files

- `frontend/src/types.ts`：`Config`、`MeResponse`、`SettingsView` 新契约。
- `frontend/src/api/client.ts`：新错误码 `enrollment_in_progress`、`rate_limited`、`recovery_required`。
- `frontend/src/api/setup.ts`：移除站点口令，setup 返回绑定二维码。
- `frontend/src/api/settings.ts`：移除站点口令，增加 `publicAccess`。
- `frontend/src/App.tsx`：管理员状态、`/admin` 路由、顶栏入口、私人面板可见性。
- `frontend/src/router.ts`：公开/私有落地规则。
- `frontend/src/views/SetupView.tsx`、`SetupView.module.scss`：二维码确认流程。
- `frontend/src/views/AuthorizeView.tsx`：公众说明与管理员入口。
- `frontend/src/views/BrowserView.tsx`：401 文案指向 `/admin`。
- `frontend/src/stores/panel.ts`：移除 `settings` panel kind。
- `frontend/src/components/StatePanel.tsx`、`StatePanel.module.scss`：清理设置浮层专用结构。
- Delete: `frontend/src/views/LoginView.tsx`、`LoginView.module.scss`、`frontend/src/components/SettingsPanel.tsx`、`SettingsPanel.module.scss`。
- `README.md`：初始化、公开访问、`/admin`、迁移/恢复说明。

---

### Task 1: 管理员加密原语、二维码与限速器

**Files:**
- Create: `src/admin.rs`
- Create: `src/web/rate_limit.rs`
- Modify: `Cargo.toml`
- Modify: `src/lib.rs`

**Interfaces:**
- Consumes: 现有 `base64`、`hmac`、`sha2`、`rand`。
- Produces:
  - `admin::ENROLLMENT_TTL_SECS: i64 = 900`
  - `admin::RECOVERY_TTL_SECS: i64 = 900`
  - `admin::AdminError`
  - `admin::RecoveryTicket { token_hash: String, expires_at: i64 }`
  - `admin::new_secret() -> String`
  - `admin::totp_for_secret(secret: &str) -> Result<TOTP, AdminError>`
  - `admin::verify_code(secret: &str, code: &str, now: i64, last_step: u64) -> Result<u64, AdminError>`
  - `admin::qr_data_url(secret: &str) -> Result<String, AdminError>`
  - `admin::random_token() -> String`
  - `admin::hash_token(session_secret: &[u8], token: &str) -> String`
  - `web::rate_limit::RateLimiter`
  - `RateLimiter::new() -> Self`
  - `RateLimiter::allow_attempt(&self, scope: &str, now: i64) -> bool`
  - `RateLimiter::record_failure(&self, scope: &str, now: i64)`
  - `RateLimiter::record_success(&self, scope: &str)`

- [ ] **Step 1: Add dependencies and write failing unit tests**

`Cargo.toml`：

```toml
totp-rs = { version = "5.2", features = ["gen_secret", "otpauth"] }
qrcode = { version = "0.14.1", default-features = false, features = ["svg"] }
```

在 `src/admin.rs` 测试中覆盖：

```rust
// secret = Base32("12345678901234567890")
assert_eq!(totp_for_secret(secret).unwrap().generate(59), "287082");
assert_eq!(totp_for_secret(secret).unwrap().generate(1_111_111_109), "081804");
assert_eq!(totp_for_secret(secret).unwrap().generate(1_234_567_890), "005924");
```

同时测试：

- `verify_code(secret, "287082", 59, 0) == Ok(1)`。
- `verify_code(secret, "287082", 59, 1)` 返回 `ReplayedCode`。
- `verify_code(secret, "12345", 59, 0)` 与含非数字输入返回 `InvalidCode`。
- `generate` 的前后一步均可验证，超出两步失败。
- `new_secret()` 解码后为 20 字节，两次调用不同。
- `qr_data_url(secret)` 以 `data:image/svg+xml;base64,` 开头；解码后是 SVG，且不包含明文 `otpauth://`。
- `hash_token` 对同一 token 稳定、不同 token 不同。

在 `src/web/rate_limit.rs` 测试中覆盖：

- 同一 scope 第 5 次失败后第 6 次 `allow_attempt` 为 `false`。
- `record_success` 清除该 scope 的失败记录。
- 不同 scope 互不影响；过期记录被清理；超过 1024 个 scope 时不会继续增长，且本次尝试被拒绝。
- 全局 scope 在第 30 次失败后拒绝任意 IP 的新尝试，即使该 IP 自身没有失败记录。

- [ ] **Step 2: Run the new tests and verify failure**

Run: `cargo test --lib admin::tests` 然后 `cargo test --lib rate_limit::tests`
Expected: FAIL，模块或函数尚不存在。

- [ ] **Step 3: Implement the primitives**

- 用 `totp_rs::{Algorithm, Secret, TOTP}` 构造固定 SHA-1/6 位/30 秒/skew 1；issuer 固定 `nubeshelf`，account 固定 `admin`，避免用户标题中的冒号破坏 URI。
- `verify_code` 遍历 `now / 30` 的前一步、当前步、后一步；跳过 `<= last_step` 的步，用现有 HMAC 固定宽度比较思路比较 6 位码，返回匹配步。
- `qr_data_url` 用 `QrCode::new(totp.get_url())`、`render::<svg::Color>()`、`.min_dimensions(240, 240)` 生成 SVG，再用标准 Base64 编码。
- `RateLimiter` 用 `Mutex<HashMap<String, Vec<i64>>>` 保存失败时间，单条记录上限 5；全局 scope 使用固定 key `global`，上限 30。查询时清理超过 300 秒的记录；最多保留 1024 个 scope，仍满时清空全部记录并拒绝本次尝试，避免匿名 IP 造成无界内存增长。
- 在 `src/lib.rs` 注册 `pub mod admin;`。

- [ ] **Step 4: Run tests and formatting**

Run: `cargo test --lib && cargo fmt --all -- --check`
Expected: PASS。

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock src/admin.rs src/web/rate_limit.rs src/lib.rs
git commit -m "feat(admin): add TOTP, enrollment QR and auth rate limiter"
```

---

### Task 2: 持久化模型、公开访问设置与版本化会话

**Files:**
- Modify: `src/store.rs`
- Modify: `src/web/cookies.rs`
- Modify: `src/lib.rs`
- Test: `src/store.rs`、`src/web/cookies.rs`

**Interfaces:**
- Consumes: Task 1 的 TOTP/二维码与限速器。
- Produces:
  - `Settings.public_access: bool`
  - `Store::get_json<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>>`（改为 `pub(crate)`）
  - `Store::set_json<T: Serialize>(&self, key: &str, value: &T) -> Result<()>`（改为 `pub(crate)`）
  - `Store::apply_batch(&self, batch: &sled::Batch) -> Result<()>`
  - `Store::session_version(&self) -> Result<u64>`
  - `Store::admin_secret(&self) -> Result<Option<String>>`
  - `Store::last_totp_step(&self) -> Result<u64>`
  - `cookies::SessionPayload { exp: i64, ver: u64 }`
  - `cookies::sign_session(secret: &[u8], exp: i64, ver: u64) -> String`
  - `cookies::verify_session(secret: &[u8], token: &str, now: i64, expected_ver: u64) -> Option<SessionPayload>`

- [ ] **Step 1: Write failing persistence and cookie tests**

`src/store.rs`：

- `Settings::default().public_access == true`。
- `public_access = false` 保存/重载后仍为 `false`。
- key 为 `meta:public_access`，值只能是 `true` / `false`；损坏值默认 `true`。
- 旧数据没有 `meta:public_access` 时：`site_password` 非空 → `false`，为空 → `true`。
- `session_version`、`admin_secret`、`last_totp_step` 缺失时分别为 `0`、`None`、`0`。
- `apply_batch` 能一次写入 `meta:a`、`meta:b` 并删除 `meta:old`。

`src/web/cookies.rs`：

```rust
let token = sign_session(b"k", 1000, 3);
assert_eq!(verify_session(b"k", &token, 999, 3).unwrap().ver, 3);
assert!(verify_session(b"k", &token, 999, 4).is_none());
assert!(verify_session(b"k", &sign(b"k", r#"{"exp":1000}"#), 999, 0).is_none());
```

保留现有过期、篡改、格式错误测试。

- [ ] **Step 2: Run tests and verify failure**

Run: `cargo test store::tests web::cookies::tests`
Expected: FAIL，新字段/签名尚不存在。

- [ ] **Step 3: Implement storage and session changes**

- `Settings` 增加 `public_access`，并补上 `Serialize` / `Deserialize`；`Debug` 不打印任何 secret。
- `Settings::load` 读取 `meta:public_access`；缺失时按旧口令迁移默认值。
- `Settings::save` 增加 `meta:public_access`，并继续 flush。
- 增加 `Settings::write_batch(&self, batch: &mut sled::Batch)`，把九个设置 key 写入 batch；`save` 复用 batch 后 `apply_batch` + flush。
- 将 `get_json` / `set_json` 可见性改为 `pub(crate)`。
- 增加 `Store::apply_batch`、`session_version`、`admin_secret`、`last_totp_step`。
- `SessionPayload` 增加必需字段 `ver`；所有 `sign_session` / `verify_session` 调用点先更新到新签名，旧 token 自然失效。
- 在 `AppState` 增加 `pub auth_rate_limiter: web::rate_limit::RateLimiter` 并在 `build_app_state_with` 初始化。

- [ ] **Step 4: Update all existing compile-time call sites and run tests**

Run: `cargo test --all-targets`
Expected: 新测试通过；旧测试仅因 fixture 尚未迁移而失败，记录并交给 Task 3–6 修正。至少 `cargo check --all-targets` 必须通过。

- [ ] **Step 5: Commit**

```bash
git add src/store.rs src/web/cookies.rs src/lib.rs
git commit -m "feat(admin): persist public access and version admin sessions"
```

---

### Task 3: 初始化绑定状态机与原子提交

**Files:**
- Create: `src/admin.rs` 中的绑定记录类型与持久化辅助
- Modify: `src/web/api.rs`
- Modify: `src/web/mod.rs`
- Test: `tests/api_setup.rs`
- Test: `tests/api_admin.rs`

**Interfaces:**
- Consumes: Task 1 的 TOTP/二维码；Task 2 的 batch 和版本会话。
- Produces:
  - `admin::EnrollmentKind::{Setup, Migration, Reset, Recovery}`
  - `admin::PendingEnrollment { kind, secret, token_hash, expires_at, session_version, settings: Option<Settings> }`
  - `admin::RecoveryTicket { token_hash, expires_at }`
  - `POST /api/setup` → `EnrollmentResponse { qrDataUrl, expiresAt }`
  - `GET /api/setup/qr` → `EnrollmentResponse`
  - `POST /api/setup/confirm` `{code}` → `{ok:true}`
  - `DELETE /api/setup` → `{ok:true}`
  - `EnrollmentResponse { qr_data_url: String, expires_at: i64 }`

- [ ] **Step 1: Rewrite setup tests around enrollment**

把 `tests/api_setup.rs` 的旧“保存即写设置/发会话”测试替换为：

- 新安装 `POST /api/setup` 返回 200、二维码 data URL、`nubeshelf_setup` Cookie；`Settings::load.client_id` 仍为空，`admin_secret` 仍为 `None`。
- 无 Cookie 的 `GET /api/setup/qr` 返回 401；错误 Cookie 返回 401。
- 错误 6 位码返回 401，正式设置仍未提交；正确码返回 200、`session` Cookie，settings/admin secret/version/last step 全部落 sled。
- 响应 JSON 不包含 secret 或 `otpauth`；二维码与设置响应带 `Cache-Control: no-store`。
- 同一 Cookie 再次 `POST /api/setup` 返回 409 `enrollment_in_progress`。
- `DELETE /api/setup` 清除 pending 和 Cookie；随后可重新开始。
- pending 过期后 GET/confirm 返回 401 `enrollment_expired`，不得写设置。
- 服务重启后，未过期 pending 与 Cookie 仍可确认。
- 两个浏览器：第二个 start 返回 409，不能替换第一个的 pending。
- setup confirm 使用 Task 1 的限速；连续错误码触发 429。

- [ ] **Step 2: Run setup tests and verify failure**

Run: `cargo test --test api_setup`
Expected: FAIL，新端点/行为不存在。

- [ ] **Step 3: Implement the setup state machine**

- `SetupBody` 删除 `site_password`；构造 `Settings` 时 `public_access = true`、`site_password = ""`。
- `POST /api/setup`：仅 `client_id` 为空可调用；若已有未过期 pending，返回 409；否则生成 20 字节 secret、32 字节 cookie token，保存 `PendingEnrollment::Setup`，返回二维码并设置 `nubeshelf_setup`。
- 新增 `setup_cookie` / `cleared_setup_cookie`，复用现有 Cookie flags，TTL 900 秒。
- `GET /api/setup/qr`：校验 Cookie token 哈希、kind、过期时间，返回同一二维码。
- `POST /api/setup/confirm`：校验 pending 与 6 位码；用一个 sled batch 写 settings、`meta:admin_totp_secret`、`meta:admin_session_version = 0`、`meta:admin_last_totp_step`，删除 pending 与旧 `meta:site_password`；flush 后更新内存和 `TokenManager`，签发 `ver = 0` 会话 Cookie并清除 setup Cookie。
- `DELETE /api/setup`：删除 pending、清除 Cookie。
- 所有二维码/绑定响应添加 `Cache-Control: no-store`。
- 在 `src/web/mod.rs` 注册新路由。

- [ ] **Step 4: Run setup and admin tests**

Run: `cargo test --test api_setup --test api_admin`
Expected: PASS。

- [ ] **Step 5: Commit**

```bash
git add src/admin.rs src/web/api.rs src/web/mod.rs tests/api_setup.rs tests/api_admin.rs
git commit -m "feat(setup): require confirmed TOTP enrollment before activation"
```

---

### Task 4: 管理员登录、设置与公开/私有访问矩阵

**Files:**
- Modify: `src/web/api.rs`
- Modify: `src/web/mod.rs`
- Modify: `src/lib.rs`
- Test: `tests/api_admin.rs`
- Modify: `tests/api_auth.rs`、`tests/api_list.rs`、`tests/api_stream.rs`、`tests/api_unlock.rs`、`tests/api_state.rs`

**Interfaces:**
- Consumes: Task 2 的版本会话；Task 3 的 setup 提交。
- Produces:
  - `admin_session_version(req: &HttpRequest, state: &AppState) -> Result<u64, ApiError>`
  - `admin_authenticated(req: &HttpRequest, state: &AppState) -> bool`
  - `require_admin(req: &HttpRequest, state: &AppState) -> Result<u64, ApiError>`
  - `require_read(req: &HttpRequest, state: &AppState) -> Result<bool, ApiError>`（返回是否为管理员）
  - `POST /api/login` `{code}` → `{ok:true}`
  - `GET /api/config` → 新 `ConfigResponse`
  - `GET /api/me` → `{adminAuthenticated, canRead}`
  - `GET/PUT /api/settings` → `SettingsView`，始终管理员可用

- [ ] **Step 1: Write failing auth/access matrix tests**

`tests/api_admin.rs` 覆盖：

- 新设置 `publicAccess = true`：匿名 list/stream/preview/raw/thumb/unlock 可读；匿名 settings/OAuth/favorites/recent/progress 全部 401。
- `publicAccess = false`：匿名所有文件读取 401；有效管理员会话可读。
- `PUT /api/settings {"publicAccess":false}` 后，下一次匿名 list 立即 401；管理员仍可读。
- 错误 `publicAccess` 类型返回 400，且旧值不变。
- 设置写失败（注入 sled/batch 失败或非法字段）不改变内存中的 `public_access`。
- 登录错误码 401；同一码重放返回 401 `otp_replayed`；第 6 次失败返回 429 `rate_limited`。
- 登录 Cookie 为 HttpOnly、SameSite=Lax、7 天，HTTPS 时 Secure。
- 会话版本变旧后 `/api/me.adminAuthenticated == false`。
- `/api/config` 不包含 `prefill`、clientId、clientSecret、TOTP secret。
- 公开 list 的媒体项 `progress == null`；管理员 list 保留进度。
- `/api/auth/start` 与 callback 都要求管理员；callback 缺会话返回 401，即使用户带了正确 oauth_state。
- 修改 Azure 凭据仍清除 refresh token；仅改标题/公开开关不清除。

把 `tests/api_list.rs`、`api_stream.rs`、`api_unlock.rs` 的 `listing_requires_a_session_once_a_site_password_is_set` 等测试改为：
- `public_access = true` 时匿名可读；
- `public_access = false` 时匿名 401；
- 两种状态下目录锁行为不变。

把 `tests/api_state.rs` 的 fixture 改为管理员会话，并增加所有私人端点匿名 401 的矩阵测试。

- [ ] **Step 2: Run tests and verify failure**

Run: `cargo test --test api_admin --test api_auth --test api_list --test api_stream --test api_unlock --test api_state`
Expected: FAIL，旧口令门禁仍存在。

- [ ] **Step 3: Replace the old gate**

- 删除 `session_ok`、`settings_writable`、`setup_is_open` 的旧匿名语义。
- 实现 `admin_session_version`：读取当前版本，验证 `session` Cookie 的 `ver` 与 exp。
- `require_admin` 失败返回 401；`require_read` 在 `public_access = true` 时放行，否则调用 `require_admin`，并返回是否为管理员。
- `config` 返回：`siteTitle`、`siteLogo`、`publicAccess`、`adminConfigured`、`setupRequired`、`migrationRequired`、`authorized`；删除 `Prefill` 输出。
- `me` 返回 `adminAuthenticated`、`canRead`。
- `login` 只接受 `{code}`；格式错误或错误码记失败并返回 401；成功时原子推进 last step、清除该 IP 失败计数、签发当前版本会话。
- `get_settings` / `put_settings` 调用 `require_admin`；`SettingsBody` 删除 `site_password`，增加 `public_access: Option<bool>`。
- `PUT /api/settings` 复用统一设置更新函数：校验 → 锁 → 比较凭据 → 必要时删除 refresh token → batch 写 settings → 更新内存/TokenManager。
- list/stream/preview/raw/thumb/unlock 调用 `require_read`；list 仅在返回值为 `true`（管理员）时附加 progress。
- favorites/recent/progress 的所有 handler 调用 `require_admin`。
- auth_start 调用 `require_admin`；auth_callback 在处理 state 前调用 `require_admin`。
- 新错误码：`otp_replayed`、`rate_limited`、`enrollment_expired`、`enrollment_in_progress`、`recovery_required`。

- [ ] **Step 4: Run backend auth and read suites**

Run: `cargo test --test api_admin --test api_auth --test api_list --test api_stream --test api_unlock --test api_state`
Expected: PASS。

- [ ] **Step 5: Commit**

```bash
git add src/web/api.rs src/web/mod.rs src/lib.rs tests/api_admin.rs tests/api_auth.rs tests/api_list.rs tests/api_stream.rs tests/api_unlock.rs tests/api_state.rs
git commit -m "feat(auth): protect admin writes and add public read mode"
```

---

### Task 5: 旧实例迁移、本机恢复 CLI 与恢复端点

**Files:**
- Modify: `src/cli.rs`
- Modify: `src/main.rs`
- Modify: `src/admin.rs`
- Modify: `src/store.rs`
- Modify: `src/web/api.rs`
- Modify: `src/web/mod.rs`
- Create: `tests/api_migration.rs`
- Modify: `tests/api_auth.rs`、`tests/api_setup.rs`

**Interfaces:**
- Consumes: Task 3 的 `PendingEnrollment` 与绑定 Cookie；Task 4 的管理员门禁。
- Produces:
  - `Cli { listen, data_dir, command: Option<AdminCommand> }`
  - `AdminCommand::Recovery`
  - `POST /api/admin/migrate` `{password}` → `EnrollmentResponse`
  - `POST /api/admin/recover` `{token}` → `EnrollmentResponse`
  - `GET /api/admin/enrollment` → `EnrollmentResponse`
  - `POST /api/admin/enrollment/confirm` `{code}` → `{ok:true}`
  - `migration_required = client_id 非空 && admin_secret 不存在`

- [ ] **Step 1: Write failing migration/recovery tests**

`tests/api_migration.rs`：

- 旧 `site_password = "old"`、无 admin secret：`migrationRequired = true`、`publicAccess = false`。
- 错误旧口令 401 且不创建 pending；正确旧口令返回二维码和 `nubeshelf_enroll` Cookie。
- 迁移确认错误码不删旧口令；正确码写 admin secret、删 `meta:site_password`、发 `ver = 1` 会话，旧 Cookie 失效。
- 旧口令为空：`POST /api/admin/migrate` 返回 403 `recovery_required`。
- CLI 生成 token 后：库中只有哈希、过期时间 900 秒、会话版本已递增；终端输出包含 token。
- `POST /api/admin/recover` 错误/过期 token 返回 401；正确 token 返回二维码且 token 被原子消费。
- 同一 token 第二次兑换返回 401。
- 已有 pending 时，有效恢复 token 可取代它，旧绑定 Cookie 立即失效。
- 恢复绑定过期后原 token 不能复用。
- 恢复确认成功后，旧口令 key 删除、管理员会话可用。
- 已绑定 OTP 但认证器丢失的实例：CLI 恢复 token 同样可兑换、确认并替换 secret；旧会话在 CLI 执行时已失效。
- 恢复端点纳入限速；错误 token 连续失败触发 429。

`src/cli.rs` 增加解析测试：`nubeshelf admin recovery --data-dir /tmp/x` 能解析，原根参数形式仍可用。

- [ ] **Step 2: Run tests and verify failure**

Run: `cargo test --test api_migration cli::tests`
Expected: FAIL，命令和端点不存在。

- [ ] **Step 3: Implement migration and recovery**

- `Cli` 增加 `Option<AdminCommand>`；`--data-dir` 使用 `global = true`，保持 `nubeshelf --listen ... --data-dir ...` 与 `nubeshelf admin recovery --data-dir ...` 两种形式。
- `main` 在 `AdminCommand::Recovery` 时打开 Store、生成 32 字节 token、保存 `RecoveryTicket` 哈希、会话版本加一、flush，然后只打印 token 并退出；不启动 HTTP。
- `Settings::load` 的旧口令迁移默认值确保旧私网实例不会在升级时突然公开。
- `POST /api/admin/migrate`：要求 `migrationRequired` 且旧口令非空；限速并常量时间比较；成功创建 `PendingEnrollment::Migration`。
- `POST /api/admin/recover`：限速并常量时间比较 token 哈希；用一个 batch 删除 ticket、写入 pending（覆盖旧 pending）；返回二维码和新的 `nubeshelf_enroll` Cookie。
- `GET /api/admin/enrollment`：校验 Cookie 与 pending；Reset 类型还要求管理员，Migration/Recovery 不要求。
- `POST /api/admin/enrollment/confirm`：
  - Migration/Recovery：验证新 secret 的码，batch 写 admin secret、`version = current + 1`、last step，删除 pending、旧口令和 ticket，发新会话。
  - Reset：留给 Task 6；本任务先返回 `bad_request`，Task 6 替换。
- 在 `src/web/mod.rs` 注册路由。

- [ ] **Step 4: Run migration and existing auth/setup suites**

Run: `cargo test --test api_migration --test api_auth --test api_setup cli::tests`
Expected: PASS。

- [ ] **Step 5: Commit**

```bash
git add src/cli.rs src/main.rs src/admin.rs src/store.rs src/web/api.rs src/web/mod.rs tests/api_migration.rs tests/api_auth.rs tests/api_setup.rs
git commit -m "feat(admin): migrate legacy installs and add local recovery"
```

---

### Task 6: 管理员 OTP 重置与旧会话吊销

**Files:**
- Modify: `src/web/api.rs`
- Modify: `src/web/mod.rs`
- Test: `tests/api_admin.rs`

**Interfaces:**
- Consumes: Task 5 的 enrollment 状态机。
- Produces:
  - `POST /api/admin/otp/start` `{currentCode}` → `EnrollmentResponse`
  - `POST /api/admin/enrollment/confirm` 对 `EnrollmentKind::Reset` 完成替换
  - 重置后 `session_version += 1`，当前浏览器收到新版本 Cookie，其它旧会话失效

- [ ] **Step 1: Write failing reset tests**

- 匿名 start 401；管理员错误当前码 401 且不创建 pending。
- 正确当前码返回新二维码；同一当前码再次 start 返回 401 `otp_replayed`。
- 新绑定过期后，原当前码仍不可复用。
- 新二维码错误确认码返回 401，旧 secret/version 不变。
- 正确确认新码：secret 替换、version 加一、last step 更新、pending 删除；当前响应带新版本会话 Cookie。
- 重置前签发的另一会话 Cookie 在重置后 401。
- 重置 pending 存在时，未登录用户仅凭 `nubeshelf_enroll` Cookie 不能确认；必须同时持有匹配版本的管理员会话。
- start/confirm 均纳入限速。

- [ ] **Step 2: Run tests and verify failure**

Run: `cargo test --test api_admin reset`
Expected: FAIL，Reset 分支尚未实现。

- [ ] **Step 3: Implement reset**

- `POST /api/admin/otp/start` 调用 `require_admin`，用当前 secret、last step 和限流验证 `currentCode`；成功后立即持久化 last step，再创建 `PendingEnrollment::Reset`，`session_version` 记录当前版本。
- `POST /api/admin/enrollment/confirm` 的 Reset 分支要求有效管理员会话且版本等于 pending 基础版本；验证新 secret 的码；batch 写新 secret、`version + 1`、last step、删除 pending；返回新版本会话 Cookie。
- 重置确认后清除 `nubeshelf_enroll` Cookie。

- [ ] **Step 4: Run reset and full admin tests**

Run: `cargo test --test api_admin`
Expected: PASS。

- [ ] **Step 5: Commit**

```bash
git add src/web/api.rs src/web/mod.rs tests/api_admin.rs
git commit -m "feat(admin): rotate OTP and revoke older sessions"
```

---

### Task 7: 前端契约、初始化二维码、路由与管理员入口

**Files:**
- Modify: `frontend/src/types.ts`
- Modify: `frontend/src/api/client.ts`
- Modify: `frontend/src/api/setup.ts`
- Create: `frontend/src/api/admin.ts`
- Create: `frontend/src/api/admin.test.ts`
- Create: `frontend/src/components/EnrollmentForm.tsx`
- Create: `frontend/src/components/EnrollmentForm.test.ts`（纯逻辑/源码 wiring）
- Create: `frontend/src/views/AdminView.tsx`
- Create: `frontend/src/views/AdminLogin.tsx`
- Create: `frontend/src/views/AdminView.module.scss`
- Modify: `frontend/src/views/SetupView.tsx`
- Modify: `frontend/src/views/SetupView.module.scss`
- Modify: `frontend/src/App.tsx`
- Modify: `frontend/src/router.ts`
- Modify: `frontend/src/views/AuthorizeView.tsx`
- Modify: `frontend/src/views/BrowserView.tsx`
- Delete: `frontend/src/views/LoginView.tsx`、`LoginView.module.scss`
- Test: `frontend/src/api/setup.test.ts`
- Test: `frontend/src/api/client.test.ts`
- Test: `frontend/src/router.test.ts`
- Test: `frontend/src/appWiring.test.ts`
- Test: `frontend/src/copyRules.test.ts`
- Test: `frontend/src/stores/panel.test.ts`
- Modify: `frontend/src/stores/panel.ts`

**Interfaces:**
- Produces:
  - `Config { siteTitle, siteLogo, publicAccess, adminConfigured, setupRequired, migrationRequired, authorized }`
  - `MeResponse { adminAuthenticated, canRead }`
  - `Enrollment { qrDataUrl: string; expiresAt: number }`
  - `postSetup(payload: SetupPayload): Promise<Enrollment>`
  - `getSetupQr(): Promise<Enrollment>`
  - `confirmSetup(code: string): Promise<{ok:boolean}>`
  - `cancelSetup(): Promise<{ok:boolean}>`
  - `postAdminLogin(code: string): Promise<{ok:boolean}>`
  - `migrateLegacy(password: string): Promise<Enrollment>`
  - `recoverAdmin(token: string): Promise<Enrollment>`
  - `getAdminEnrollment(): Promise<Enrollment>`
  - `confirmAdminEnrollment(code: string): Promise<{ok:boolean}>`
  - `startOtpReset(currentCode: string): Promise<Enrollment>`
  - `EnrollmentForm` props：`{ enrollment: Enrollment; busy: boolean; error: string; onConfirm: (code: string) => Promise<void>; onCancel?: () => Promise<void> }`
  - `resolveLanding(cfg: Config, adminAuthenticated: boolean): "setup" | "admin" | "authorize" | "browser"`
  - `landingRedirect(landing, path): string | null`

- [ ] **Step 1: Write failing API, routing and wiring tests**

- `Config` fixture 删除 `siteAuthRequired`、`prefill`，增加 `publicAccess`、`adminConfigured`、`migrationRequired`。
- `SetupForm` / `SetupPayload` 删除 `sitePassword`；payload 仍发送其余七个字段。
- `postSetup` 断言返回 `{qrDataUrl, expiresAt}`；新增 `getSetupQr`、`confirmSetup`、`cancelSetup` 的 URL/method/body 测试。
- `admin.test.ts` 覆盖每个管理员 API 的 URL、method、body 和错误透传。
- 错误码 union 增加 `otp_replayed`、`rate_limited`、`enrollment_expired`、`enrollment_in_progress`、`recovery_required`。
- `EnrollmentForm` 源码测试：二维码用 `<img>` 展示；输入只允许 6 位数字；错误/取消按钮可见；不在 DOM 属性中写 secret 或 otpauth URI。
- `router.test.ts` 新矩阵：
  - `setupRequired = true` → `setup`；
  - `publicAccess = false && !adminAuthenticated` → `admin`；
  - `publicAccess = false && adminAuthenticated && !authorized` → `authorize`；
  - `publicAccess = true && !authorized && !adminAuthenticated` → `browser`；
  - `authorized = true` → `browser`；
  - `/admin`、`/admin/recover` 不被 `landingRedirect` 弹走；`/login` 不再是 gate route。
- `appWiring.test.ts` / `copyRules.test.ts`：
  - `App.tsx` 包含 `/admin` 与 `/admin/recover` 路由和管理员入口；
  - 收藏/最近/退出登录条件均为 `adminAuthenticated`；
  - 不再导入/挂载 `SettingsPanel`；
  - UI 源码（`views/**`、`App.tsx`）不再包含 `siteAuthRequired`、`sitePassword`、`LoginView`；`api/settings.ts` 的 `sitePassword` 属 Task 8 范围，不在此断言；
  - `AuthorizeView` 仅管理员显示“登录 Microsoft”。

- [ ] **Step 2: Run tests and verify failure**

Run: `cd frontend && npm test -- --run src/api/setup.test.ts src/api/admin.test.ts src/router.test.ts src/appWiring.test.ts src/copyRules.test.ts`
Expected: FAIL，旧契约和路由仍存在。

- [ ] **Step 3: Implement contracts, setup enrollment and routing**

- 按 Interfaces 更新 `Config`、`MeResponse`、`Enrollment` 和 API；`SettingsView` 与 `api/settings.ts` 留在 Task 8 修改，避免本任务提前破坏旧设置页类型。
- `SetupView` 用本地默认值构造表单：tenant `organizations`、clientId/clientSecret/redirectUri 空、siteTitle `我的网盘`、siteLogo 空、streamMode `redirect`；redirectUri 默认 `defaultRedirectUri(location.origin)`。
- 提交设置后显示 `EnrollmentForm`；确认正确码后 `refreshConfig()`，未授权时显示 Microsoft 授权按钮。
- 页面刷新时调用 `getSetupQr()`：有 pending 则恢复二维码；401/过期则回到设置表单；“重新填写”调用 `cancelSetup()`。
- 6 位输入使用 `inputmode="numeric"`、`pattern="[0-9]{6}"`、`maxlength=6`；提交前校验长度。
- 实现 `api/admin.ts`。
- `resolveLanding` 实现新优先级；`LANDING_ROUTES` 为 `{setup:"/setup", admin:"/admin", authorize:"/authorize"}`。
- `landingRedirect` 对 `/admin`、`/admin/recover` 始终返回 `null`，由页面自身状态处理。
- `App` 把 `authenticated` 改名为 `adminAuthenticated`；注册 `/admin`、`/admin/recover`；删除 `/login` 组件路由，改为 `/login` → `/admin` redirect；移除 `SettingsPanel` 挂载；顶栏用 `<A href="/admin">管理</A>`；收藏/最近/退出登录仅管理员可见。
- 同步从 `frontend/src/stores/panel.ts` 删除 `settings` kind（`PanelKind`、`PANELS`、`PANEL_LABELS`、`PANEL_GLYPHS`）及 `stores/panel.test.ts` 中对应断言，否则 `PANELS` 仍会驱动一个已不存在的设置入口而无法通过类型检查。
- `AdminView`：
  - `migrationRequired && !adminAuthenticated` 显示迁移/恢复模式；
  - `!adminAuthenticated` 显示 TOTP 登录；
  - 已登录暂时显示“设置加载中…”占位，Task 8 替换为 `AdminSettings`。
- `AdminLogin` 支持 TOTP 登录、旧口令迁移、恢复 token；后两者成功后显示 `EnrollmentForm`。
- `AuthorizeView` 接收 `adminAuthenticated`；公众只显示“管理员尚未连接 OneDrive”和 `/admin` 链接。
- `BrowserView` 的 401 文案改为“站点已关闭公开访问，请让管理员登录”，链接 `/admin`。
- 移除所有站点口令输入和文案。

- [ ] **Step 4: Run frontend checks**

Run: `cd frontend && npm test -- --run && npm run typecheck`
Expected: PASS；此时 `/admin` 已登录态仍是占位，Task 8 接入完整设置页。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/types.ts frontend/src/api/client.ts frontend/src/api/setup.ts frontend/src/api/admin.ts frontend/src/api/admin.test.ts frontend/src/components/EnrollmentForm.tsx frontend/src/components/EnrollmentForm.test.ts frontend/src/views/AdminView.tsx frontend/src/views/AdminLogin.tsx frontend/src/views/AdminView.module.scss frontend/src/views/SetupView.tsx frontend/src/views/SetupView.module.scss frontend/src/App.tsx frontend/src/router.ts frontend/src/views/AuthorizeView.tsx frontend/src/views/BrowserView.tsx frontend/src/views/LoginView.tsx frontend/src/views/LoginView.module.scss frontend/src/router.test.ts frontend/src/appWiring.test.ts frontend/src/copyRules.test.ts
git commit -m "feat(admin-ui): add TOTP setup, login and public routing"
```

---

### Task 8: 独立 Admin 设置页、公开开关与 OTP 重置

**Files:**
- Modify: `frontend/src/types.ts`
- Modify: `frontend/src/api/settings.ts`
- Create: `frontend/src/views/AdminSettings.tsx`
- Create: `frontend/src/views/AdminSettings.module.scss`
- Delete: `frontend/src/components/SettingsPanel.tsx`、`SettingsPanel.module.scss`
- Modify: `frontend/src/components/StatePanel.tsx`、`StatePanel.module.scss`
- Modify: `frontend/src/App.tsx`
- Modify: `frontend/src/App.module.scss`
- Test: `frontend/src/appWiring.test.ts`
- Test: `frontend/src/api/settingsValidation.test.ts`

**Interfaces:**
- Consumes: Task 7 的 admin API；本任务同时扩展 `SettingsView` / `publicAccess`。
- Produces:
  - `SettingsView extends Prefill { publicAccess: boolean }`
  - `SettingsForm.publicAccess: boolean`
  - `SettingsPayload = Partial<Record<Exclude<SettingsField, "publicAccess">, string>> & { publicAccess?: boolean }`
  - `AdminSettings` props：`{ authorized: boolean; refreshConfig: () => Promise<void> }`
  - 页面区块：站点、公开访问、Azure 凭据、管理员安全。

- [ ] **Step 1: Write failing settings/panel tests**

- `SETTINGS_FIELDS` 不再包含 `sitePassword`，包含 `publicAccess`。
- `buildSettingsPayload` 在 `publicAccess` 从 `true` 改为 `false` 时发送 `{publicAccess:false}`；不变时省略。
- `panel.ts` 的 `PANELS` 仅为 `favorites`、`recent`（Task 7 已改，本任务回归确认）。
- `App.tsx` 不再导入/挂载 `SettingsPanel`；顶栏管理入口是 `/admin` 链接。
- `AdminSettings` 源码包含公开开关说明、重新授权按钮、重置认证器区域；`AdminView` 已登录分支挂载 `AdminSettings` 而非占位。
- `StatePanel` 不再引用 `formBody` / `wide` 设置专用 class。

- [ ] **Step 2: Run tests and verify failure**

Run: `cd frontend && npm test -- --run src/stores/panel.test.ts src/appWiring.test.ts src/api/settingsValidation.test.ts`
Expected: FAIL。

- [ ] **Step 3: Convert the settings panel into a page**

- 把 `SettingsPanel` 的表单逻辑迁入 `AdminSettings`，移除 `open` / `onClose` / `PanelShell`，挂载即 `getSettings()`。
- 保留标题、Logo、播放模式、Azure 凭据、连接状态、重新授权、凭据变更确认。
- 新增“公开访问”开关：
  - 开启：任何人可浏览、预览、播放和下载；目录锁仍然有效。
  - 关闭：上述操作需要管理员登录；收藏/最近/进度始终仅管理员可见。
- 新增“重置认证器”：
  1. 输入当前 6 位码，调用 `startOtpReset`；
  2. 显示 `EnrollmentForm`；
  3. 确认新码后 `refreshConfig()`，提示其它设备会话已失效。
- 保存设置后始终 `refreshConfig()`；公开开关变化后顶栏和路由立即使用新值。
- `panel.ts` 的 `settings` kind 已在 Task 7 移除；本任务只需确认 `PANELS` 仍只有 `favorites`、`recent`，并把 `App` 顶栏入口保持为 `<A href="/admin">管理</A>`。
- 清理 `StatePanel` 的 `formBody` / `wide` 及设置专用样式。

- [ ] **Step 4: Run frontend checks and build**

Run: `cd frontend && npm test -- --run && npm run typecheck && npm run build`
Expected: PASS。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/types.ts frontend/src/api/settings.ts frontend/src/api/settingsValidation.test.ts frontend/src/views/AdminSettings.tsx frontend/src/views/AdminSettings.module.scss frontend/src/components/SettingsPanel.tsx frontend/src/components/SettingsPanel.module.scss frontend/src/components/StatePanel.tsx frontend/src/components/StatePanel.module.scss frontend/src/App.tsx frontend/src/App.module.scss frontend/src/appWiring.test.ts
git commit -m "feat(admin-ui): move settings and OTP rotation into admin page"
```

---

### Task 9: 文档、全量回归与发布前验证

**Files:**
- Modify: `README.md`
- Test: 全部现有测试

**Interfaces:**
- Consumes: Task 1–8 的全部功能。
- Produces: 可发布的单二进制与匹配文档。

- [ ] **Step 1: Update README**

覆盖：

- 初始化改为“Azure/站点设置 → 扫描二维码 → 输入 6 位码 → Microsoft 授权”。
- 默认公开完整只读访问；`/admin` 可关闭。
- `/admin` 设置项和 OTP 重置流程。
- 旧口令实例迁移；无口令实例执行 `nubeshelf admin recovery --data-dir ./data`。
- 删除站点口令、`/login`、设置浮层、口令不能清除等旧说明。
- 更新路由、API 概览、手工验收清单和已知限制。
- 保留首次初始化应先在可信网络完成的警告。

- [ ] **Step 2: Run full frontend verification**

Run:

```bash
cd frontend
npm test -- --run
npm run typecheck
npm run build
cd ..
```

Expected: 所有测试通过，类型检查通过，`frontend/dist` 更新。

- [ ] **Step 3: Run full backend verification**

Run:

```bash
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
cargo test --release --test api_static
```

Expected: 全部 PASS，无 Clippy 警告、无格式差异。

- [ ] **Step 4: Run manual smoke checks against a temporary data directory**

- 空目录启动 → `/setup` → 二维码 → 错误码不提交 → 正确码提交 → Microsoft 授权页。
- 默认公开：无会话浏览器可 list、预览、播放、下载。
- `/admin` 未登录显示 6 位码；正确码进入设置。
- 关闭公开访问后匿名读取 401；管理员仍可读。
- 重置 OTP 后另一旧会话失效。
- 旧口令数据目录升级：旧口令 → 二维码 → 确认 → 新会话可用。
- 无口令旧数据目录：CLI 恢复 token → 网页绑定 → 管理员可用。
- `.password` 目录锁在公开和私有模式下都仍生效。

- [ ] **Step 5: Commit**

```bash
git add README.md
git commit -m "docs: describe TOTP admin and public read mode"
```

---

## Completion Criteria

- 初始化不能在 OTP 确认前写正式配置。
- 不存在任何匿名设置写入口。
- 默认公开完整只读；关闭后所有读取要求管理员。
- 所有私人写接口仅管理员可达，公开 list 不泄露进度。
- 旧口令与无口令旧实例都有可完成的迁移/恢复路径。
- OTP 重置、恢复、迁移均使旧会话失效。
- TOTP 限速、防重放、二维码保密与 no-store 有自动化测试。
- 前端不再包含站点口令或设置浮层。
- 全部前端/后端测试、Clippy、格式和 release 静态资源测试通过。
