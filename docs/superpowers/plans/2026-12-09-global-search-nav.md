# 顶栏重做 + 全盘搜索索引 + 删收藏/最近 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Stitch 式顶栏（品牌 + 全页面全盘搜索框 + 管理/主题）落地；后端 10 分钟递归爬取建内存索引供全盘搜索；收藏/最近前后端整删；本目录过滤搜索保留并存。

**Architecture:** 后端新增 `search_index` 模块：循环任务每 10 分钟经现有列表缓存广度爬取全盘、建排序索引（点文件排除、锁在查询时按访客过滤），`/api/search` 与 `/api/search/refresh` 只查索引；前端 Shell 顶栏搜索框经 URL `?q=` 驱动 `BrowserView` 的结果态，`/` 快捷键与 dialog 门控在 Shell。

**Tech Stack:** Rust（actix-web + Graph `children`）/ Yew + stylist / Trunk（`/home/eziosweet/.asdf/installs/rust/1.99.1/bin/trunk`）

**Spec:** `docs/superpowers/specs/2026-12-09-global-search-nav-design.md`

## Global Constraints

- 索引上限：条目 100_000、目录 20_000、结果 2000；刷新周期 600s；前端 Building 轮询 3s。
- 锁语义不可破：文件命中须查自身路径锁链，文件夹命中只查父链（自身带锁可命中）；探针错误走既有 `graph_error` 不吞。
- `?q=` 与 `?preview=` 同在查询串时互不覆盖：读取各取各的键，打开文件写 `preview` 时丢弃 `q`。
- 删除收藏/最近不得伤及播放进度（`put_progress`、卡片已看进度、预览续播全部保留）。
- sled 中既有收藏/最近数据留置不读，不做迁移。

## Review Focus

- 锁目录内文件经索引泄漏给未解锁访客（查询时锁过滤是唯一防线，文件夹自身锁的例外不能扩散到内容）。
- 索引 Building/Failed/根已变更时搜索请求不得返回旧根条目或长时间阻塞。
- 删收藏/最近后预览心形残留引用导致编译或运行时错误、进度写入被误删。
- `?q=` 与 `?preview=` 在返回/前进间互相覆盖导致结果或预览丢失。
- 爬取触顶（complete=false）与结果截断（truncated）时前端文案诚实，不假装全盘已搜完。

---

### Task 1: 后端搜索索引模块与端点

**Files:**
- Create: `src/search_index.rs`（`SearchEntry`、`SearchIndex`、`build_entries`、`lock_allows_file/lock_allows_folder` 纯函数、状态机）
- Modify: `src/lib.rs`（`AppState.search_index` 字段；`build_app_state_with` 末尾拉起循环，`Handle::try_current` 守卫）
- Modify: `src/web/mod.rs`（注册 `search`、`search_refresh` 两路由）
- Modify: `src/web/api.rs`（`search`/`search_refresh` handler、`SearchResponse/SearchItemDto`、`graph_error` 复用）
- Test: `src/search_index.rs` 内单测；`tests/api_search.rs`（复用现有 mock Graph 基建；无现成基建则本任务先以纯函数单测 + 手工桩验证，端点测试在 Task 2 后补）

**Interfaces:**
- Produces: `SearchIndex::new()`, `snapshot() -> IndexSnapshot{ready,building,entries:Arc<Vec<SearchEntry>>,root,complete,error:Option<String>}`, `kick(&self, graph:Arc<Graph>, caches:Arc<Caches>, root:String)`（已在构建则合并), `spawn_refresh_loop(self:Arc<Self>, graph, caches, settings:Arc<RwLock<Settings>>)`（600s 周期，未授权跳过）。
- `lock_allows_file(entry:&SearchEntry, locked:&dyn Fn(&str)->bool)->bool` = `!locked(&entry.path)`；`lock_allows_folder` = `!locked(parent_of(&entry.path))`，`parent_of` 本地纯函数含单测。
- 端点响应 JSON（camelCase）：`{ready,building,items:[{id,name,kind,size,modified,path,progress}],truncated,indexComplete}`；未 Ready 时 items 空且 `building:true`（已踢构建）；根不一致视为 Building。
- Consumes: `Graph::list_children`、`Caches.lists`（与 list handler 同缓存法）、`Guard::locked_at`、`filter_hidden`、`page_progress/is_media`、`require_read`、`unlocked_paths`。

- [ ] **Step 1: 写失败测试**——纯函数：`name_matches` 大小写/中文、锁矩阵（文件被祖先锁排除、文件夹自身锁保留、父链锁排除文件夹）、`parent_of`（根的父为根）。
- [ ] **Step 2: 跑确认失败** `cargo test --lib search_index` → 编译错误（模块未建）。
- [ ] **Step 3: 实现模块与端点**——爬取 BFS + 上限 + complete；10 分钟循环；查询时锁过滤（顺序查探针、命中收集后裁 2000）；管理员进度填充同 `listed`。
- [ ] **Step 4: 跑测试** `cargo test --lib search_index` → PASS；`cargo test --test api_static` 不受影响。

### Task 2: 后端删收藏/最近

**Files:**
- Modify: `src/web/api.rs`（删五 handler 与 DTO）、`src/web/mod.rs`（删五服务行）、`src/store.rs`（删收藏/最近读写与单测）、`src/web/rate_limit.rs`（删专属范围若仅供二者）
- Test: `tests/api_state.rs`（删对应场景，保留进度场景）

**Interfaces:** 删除面之外的端点与 `put_progress` 不动。

- [ ] **Step 1: 跑现有相关测试确认基线** `cargo test --test api_state` 记录通过数。
- [ ] **Step 2: 删除** 五端点/服务/存储方法/限流范围/测试场景；全仓 grep 无 `favorite|recent` 功能引用（注释中历史叙述可留）。
- [ ] **Step 3: 跑** `cargo test`（根全套）→ PASS。

### Task 3: 前端路由助手与门控迁移

**Files:**
- Modify: `frontend/src/route.rs`（`search_query_from_query`、`search_query_string`、`route_for_drive_path`，镜像 preview 助手写法）
- Modify: `frontend/src/lib/search.rs`（新增 `search_blocked_by_overlay(preview_active, dialog_present)` 与单测；保留 `filter_items/should_focus_search`）
- Modify: `frontend/src/views/browser_view.rs`（删 `/` 监听 effect 与旧 `search_blocked_by_overlay` 及其单测；`route_for` 改为调 `route_for_drive_path` 的薄包装）

**Interfaces:**
- Produces: `search_query_from_query(&str)->Option<String>`（无键→None，空值→Some("")由调用方判空白）、`search_query_string(&str)->String`、`route_for_drive_path(&str)->Route`。

- [ ] **Step 1: 写失败测试**——route 助手：`?q=a+b%26c` 解码、preview 与 q 同串共存各取其键、无 q 时 None；门控：四组合真值表。
- [ ] **Step 2: 跑确认失败** `cargo test --manifest-path frontend/Cargo.toml --lib` → 编译错误。
- [ ] **Step 3: 实现并迁移**；`cargo test` 前端宿主 → PASS。

### Task 4: 前端删收藏/最近

**Files:**
- Delete: `frontend/src/components/{favorites_panel,recent_panel,state_panel,favorite_button}.rs`、`frontend/src/state/{favorites,recent,panel,snapshot}.rs`、`frontend/tests/panels.rs`
- Modify: `frontend/src/components/mod.rs`、`frontend/src/state/mod.rs`、`frontend/src/api/mod.rs`（删导出）、`frontend/src/api/state.rs` 与 `admin.rs` 中收藏/最近函数、`frontend/src/types.rs`（`Favorite`/`Recent`/`ItemSnapshot` 无引用后删）、`frontend/src/lib/format.rs`（仅面板助手：`kind_icon_for`、`format_ago`、`HIDDEN_ROW_*` 若无引用）
- Modify: `frontend/src/app.rs`（删两 Context、面板挂载与回调、navGroup）、`frontend/src/views/browser_view.rs`（删 PanelStore 依赖与 pending 导航效应）、`frontend/src/components/viewer/viewer_overlay.rs`（删心形与 recent 触摸，保留进度）、`frontend/src/components/viewer/audio_bar.rs`（删 snapshot 心形 prop）、`frontend/src/components/viewer/preview.rs`（删 `favorite_target/recent_target/may_write_preview_state` 及单测，保留 `player_item_id`）

**Interfaces:** `ViewerOverlay` props 不变（心形在内部）；`AudioBarProps` 删除 `snapshot` 字段，调用方同步。

- [ ] **Step 1:** 全仓 grep 列出所有引用点（预期：app/browser_view/viewer_overlay/audio_bar/preview 及各测试 harness）。
- [ ] **Step 2:** 逐文件删除与接线拆除；`cargo test --manifest-path frontend/Cargo.toml --no-run` 编译通过（测试 harness 同步删 Context 提供者）。
- [ ] **Step 3:** `cargo test --manifest-path frontend/Cargo.toml` 宿主 PASS。

### Task 5: Shell 顶栏 Stitch 化 + 全盘搜索框

**Files:**
- Modify: `frontend/src/styles.rs`（`.topbar` 搜索区全局类：`.topSearch` 容器、`.topSearchInput` 凹陷药丸、`.topSearchKbd`、窄屏整行规则；brand/nav 样式按新 DOM 收口）
- Modify: `frontend/src/app.rs`（Stitch 布局：品牌块、`role=search` 表单 `#globalSearch`、管理/退出/主题；`/` 快捷键监听含 dialog 门控；提交导航到当前目录路由或根 + `?q=`）

**Interfaces:**
- Consumes: `route::search_query_string/route_for_drive_path`（Task 3）、`lib::search::{should_focus_search, search_blocked_by_overlay}`、当前 URL 目录解析（`/`→Root，`/admin|/setup|/authorize|/login` 前缀→Root，其余解码拼 `Browser{path}`）。
- DOM 契约：删除 `.navGroup/.nav/.navActive` 依赖后，`tests/shell.rs` 的活动导航测试整删（保留品牌与守卫测试）。

- [ ] **Step 1:** 改 `styles.rs` 全局类与 Shell DOM；宿主编译通过。
- [ ] **Step 2:** WASM `cargo test --target wasm32-unknown-unknown --test shell --no-run` 编译通过（活动导航测试已删）。

### Task 6: 全盘结果组件与 BrowserView 接线

**Files:**
- Create: `frontend/src/api/search.rs`（`search_path(q)`、`refresh_search()`）、`frontend/src/components/search_results.rs`（`SearchResults`：轮询状态机 + 结果行）
- Modify: `frontend/src/api/mod.rs`（导出）、`frontend/src/types.rs`（`SearchResponse/SearchItem` DTO）、`frontend/src/views/browser_view.rs`（读 `?q=`、`body` 分支前插结果态、结果态隐藏工具栏目录过滤框、folder/file 导航回调）
- Test: `frontend/tests/browser.rs` 新增端到端测试（扩现有 fetch 桩：`/api/search` 先 building 后 ready 的场景切换在测试内用 JS 变量计数实现）

**Interfaces:**
- Produces: `SearchResultsProps{query:String, on_open_folder:Callback<String>, on_open_file:Callback<(String,String)>, on_clear:Callback<()>}`；行点击：文件夹传完整虚拟路径，文件传 `(父目录, 完整路径)`。
- Consumes: Task 1 响应形状、Task 3 路由助手、既有 `CopyLinkButton`（文件行）、`kind_icon/format_size/format_date`。

- [ ] **Step 1: 写失败测试**——WASM：种 q 后断言结果行出现且含虚拟路径、Building 文案在 ready 前可见、清空钮存在。
- [ ] **Step 2: 跑确认失败**（单测过滤）。
- [ ] **Step 3: 实现**组件与接线（轮询 3s、取消标志、错误重试调 refresh、横幅文案）。
- [ ] **Step 4: 跑确认通过**；浏览器套件全绿。

### Task 7: 测试 harness 收尾与全量验收

**Files:**
- Modify: `frontend/tests/{browser,viewer,media,shell}.rs`（删收藏/最近机具与断言；删除 `panels.rs`）
- Modify: `frontend/Cargo.toml` 无（web-sys feature 若 `/` 监听需新 API 时在此增补）

- [ ] **Step 1:** `cargo test`（根）+ `cargo test --manifest-path frontend/Cargo.toml`（宿主）→ PASS。
- [ ] **Step 2:** WASM 八套件（admin/theme/shell/browser/viewer/setup/media；panels 已删）全跑 → PASS。
- [ ] **Step 3:** `trunk build --release --locked`（frontend 目录、全路径 trunk）→ 成功；`cargo test --release --test api_static` → PASS。
- [ ] **Step 4:** bundled web-design-guidelines 复审改动文件，修正违规后重跑 Step 1–3；后端起临时实例截图顶栏（setup 页须见搜索框）。

---

## Self-Review

- Spec 覆盖：索引模块/循环/端点→T1；删后端→T2；路由助手/门控迁移→T3；删前端→T4；顶栏→T5；结果组件→T6；验收→T7。spec 非目标（正文检索、Graph $search、数据迁移、进度不动）均有对应任务边界。
- 类型一致：`SearchEntry/SearchResponse/SearchItem`、`search_query_from_query/search_query_string/route_for_drive_path`、`search_blocked_by_overlay(preview_active, dialog_present)`、`SearchResultsProps` 在产出任务定义、消费任务按名引用。
- Review Focus 五项分别落 T1（锁过滤单测与端点测试）、T1（状态机）、T4（harness 收尾 + 进度保留）、T3/T6（q/preview 共存单测与导航回调）、T6（complete/truncated 文案与测试断言）。
