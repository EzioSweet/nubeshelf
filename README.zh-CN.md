# NubeShelf

[English](README.md) | **简体中文**

一个自己部署、只给自己用的 OneDrive 在线网盘。单个 Rust 二进制（前端产物已 embed 在内），浏览器里浏览目录、预览图片/文本/PDF、播放音视频（可续播）、收藏、记录最近访问；管理员在 `/admin` 把目录列入保护清单并设一个统一口令，即可锁住这些子树（输一次口令、7 天内全部打开）。只读，不做上传/删除/改名。

访问模型：**默认公开完整只读**——任何人都能浏览、预览、播放和下载；管理员用认证器 App 的 6 位动态码（TOTP）登录 `/admin`，在那里可以关闭公开访问、改设置、重置认证器。没有站点口令，也没有用户名、密码或用户表。

- 后端：Rust + Actix Web + sled（嵌入式 KV，存全部持久状态）
- 前端：Yew（Rust/WASM）+ Trunk + stylist，构建产物由 `rust-embed` 打进二进制
- 无配置文件、设置不读环境变量：CLI 只有 `--listen` 与 `--data-dir`（外加一个仅限本机的 `admin recovery` 维护子命令），其余设置全部走网页并写入 sled。唯一例外是日志级别可用 `RUST_LOG` 调整（默认输出本站与访问日志到 stderr，无需设置即可开箱看到启动与请求日志；`RUST_LOG=warn` 可收窄，`=debug` 可放宽到依赖库）

设计文档见 `docs/superpowers/specs/2026-12-01-onedrive-drive-design.md`；管理员 TOTP 与公开只读访问见 `docs/superpowers/specs/2026-12-08-admin-totp-design.md`。

---

## 1. 准备 Azure 应用注册

NubeShelf 用 Microsoft Graph 的授权码流程读取 OneDrive，需要你自己的一个应用注册（免费，个人/工作账号都能建）。

1. 打开 [Azure 门户 → Microsoft Entra ID → 应用注册](https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade) → **新注册**。
2. **受支持的账户类型** 选其一：
   - 个人版 OneDrive → *仅此组织目录中的账户*（单租户）或 *任何组织目录和个人账户*；
   - 工作/学校账号（含 E5 开发者订阅）→ *仅我的组织目录中的账户*（**单租户**）。
   - nubeshelf 的 `tenant` 字段支持 `organizations`（工作/学校）、`consumers`（个人版）或直接填租户 ID。
3. **重定向 URI**：平台选 **Web**，地址填

   ```
   https://你的域名/api/auth/callback
   ```

   必须与 nubeshelf 实际使用的回调地址逐字节一致（协议、主机、端口、路径）。**显式填写的回调地址通常必须是 `https`**；本地开发可以直接使用 `http://localhost:8080/api/auth/callback` 或 `http://127.0.0.1:8080/api/auth/callback`，初始化向导和 `/admin` 都会接受。其他 `http` 地址仍会被拒绝，IPv6 loopback `http://[::1]:...` 也不支持。也可以清空此字段，让后端按访问域名和 `X-Forwarded-Proto` 推断；正式部署请填公网 `https` 域名。
4. 记下 **应用程序（客户端）ID** → 初始化向导里的 `client_id`。
5. **证书与机密** → **新建客户端机密**，把 **值** 记下来 → `client_secret`。机密只显示一次，离开页面就再也看不到。
6. **API 权限** → 添加权限 → **Microsoft Graph → 委托权限**，只勾这两项：
   - `Files.Read` —— 只读访问用户自己的文件（够用且最小）
   - `offline_access` —— 拿 refresh token，否则每次 access token 过期就要重新登录微软
   不需要 `Files.ReadWrite`：nubeshelf 是只读网盘。
7. 如果用的是工作/学校租户，点 **授予管理员同意**（Grant admin consent）。没有这一步，授权页会报 `AADSTS65001`。个人版（`consumers`）没有这个按钮，跳过。
8. （仅企业/学校租户）**应用注册 → 身份验证 → 高级（可选）** 里 "支持账户类型" 与第 2 步保持一致；`tenant` 填 `organizations` 或该租户 ID 都行。

> E5 开发者订阅需要每 90 天在开发者计划里续期，不续期租户和文件都会被微软清理。nubeshelf 只是浏览前端，不承担数据保管。

## 2. 构建

### 2.1 构建顺序（重要）

**必须先构建前端，再构建/测试后端。**

注意 **MSRV 与完整构建工具链不是一回事**：

- **前后端 MSRV 都是 1.92、edition 都是 2024**（根目录与 `frontend/` 的 `Cargo.toml` 的 `rust-version` / `edition`）。只构建后端时 1.92 即可，更旧的工具链会在编译时报一个看不出原因的错；依赖也是按 1.92 解析的（`cargo +1.92 update` 只会锁 1.92 兼容的版本）。
- **完整构建（前端 + 后端）用 Rust 1.99.1**：本仓库锁定用 1.99.1 工具链 + Trunk 0.22.2 构建前端，Docker 前端阶段也是这个版本（后端的 MSRV 则由 Docker 后端阶段精确钉住的 `rust:1.92-alpine` 证明，见第 5 节）。前端构建不需要 Node。

```bash
# 一次性准备前端工具（已有 trunk 0.22.2 时可跳过第二行）
rustup target add wasm32-unknown-unknown
cargo install --locked trunk --version 0.22.2

(cd frontend && trunk build --release --locked)
cargo build --release
```

原因：`rust-embed` 在 **编译后端 crate 时** 读取 `frontend/dist/`。顺序反了不会报错，只会得到一个页面返回 503（提示"尚未构建前端资源"）的二进制。

同一件事也影响 `cargo test`：`tests/api_static.rs` 需要 `frontend/dist` 里有真实的 `index.html` 与 Trunk 资产（`static/*.js`、`static/*_bg.wasm`），所以 **全新克隆的仓库里直接跑 `cargo test` 会失败**（用例返回 503）。先 `(cd frontend && trunk build --release --locked)`，再 `cargo test`。

### 2.2 开发模式

```bash
# 终端 1：后端
cargo run -- --listen 127.0.0.1:8080 --data-dir ./data

# 终端 2：前端 dev server（Trunk，代理 /api → 127.0.0.1:8080，见 frontend/Trunk.toml）
cd frontend && trunk serve
```

浏览器开 `http://localhost:3000`（`frontend/Trunk.toml` 里 `[serve]` 的端口）。改前端不用重启后端；`trunk serve` 会在源码变化时重新构建并热重载。

### 2.3 测试

```bash
cargo test --manifest-path frontend/Cargo.toml   # 前端 Rust 测试（host 侧；WASM 专用测试可用 wasm-pack test --headless）
cargo test                                       # 后端（需要先 build 前端）
```

### 2.4 release 校验（发布前跑一次）

```bash
cargo test --release --test api_static
```

默认的 `cargo test` 在 `debug_assertions` 下运行，而 rust-embed 在 debug 构建里是 **从磁盘读 `frontend/dist`**，也就是说普通 `cargo test` 测的不是真正打进二进制的那份字节。`--release` 才会走 embed 路径（`include_bytes!` + 编译期键表），这条命令是发布流程的一部分，不是可选项。

## 3. 运行

```bash
./target/release/nubeshelf --listen 0.0.0.0:8080 --data-dir /data
```

| 参数 | 默认 | 说明 |
|---|---|---|
| `--listen <addr>` | `0.0.0.0:8080` | 监听地址与端口 |
| `--data-dir <dir>` | `./data` | 唯一可写目录，sled 数据在 `<dir>/app.db/` |

没有别的参数，没有配置文件，设置不读环境变量。站点标题、公开访问开关、播放模式、Azure 凭据全部在 `/admin` 里改，写进 sled。

启动后控制台（stderr，Docker 里即 `docker logs`）会打印监听地址、每条请求的访问日志（方法、路径、状态、字节数、耗时），服务端/API 的 5xx 错误与后台搜索索引的重建结果也会记为错误/警告行；路径只记不含查询串，避免 OAuth 回调的 `code` 进日志。日志级别默认 `nubeshelf=info,actix_web=info`，可用 `RUST_LOG=warn` 收窄或 `RUST_LOG=debug` 放宽（排查时连依赖库日志一起看）。

维护用的子命令只有一个，且必须在**服务已停止**时跑（sled 独占数据目录）：`nubeshelf admin recovery --data-dir <dir>`，见第 4 节「旧实例：迁移与恢复」。

## 4. 初始化向导与管理员登录

### 首次初始化（`/setup`）

1. 启动后打开首页。**从未配置过**（sled 里还没有 `client_id`）时会被自动送到 `/setup`。已经配置好、但还没拿到微软授权时，管理员会被送到**授权引导页** `/authorize`，匿名访客则看到"管理员还没有连接 OneDrive"的只读说明页。
2. 第一阶段填表，全是 Azure 与站点信息：
   - **回调地址**：预填为按当前访问域名推断的 `https://你的域名/api/auth/callback`。**先去 Azure 登记这个地址**（第 1 节第 3 步）。本地可以直接填 `http://localhost:8080/api/auth/callback` 或 `http://127.0.0.1:8080/api/auth/callback`；清空则按访问域名推断。
   - **tenant**：`organizations`（工作/学校/E5）、`consumers`（个人版 OneDrive），或选"自定义"直接填租户 ID。
   - **client_id / client_secret**：Azure 应用注册给的值。
   - **站点标题 / 站点 Logo**：顶栏文字，加一个 emoji 或图片地址（`https://…/logo.png`、`/logo.png` 都会渲染成图片，其它内容按文字显示）。
   - **根文件夹**：`/Photos` 式路径，留空或填 `/` 表示整个 OneDrive（填已存在的文件夹路径；系统不校验存在性，填不存在的路径时列表报错），之后可在 `/admin` 改；目录保护清单按虚拟路径（相对根）解释，改根后清单按新根重新对照。
   - **播放模式**：`redirect`（微软直链，服务器零带宽）或 `proxy`（经本服务器转发）。
3. 点 **保存并绑定认证器** → 页面换成二维码 → 用认证器 App（Microsoft Authenticator、1Password、Google Authenticator 等）扫码 → 输入它显示的 **6 位动态码** → **确认并完成绑定**。
4. 绑定成功后点 **登录 Microsoft**（页面上的按钮，或 `/authorize` 上的同名按钮）→ 微软账号授权 → 回到首页，看到文件列表。

**确认动态码之前不会提交任何东西。** 第一阶段只是把设置、TOTP secret 和一条 15 分钟有效的待绑定记录暂存起来；错误动态码不写正式配置，过期后重新填写即可。同一个实例同时只允许一条待绑定记录，**第二个浏览器提交会拿到 409**（`enrollment_in_progress`），不会抢走或换掉二维码。二维码是动态码的唯一副本，刷新页面会通过 `GET /api/setup/qr` 把它取回来；想重填就点二维码下面的 **取消**（`DELETE /api/setup`）。

`setupRequired` 只表示**从未配置过**（还没有 `client_id`），所以向导是真正的"首次"入口：配置一提交就关闭，之后未授权只会看到 `/authorize`。所有设置此后都在导航栏的 **管理** 链接（`/admin`）里改。

### 管理员页（`/admin`）

`/admin` 是唯一的管理页，顶栏的 **管理** 一直可见：

- **未登录**：显示 6 位动态码输入框。正确即签发 7 天有效期的管理员会话 Cookie；顶栏此时多出 **退出登录**。
- **设置**：站点标题、Logo、播放模式、根文件夹；**公开访问**开关（见下一节）；**目录保护**（受保护文件夹清单 + 统一口令，见「目录保护」一节）；Azure 的 tenant / client_id / client_secret / 回调地址；顶部是 **已连接 / 未连接** 指示（来自 `/api/config` 的 `authorized`，即 sled 里是否存在 refresh token）和 **重新授权** 按钮（点了就整页跳去微软登录）。
- **管理员安全 → 重置认证器**：换手机或认证器丢失时，先输入当前认证器显示的 6 位动态码，再扫新二维码并确认。确认新码后当前认证器立即作废，**其它设备上的管理员会话也同时失效**。
- 收藏、最近访问两个浮层只对管理员显示。

细节：

- **留空表示保持不变。** `client_secret` 不会回显，所以它永远是空输入框；留空 = 不改，填入新值 = 替换。`tenant` 同理。`siteTitle` / `siteLogo` 是照字面写入的，清空就是清空。`redirectUri` 留空表示按访问域名推断；但页面只提交**改动过的**字段，所以已存的显式地址只能替换、不能清空——要改回推断，把推断出来的那个地址原样填回去。**例外：根文件夹清空表示改回 `/`**（即清空 = 改回整盘，不是保持不变；填 `/` 效果相同）。目录保护的口令同样是留空保持不变（填新值 = 换口令，旧解锁立即失效）；「受保护的文件夹」清空则是真的清空清单（不再保护任何目录）。
- 改动 tenant / client_id / client_secret / 回调地址 会让已保存的授权失效（refresh token 属于签发它的那个应用注册）。页面会在保存前要求勾选确认，保存后提示点 **重新授权** 重新登录微软即可。
- 改凭据保存后，页面会提示必须重新授权。就算页面重新加载，也只会到 `/authorize`，不会再被丢回初始化向导——`setupRequired` 看的是"有没有配置过"，不是"有没有 token"，所以**凭据填错也能救**（比如 `client_secret` 打错一个字符）：在 `/authorize` 点 **前往管理页** 就是 `/admin`。

### 公开访问

**默认公开完整只读**：任何人无需登录即可浏览目录、预览、播放和下载。`/admin` → **公开访问** 开关可以关掉它——关闭后所有这些读取都要求管理员会话，匿名访客会被引导去 `/admin`。

两件事和这个开关无关：

- **收藏、最近访问、播放进度始终只有管理员可见**，公开访客看不到入口，`/api/list` 也不会给他们带回 `progress`。
- **目录保护（统一口令）在两种模式下都仍然生效**，公开访问不等于绕过目录锁。

### 目录保护

在 `/admin` 的「目录保护」里维护两样东西：**受保护的文件夹**清单（多行文本，一行一个）和一个**统一口令**，然后保存。规则：

- 清单里的路径是**相对根文件夹的虚拟路径**（和浏览器里看到的地址栏路径一致，如 `/相册`、`/私密/文档`）。改根文件夹后，清单按新根重新解释。路径写错（不存在）只是没保护上，不报错，和根文件夹的填法一致。
- 命中的**目录及其子树**需要输入这一个口令才能浏览/预览/播放/下载；清单里填 `/` 表示保护整个根。单个文件不能单独保护。
- **输一次、全部打开**：口令正确后签发 7 天的解锁 Cookie，期间所有受保护目录直接进入，不用逐个输。Cookie 带口令版本号，**改口令后所有旧解锁立即失效**（已解锁的浏览器下次刷新会重新弹窗）；只改清单不动口令，解锁状态保持。
- 口令**只存 PBKDF2-HMAC-SHA256 哈希**（随机盐、20 万轮），不存明文，设置页也永远看不到原口令。解锁连错 5 次 / 全站连错 30 次（5 分钟窗）返回 429。
- **只填清单不设口令、或者清单清空，都等于没有保护**（没有口令可解锁，锁了也没人能进）。停用保护就是删光清单；口令哈希留着无害。
- 盘里原有的 `.password` 文件**不再生效**（界面里仍隐藏所有 `.` 开头文件）。从旧版本升级后如果想继续保护目录，请先在「目录保护」里列好路径并设口令。

### 旧实例：迁移与恢复

**有旧站点口令的实例**（本分支之前部署的）：`/admin` 会直接显示迁移表单而不是动态码输入框。输入**原口令** → 系统创建迁移绑定记录并显示二维码 → 扫码、输入 6 位动态码确认。确认成功后旧口令被彻底删除，新认证器生效，迁移前签发的所有会话同时失效。

**没有旧站点口令、又丢了认证器的实例**：网页上没有任何入口，只能在本机操作。

1. **先停服务**（sled 独占数据目录）。
2. 在数据目录的运行机器上执行：

   ```bash
   nubeshelf admin recovery --data-dir ./data
   ```

   `--data-dir` 要与服务启动时用的一致（默认 `./data`）。放在子命令前面或后面都能解析：`nubeshelf --data-dir ./data admin recovery` 等价。命令只往 stdout 打印一个一次性令牌，库里只存它的哈希，有效期 15 分钟。
3. 重启服务，打开 `/admin/recover`（`/admin` 上的「用本机恢复令牌」也会到那里），粘贴令牌 → 扫码 → 输入 6 位动态码确认。

令牌兑换后立即作废，且会取代任何已存在的待绑定记录；如果随后的绑定过期了，令牌不能再用，重新跑一次命令即可。确认之前**不删除**现有 secret，所以命令误执行不会留下认证空窗；确认成功才替换，并让所有旧会话失效。

### API 概览

页面路由：`/setup`（仅 `setupRequired` 时）、`/admin`、`/admin/recover`、`/authorize`（仅管理员能发起授权）、`/*path`（文件浏览器）。`/admin` 与 `/admin/recover` 由自身的状态决定显示什么，落地判断（`setupRequired` → `/setup`；私有实例且非管理员 → `/admin`；管理员未授权 → `/authorize`；否则文件浏览器）不会把它们抢走。

接口按门禁分三类，没有第四类：

- **公开**：`GET /api/config`（七个字段：`siteTitle`、`siteLogo`、`publicAccess`、`adminConfigured`、`setupRequired`、`migrationRequired`、`authorized`；**不含 Azure prefill，`rootPath` 仅管理员可见**，完整设置（含 `rootPath`）只由 `/api/settings` 给管理员，公开的 `/api/config` 仍是七字段）、`GET /api/me`（`{adminAuthenticated, canRead}`，`canRead = publicAccess || adminAuthenticated`）。
- **读**（`publicAccess` 开着就匿名可用）：`/api/list`、`/api/stream`、`/api/preview`、`/api/raw`、`/api/thumb`、`/api/unlock`、`/api/search`、`/api/search/refresh`。
- **仅管理员**：`GET/PUT /api/settings`、`GET /api/auth/start`、`GET /api/auth/callback`、`/api/favorites`（GET/POST/DELETE）、`/api/recent`（GET/POST）、`PUT /api/progress`，以及全部绑定/迁移/恢复端点（`/api/admin/*`）。`POST /api/logout` 不属于任何一类：它只是清掉当前浏览器的会话 Cookie，对谁都返回 200。

`POST /api/login`（`{code}`）验证 6 位动态码并签发会话，是日常唯一的登入口；除此之外还有三条不需要既有会话、但各自要另一种证明的写路径：`POST /api/setup`（仅未配置实例）、`POST /api/admin/migrate`（旧站点口令）、`POST /api/admin/recover`（本机恢复令牌）。`POST /api/setup` 只暂存、不提交；提交要 `POST /api/setup/confirm`，`/api/admin/enrollment/confirm` 同理。二维码、绑定状态、设置与会话相关响应都带 `Cache-Control: no-store`，且不返回 TOTP secret 或 `otpauth://` URI。登录、初始化确认、迁移、恢复、重置和目录保护解锁的失败都受限速：每个直接连接地址 5 分钟 5 次，整个实例 5 分钟 30 次，超限返回 `429 rate_limited`。`X-Forwarded-For` 一律不信任（来源地址取直接连接方）。成功认证会清掉本地址的计数；实例级计数只由初始化确认清零，普通登录不会把它清零。

## 5. Docker

```bash
docker build -t nubeshelf .
docker run -d --name nubeshelf -p 8080:8080 -v nubeshelf:/data nubeshelf
```

或者直接用仓库自带的 `docker-compose.yml`（镜像已发布到 `quay.io/eziosweet/nubeshelf:0.1.0`）：`docker compose up -d`。服务定义（端口、`/data` 卷、重启策略）见该文件。

镜像是三阶段 Alpine/musl 构建（见 `Dockerfile`）：`rust:1.99.1-alpine`（装 wasm32 target + Trunk 0.22.2 后 `trunk build --release --locked`）构建前端 → `rust:1.92-alpine` 构建后端，产物为静态 `x86_64-unknown-linux-musl` 二进制 → `alpine:3.22` 运行。后端阶段精确钉在 MSRV 1.92（绿构建即契约），完整构建的 1.99.1 只用于前端阶段，见 2.1。前端产物在 `cargo build --release` **之前** 拷进后端构建阶段，原因同 2.1。

运行时镜像里只有 `/usr/local/bin/nubeshelf` 和 `ca-certificates`；`/data` 是卷，sled 数据在里面。容器以 exec 形式启动，`docker stop` 会发 SIGTERM。

反代 + TLS（certbot 签发）示例：

```yaml
services:
  nubeshelf:
    image: nubeshelf
    restart: unless-stopped
    ports: ["127.0.0.1:8080:8080"]
    volumes: ["nubeshelf:/data"]

  nginx:
    image: nginx:alpine
    restart: unless-stopped
    ports: ["80:80", "443:443"]
    volumes:
      - ./nginx.conf:/etc/nginx/conf.d/default.conf:ro
      - /etc/letsencrypt:/etc/letsencrypt:ro
```

## 6. 反向代理

nubeshelf 需要知道"用户实际用的域名和协议"，两件事依赖它：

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
- 如果不想依赖推断，就在 `/admin` 里把 **回调地址** 显式填成 `https://你的域名/api/auth/callback`。本地开发也可填 `http://localhost:端口/...` 或 `http://127.0.0.1:端口/...`；其他 HTTP 地址仍会被后端拒绝。
- 大文件下载/播放是流式转发，`proxy_buffering off`（或 Nginx 的 `X-Accel-Buffering: no`）能避免内存堆积与首字节延迟。

## 7. 功能速览

| 功能 | 说明 |
|---|---|
| 访问模式 | 默认公开完整只读（浏览、预览、播放、下载）；`/admin` 的 **公开访问** 开关可关闭它，改成只有管理员能读 |
| 管理员登录 | `/admin` 输入认证器 App 的 6 位 TOTP 动态码，签发 7 天会话；顶栏 **管理** 常驻，登录后多出 **退出登录** |
| 目录浏览 | 面包屑、网格/列表切换、文件夹优先的排序（列表模式点表头：名称/大小/修改时间可点、当前列带方向箭头，点已选列切换方向、点其它列按其默认方向排序；网格模式用工具栏下拉+方向按钮，两者共用同一排序，切换模式保持）；单目录最多 2000 项，超出提示"仅显示前 2000 项" |
| 全局搜索 | 顶栏搜索框全盘检索文件名（按 `/` 快捷键聚焦；后台索引每 10 分钟重建，也可经 `POST /api/search/refresh` 立即刷新；索引未就绪时提示等待并轮询），点结果进入所在目录（文件夹）或打开文件预览 |
| 根文件夹 | 默认 `/`（整个 OneDrive）。初始化向导或 `/admin` 可把根设为文件夹路径（如 `/Photos`；填已存在的文件夹路径；系统不校验存在性，填不存在的路径时列表报错）；浏览器以虚拟路径浏览，根自身显示为 `/`、面包屑不显示上层、无法越出根。改根立即生效、无需重新授权，改回 `/` 即恢复整盘；换根不影响解锁状态（解锁 Cookie 只证明知道口令、带口令版本号，与路径和根都无关）；目录保护清单是虚拟路径，按新根重新解释。收藏/最近访问存虚拟路径快照，换根后旧记录可能失效（404 或指向新根下的同名相对路径），不会自动迁移；播放进度按文件 id 记录，不受换根影响 |
| 预览 | 图片灯箱（同目录左右切换）、文本（≤1 MiB）、PDF 内嵌 |
| 缩略图 | 图片与视频卡片取 `/api/thumb`；没有缩略图时退回类型图标 |
| 播放 | 视频浮层播放器、音频底部播放条，支持拖动（Range） |
| 续播 | 播放中每 10 秒及暂停/关闭时上报进度；重开自动续播，卡片显示"已看 xx%"，播完清除。**管理员专属** |
| 收藏 | 预览里点心形收藏；导航栏 收藏 浮层列出快照，点击跳到所在目录并打开。**管理员专属** |
| 最近访问 | 打开任意预览即记录，同一文件 5 分钟内去重，保留最近 200 条。**管理员专属** |
| 管理员设置 | `/admin`：站点标题 / Logo / 播放模式 / 根文件夹、公开访问开关、目录保护（受保护清单 + 统一口令）、Azure 凭据与重新授权、重置认证器 |
| 下载 | 预览浮层（以及音频播放条）里的 **下载**，走 `GET /api/stream?path=…&download=1`，保留原始文件名（`Content-Disposition: filename*=UTF-8''…`），`# ? ' % 空格 中文 emoji` 都能正确保存。文件卡片本身是一个按钮，不能再嵌一个下载按钮，所以这个操作在浮层里 |
| 目录锁（目录保护） | 在 `/admin`「目录保护」里列出受保护的文件夹（相对根的虚拟路径，一行一个）并设一个统一口令：命中的目录及其子树需要输这个口令，输一次 7 天内全部打开；口令只存 PBKDF2 哈希不存明文，连错 5 次限速（429）；所有 `.` 开头的文件在界面里隐藏。**公开访问不会绕过它**。**升级注意**：盘里原有的 `.password` 文件不再生效——要继续保护，先在新设置里列好目录并设口令 |
| 主题 | 全部颜色/圆角/字体收敛在 `frontend/src/styles.rs`（stylist 全局样式），改这一个文件即可换肤；内置深色 + 亮色，切换记在 localStorage（键名在 `frontend/src/lib/theme.rs`，与 `frontend/index.html` 的预加载内联脚本一致） |
| 许可证 | BSD 3-Clause，见根目录 `LICENSE` |

## 8. 手工验收清单

真实凭据下的端到端验收（部署完成后自己跑一遍）：

1. `(cd frontend && trunk build --release --locked) && cargo build --release` 通过。
2. 空目录启动：`./target/release/nubeshelf --listen 127.0.0.1:8080 --data-dir /tmp/nubeshelf-e2e`。
3. 浏览器打开 → `/setup` → 填真实 Azure 凭据 → **保存并绑定认证器** → 扫码 → 输 6 位动态码 → **确认并完成绑定** → 登录 Microsoft → 看到文件列表。确认前故意输错一次码：配置不应被提交，页面应停在二维码上。
4. 关掉公开访问前，用另一个没有会话的浏览器（或无痕窗口）打开同一地址：应能浏览、预览、播放、下载。
5. `/admin`：未登录时显示 6 位动态码输入框；输入认证器上的当前码后进入设置页；顶栏出现 **退出登录**。
6. `/admin` 关掉 **公开访问** → 匿名浏览器刷新应被要求管理员登录（`/api/*` 返回 401），管理员自己仍能读；再打开回来，匿名读取恢复。
7. 浏览 / 面包屑 / 网格切换；排序：列表模式点表头（名称/大小/修改时间）切换升降序、当前列箭头正确，网格模式用工具栏下拉+方向按钮，切换模式排序保持；图片灯箱左右切换；视频播放并拖动进度；音频播放条；文本与 PDF 预览。
8. 特殊字符文件（`# ? ' % 空格 中文 emoji`）能打开与下载，下载文件名正确（下载入口在预览浮层右上角）。
8b. 图片/视频卡片显示缩略图；微软没给缩略图的文件退回 emoji 图标，不出现破图。
8c. 收藏 / 删除收藏；最近访问列出刚看过的文件；播放中途关闭再开 → 续播，列表显示"已看 xx%"。这些只在管理员会话下出现。
9. 目录保护：在 `/admin`「目录保护」填两行（如 `/相册`、`/私密/文档`）+ 统一口令保存；新开无痕窗口进任一受保护目录 → 弹窗，输对进入，再进另一个受保护目录不再弹窗；连错 5 次第 6 次 429；直接访问深层文件 URL 仍被拦；在盘里放一个 `.password` 文件不再触发任何锁。**公开访问开启时也要跑一遍**；改口令保存后，已解锁的浏览器刷新应重新弹窗、旧口令被拒。
10. `/admin` 设置：改站点标题（顶栏立刻变）；站点 Logo 填一个图片地址（顶栏出现图片）；切换 `streamMode` 为 `proxy` 后视频仍可播；改动凭据触发重新授权流程（保存前有确认勾选，保存后 `authorized` 变未连接）。
11. **重置认证器**：`/admin` → 重置认证器 → 输当前 6 位码 → 扫新二维码 → 输新码确认。之后旧认证器不再能登录，**另一个浏览器上已登录的管理员会话被踢出**。
12. **旧口令实例迁移**：拿一份本分支之前的数据目录启动 → `/admin` 显示迁移表单 → 输原口令 → 扫码 → 输码确认 → 新认证器可用，旧口令失效。
13. **无口令实例恢复**：停服务 → `nubeshelf admin recovery --data-dir <dir>` → 记下打印的令牌 → 重启 → `/admin/recover` 粘贴令牌 → 扫码 → 输码确认 → 管理员可用。
14. **根文件夹（初始化）**：另起空数据目录，初始化第一阶段填 `/Photos` 后完成绑定与 Microsoft 授权，首页只见该目录内容、根显示为虚拟 `/`，面包屑无上层（根目录下没有 `/Photos` 一层）。
15. **根文件夹（`/admin` 改根）**：在 `/admin` 把根改到另一个文件夹路径，保存后立即生效且不要求重新授权（不跳重新授权、仍处已连接状态）；已解锁状态是全局的（只认口令版本号），换根不失效、不用重新输入；收藏条目点进新根下的同名相对路径，可能 404，符合快照语义。
16. **根文件夹与目录保护**：清单填 `/` 后虚拟 `/` 被锁住，口令正确才解锁进入（即保护整个根）；改根到 `/Photos` 后，清单里的 `/2024` 锁的是新根下的 Photos/2024（虚拟视角）。
17. **根文件夹改回 `/`**：把根改回 `/`（或在 `/admin` 清空根文件夹字段），整盘恢复，面包屑与上层目录重新可见。
18. **根文件夹填不存在路径**：把根填成不存在的路径保存后，列表给出错误提示而不是白屏，改回有效路径即恢复浏览。
19. Docker：`docker build -t nubeshelf . && docker run -p 8080:8080 -v nubeshelf:/data nubeshelf` → 重复 3–9 的关键项。

## 9. 已知限制

- **播放格式取决于浏览器**：mp4(H.264/AAC)/webm/mp3/flac 等浏览器原生支持的能播；mkv、HEVC、DTS 等能否播看浏览器。不做转码，这是明确取舍。
- **直链模式的过期**：`redirect` 模式用的是微软约 1 小时时效的下载直链。正常一集视频内拖动不受影响，超长播放后再拖可能 403。`proxy` 模式每次请求重新解析直链，无此问题。
- **sled 仍是 beta（0.34）**：它同时存着凭据与会话密钥。数据异常时删 `data/app.db/` 重建，意味着要重新授权、所有旧会话失效（进度/收藏丢了无妨，凭据要重填）。
- **首次初始化的暴露窗口**：动态码确认之前，未配置实例的 `/setup` 和 `POST /api/setup` 对任何能访问到实例的人都是开放的——先访问到的人可以抢先绑定自己的认证器，把实例授权成他自己的微软账号（`/api/auth/*` 要管理员会话，这一点已经收紧）。**先在可信网络里完成初始化，再暴露公网**：也就是走完 `/setup`（Azure/站点设置 → 扫码 → 6 位码确认）并完成 Microsoft 授权。待绑定记录存在时，其它浏览器只会拿到 409，抢不走二维码；但这只是把窗口缩小到「第一个访问者」，不等于关掉它。
- **认证器就是唯一凭据**：没有站点口令、没有用户名密码、没有恢复码。认证器丢了只能在本机跑 `nubeshelf admin recovery --data-dir <dir>`（要停服务），其它任何途径都不行。重置或恢复完成后，设备上已登录的管理员会话全部失效，需要重新输动态码。
- **公开访问默认是开的**：初始化完成后站点立刻对所有人可读。要私有化就到 `/admin` 关掉它，不要指望默认值。
- **`GET /api/progress` 没有实现**（设计文档 §6.4 列了它）。单个文件的播放进度由 `GET /api/list` 的 `progress` 字段批量带回，而深链进来的文件没有 `itemId` 可问，所以这个读端点没有调用者；实现阶段把它连同测试一起删掉了，避免在安全敏感的 API 里留一条没人走的路径。写入仍是 `PUT /api/progress`。
- **页面路由的 405 是空响应体**（只有 `Allow: GET, HEAD`）。JSON 错误信封是 `/api/*` 的契约，页面路由不是 API；`/api/*` 下的任何错误（包括未知路径、错误方法、请求体与查询串解析失败）都仍是 JSON 信封。
- **回调地址只能替换，不能改回"留空推断"。** 一旦存了显式地址，`/admin` 里清空再保存不会把它抹掉（空值 = 保持不变）。要改回按域名推断，就把推断出来的那个地址原样填回去（字段的提示里就写着它）。
- **目录保护是全局单一口令**：输一次口令，7 天内所有受保护目录都打开（没有按目录分别解锁）；改口令会立即让全部旧解锁 Cookie 失效。清单为空、或只填了清单没设口令时不保护任何目录；保护对象只能由管理员在 `/admin` 设置，盘里的 `.password` 文件不再生效。
- **只读**：没有上传、删除、改名、移动，也没有多账户、分享链接、WebDAV、Office 文档预览、视频转码与外挂字幕。
- **收藏/最近访问存的是快照**：OneDrive 端改名或移动后，旧记录点进去会 404（v1 不做追更）。
- **单实例**：sled 独占数据目录，同一目录不能起两个进程。
