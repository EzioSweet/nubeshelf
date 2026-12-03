# one-go

一个自己部署、只给自己用的 OneDrive 在线网盘。单个 Rust 二进制（前端产物已 embed 在内），浏览器里浏览目录、预览图片/文本/PDF、播放音视频（可续播）、收藏、记录最近访问；目录里放一个 `.password` 文件即可锁住该子树。只读，不做上传/删除/改名。

- 后端：Rust + Actix Web + sled（嵌入式 KV，存全部持久状态）
- 前端：SolidJS + Rsbuild + TypeScript + SCSS（CSS Modules），构建产物由 `rust-embed` 打进二进制
- 无配置文件、无环境变量：CLI 只有 `--listen` 与 `--data-dir`，其余设置全部走网页并写入 sled

设计文档见 `docs/superpowers/specs/2026-12-01-onedrive-drive-design.md`。

---

## 1. 准备 Azure 应用注册

one-go 用 Microsoft Graph 的授权码流程读取 OneDrive，需要你自己的一个应用注册（免费，个人/工作账号都能建）。

1. 打开 [Azure 门户 → Microsoft Entra ID → 应用注册](https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade) → **新注册**。
2. **受支持的账户类型** 选其一：
   - 个人版 OneDrive → *仅此组织目录中的账户*（单租户）或 *任何组织目录和个人账户*；
   - 工作/学校账号（含 E5 开发者订阅）→ *仅我的组织目录中的账户*（**单租户**）。
   - one-go 的 `tenant` 字段支持 `organizations`（工作/学校）、`consumers`（个人版）或直接填租户 ID。
3. **重定向 URI**：平台选 **Web**，地址填

   ```
   https://你的域名/api/auth/callback
   ```

   必须与 one-go 实际使用的回调地址逐字节一致（协议、主机、端口、路径）。本地试跑可以先填 `http://127.0.0.1:8080/api/auth/callback`——**初始化向导不校验协议**，`http` 也存得下来；但**设置浮层只接受 `https` 的显式回调地址**（留空则按访问域名推断），所以试跑时存进去的 `http` 地址在设置里只能原样保留，或改成 `https` 地址（改成另一个 `http` 会被拒绝）。正式部署请把它换成公网 `https` 域名。
4. 记下 **应用程序（客户端）ID** → 初始化向导里的 `client_id`。
5. **证书与机密** → **新建客户端机密**，把 **值** 记下来 → `client_secret`。机密只显示一次，离开页面就再也看不到。
6. **API 权限** → 添加权限 → **Microsoft Graph → 委托权限**，只勾这两项：
   - `Files.Read` —— 只读访问用户自己的文件（够用且最小）
   - `offline_access` —— 拿 refresh token，否则每次 access token 过期就要重新登录微软
   不需要 `Files.ReadWrite`：one-go 是只读网盘。
7. 如果用的是工作/学校租户，点 **授予管理员同意**（Grant admin consent）。没有这一步，授权页会报 `AADSTS65001`。个人版（`consumers`）没有这个按钮，跳过。
8. （仅企业/学校租户）**应用注册 → 身份验证 → 高级（可选）** 里 "支持账户类型" 与第 2 步保持一致；`tenant` 填 `organizations` 或该租户 ID 都行。

> E5 开发者订阅需要每 90 天在开发者计划里续期，不续期租户和文件都会被微软清理。one-go 只是浏览前端，不承担数据保管。

## 2. 构建

### 2.1 构建顺序（重要）

**必须先构建前端，再构建/测试后端。**

```bash
cd frontend && npm ci && npm run build && cd ..
cargo build --release
```

原因：`rust-embed` 在 **编译后端 crate 时** 读取 `frontend/dist/`。顺序反了不会报错，只会得到一个页面返回 503（提示"尚未构建前端资源"）的二进制。

同一件事也影响 `cargo test`：`tests/api_static.rs` 需要 `frontend/dist` 里有真实的 `index.html`，所以 **全新克隆的仓库里直接跑 `cargo test` 会失败**（实测 11 个用例返回 503）。先 `cd frontend && npm run build`，再 `cargo test`。

### 2.2 开发模式

```bash
# 终端 1：后端
cargo run -- --listen 127.0.0.1:8080 --data-dir ./data

# 终端 2：前端 dev server（代理 /api → 127.0.0.1:8080）
cd frontend && npm run dev
```

浏览器开 `http://localhost:3000`（Rsbuild 的默认端口）。改前端不用重启后端。

### 2.3 测试

```bash
cd frontend && npm test && npm run typecheck   # 前端：459 个用例
cargo test                                     # 后端：306 个用例（需要先 build 前端）
```

### 2.4 release 校验（发布前跑一次）

```bash
cargo test --release --test api_static
```

默认的 `cargo test` 在 `debug_assertions` 下运行，而 rust-embed 在 debug 构建里是 **从磁盘读 `frontend/dist`**，也就是说普通 `cargo test` 测的不是真正打进二进制的那份字节。`--release` 才会走 embed 路径（`include_bytes!` + 编译期键表），这条命令是发布流程的一部分，不是可选项。

## 3. 运行

```bash
./target/release/one-go --listen 0.0.0.0:8080 --data-dir /data
```

| 参数 | 默认 | 说明 |
|---|---|---|
| `--listen <addr>` | `0.0.0.0:8080` | 监听地址与端口 |
| `--data-dir <dir>` | `./data` | 唯一可写目录，sled 数据在 `<dir>/app.db/` |

没有别的参数，没有配置文件，不读环境变量。站点标题、口令、播放模式、Azure 凭据全部在网页里改，写进 sled。

## 4. 初始化向导

1. 启动后打开首页。**从未配置过**（sled 里还没有 `client_id`）时会被自动送到 `/setup`；已经配置好、但还没拿到微软授权时，会送到**授权引导页** `/authorize`，点 登录 Microsoft 就行。
2. 填表：
   - **回调地址**：默认按当前访问域名推断为 `https://你的域名/api/auth/callback`。**先去 Azure 登记这个地址**（第 1 节第 3 步），再保存。
   - **tenant**：`organizations`（工作/学校/E5）、`consumers`（个人版 OneDrive），或选"自定义"直接填租户 ID。
   - **client_id / client_secret**：Azure 应用注册给的值。
   - **站点标题 / 站点 Logo**：顶栏文字与一个 emoji（或图片地址）。
   - **站点口令**：可选。**公网部署强烈建议设置**——不设口令时任何人都能读你的网盘。
   - **播放模式**：`redirect`（微软直链，服务器零带宽）或 `proxy`（经本服务器转发）。
3. 保存 → 自动建立站点会话 → 点 **登录 Microsoft** → 微软账号授权 → 回到首页，看到文件列表。

`setupRequired` 只表示**从未配置过**（还没有 `client_id`），所以向导是真正的"首次"入口：配置一保存就关闭，之后未授权只会看到 `/authorize`。授权完成之后，所有设置都在导航栏 ⚙ 设置 浮层里改。

### 设置浮层（⚙）

- **站点**：标题、Logo、口令、播放模式。
- **Azure 应用凭据**：tenant、client_id、client_secret、回调地址。
- 顶部有 **已连接 / 未连接** 指示（来自 `/api/config` 的 `authorized`，即 sled 里是否存在 refresh token）和 **重新授权** 按钮（点了就整页跳去微软登录）。
- ⚙ 入口只在文件浏览器页出现。未授权时守卫会把你送到 `/authorize`（授权引导页），那里没有这个浮层——改完凭据直接点面板里的 **重新授权**，或按 `/authorize` 上的按钮登录微软。
- **留空表示保持不变。** 这一点和初始化向导相反：向导是逐字段覆盖写入，留空会清除；设置浮层是"空值 = 不改"。
- **站点口令只能改，不能清除。** 留空保存不会取消口令（后端把空值当作"保持"）。要取消口令只能停服务、删数据目录、重新初始化——那会同时清掉凭据、进度、收藏和最近访问。
- 改动 tenant / client_id / client_secret / 回调地址 会让已保存的授权失效（refresh token 属于签发它的那个应用注册），浮层会在保存前要求勾选确认，保存后点 **重新授权** 重新登录微软即可。
- 改凭据保存后，浮层会停在原地提示你点 **重新授权**（它不会自动刷新配置）。就算你手动刷新，也只会到 `/authorize`，不会再被丢回初始化向导——`setupRequired` 看的是"有没有配置过"，不是"有没有 token"。
- 初始化向导里 **留空会清除**，所以它现在对两个不会回显的字段都要求显式勾选：留空保存会清除已保存的 `client_secret`、会清除已保存的站点口令（后者会让网盘变成任何人可读）。不勾选就拒绝提交。

## 5. Docker

```bash
docker build -t one-go .
docker run -d --name one-go -p 8080:8080 -v onego:/data one-go
```

镜像是三阶段构建（见 `Dockerfile`）：`node:22-alpine` 构建前端 → `rust:slim-bookworm` 构建后端 → `debian:bookworm-slim` 运行。前端产物在 `cargo build --release` **之前** 拷进后端构建阶段，原因同 2.1。

运行时镜像里只有 `/usr/local/bin/one-go` 和 `ca-certificates`；`/data` 是卷，sled 数据在里面。容器以 exec 形式启动，`docker stop` 会发 SIGTERM。

反代 + TLS（certbot 签发）示例：

```yaml
services:
  one-go:
    image: one-go
    restart: unless-stopped
    ports: ["127.0.0.1:8080:8080"]
    volumes: ["onego:/data"]

  nginx:
    image: nginx:alpine
    restart: unless-stopped
    ports: ["80:80", "443:443"]
    volumes:
      - ./nginx.conf:/etc/nginx/conf.d/default.conf:ro
      - /etc/letsencrypt:/etc/letsencrypt:ro
```

## 6. 反向代理

one-go 需要知道"用户实际用的域名和协议"，两件事依赖它：

1. **Cookie 的 `Secure` 标记**：判定为 https 时，会话 Cookie 与解锁 Cookie 都带 `Secure`。
2. **回调地址的推断**：设置里 `redirectUri` 留空时，回调地址按 `X-Forwarded-Proto` 的协议 + `Host` 头拼出来。

所以 TLS 在代理上终止时，必须转发这两个头：

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header Host              $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header X-Real-IP         $remote_addr;
    # 音视频走 proxy 模式时是流式响应，关掉缓冲才不会卡
    proxy_buffering off;
    client_max_body_size 0;
}
```

要点：

- `proxy_set_header Host $host` 不能省。漏了它，`Host` 会变成 `127.0.0.1:8080`，推断出的回调地址和 Azure 里登记的就不一致，微软会拒绝授权。
- `X-Forwarded-Proto` 决定 Cookie 是否带 `Secure`。漏了它，通过 https 访问时 Cookie 会被判为 http 场景，行为不一致。
- 如果不想依赖推断，就在设置浮层里把 **回调地址** 显式填成 `https://你的域名/api/auth/callback`（显式值必须是 https，后端会校验）。
- 大文件下载/播放是流式转发，`proxy_buffering off`（或 Nginx 的 `X-Accel-Buffering: no`）能避免内存堆积与首字节延迟。

## 7. 功能速览

| 功能 | 说明 |
|---|---|
| 目录浏览 | 面包屑、网格/列表切换、文件夹优先排序；单目录最多 2000 项，超出提示"仅显示前 2000 项" |
| 预览 | 图片灯箱（同目录左右切换）、文本（≤1 MiB）、PDF 内嵌 |
| 播放 | 视频浮层播放器、音频底部播放条，支持拖动（Range） |
| 续播 | 播放中每 10 秒及暂停/关闭时上报进度；重开自动续播，卡片显示"已看 xx%"，播完清除 |
| 收藏 | 预览里点心形收藏；导航栏 收藏 浮层列出快照，点击跳到所在目录并打开 |
| 最近访问 | 打开任意预览即记录，同一文件 5 分钟内去重，保留最近 200 条 |
| 下载 | 保留原始文件名（`Content-Disposition: filename*=UTF-8''…`），`# ? ' % 空格 中文 emoji` 都能正确保存 |
| 目录锁 | 目录里放一个 `.password` 文件即锁住该子树，文件内容就是口令；逐层独立解锁，签名 Cookie 记 7 天；`.password` 与所有 `.` 开头的文件在界面里隐藏 |
| 主题 | 全部颜色/圆角/字体收敛在 `frontend/src/styles/theme.scss`，改这一个文件即可换肤；内置深色 + 亮色，切换记在 localStorage |

## 8. 手工验收清单

真实凭据下的端到端验收（部署完成后自己跑一遍）：

1. `(cd frontend && npm run build) && cargo build --release` 通过。
2. 空目录启动：`./target/release/one-go --listen 127.0.0.1:8080 --data-dir /tmp/onego-e2e`。
3. 浏览器打开 → 初始化向导 → 填真实 Azure 凭据 → 保存 → 登录 Microsoft → 看到文件列表。
4. 浏览 / 面包屑 / 排序 / 网格切换；图片灯箱左右切换；视频播放并拖动进度；音频播放条；文本与 PDF 预览。
5. 特殊字符文件（`# ? ' % 空格 中文 emoji`）能打开与下载，下载文件名正确。
6. `.password` 目录：未解锁时 list 返回 `lockedAt` 并弹窗；口令正确进入；直接访问深层 URL 仍被拦；解锁 Cookie 过期后重新要求口令。
7. 进度：播放中途关闭再开 → 续播；列表显示"已看 xx%"；收藏/取消收藏；最近访问列出刚看过的文件。
8. 设置：改站点标题（顶栏立刻变）；切换 `streamMode` 为 `proxy` 后视频仍可播；改动凭据触发重新授权流程（保存前有确认勾选，保存后 `authorized` 变未连接）。
9. Docker：`docker build -t one-go . && docker run -p 8080:8080 -v onego:/data one-go` → 重复 3–8 的关键项。

## 9. 已知限制

- **播放格式取决于浏览器**：mp4(H.264/AAC)/webm/mp3/flac 等浏览器原生支持的能播；mkv、HEVC、DTS 等能否播看浏览器。不做转码，这是明确取舍。
- **直链模式的过期**：`redirect` 模式用的是微软约 1 小时时效的下载直链。正常一集视频内拖动不受影响，超长播放后再拖可能 403。`proxy` 模式每次请求重新解析直链，无此问题。
- **sled 仍是 beta（0.34）**：它同时存着凭据与会话密钥。数据异常时删 `data/app.db/` 重建，意味着要重新授权、所有旧会话失效（进度/收藏丢了无妨，凭据要重填）。
- **首次初始化的暴露窗口**：初始化完成前，向导与 `/api/auth/*` 不设防——先访问到实例的人可以抢先设置口令、把实例授权成他自己的微软账号。先在可信网络里完成初始化（或向导第一步先设站点口令），再暴露公网。
- **站点口令不能清除**：设置里留空 = 保持不变，不是取消口令。要取消只能删数据目录重来（见第 4 节）。
- **地址栏 hash 里出现裸 `%` 会让前端崩**：`@solidjs/router` 会对 `location.hash` 跑 `decodeURIComponent`，一个不合法的百分号序列（例如手输 `https://站点/#50%`）会抛 `URIError`，整页白屏，需要重新加载。路径与查询串已在入口处规范化修复，**hash 没有**（重写 hash 会破坏真正设置它的东西）。正常浏览不会碰到；自己往地址栏 hash 里塞裸 `%` 会。
- **回调地址只能替换，不能改回"留空推断"。** 一旦存了显式地址，设置里清空再保存不会把它抹掉（空值 = 保持不变）。要改回按域名推断，就把推断出来的那个地址原样填回去（面板的提示里就写着它）。
- **只读**：没有上传、删除、改名、移动，也没有多账户、分享链接、WebDAV、全局搜索、Office 文档预览、视频转码与外挂字幕。
- **收藏/最近访问存的是快照**：OneDrive 端改名或移动后，旧记录点进去会 404（v1 不做追更）。
- **单实例**：sled 独占数据目录，同一目录不能起两个进程。
