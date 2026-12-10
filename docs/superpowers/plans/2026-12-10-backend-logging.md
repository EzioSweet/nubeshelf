# 后端日志输出 Implementation Plan（回溯补记）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**状态：事后补记。** 本计划在工作完成后回溯写成，记录的是实际执行过的调查、测试与改动（勾选均为已完成），不是预先审批的设计。执行期间没有创建任务清单文档，也没有派发子代理；流程为会话内联执行 `systematic-debugging`（Phase 1–4）+ `test-driven-development` 红绿循环 + `verification-before-completion`。

**Goal:** 后端不再静默运行：操作者（终端或 `docker logs`）能看到启动/监听行、每条请求的访问日志、5xx 错误行与后台搜索索引的重建结果。

**Architecture:** `log` 门面 + `env_logger`（stderr）。二进制入口初始化日志并挂 Actix 访问日志中间件；5xx 在唯一的错误响应出口 `ApiError::error_response` 统一记录；搜索索引的后台重建结果在其发布点记录。库代码只调用 `log::*` 宏，测试进程不初始化 logger，天然无输出。

**Tech Stack:** Rust、Actix Web 4（`middleware::Logger`）、`log 0.4`、`env_logger 0.10`、sled（不变）。

**Spec:** 无独立 spec——用户直接要求“后端完全没有输出，请添加一些日志/控制台输出”。根因调查与决策记录在下方 Task 1 与 Global Constraints。

## Global Constraints

- **日志只去 stderr。** stdout 在 `admin recovery` 时独占恢复令牌（`src/main.rs` 原有注释即此约束），因此日志 target 固定 `Stderr`，且恢复路径不新增任何日志调用。
- **查询串不得进日志。** Actix Logger 默认格式的 `%r` 是完整请求行，包含查询串；`/api/auth/callback?code=…&state=…` 会把一次性 OAuth 授权码写进日志。改用 `%U`（Actix 源码确认只渲染 `req.path()`）+ 自定义方法替换。
- **后端 MSRV 1.82 不破。** `env_logger 0.11.13` 的 `rust-version` 是 1.85，故按仓库既有 pin 惯例（totp-rs、qrcode）固定 `env_logger = "0.10"`（0.10.2 需 Rust 1.60），并在 `Cargo.toml` 注释写明原因。
- **设置依然不读环境变量。** 唯一例外是日志级别可用 `RUST_LOG` 覆盖，默认 `nubeshelf=info,actix_web=info`——刻意不用裸 `info`，否则 actix-server 每 worker 的启停噪声（实测关停时 32 行）会淹没本站日志。README 与 Dockerfile 中“不读环境变量”的表述已同步修改为这一口径。
- **4xx 不重复记错误行**，只出现在访问日志；只有 5xx（本机或上游故障）在 `error_response` 记 ERROR，且记录的正是已返回给客户端的 `code + message`，不新增暴露面。
- 不改任何 API 契约、路由或响应格式；lib 层测试不受影响（无 logger 初始化则日志宏为空操作）。

## Review Focus

- 关闭/删除 `init_logging()` 或访问日志包装后，`tests/logging.rs` 必须失败（即本次要防的回归形态）。
- 访问日志行不得出现 `?code=` 等查询串内容。
- `admin recovery` 的 stdout 必须仍是恰好一行令牌、stderr 为空。
- 启动失败（如端口占用）时 ERROR 行带 anyhow 上下文链且进程退出码为 1；无双份打印。

## Task 1: 根因调查与复现（systematic-debugging Phase 1–2）

**Files:**
- Read: `src/main.rs`、`src/lib.rs`、`Cargo.toml`、`src/web/mod.rs`
- Grep: `src/` 全量搜 `println!|log::|Logger|env_logger`，仅命中恢复令牌一处 `println!`

- [x] **Step 1: 确认缺失面**

  全仓除恢复令牌外没有任何输出设施：无日志 crate 依赖、无 logger 初始化、`App` 未挂 `middleware::Logger`、启动路径无打印。结论：不是日志被过滤，而是根本没有产生日志的代码。

- [x] **Step 2: 复现**

  ```bash
  timeout 5 ./target/debug/nubeshelf --listen 127.0.0.1:18080 --data-dir /tmp/opencode/nubeshelf-nosilent-test
  # 另终端 curl /api/health 与 /api/config 均 200
  ```

  Expected（实测）: 进程输出文件 **0 字节**。

- [x] **Step 3: 确定落点（Phase 2）**

  Actix 生态标准组合即 `log` + `env_logger` + `Logger` 中间件；错误集中点已存在（`ApiError::error_response`、`build_once` 的 outcome 分支、进程顶层 anyhow 返回），无需在每个 handler 埋点。静默吞错点复查（`let _ =`、`unwrap_or_default`）均为良性或经 `GraphError` 上浮到 API 层。

## Task 2: RED — 二进制日志冒烟测试（TDD）

**Files:**
- Create: `tests/logging.rs`

**Interfaces:**
- Consumes: 二进制目标 `CARGO_BIN_EXE_nubeshelf`、其 `--listen/--data-dir` CLI。
- Produces: 断言进程 stderr 含监听地址与 `/api/health` 访问行、stdout 为空。

- [x] **Step 1: 写失败测试**

  `server_binary_logs_startup_and_requests_to_stderr`：取空闲端口启动真实二进制（`env_remove("RUST_LOG")` 保证测的是默认级别而非 CI 环境）、后台线程收集 stdout/stderr、轮询真实 HTTP `GET /api/health` 直至 `{"ok":true}`、停掉进程后断言。

- [x] **Step 2: 运行测试确认失败**

  Run: `cargo test --test logging`
  Expected（实测）: FAIL — 健康检查其实能通过，但断言输出时 stderr 为空：`stderr should name the listen address 127.0.0.1:<port>; got:`（空）。

## Task 3: 初始化日志与访问日志（`src/main.rs`）

**Files:**
- Modify: `Cargo.toml`（`log = "0.4"`、`env_logger = "0.10"` + MSRV 注释）、`Cargo.lock`
- Modify: `src/main.rs`

**Interfaces:**
- Produces: `init_logging()`；`main` 改为 `run() -> Result<()>`，顶层错误统一 `log::error!("{err:#}")` 后 `process::exit(1)`。

- [x] **Step 1: 初始化**

  `env_logger::Builder::from_env(Env::default().default_filter_or("nubeshelf=info,actix_web=info")).target(Target::Stderr).init()`。在解析参数之前初始化；恢复路径不调用任何日志宏。

- [x] **Step 2: 访问日志格式**

  ```rust
  Logger::new("%a \"%{METHOD}xi %U\" %s %b %T")
      .custom_request_replace("METHOD", |req| req.method().to_string())
  ```

  `%U` 只出路径（已核对 actix-web 4.20 源码 `FormatText::UrlPath => req.path()`），`%a/%s/%b/%T` 为来源、状态、字节数、耗时。

- [x] **Step 3: 生命周期行**

  bind 成功后打印 `nubeshelf v<version> listening on <url> (data_dir: <path>)`；`server.run()` 正常返回后打印 `nubeshelf stopped`。地址写成 URL 形态（`listen_url`，`src/main.rs`）：VS Code 的 `output` 来源自动转发扫描的是终端输出中的 URL，裸 `host:port` 不会被识别；通配绑定 `0.0.0.0`/`::` 显示为 `http://localhost:<port>`，具体地址与主机名原样保留在 `http://` 之后。

- [x] **Step 4: 错误出口收敛**

  `main` 不再直接返回 `Result`（避免运行时再打印一份无时间戳的副本），改为记录 `{err:#}` 完整链后以退出码 1 结束；clap 解析错误维持 `err.exit()` 原行为。

## Task 4: 5xx 与搜索索引后台日志

**Files:**
- Modify: `src/web/api.rs`（`ApiError::error_response`）
- Modify: `src/search_index.rs`（`build_once`）

- [x] **Step 1: API 5xx**

  `status.is_server_error()` 时 `log::error!("api {} {}: {}", status, code, message)`。此出口由 `json_error_handler` 等路径共用，序列化失败类 500 也被覆盖。

- [x] **Step 2: 搜索索引重建结果**

  `build_once` 先在锁内发布结果、构造 `rebuild: Result<(count, complete), String>`，出锁后再记：成功 `info!`（root、条目数、complete），失败 `warn!`（root + 已有中文错误信息）。原先失败只写内存状态、对外无声，十分钟一轮的后台任务无人值守时这是唯一信号。

## Task 5: 文档同步与收尾验证

**Files:**
- Modify: `README.md`（第 1 节“无环境变量”与第 3 节运行说明）
- Modify: `Dockerfile`（runtime 阶段注释）

- [x] **Step 1: 更新文档口径**

  README 两处与 Dockerfile 注释改为“设置不读环境变量，仅 `RUST_LOG` 可调日志级别（默认本站 + 访问日志到 stderr）”；第 3 节补一段日志内容与避免查询串的说明。Dockerfile 只改注释，不改构建步骤。

- [x] **Step 2: 跑通测试与格式**

  Run: `cargo fmt && cargo test`
  Expected（实测）: `cargo test` 退出码 0，全部套件共 **456** 个用例通过（含新 `tests/logging.rs` 与 `src/main.rs` 中 `listen_url` 的 3 个单测）；`cargo fmt --check` 通过；`cargo clippy --all-targets` 仅剩 `tests/api_static.rs:105` 一条既有警告（本次未触碰该文件）。

- [x] **Step 3: 手工验收（真实二进制）**

  - `curl /api/health` 后 stderr 出现监听行 + 访问行（含 200 与耗时）；SIGTERM 后出现 `nubeshelf stopped`，stdout 0 字节；
  - `curl "/api/auth/callback?code=SUPERSECRETCODE123&state=xyz"` 返回 401，日志中只有路径、**无 `SUPERSECRETCODE123`**；
  - `curl /api/nope`（404）只有访问行；`curl /api/list` 未授权（503）额外有 ERROR 行；
  - 第二实例绑同一端口：`[ERROR nubeshelf] bind 127.0.0.1:<port>: Address already in use (os error 98)`，退出码 1，stdout 为空；
  - `admin recovery`：退出码 0，stdout 恰一行令牌，stderr 0 字节；
  - `RUST_LOG=warn` 时启动 INFO 被收窄（stderr 为空），bind 错误仍可见；
  - `cargo build --release` 后以 release 二进制重复冒烟，输出与 debug 一致。

## 未做 / 后续

- 未做日志文件输出或轮转：stderr 交给 Docker/journald/部署方，符合单二进制部署形态。
- 未做 Docker 镜像构建验证（Dockerfile 仅改注释；release 二进制已在本机冒烟通过）。
- 未提交：改动保留在工作区（`Cargo.toml`、`Cargo.lock`、`Dockerfile`、`README.md`、`src/main.rs`、`src/web/api.rs`、`src/search_index.rs`、`tests/logging.rs`、本计划），待单独决定提交时机与信息。
