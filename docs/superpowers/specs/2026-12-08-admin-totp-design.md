# nubeshelf 管理员 TOTP 与公开只读访问设计

日期：2026-12-08
状态：待用户批准
依据：`docs/superpowers/reviews/2026-12-08-backend-review.md`，尤其 High 2.1、Medium 3.4 / 3.5 / 3.7

## 1. 意图与why

把当前“可选站点口令”改成单一管理员的 TOTP 认证：

- 不做用户名、密码、用户表、角色或分享账户。
- 初始化时展示认证器二维码，输入 6 位动态码确认后才正式启用。
- 文件目录、预览、播放、下载默认向所有人公开；管理员可在 `/admin` 关闭公开访问。
- 设置、Microsoft 重新授权、收藏、最近访问和播放进度属于管理员私人状态，始终要求管理员会话。
- 旧实例按 A 方案升级：有旧口令的实例验证旧口令后绑定 OTP；无口令旧实例通过本机恢复命令进入绑定流程。

这直接消除“无口令实例允许匿名改写设置”的 High 风险，并补上会话吊销、私人写接口匿名可达和在线爆破防护等诊断问题。Graph 401 重试、缓存预算、路径深度、Cookie 字节预算等其他诊断项不属于本次范围。

## 2. 目标与非目标

### 目标

1. 标准 TOTP：RFC 6238，SHA-1、6 位、30 秒周期，接受当前时间步及前后各一步。
2. 二维码由服务端生成，只返回给正在完成绑定的浏览器；JSON、日志和错误信息不返回 TOTP secret 或 `otpauth://` URI。
3. 初始化、旧实例迁移、丢失认证器恢复都使用“先生成待绑定记录，再验证动态码，最后提交”的同一模型。
4. 默认公开完整只读访问；`publicAccess` 可在 `/admin` 切换。
5. 所有配置写操作和私人状态接口始终要求有效管理员会话，不再有“无口令所以匿名可写”的分支。
6. 管理员会话带版本号；OTP 重置、恢复和旧实例迁移完成后使旧会话失效。
7. 登录、绑定确认和恢复令牌兑换具备失败限速与 TOTP 重放保护。
8. 前端将设置浮层迁到独立 `/admin` 页，文件浏览器不再出现站点口令门禁。

### 非目标

- 多用户、多角色、用户名/密码、邀请链接、分享链接、恢复码。
- 短信或邮件 OTP；这里的 OTP 明确指认证器 App 的 TOTP。
- 改写 OneDrive OAuth token 生命周期、Graph 401 重试、缓存容量、路径预算和目录锁 Cookie 截断。
- 在本次实现中解决首次初始化暴露窗口的根因：未初始化实例仍应先限制在可信网络，待绑定记录存在时也不允许其他浏览器替换它。

## 3. 约束与现有基础

- 继续使用单个 Rust 二进制、Actix Web、sled、SolidJS；不引入外部数据库、Redis 或认证服务。
- 前端产物仍在后端编译前构建并 embed。
- TOTP secret、恢复令牌哈希、待绑定记录和会话版本都存 sled；secret 明文存储的保护边界仍是数据目录权限，与现有 Azure secret 一致。
- 现有 `.password` 目录锁保持不变；公开访问不等于绕过目录锁。
- CLI 继续支持现有 `--listen` / `--data-dir` 根参数，并增加仅限本机使用的恢复子命令。

## 4. 方案选择

### 4.1 绑定的实现方式

**采用：服务端暂存绑定 + 服务端二维码。**

`POST /api/setup` 只创建 15 分钟有效的待绑定记录和 HttpOnly 绑定 Cookie，并返回二维码 data URL；`POST /api/setup/confirm` 验证动态码后才把设置、TOTP secret 和会话版本一次性提交。迁移和重置复用同一待绑定模型。

备选方案：

- **浏览器生成 secret 和二维码**：依赖少，但 secret 在浏览器中生成并回传，绑定状态和错误处理更分散；不如服务端暂存清晰。
- **CLI 直接输出 secret/二维码**：适合恢复，但不符合“初始化页面展示二维码”的首要体验，也只应作为本机恢复的辅助。

### 4.2 访问控制

**采用：一个 `publicAccess` 布尔值控制完整只读访问。**

关闭时所有文件读取端点都要求管理员会话；设置和私人状态始终要求管理员会话。

备选方案：

- **只公开目录列表、文件内容仍需登录**：与本次确认的“公开包含预览、播放和下载”冲突。
- **为公开读者签发独立访客 token**：当前没有账户或分享需求，增加不必要的凭证和撤销逻辑。

## 5. 后端设计

### 5.1 持久化模型

设置中的 `site_password` 退出使用；旧 key 仅在迁移完成前读取，完成后删除。

新增/调整：

| key | 内容 |
|---|---|
| `meta:public_access` | `true` / `false`；新安装默认 `true`，旧实例按旧口令是否为空迁移 |
| `meta:admin_totp_secret` | Base32 TOTP secret；仅绑定完成后存在 |
| `meta:admin_session_version` | 单调递增 `u64`；初始 `0` |
| `meta:admin_last_totp_step` | 最近成功接受的 TOTP 时间步，防止重放 |
| `meta:pending_enrollment` | JSON：kind、secret、过期时间、绑定 Cookie 的哈希、基础会话版本、旧实例迁移标记 |
| `meta:recovery_token_hash` | JSON：一次性恢复令牌哈希、过期时间、用途 |

待初始化设置暂存在 `meta:pending_enrollment` 的 `settings` 字段中，与 TOTP secret、绑定 Cookie 哈希和过期时间一起提交，避免配置已写入但 OTP 尚未确认。待绑定记录过期后由读取/写入路径清理。

设置提交、绑定提交、会话版本变更使用 sled batch，避免诊断报告 4.3 所述的多 key 半写入。设置更新继续由现有 `settings_write` 互斥锁保护，并在同一更新函数中处理 Azure 凭据变化与 refresh token 清理，消除 setup 与 settings 行为分叉。

### 5.2 TOTP 与二维码

- 每个绑定请求生成 20 字节随机 secret，Base32 编码。
- URI 固定使用 `otpauth://totp/nubeshelf:admin?secret=...&issuer=nubeshelf&algorithm=SHA1&digits=6&period=30`；label 不包含用户填写的标题，避免冒号等字符破坏认证器识别。
- 服务端用 Rust TOTP 库校验，二维码库生成 SVG，再编码为 `data:image/svg+xml;base64,...`。
- API 只返回 `qrDataUrl`、`expiresAt` 和提示文字，不返回 secret 或 otpauth URI。
- 校验使用固定宽度比较；成功时间步必须严格大于 `meta:admin_last_totp_step`。
- 为保持项目 Rust 1.82 的最低版本，采用 `totp-rs 5.2`（MSRV 1.61）和 `qrcode 0.14.1`（MSRV 1.67.1），不引入要求更高工具链的最新大版本。

### 5.3 绑定 Cookie 与并发

- Cookie 名：初始化用 `nubeshelf_setup`，迁移/重置/恢复用 `nubeshelf_enroll`。
- 值均为 32 字节随机 token；库中只存 HMAC-SHA256 哈希。
- HttpOnly、SameSite=Lax、HTTPS 时 Secure、path=/、15 分钟有效。
- 同一实例最多一个待绑定记录。其他浏览器尝试替换时返回 `409 enrollment_in_progress`，原浏览器可查询或继续，过期后可重新开始。
- 待绑定记录持久化，服务重启后在未过期期间仍可继续。
- 同一初始化浏览器再次提交设置时返回 `409 enrollment_in_progress`，不会静默更换 secret；可查询原二维码或调用 `DELETE /api/setup` 取消后重新填写。Cookie 丢失时只能等待 15 分钟过期。
- 二维码、绑定状态、设置和会话相关响应均带 `Cache-Control: no-store`，避免浏览器或共享代理缓存敏感材料。

### 5.4 HTTP API

#### 公开状态

- `GET /api/config`
  - 返回：`siteTitle`、`siteLogo`、`publicAccess`、`adminConfigured`、`setupRequired`、`migrationRequired`、`authorized`。
  - 不再向匿名调用者返回 Azure prefill；完整设置只由 `/api/settings` 提供给管理员。
- `GET /api/me`
  - 返回：`adminAuthenticated`、`canRead`。
  - `canRead = publicAccess || adminAuthenticated`；迁移尚未完成且旧实例为私有时，管理员需先完成迁移。

#### 初始化

- `POST /api/setup`：仅未配置实例可调用。提交现有 Azure/站点字段，创建待初始化设置、TOTP secret 和绑定 Cookie，返回二维码。
- `GET /api/setup/qr`：仅持有效 `nubeshelf_setup` Cookie 且仍在初始化期间可调用，返回同一二维码。
- `POST /api/setup/confirm`：`{code}`；验证后原子提交设置、TOTP secret、会话版本和待绑定清理，并签发管理员会话 Cookie。
- `DELETE /api/setup`：仅持有效 `nubeshelf_setup` Cookie 时可调用，取消待初始化记录和 Cookie，允许重新填写。
- 配置提交后立即关闭 setup 写入口；错误动态码不会写入正式设置。

#### 管理员认证

- `POST /api/login`：`{code}`，6 位 TOTP；成功签发 7 天管理员会话 Cookie。
- `POST /api/logout`：清除当前浏览器会话 Cookie。
- `GET /api/settings` / `PUT /api/settings`：始终要求有效管理员会话。
  - 设置项：站点标题、Logo、播放模式、公开访问开关、Azure 凭据。
  - 不再接受 `sitePassword`。
- `GET /api/auth/start`：要求管理员会话。
- `GET /api/auth/callback`：要求有效管理员会话和原有 OAuth state Cookie，防止公众触发 token 覆盖。

#### 旧实例迁移与恢复

- `POST /api/admin/migrate`：`{password}`；仅 `migrationRequired` 且有旧口令时可调用。验证旧口令后创建迁移绑定记录并返回二维码。
- `POST /api/admin/recover`：`{token}`；兑换本机 CLI 生成的一次性恢复令牌，创建绑定记录并返回二维码。兑换时原子消费令牌；有效令牌可取代已有待绑定记录并使旧绑定 Cookie 失效。绑定随后过期时原令牌不能再次使用，需重新运行 CLI。
- `GET /api/admin/enrollment`：返回当前绑定 Cookie 对应的二维码。
- `POST /api/admin/enrollment/confirm`：`{code}`；根据 kind 完成迁移、恢复或重置。
- 旧口令迁移完成后删除 `meta:site_password` 并递增会话版本。
- 无口令旧实例的 `migrationRequired` 页面提示运行本机恢复命令，不接受匿名自选绑定。

#### OTP 重置

- `POST /api/admin/otp/start`：要求管理员会话和 `{currentCode}`；创建重置绑定记录并返回新二维码。
- 确认新二维码的动态码后，原子替换 TOTP secret、重置 last step、递增会话版本，并为当前浏览器签发新版本会话 Cookie；其它旧会话立即失效。

#### 读取与私人状态

- `read_ok = publicAccess || adminAuthenticated` 控制 list、stream、preview、raw、thumb、unlock。
- `POST /api/favorites`、`GET /api/favorites`、`DELETE /api/favorites`、recent、progress 的读写始终要求管理员会话。
- 公开 list 不返回 `progress`；非管理员浏览器不显示收藏、最近访问和记录播放进度。
- 所有设置/管理端点不再使用 `session_ok()` 的匿名放行语义。

### 5.5 会话

`SessionPayload` 改为 `{exp, ver}`，验证时同时比较当前 `meta:admin_session_version`。旧版本或缺少 `ver` 的 Cookie 全部失效。

目录解锁 Cookie 继续使用现有格式和 7 天有效期；本次不修改其容量策略。

### 5.6 限速与重放

- 进程内滑动窗口：每个直接连接 IP 每 5 分钟最多 5 次失败；实例全局每 5 分钟最多 30 次失败。
- 成功认证清除该 IP 的失败计数；超限返回 `429 rate_limited`。
- 不默认信任 `X-Forwarded-For`，避免伪造来源。反代后的共享 IP 由全局上限兜底；可信代理 IP 配置不在本次范围。
- 登录、setup confirm、enrollment confirm、migrate 和 recovery 兑换均纳入限速。
- `/api/admin/otp/start` 的当前动态码与登录使用相同的限速和重放规则；验证成功时立即推进 last step，即使随后新绑定过期，该时间步也不能重复使用。
- 已接受的 TOTP 时间步不能重复使用；重置 OTP 后从新 secret 重新开始。

### 5.7 本机恢复 CLI

增加：

```bash
nubeshelf admin recovery --data-dir ./data
```

要求先停止服务（sled 独占数据目录）。命令生成 32 字节一次性 token，仅保存哈希和 15 分钟过期时间，并立即递增会话版本使现有会话失效。终端只打印 token；用户重启服务后在 `/admin/recover` 粘贴 token，扫描新二维码并确认动态码。

命令对以下状态均可用：

- 已配置但无旧口令、尚未迁移的实例；
- 已绑定 OTP 但认证器丢失的实例。

恢复确认前不删除当前 secret；确认成功后才替换，避免命令误执行导致认证状态空窗。

## 6. 前端设计

### 6.1 路由与落地

- `/setup`：仅 `setupRequired` 时可达；提交 Azure/站点设置后显示二维码和 6 位确认框。
- `/admin`：独立页面。未登录显示 TOTP 登录；`migrationRequired` 显示旧口令迁移或本机恢复入口；登录后显示设置。
- `/admin/recover`：粘贴本机恢复 token，随后展示二维码和确认框。
- `/authorize`：仅管理员可发起 Microsoft 授权；公开访客看到“管理员尚未连接 OneDrive”的说明和管理员入口。
- `/*path`：公开文件浏览器；私有实例且非管理员时 redirect 到 `/admin`。

落地优先级：

1. `setupRequired` → `/setup`
2. `/admin` 与 `/admin/recover` 由自身状态处理，不被文件浏览器 guard 抢走
3. 文件路径在 `!publicAccess && !adminAuthenticated` 时 → `/admin`
4. 未授权时管理员 → `/authorize`；公开访客 → 只读说明/浏览器空态
5. 否则文件浏览器

### 6.2 `/admin` 设置页

由现有 `SettingsPanel` 转为独立页面，保留：

- 站点标题、Logo、播放模式；
- 新增“公开访问”开关及说明；
- Azure tenant、client_id、client_secret、回调地址；
- 已连接/未连接状态和重新授权按钮；
- 新增“重置认证器”区域，要求当前动态码后展示新二维码并确认。

顶栏 ⚙ 改为指向 `/admin` 的链接；移除设置浮层。收藏/最近访问入口只对管理员显示。退出登录只对管理员显示。

### 6.3 初始化与登录 UI

初始化二维码区域：

```text
┌─ 绑定管理员认证器 ──────────────────────────┐
│ 用认证器 App 扫描二维码，然后输入 6 位动态码。      │
│ [ QR ]   1 2 3 4 5 6     [ 确认并完成初始化 ]     │
│ 二维码 15 分钟内有效；确认前不会启用正式配置。        │
└──────────────────────────────────────────────┘
```

登录页只保留 6 位数字输入，不再出现站点口令或用户名。

## 7. 诊断报告对应关系

| 报告问题 | 本次处理 |
|---|---|
| High 2.1 无口令匿名接管配置 | 删除匿名写设置分支；设置始终要求 TOTP 管理员会话 |
| Medium 3.4 改口令不吊销旧会话 | 会话版本化；OTP 重置/迁移/恢复均递增版本 |
| Medium 3.5 收藏/进度无界匿名写入 | 所有私人写接口要求管理员；公开访客不可达 |
| Medium 3.7 登录无限速 | 登录/绑定/迁移/恢复失败限速 |
| Medium 3.1 setup 换凭据保留旧 token | setup 与 settings 复用统一更新函数 |
| Low 4.3 设置多 key 半写入 | 设置与绑定提交使用 sled batch |
| 首次初始化半配置窗口 | 待绑定记录 + 动态码确认后才提交正式设置 |

未处理项在非目标中列出，后续可单独排期。

## 8. 测试与验收

### 后端

- TOTP RFC 测试向量、时间窗边界、错误格式、重放拒绝、secret/URI 不泄露。
- setup：错误码不提交、正确码提交、二维码仅绑定 Cookie 可见、过期、重启恢复、并发替换拒绝。
- 鉴权矩阵：公开读完整可用；私有读 401；设置/私人写匿名 401；管理员可用。
- 会话：版本匹配、旧版本失效、退出清除、OTP 重置后其它会话失效。
- 迁移：旧口令正确/错误、无口令实例匿名迁移被拒、恢复 token 一次性/过期、旧 password key 删除。
- 限速：失败计数、429、成功清除、不同 IP 隔离。
- OAuth：start/callback 均要求管理员；state 校验保持。
- 现有 list/stream/unlock 测试改为公开读或管理员读两种矩阵。

### 前端

- setup 二维码与 6 位确认流程；错误、过期、重试。
- `/admin` 登录、迁移、恢复、设置、公开开关、OTP 重置。
- 公开浏览器不显示管理员功能；私有实例未登录跳 `/admin`。
- 设置保存后公开开关立即影响路由和 API 行为。

### 验证命令

```bash
cd frontend && npm test && npm run typecheck && npm run build
cd ..
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
cargo test --release --test api_static
```

## 9. 留给实施者的决定

- 具体 Rust TOTP/二维码 crate 及最小 feature 集。
- `admin.rs` 与现有 `web/api.rs` 的模块切分。
- 管理页 SCSS 的细节布局，沿用现有 SetupView 视觉语言。
- 测试辅助函数的重构方式，以覆盖公开/私有两种矩阵。
