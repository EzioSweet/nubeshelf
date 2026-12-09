# nubeshelf：单 OneDrive 个人在线网盘 — 设计文档

日期：2026-12-01
状态：待审批

## 1. 背景与意图

用户想要一个自己部署、只给自己用的 OneDrive 在线网盘，灵感来自早期的 OneIndex：

- 浏览器里按目录浏览 OneDrive 文件；
- 图片、音视频直接在网页里预览/播放，可拖动进度；
- 文件夹里放一个 `.password` 文件即可锁住该文件夹；
- 界面风格完全按自己的口味定制；
- 代码完全自己掌控，不依赖 alist 这类通用网盘程序。

这是一个个人工具，不是一个产品：不需要多用户、多存储、生态兼容。它要简单到一个人能完整读懂和维护，同时把"界面的自由度"放在第一位。

## 2. 目标 / 非目标 / 反目标

### 目标（v1）

1. 单个 OneDrive 账户（Microsoft Graph API），凭据在初始化向导里填写，多账户不支持。
2. 目录浏览：面包屑、文件夹优先排序、网格/列表视图切换。
3. 文件预览：图片灯箱（可上一张/下一张）、文本文件、PDF（浏览器内嵌）。
4. 音视频播放：视频浮层播放器、音频底部播放条，支持拖动进度（Range）。
5. 记忆类功能：播放进度（续播 + 卡片进度条）、收藏夹、最近访问；存于内嵌 KV 存储 sled（见 6.8）。
6. 文件下载（保留原始文件名）。
7. 权限：
   - 站点级访问口令（初始化向导/设置中设置，可留空关闭）；
   - 文件夹级 `.password` 保护，输入口令后该文件夹子树解锁（签名 Cookie 记住 7 天）。
8. 界面完全定制：站点标题/Logo 可配置；颜色、圆角、字体等由 CSS 变量（design tokens）统一控制，改主题 = 改一个 CSS 文件。
9. 部署简单：单个 Rust 二进制（前端产物 embed 在内），另提供 Dockerfile；无外部数据库、无外部缓存，本地状态用嵌入式 sled。
10. 首次启动零配置：没有配置文件，启动参数只有监听地址与数据目录；打开网页完成初始化向导（Azure 凭据、站点标题、口令、播放链路等）并登录 Microsoft。

### 非目标（v1 明确不做）

- 上传、重命名、删除、移动（Graph 权限仅 `Files.Read`，只读）。
- 多账户、多用户、用户注册、分享链接、WebDAV。
- 视频转码、外挂字幕（浏览器能原生播的格式才能播，见第 9 节风险）。
- 文件夹打包下载、全局搜索（搜索列入 v1.1 候选）。
- README 渲染、Office 文档在线预览。

### 反目标（即使"能实现"也不做）

- 变成通用网盘聚合器（存储驱动抽象层）；
- 复杂的权限矩阵（角色、ACL）；
- 引入需要独立运维的外部数据库或队列。

## 3. 约束

- 后端：Rust + Actix Web（用户指定）。
- 前后端分离：SolidJS + Rsbuild + TypeScript + SCSS（CSS Modules）；构建产物通过 `rust-embed` 嵌入二进制。
- 单人使用，单实例部署；不需要分布式、不需要水平扩展。
- Microsoft Graph API（旧的 live.com API 已废弃），OAuth2 授权码流程获取 refresh token。
- 无配置文件：运行参数只有 CLI（`--listen`、`--data-dir`）；所有应用设置存 sled、通过网页设置页修改。
- 运行时只允许一个可写目录 `data/`（sled 数据目录 `data/app.db/`，所有持久状态都在里面）。

## 4. 方案选择

讨论过三种建法：

- **A. OneIndex 式服务端渲染**：Go + 模板，改界面 = 改模板 + CSS。代码最少，但整页刷新的交互做不出浮层预览、缩略图墙的现代感。
- **B. 前后端分离 + 单二进制（采纳）**：后端提供 JSON API，前端独立 SPA 工程，构建产物 embed 进二进制。界面自由度最大，部署仍是一个文件。用户进一步指定后端为 **Rust + Actix Web**、前端为 **SolidJS + Rsbuild + SCSS/CSS Modules**（替代原提议的 Go + Vue 3）。
- **C. Next.js 全栈**：一个 TypeScript 工程，但部署带 Node 运行时，媒体代理不如 Rust 干净，与"简单、掌控"的方向相悖。

选择 B，原因：UI 定制是核心诉求（SPA 最能发挥）；Rust 静态二进制部署简单、流式代理性能好；`.password` 等逻辑与 OneIndex 一致、实现很薄。

**横切决策——播放链路**：做成设置项 `stream_mode`（向导/设置页写入 sled）：

- `redirect`（默认）：服务端仅签发微软短时效下载直链（`@microsoft.graph.downloadUrl`，约 1 小时有效），浏览器直接从微软 CDN 拉流，服务器零带宽；
- `proxy`：音视频流经服务器转发（透传 Range）。部署在海外 VPS、观看端在国内时通常更快更稳，代价是服务器流量。

两种模式共用同一套 API，切换只改设置项，前端无感知。

## 5. 总体架构

```
浏览器 (SolidJS SPA)
   │  JSON API / 直链跳转 / 流
   ▼
Actix Web (单二进制, 前端产物 embed)
   ├── 会话与解锁校验（HMAC 签名 Cookie）
   ├── Graph 客户端（reqwest）
   ├── 内存缓存（moka，TTL）
   ├── 本地状态（sled：Azure 凭据、refresh token、站点口令与会话密钥、进度/收藏/最近）
   └── data/：app.db/（sled）
   │  HTTPS
   ▼
Microsoft Graph API → OneDrive
```

- 渲染与逻辑全部同源，无 CORS 问题；开发期 Rsbuild dev server 代理 `/api` → `127.0.0.1:8080`。
- 无外部数据库、无配置文件；内嵌 sled 统一存放全部持久状态（应用设置、Azure 凭据、微软 refresh token、站点口令与会话密钥、播放进度、收藏、最近访问）；运行参数只有 CLI 的监听地址与数据目录。列表/直链等缓存仍只在内存，丢了即重建。

## 6. 后端设计

### 6.1 目录结构

```
nubeshelf/
├── Cargo.toml
├── src/
│   ├── main.rs        # 启动、CLI 参数、embed 服务
│   ├── cli.rs         # --listen / --data-dir / --help
│   ├── state.rs       # AppState：settings、graph、caches、store
│   ├── graph/
│   │   ├── mod.rs     # GraphClient 封装
│   │   ├── auth.rs    # token 刷新与持久化
│   │   └── items.rs   # 列表、单文件、downloadUrl、缩略图
│   ├── web/
│   │   ├── api.rs     # /api/* 路由
│   │   ├── guard.rs   # 站点会话 + 目录锁校验
│   │   └── static.rs  # rust-embed + SPA fallback
│   ├── cache.rs
│   ├── store.rs       # sled：设置、凭据、进度、收藏、最近
│   └── util.rs        # 路径规范化、HMAC、Cookie 编解码
├── frontend/          # SolidJS + Rsbuild + TS + SCSS
├── docs/superpowers/specs/
├── Dockerfile
└── README.md
```

### 6.2 启动参数与设置存储（无配置文件）

启动参数只有这些：

| 参数 | 默认 | 说明 |
|---|---|---|
| `--listen <addr>` | `0.0.0.0:8080` | 监听地址与端口 |
| `--data-dir <dir>` | `./data` | 唯一可写目录（sled 数据） |
| `--help` / `--version` | | |

其余全部是应用设置，存在 sled 的 `meta:*` 里，通过网页修改（首次为 `/setup` 向导，之后为设置浮层）：

| 设置 | 默认 | 说明 |
|---|---|---|
| 站点标题 | `我的网盘` | 顶栏文字，可随时改 |
| 站点口令 | 空 | 空 = 不设口令（公网部署强烈建议设置） |
| `stream_mode` | `redirect` | `redirect` / `proxy` |
| Azure tenant | `organizations` | `organizations`（工作/学校，含 E5 开发者）\| `consumers`（个人版）\| 租户 ID |
| client_id / client_secret | 空 | Azure 应用注册提供 |
| redirect_uri | 空 | 留空则按访问域名推断为 `<origin>/api/auth/callback` |

没有 config.toml、没有环境变量覆盖：Docker 部署通过命令行参数指向 `/data` 卷即可。

### 6.3 首次启动与 Microsoft Graph 集成

- **初始化向导（首次启动）**：
  - 无 `meta:refresh_token` 时，访问任何页面都被引导到 `/setup`；
  - 表单：tenant（默认 `organizations`；个人版填 `consumers`，也可直接填租户 ID）、client_id、client_secret、回调地址（按访问域名推断为 `<origin>/api/auth/callback`，可编辑，并提示先到 Azure 应用注册登记）、站点标题（默认"我的网盘"）、站点口令（可选，留空则不设）、stream_mode（`redirect`/`proxy`，默认 `redirect`）；
  - 提交 `POST /api/setup` → 全部设置写入 sled → 自动建立站点会话 → 显示"使用 Microsoft 账号登录"按钮；
  - 初始化完成（存在 `meta:refresh_token`）后向导关闭；之后在设置浮层里修改（站点标题/口令/stream_mode/凭据，改凭据后需重新授权）。
- **授权**：OAuth2 授权码流程，全程在浏览器里完成——sled 单进程独占，server 自己写库，不再需要 CLI 子进程。Scopes：`Files.Read offline_access`。
  - `GET /api/auth/start`：生成随机 state 写入短期 HttpOnly Cookie，302 到微软授权页；
  - `GET /api/auth/callback`：校验 state，用 code 换 refresh token，写入 sled 的 `meta:refresh_token`，302 回首页；
  - 回调地址（sled 中保存的 `meta:azure_redirect_uri`，默认按访问域名推断）必须在 Azure 应用注册里登记；
  - 设置了 `site_password` 时，`/api/auth/start` 要求已登录会话；未设口令的实例上该端点不设防，公网暴露前务必先设口令（见第 9 节）；
  - 无有效 token 时前端显示授权引导页（`/api/config` 返回 `authorized: false`）。
- **Token 管理**：access token 存内存，过期前 5 分钟用 refresh token 刷新；微软刷新会轮换 refresh token，每次将新值写回 sled；并发刷新用互斥锁串行化。
- **路径寻址**：统一用 Graph 的 path 语法 `{drive}/root:/{path}:/…`，路径段做 percent-encoding；文件名中特殊字符（`#`、`?`、`'`）必须编码。
- **路径规范化**：URL 路径逐段 percent-decode，拒绝 `.`/`..`/空段；Unicode NFC；统一转小写（OneDrive 路径大小写不敏感）；统一以 `/` 开头、无尾部 `/`（根为 `/`）。规范化后的形式是解锁 Cookie、缓存键、锁校验的唯一形式；发给 Graph 前再逐段 percent-encode。界面展示名始终用 Graph 返回的原始大小写。
- **列表**：`GET /root:/{dir}:/children?$select=id,name,size,folder,file,image,video,audio,lastModifiedDateTime`，跟随 `@odata.nextLink`（Graph 单页默认 200），单文件夹最多取 2000 项；超出时响应带 `truncated: true`，界面提示"仅显示前 2000 项"。Graph 不支持可靠的 `$orderby`，由服务端排序：文件夹优先，再按名称不区分大小写。
- **下载直链**：`GET /root:/{path}:/?$select=@microsoft.graph.downloadUrl,size`，按路径缓存 45 分钟（短于 1 小时有效期）。
- **缩略图**：`GET /root:/{path}:/thumbnails`，302 到返回体中合适尺寸的预签名 URL；JSON 结果缓存 30 分钟。
- **错误映射**：Graph 401 → 触发一次刷新重试；刷新失败 → 500 且前端提示重新授权；404 → 前端 404；429/5xx → 502 并透传信息。

### 6.4 API 设计

所有 `/api/*` 除 `config`、`setup`（仅初始化完成前）、`login`、`auth/*`、`health` 外都需要站点会话（若 `site_password` 非空）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/config` | 站点标题、`siteAuthRequired`、`authorized`、`setupRequired` 及向导预填（tenant/clientId/redirectUri/hasClientSecret/siteTitle/streamMode，不回传密钥）（无需鉴权） |
| POST | `/api/setup` | 首次初始化：`{tenant, clientId, clientSecret, redirectUri, siteTitle, sitePassword?, streamMode}` → 全部写入 sled 并建立会话；仅初始化完成前或已登录会话可用 |
| GET | `/api/settings` | 已登录：读取当前设置（不含 client_secret） |
| PUT | `/api/settings` | 已登录：修改站点标题/口令/stream_mode/Azure 凭据（未提供的字段保持不变；改凭据后需重新授权） |
| POST | `/api/login` | `{password}` → 设置签名会话 Cookie（7 天） |
| POST | `/api/logout` | 清除会话 |
| GET | `/api/me` | `{authenticated, siteAuthRequired}` |
| GET | `/api/auth/start` | 302 到微软授权页（随机 state 写入 10 分钟 HttpOnly Cookie） |
| GET | `/api/auth/callback` | 校验 state，用 code 换 refresh token 写入 sled，302 回首页 |
| GET | `/api/list?path=/` | 目录列表；若目标路径上存在未解锁的 `.password` 祖先 → `{locked: true, lockedAt: "<最近的未解锁加锁祖先路径>"}`，不返回子项；响应含 `truncated` 标记；媒体文件批量附带 `progress`（来自 sled） |
| POST | `/api/unlock` | `{path, password}`（path 用 `lockedAt`，服务端也会自行解析最近的加锁祖先）→ 比对 `.password` 内容，成功则把该路径写入签名解锁 Cookie，失败 403 |
| GET | `/api/stream?path=/a/b.mp4` | 音视频播放与图片：按 `stream_mode` 302 直链或代理流（透传 Range） |
| GET | `/api/stream?path=…&download=1` | 下载：强制代理并设置 `Content-Disposition: attachment`（UTF-8 文件名），保证保存名正确 |
| GET | `/api/preview?path=…` | PDF 等内嵌预览：始终代理，按扩展名强制 `Content-Type` 与 `Content-Disposition: inline` |
| GET | `/api/raw?path=…` | 文本预览：代理返回内容，`text/plain; charset=utf-8`，上限 1 MiB |
| GET | `/api/thumb?path=…` | 302 到缩略图预签名 URL（按路径鉴权，不能用 id，保证锁校验） |
| GET | `/api/progress?itemId=…` | 单个文件的播放进度 |
| PUT | `/api/progress` | `{itemId, positionMs, durationMs}` → 写入播放进度（前端每 10 秒及暂停/关闭时上报；播完清除） |
| GET | `/api/favorites` | 收藏列表（快照，倒序） |
| POST | `/api/favorites` | `{itemId, name, path, type}` → 添加收藏（幂等） |
| DELETE | `/api/favorites?itemId=…` | 取消收藏 |
| GET | `/api/recent` | 最近访问（最多 200 条，倒序） |
| POST | `/api/recent` | `{itemId, name, path, type}` → 记录一次访问 |
| GET | `/api/health` | 存活探针（无需鉴权） |

统一错误体：`{"error": {"code": "unauthorized|locked|not_found|upstream|internal", "message": "..."}}`。

### 6.5 鉴权与 `.password` 目录锁

- **站点会话**：口令来源为 sled 的 `meta:site_password`（初始化向导或设置中设置）；为空则站点不设口令。非空时，登录成功后设置 Cookie `session=<payload>.<hmac>`，HttpOnly、SameSite=Lax、HTTPS 时 Secure，7 天过期。payload 为 `{"exp": <时间戳>}`；会话/解锁 Cookie 的 HMAC 密钥在首次启动时随机生成，存于 sled 的 `meta:session_secret`，删库即轮换。
- **目录锁**（与 OneIndex 语义一致：目录下存在名为 `.password` 的文件即上锁，文件内容即口令，比对时去掉尾部换行）：
  - **锁的粒度是子树，且逐层独立**：访问任何受保护路径（list / stream / download / preview / raw / thumb）都要求该路径上每一个含 `.password` 的祖先目录都在解锁列表里；父目录解锁不会顺带解锁子目录自己的锁——每个 `.password` 都要输入对应口令。
  - 列目录（或深链进入任意路径）时，若路径上有未解锁的加锁祖先 → 返回 `{locked: true, lockedAt: "<最近的未解锁加锁祖先路径>"}`，不返回子项；前端据 `lockedAt` 弹出口令浮层并指明是哪个文件夹，解锁成功后重试原请求。
  - 锁校验在缓存查询之前执行；每个目录"是否含 `.password`"用内存缓存（TTL 5 分钟），避免热路径反复打 Graph。
  - 解锁 Cookie `unlocked` 为 HMAC 签名的规范化路径数组，7 天有效；鉴权规则：路径上每个加锁祖先都恰好出现在解锁数组中。
  - 不预先探测子文件夹是否加锁（每个子项都多打一次 Graph，成本不划算）；进入时懒发现，结果进缓存。
  - `.password` 及所有以 `.` 开头的文件在界面中始终隐藏。
  - 口令错误只返回 403，不做限速（单人使用，部署环境可信）。

### 6.6 缓存

| 内容 | TTL | 说明 |
|---|---|---|
| 目录列表 | 60 秒 | 按规范化路径 |
| 下载直链 | 45 分钟 | 必须短于 Graph 的 1 小时 |
| 缩略图 JSON | 30 分钟 | |
| 祖先锁检测 | 5 分钟 | 按目录路径 |

缓存只存内存（moka），重启即失效，无需持久化。

### 6.7 流式代理（proxy 模式）

- 透传请求的 `Range` 头，转发 Graph 直链请求（直链本身免鉴权）；
- 回传 `206/200`、`Content-Range`、`Content-Length`、`Accept-Ranges`、`Content-Type`；
- 响应体以字节流转发，不整块缓冲进内存；
- `download=1` 时附加 `Content-Disposition: attachment; filename*=UTF-8''…`；`/api/preview` 则强制 `Content-Disposition: inline` 并按扩展名覆盖 `Content-Type`；
- redirect 模式的响应头完全由微软决定、无法覆盖，因此 PDF/文本预览固定走代理；`stream_mode` 只影响音视频播放与普通下载。

### 6.8 本地状态存储（sled）

- 内嵌 `sled`（纯 Rust、无 C 依赖），数据目录 `data/app.db/`；server 进程独占打开，不引入外部服务，也没有第二个进程写库（授权流程走 HTTP，见 6.3）。
- 键空间：
  - `meta:site_title` → 站点标题；
  - `meta:site_password` → 站点口令（可空，空 = 不设口令）；
  - `meta:stream_mode` → `redirect` / `proxy`；
  - `meta:azure_tenant` / `meta:azure_client_id` / `meta:azure_client_secret` / `meta:azure_redirect_uri` → 向导/设置写入的 Azure 应用凭据；
  - `meta:refresh_token` → 微软 refresh token（轮换后立即回写）；
  - `meta:session_secret` → 会话/解锁 Cookie 的 HMAC 密钥，首次启动随机生成；
  - `progress:<id>` → `{positionMs, durationMs, updatedAt}`；
  - `fav:<id>` → `{name, path, type, addedAt}`；
  - `recent:<id>` → `{name, path, type, openedAt}`，写入时裁剪只保留最近 200 条。
- 进度/收藏/最近访问的 `id` 是 OneDrive item id（重命名/移动后不变），路径仅作展示与跳转。
- 写入非关键：落盘交给 sled 的批量 flush；丢弃进度/收藏/最近访问不影响核心功能（删库即重建）。但删库会同时清掉凭据与会话密钥：需要重新授权，所有会话失效。
- 收藏/最近访问存快照（名称、路径），OneDrive 端文件改名/移动后可能失效，点击 404 即可（v1 不做追更）。
- 明文存储：依赖数据目录权限保护，不额外加密。
- 选型说明：用 sled 而非 SQLite/JSON——纯 Rust 无 C 依赖、KV 模型贴合"按 id 存小对象"、播放进度的频繁写入不必整文件重写；接受其 beta 属性（见第 9 节）。

## 7. 前端设计

### 7.1 技术

- SolidJS + Rsbuild + TypeScript + @solidjs/router + createStore；样式用 SCSS + CSS Modules（组件级 `*.module.scss`），细粒度响应式适合文件浏览这类高频更新的列表界面；
- 视频播放器：西瓜播放器 xgplayer（可换肤、插件化）；音频：自定义 HTML5 `<audio>` 控制条（与视频共用同一套视觉）；
- 图标：lucide-solid。

### 7.2 路由与页面

- `/setup`：首次初始化向导（Azure 凭据 + 站点口令 → 登录 Microsoft），仅 `setupRequired` 时可达；
- `/login`：站点口令页（仅在 `siteAuthRequired` 时可达）；
- 设置浮层（已登录后任意页面可开）：站点标题、站点口令、stream_mode、Azure 凭据与重新授权；
- `/:path(.*)*`：文件浏览器，路径即 URL（可收藏、可刷新）；
- 预览不换页：浮层组件，`?preview=<文件路径>` 同步到 query（可刷新恢复）。
- 访问 `/` 的状态机：`setupRequired` → `/setup`；需要站点口令且未登录 → `/login`；未授权 → 授权引导页；否则进入文件浏览器。

### 7.3 界面结构

```
┌──────────────────────────────────────────────┐
│ Logo/站点名  [面包屑 / 相册 / 视频 …]  ♥收藏 ⏱最近 ⚙设置 │
├──────────────────────────────────────────────┤
│ [网格|列表] 排序: 名称▾            搜索v1.1…  │
│ ┌──────┐ ┌──────┐ ┌──────┐                  │
│ │缩略图 │ │ 📁   │ │ ▶ 视频 │   文件卡片      │
│ │文件名 │ │ 文件夹│ │ 文件名 │                │
│ │▓▓░░░░ │ │       │ │ 已看45%│   媒体进度      │
│ └──────┘ └──────┘ └──────┘                  │
├──────────────────────────────────────────────┤
│ 音频播放条（播放时出现在底部）                  │
└──────────────────────────────────────────────┘
```

- 文件夹点击进入；若接口返回 `locked`（包括深链/刷新/前进后退落在锁子树内的情况）→ 按 `lockedAt` 弹出口令浮层并标出文件夹名，解锁成功后自动重试原请求。
- 文件卡片按类型给图标/缩略图（图片与视频取 `/api/thumb`），悬停出现操作：播放/预览、下载。
- 预览浮层：图片灯箱支持左右切换（同目录图片序列，经 `/api/stream`）；视频/音频浮层播放器（经 `/api/stream`）；文本经 `/api/raw`、PDF 经 `/api/preview` 内嵌。
- 列表 `truncated` 为真时，顶部显示一条"仅显示前 2000 项"的提示。
- 导航栏有"收藏""最近"两个入口：浮层列表展示快照，点击跳转到所在目录并打开预览。
- 有播放进度的媒体卡片在缩略图底部显示进度条与"已看 xx%"（列表接口批量带回）。
- 播放器打开时从保存位置续播；播放中每 10 秒及暂停/关闭时上报进度，播完清除。
- 打开任意预览（含播放）时上报最近访问，同一文件 5 分钟内去重。

首次设置页（`/setup`）：

```
┌─ 初始化 —— 连接到你的 OneDrive ────────────────────┐
│ 回调地址（先到 Azure 应用注册登记）：                 │
│   https://drive.example.com/api/auth/callback       │
│ tenant [organizations ▾]                            │
│ client_id [__________________]                      │
│ client_secret [______________]                      │
│ 站点标题 [我的网盘____]  播放模式 [redirect ▾]       │
│ 站点口令（可选）[____________]                       │
│                          [ 保存，登录 Microsoft ]     │
└─────────────────────────────────────────────────────┘
```

- 保存成功后自动建立会话并进入授权页；授权回调后直接落到文件浏览器。
- 初始化完成前，文件浏览相关页面一律重定向到 `/setup`。
- 所有设置之后都能在设置浮层里修改；凭据字段留空表示保持不变，保存后可跳到"重新授权"。

### 7.4 主题定制

- 全部颜色、字体、圆角、阴影收敛为 CSS 变量（design tokens），
  `frontend/src/styles/theme.scss` 是唯一改主题的地方：`--bg`、`--surface`、`--text`、`--muted`、`--accent`、`--radius`、`--font-*`…
- 组件样式通过 CSS Modules（`*.module.scss`）引用这些变量；默认深色，亮色主题以 `[data-theme="light"]` 覆盖同一组变量；切换状态存 localStorage。
- xgplayer 自带皮肤用 SCSS 覆盖为同一套 tokens，不另起一套视觉。
- 站点标题等设置通过 `/api/config` 下发（来自 sled）。
- 成品默认是什么视觉风格，实现阶段先出 2-3 版配色/布局给用户挑，再定稿。

### 7.5 前端工程

```
frontend/src/
├── api/            # fetch 封装、401 跳登录
├── stores/         # auth、browser（cwd、items、排序）、favorites/recent/progress
├── views/          # LoginView、BrowserView
├── components/     # FileCard、FileList、Breadcrumb、DevModal、Viewer/（各配 *.module.scss）
├── styles/theme.scss   # design tokens（全局唯一主题入口）
└── router.ts
```

## 8. 构建与部署

- 开发：`cargo run -- --listen 127.0.0.1:8080`（后端）+ `npm run dev`（Rsbuild dev server，代理 /api）。
- 生产：`npm run build` → `cargo build --release`（`rust-embed` 读入 `frontend/dist`）→ 单二进制 `nubeshelf`，运行 `nubeshelf --listen 0.0.0.0:8080 --data-dir /data`。
  若 `dist` 不存在，二进制正常启动但页面返回 503 并提示先构建前端。
- Dockerfile 多阶段：node 构建前端 → rust 构建后端 → 精简运行时镜像（debian-slim 或 distroless），暴露 8080，`/data` 为卷；`docker run -p 8080:8080 -v nubeshelf:/data nubeshelf`。
- README 提供：Azure 应用注册步骤（含回调地址）、初始化向导说明（启动 → 打开页面 → 设置 → 登录 Microsoft）、Docker 与反代示例。

## 9. 风险与已知限制

- **播放格式取决于浏览器**：mp4(H.264/AAC)/webm/mp3/flac 等可直接播；mkv、HEVC、DTS 等能否播看浏览器。不做转码是明确取舍。
- **直链模式与长视频**：下载直链约 1 小时过期；正常一集视频内拖动不受影响，超长播放后再拖动可能 403。`proxy` 模式无此问题（每次请求重新解析直链）。
- **网络路径**：观看端在国内、直链到微软慢时，切 `proxy` 并把服务器放在线路好的区域。
- **Graph 限流**：单用户正常使用远低于阈值；429 时透传错误。
- **账号与数据**：文件所有权与可用性完全取决于微软账号状态，本应用不承担。
- **E5/企业账号与个人账号差异**：工作/学校账号（含 E5 开发者订阅）用 `organizations` 或租户 ID，个人版用 `consumers`；E5 开发者订阅需每 90 天在开发者计划里续期，不续期租户与文件会被清理——本应用只是浏览前端，不承担数据保管。
- **sled 仍是 beta（0.34）**：它同时存着凭据与会话密钥，数据异常时删 `data/app.db/` 重建意味着需要重新授权、旧会话全部失效（进度/收藏丢失无妨）。
- **首次初始化的暴露面**：初始化完成前，向导与 `/api/auth/*` 不设防，先访问到实例的人可以抢先设置口令并把实例授权成自己的微软账号。先在可信网络内完成初始化（或向导第一步先设口令），再暴露公网。

## 10. 测试策略

- Rust 单元测试：路径规范化（大小写、NFC、拒绝 `..`）、HMAC 签名/校验、锁规则（每个加锁祖先独立解锁、最近加锁祖先解析）、Cookie 编解码、CLI 参数解析、sled 状态层（设置/凭据/密钥读写、进度/收藏/最近增删查、收藏幂等、最近裁剪 200 条）。
- Rust 集成测试：actix test + mock Graph（wiremock），覆盖 `/api/setup` 与 `/api/settings`（仅初始化前/已登录可用、设置落 sled、读取不回传密钥、未提供字段保持不变）、`/api/auth/start|callback`（state 校验、code 交换、token 落 sled）、list/`lockedAt`/unlock/stream（proxy Range）/download/preview 强制响应头/`truncated` 标记/progress/favorites/recent 接口/鉴权中间件（含祖先锁对全部读端点的拦截）。
- 前端：单测（Rstest/Vitest，实现时定）覆盖 store 与路径工具；播放器等视觉组件以手测为主。
- 手工验收清单：真实 OneDrive 授权、浏览、四种预览、拖动进度、.password 解锁/过期、两种 stream_mode、Docker 部署。

## 11. 留给实现者的决定

- 具体视觉稿（实现阶段出 2-3 版与用户确认）；
- 代码组织细节、错误文案、加载态与骨架屏样式；
- 缓存参数微调；缩略图尺寸档位；
- 进度上报节奏、收藏/最近的交互形态（浮层 vs 独立页面）、sled flush 参数；
- 首次设置向导与设置浮层的表单细节（校验规则、凭据留空 = 不改）；重新授权入口的位置；
- 是否需要 `lastModifiedDateTime`/大小排序 UI（倾向于有，成本低）；
- v1.1 候选：全局搜索、按住 shift 多选下载。

## 12. 待用户确认

1. **部署环境**（国内/海外 VPS？NAS？带宽？）——决定 `stream_mode` 默认值与 Docker 示例。
