# 顶栏重做（Stitch 式）+ 全盘搜索索引 + 删收藏/最近 设计

日期：2026-12-09 · 状态：待批准 · 前置：`2026-12-09-neumorphic-ui-design.md`（已落地提交 3000058、8052560）

## 意图

顶栏完全对齐 Stitch 三页的页眉形态（品牌方块 + 中央凹陷搜索 + 右侧动作钮）；
收藏与最近访问前后端整删；搜索从「本目录过滤」之外再加**全盘搜索**：
后端每 10 分钟向 Graph 全量爬取并在内存建搜索索引，搜索请求只查索引。

## 已拍板（2026-12-09 对话）

1. 全盘搜索路线：**递归爬目录建索引**（非 Graph 搜索端点）；索引 10 分钟刷新一次并缓存。
2. 收藏/最近：**前后端全删**（接口、存储读写、前端组件/状态/心形按钮）。
3. 本目录过滤搜索与全盘搜索**并存**；顶栏全盘搜索**所有页面显示**。

## 后端：搜索索引（新模块 `src/search_index.rs`）

- `SearchIndex` 持有 `RwLock<IndexState>`：状态 `Empty | Building | Ready | Failed{message}`、
  条目 `Arc<Vec<SearchEntry>>`（`id/name/kind/size/modified/path(虚拟路径)`，构建后按路径排序）、
  `root`（构建时根）、`complete`（是否触顶截断）、`built_at`。
- 构建任务（启动时在 `lib.rs` 的 `build_app_state_with` 后拉起 tokio 循环）：
  每 10 分钟一轮，未授权（无 client_id/未授权）跳过；广度优先自虚拟根起，
  经现有列表缓存（`caches.lists`，与 `/api/list` 同 Key 同 TTL）或 `Graph::list_children`
  拉真实目录；点文件（`filter_hidden`）不入索引也不下钻；文件夹入队下钻（含带锁目录——
  索引面向服务者本人，锁在查询时按访客过滤，见下）。上限：条目 100_000、目录 20_000，
  任一触顶或单目录 `truncated` 置 `complete=false`。成功整表替换；失败保留旧表（有表时
  继续服务并记 `last_error`，无表时 `Failed`）。
- `POST /api/search/refresh`（`require_read`）：强制踢一轮构建（并发时合并为进行中的一轮），
  返回当前状态快照。根设置变更（PUT settings 后根变化）在查询时发现根不一致即踢构建并报 Building，
  不服务旧根条目。
- `GET /api/search?q=`（`require_read`）：`q` trim 后为空/超 200 字 → 400；
  索引未 Ready → 踢构建并返回 `{ready:false, building:true, items:[], truncated:false, indexComplete:false}`；
  Ready 后按名大小写不敏感子串过滤，再**按访客解锁集过滤锁**：文件查 `guard.locked_at(自身路径)`
  （错误不吞、走既有 `graph_error` 映射），文件夹只查父链（自身带锁仍可命中、内容不下泄）；
  结果上限 2000 → `truncated`；管理员附加播放进度（复用 `page_progress`/`is_media`）。
  响应：`{ready, building, items:[{...,path,progress}], truncated, indexComplete}`。

## 后端：删收藏/最近

删 `web/api.rs` 的 `list_favorites/add_favorite/remove_favorite/list_recent/add_recent` 与 DTO、
`web/mod.rs` 五个服务注册、`store.rs` 对应读写与限流中专属范围、相关单元测试；
`tests/api_state.rs` 删除对应场景。sled 中旧键留置不读（不迁移、不清库）。

## 前端：顶栏（`app.rs` Shell + `styles.rs` 全局类）

- 布局对齐 Stitch：品牌（已有 logo 凸起方块 + 标题截断）→ 中央搜索框 → 管理/N退出登录/主题钮。
  新增全局类 `.topSearch/.topSearchInput` 等：凹陷药丸、`/` kbd 提示（窄屏隐藏）、窄屏整行换行。
- 搜索框所有页面显示：`role=search`、可见/aria 标签、「搜索全盘文件…」placeholder、
  `name=q autocomplete=off spellcheck=false`；提交 → 导航到当前目录路由（非浏览页则根）
  并写 `?q=`（push，预览参数被替换）；空词提交 = 清除 q。
- `/` 快捷键归顶栏：在 Shell 注册（目标不可编辑、非修饰键、页面无 `role=dialog` 时才聚焦
  `#globalSearch`）；BrowserView 内的旧快捷键删除，`lib/search::should_focus_search` 保留，
  门控纯函数 `search_blocked_by_overlay` 移到 `lib/search.rs` 配单测。
- 路由工具进 `route.rs`：`search_query_from_query` / `search_query_string`（镜像既有 preview 助手）、
  `route_for_drive_path`（把 BrowserView 内的 `route_for` 提升共享）、当前 URL → 目录路由解析。

## 前端：全盘结果（`browser_view` + 新 `components/search_results.rs`）

- `?q=` 非空且非空白时主区域被搜索结果取代（失败/锁等既有状态优先）；工具栏本目录过滤框
  在结果态隐藏（功能仍在，两者不并行生效）。
- 结果组件状态机：载入中 → Building 时每 3 秒轮询同一 q（卸载/换 q 取消）→ Ready 列表/空态/错误
  （Error 带「重新索引」钮调 refresh 后继续轮询）；`indexComplete=false` 显示索引不完整提示，
  `truncated` 显示「仅显示前 2000 项」横幅（与列表横幅同文案新样式）。
- 结果行显示：图标、名称、**虚拟路径**（单行截断、mono）、大小/日期（tabular-nums）；
  文件行带同级复制直链钮。点击文件夹 → 导航该目录；点击文件 → 导航其父目录并 `?preview=` 打开
  （原子导航，复用既有面板跳转模式的写法规约）；「清除搜索」回当前目录无 q。
- 播放进度在结果行保留（admin），与列表一致。

## 前端：删收藏/最近

删组件 `favorites_panel/recent_panel/state_panel/favorite_button`、状态 `state/{favorites,recent,panel,snapshot}`、
API 客户端对应函数、`types` 中 `Favorite/Recent/ItemSnapshot`（无引用后）、`lib/format` 仅供面板的助手；
`app.rs` 删两个 Context 与面板挂载；`BrowserView` 删 PanelStore 依赖与 pending 导航效应；
`viewer_overlay` 删心形钮与「最近」触摸记录（保留播放进度写入）、`audio_bar` 删 snapshot 心形 prop；
`tests/panels.rs` 整套删除，`tests/{viewer,media,browser}.rs` 中收藏/最近机具（harness 的 Context、断言）改写删除，
`preview.rs` 的 `favorite_target/recent_target/may_write_preview_state` 与单测删除（`player_item_id` 保留）。

## 测试与验收

- 后端：`search_index` 纯函数单测（查询过滤 + 锁过滤矩阵：文件被祖先锁排除、文件夹自身锁保留命中、
  已解锁 cookie 放行）；如现有 mock Graph 基建可复用，再加索引构建与 `/api/search` 的端点测试。
- 前端：宿主单测（路由 q 助手、门控纯函数）；WASM 更新 browser/viewer/media harness 并新增
  全盘结果端到端测试（桩 `/api/search` 响应：building→ready 轮询、结果行含路径、空态、文件夹/文件导航断言其一）。
- 验收：`cargo test`（根）+ 前端宿主 + 全部 WASM 套件（删 panels 后）+ trunk build + `api_static` release；
  再按 bundled web-design-guidelines 复审改动文件；截图顶栏（setup 页已可见搜索框）。

## Builder 自检

- 已答：三项拍板已定；索引的进程内单例与 10 分钟循环、锁的查询时过滤、q 的 URL 语义、
  结果打开方式均由现有代码先例决定（列表缓存、面板跳转写法、preview 查询互斥）。
- 我的裁量（批准时确认）：结果态隐藏本目录过滤框；索引上限 10 万条/2 万目录、结果上限 2000；
  Building 时前端轮询 3 秒、错误态给「重新索引」；sled 旧收藏/最近数据留置不读。
- 非目标：不做正文检索、不做 Graph $search、不迁移旧收藏数据、不动播放进度功能。
