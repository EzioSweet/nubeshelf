# nubeshelf 后端代码审查报告

日期：2026-12-08
范围：Rust 后端；前端未审查
方法：Superpowers 分模块审查，3 个 `kimi-for-coding` 子代理并行检查 OAuth/Graph、鉴权与持久化、流式代理与静态服务；主代理复核代码并构造最小复现。

## 1. 结论

未发现 Critical 问题。发现 1 个 High 风险问题，以及多处并发、鉴权、资源管理和持久化缺陷。

优先处理顺序：

1. 无口令实例的配置鉴权；
2. setup 与 token 生命周期的一致性；
3. 会话吊销；
4. 资源预算与限速；
5. 其余兼容性和持久化问题。

## 2. High

### 2.1 无口令实例允许匿名接管配置

**位置**：

- `src/web/api.rs:230-238`
- `src/web/api.rs:275-277`
- `src/web/api.rs:698-705`
- `tests/api_auth.rs:959-998`

`session_ok()` 在没有站点口令时直接放行，`settings_writable()` 又复用了它。因此匿名调用者可以：

1. 请求 `PUT /api/settings {"sitePassword":"attacker-password"}`；
2. 保持原 Azure 凭据和 refresh token 不变；
3. 使用新口令登录并访问原 OneDrive；
4. 使不知道新口令的所有者无法登录。

现有测试明确把这个行为固定为预期设计，用于解决无口令实例无法恢复配置的问题。它的安全后果仍然成立：公网无口令模式同时开放了配置写权限。

**建议**：将文件读取权限与配置写权限分开。初始化完成后，配置修改始终要求有效会话；无口令实例的恢复可以通过本机管理命令或一次性恢复令牌完成。

## 3. Medium

### 3.1 `setup` 更换 Azure 凭据时保留旧 refresh token

**位置**：

- `src/web/api.rs:388-447`
- 对照 `src/web/api.rs:771-789`

`PUT /api/settings` 会在凭据变化时删除 refresh token，`POST /api/setup` 没有对应逻辑。

持有效会话重新提交 setup 并更换 `clientId` 后：

- 旧注册的 refresh token 仍留在 sled；
- `/api/config` 继续报告 `authorized: true`；
- 后续使用旧 token 和新凭据刷新时失败，才转入重新授权流程。

**建议**：让 setup 和 settings 共用同一个设置更新函数，统一处理 `credentials_changed`、token 清理和内存发布。

### 3.2 token 刷新存在两个已复现的竞态

**位置**：

- `src/graph/auth.rs:196-245`
- `src/graph/auth.rs:351-362`
- `src/web/api.rs:784-794`

#### 凭据变更竞态

刷新请求在途时修改 Azure 凭据，settings 会先删除旧 refresh token，但后台刷新任务随后又把旧注册签发的 rotated token 写回 sled。

最小复现最终读到：

```text
Some("rt-old-registration-rotated")
```

结果是 `/api/config` 可能显示已授权，但保存的是与新凭据不匹配的旧注册 token。

#### 取消竞态

调用方取消后，`grant_lock` 被释放，后台任务继续运行。紧接着的新请求拿不到缓存 token，会再次使用旧 refresh token 发起刷新。

最小复现中 token 端点收到两次请求，两次都携带旧 refresh token。真实环境中可能产生 `invalid_grant`、重复轮换或旧值覆盖。

**建议**：为凭据引入递增版本号，持久化 token 前确认版本仍匹配；同时把后台任务完成、缓存更新和 single-flight 状态纳入同一个生命周期。

### 3.3 Graph 401 不会触发强制刷新重试

**位置**：

- `src/graph/items.rs:319-338`
- `src/graph/auth.rs:247-257`

Graph 返回 401 后直接映射为 `GraphError::Unauthorized`，缓存中的 access token 不会失效，也不会使用 refresh token 重试。

当 access token 被提前吊销、服务端时钟存在偏差或 CAE 使其失效时，即使 refresh token 仍有效，请求也会持续返回 `reauthorize`，通常最长约 55 分钟。

设计文档 §6.3 已要求“401 → 刷新并重试一次”，当前实现缺少这条路径。

### 3.4 修改站点口令不会吊销旧会话

**位置**：

- `src/web/cookies.rs:12-16`
- `src/web/cookies.rs:61-66`
- `src/web/api.rs:743-747`

会话载荷只有 `exp`，验证时只检查签名和过期时间。修改口令不会轮换 `session_secret`，也不更新任何会话版本。

因此，口令泄露后即使立即修改口令，攻击者已有的会话仍可在剩余有效期内访问，最长 7 天。目录解锁 Cookie 也没有绑定 `.password` 内容版本。

**建议**：在会话中记录口令版本或设置版本，并在验证时与当前版本比较。

### 3.5 收藏和进度接口支持无界持久化写入

**位置**：

- `src/web/api.rs:1338-1380`
- `src/web/api.rs:1561-1584`
- `src/store.rs:305-360`

`itemId` 只检查非空，收藏和进度没有数量上限，字段长度主要受单次 1 MiB JSON 限制。调用者可以不断使用新 ID 创建永久的 `fav:*` 和 `progress:*` 键。

无口令部署中这些接口匿名可达，可用于持续占用磁盘。

**建议**：增加 ID 和快照字段长度限制、记录数量配额，以及写入速率限制。

### 3.6 深层路径会放大为大量串行 Graph 请求

**位置**：

- `src/web/guard.rs:46-66`
- `src/util.rs:14-34`

目录锁检查会针对路径本身和每个祖先串行调用 Graph。子代理最小复现中，20 层路径产生了 21 次上游探测。

随机化路径可以持续产生冷缓存请求；负探测结果还会进入没有容量限制的 moka 缓存。无口令实例中，这会形成匿名可达的上游配额和内存消耗放大器。

**建议**：限制路径深度和单次锁探测预算，并为所有缓存设置容量上限。

### 3.7 站点登录没有在线爆破防护

**位置**：`src/web/api.rs:456-471`

`/api/login` 没有速率限制、失败退避或审计日志。站点口令是口令保护实例的主要访问屏障，弱口令可以被持续在线穷举。

设计文档明确记录了目录解锁不限速的取舍，站点登录没有对应说明。

**建议**：至少按来源地址实施滑动窗口限速，并记录失败事件。来源地址策略需要与反向代理的可信边界一起设计。

## 4. Low

### 4.1 解锁 Cookie 按条数而非字节截断

**位置**：`src/web/api.rs:810-837`

最多保存 64 条路径，但几十条中等长度路径就能超过浏览器约 4 KiB 的单 Cookie 限制。浏览器可能拒存整个 Cookie，使所有目录锁重新出现。

建议按序列化后的实际字节数执行淘汰，并添加长路径回归测试。

### 4.2 Graph 回退客户端没有超时

**位置**：

- `src/graph/items.rs:70-80`
- `src/graph/items.rs:171-202`

`no_redirect` 客户端未设置 timeout。`content_redirect()` 挂起时会长期占用请求和缓存初始化任务。

### 4.3 持久化存在一致性与耐久性窗口

**位置**：

- `src/store.rs:140-150`
- `src/store.rs:211-213`
- `src/graph/auth.rs:351-362`

设置分八次写入，中途失败会留下混合配置。rotated refresh token 写入后没有显式 flush，进程被强制终止时可能丢失新 token并要求重新授权。

### 4.4 OAuth 换码成功不要求返回 refresh token

**位置**：`src/graph/auth.rs:195-209`

响应缺少 refresh token 时仍返回成功，可能形成“回调成功但仍未授权”的循环。建议在没有可用 refresh token 时让回调明确失败。

### 4.5 API 不支持 HEAD

GET 路由的 HEAD 请求会落入默认服务并返回 404，可能影响 HEAD 健康检查和下载工具预探测。页面路由的 HEAD 正常。

### 4.6 视频分类需要真实账号确认

**位置**：`src/graph/items.rs:354-367`

当前优先判断 `image`，再判断 `video`。若真实 OneDrive 响应同时为视频返回这两个 facet，视频会被归类为图片。

组合 facet 的代码行为已经确认，真实账号是否产生该响应仍需端到端验证。建议补充真实响应样本和组合 facet 测试。

## 5. 做得较好的部分

- 所有内容端点统一经过会话、路径规范化和目录锁检查，锁检查先于缓存。
- 流式代理按字节流转发，Range、`206/416`、下载文件名和特殊字符处理覆盖较完整。
- inline 内容具有 MIME 降级、CSP 和 `nosniff` 防护。
- 分页具有循环检测、条目上限和跨域 `nextLink` 拒绝。
- `.password` 解锁目标由服务端解析，伪造或损坏 Cookie 均失败关闭。
- 正常并发刷新、token 取消后的持久化、路径特殊字符、内容大小限制等已有较有针对性的测试。

## 6. 验证记录

以下命令均在本次审查中实际运行并成功：

```bash
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
cargo test --release --test api_static
```

结果：

- debug 全部 **319 个测试通过**；
- Clippy 无警告；
- 格式检查通过；
- release 静态资源 **16 个测试通过**；
- 两个 token 竞态均通过 `/tmp` 中的独立最小复现确认；
- 未进行真实 OneDrive 账户的端到端验证；
- 审查期间未修改项目源码，临时复现工程已清理。

现有测试全部通过并不覆盖上述问题。主要测试缺口是：无口令部署的安全语义、setup 换凭据、token 请求的交错时序、口令轮换后的会话失效、资源预算，以及真实 Graph 组合 facet 响应。
