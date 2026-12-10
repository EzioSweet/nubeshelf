# 列表排序移到表头设计

日期：2026-12-10 · 状态：待批准

## 意图与为什么

把文件列表的排序入口从工具栏（下拉 + 方向按钮）搬到列表表头：排序键与它所排序的列相邻，
访客不用在工具栏找控件。工具栏排序控件彻底删除——这是已拍板的取舍（见下）。

## 已拍板的决策（2026-12-10 对话）

1. **完全移除工具栏排序**：`BrowserView` 工具栏的排序下拉（`#sortBy` 三个选项）与 `↑/↓` 方向按钮
   一并删除，对应常量、取值互转函数、事件回调与 `.sort*` / `.dir` 样式随之清理。
2. **排序只能在列表表头改**：网格模式没有表头，因此没有排序入口；网格沿用列表里最后所选的
   排序（排序状态仍在 `BrowserStore` 本地，网格/列表切换不丢）。想改排序需切到列表——接受这一退化，
   不为网格保留工具栏下拉。
   - **2026-12-10 后续修正（用户拍板）**：网格模式仍要有自己的排序入口——工具栏下拉+方向按钮
     恢复，但**仅网格模式可见**；与列表表头共用同一份排序状态（切换模式排序保持、不另存一份）。
     列表模式下工具栏仍然没有排序控件。

## 目标 / 非目标 / 反目标

- 目标：列表模式下 `名称`、`大小`、`修改时间` 三列变为可点击的表头按钮，点击即排序；
  当前排序列带方向箭头。
- 非目标：不改排序规则本身（文件夹优先、名称忽略大小写、未知大小/日期最后、稳定排序全不变）；
  不改后端 API；`类型`、`操作` 两列不可排序（没有对应的排序键）；不把列表改成 `<table>`
  （保持现有 div 网格 + 共享 `--listing-row-*` 几何变量）。
- 反目标（出现即失败）：工具栏残留 `#sortBy` 下拉或方向按钮；表头按钮与行几何漂移（表头必须读
  同一几何变量）；网格模式出现第二个排序入口。（初版口径；后续修正后 `#sortBy` 仅允许出现在
  网格模式，列表模式残留即失败。）

## 方案（已考虑三案，选定第 2 案）

1. 表头排序 + 网格保留工具栏下拉：永不同时出现、能力无损，但留两套入口代码。**未选**——用户选了
   彻底搬移。
2. **完全移除工具栏排序（初版选定，后为修正取代）**：排序入口唯一化为列表表头；网格只沿用最后
   选择。界面最简，代价是网格模式不可改排序。后续修正实际落地为第 1 案的形态（列表表头 +
   网格工具栏，永不同时出现，共用同一排序状态）。
3. 表头与工具栏并存：改动最小，但与“搬到表头”不符，列表里出现两个同步入口。未选。

## 设计

### 点击语义（沿用现有 `default_dir` 口径）

新增纯函数（置于 `frontend/src/lib/sort.rs`，便于 host 单测）：

```rust
pub fn sort_after_header_click(current: (SortBy, SortDir), clicked: SortBy) -> (SortBy, SortDir)
```

- 点击当前列：方向取反（Asc ↔ Desc）。
- 点击其它列：切换到该键，并用现有默认方向（名称 Asc、大小 Desc、修改时间 Desc）。
- `BrowserView` 的 `default_dir` 迁入 `lib/sort.rs` 并改为 `pub`：表头点击经本函数用之，
  后续修正恢复的网格工具栏下拉亦复用同一份默认方向。

### 表头（`frontend/src/components/file_list.rs`）

- `FileListProps` 新增：`sort_by: SortBy`、`sort_dir: SortDir`、`on_sort: Callback<SortBy>`
  （点击只上报被点列；取反/默认方向由 `BrowserView` 用上面的纯函数算好后调
  `apply_sort` / `store.set_sort`，与现行为一致）。
- 表头六列布局不变（图标空列 + 五标签）。`名称`（左对齐）、`大小`、`修改时间`（右对齐）渲染为
  `<button type="button">`，其余两列保持 `<span>`：
  - 当前排序列：标签后加 `↑`（升序）/ `↓`（降序），箭头 `aria-hidden`；
  - 每个可排序表头带 `aria-label` 说明当前方向与点击后果，如“按大小排序，当前降序，点击改为升序”
    （非当前列则为“按大小排序”），并给 `title` 同义提示；
  - 按钮无边框、继承表头字号/颜色（`.head` 的 `--text-faint`），右对齐列按钮整体右对齐，
    保证与行内数值同列；可达焦点样式与其他按钮一致（accent 描边）。
- 表头数据从现有 `HEADINGS: [(&str, bool); 5]` 改为带 `Option<SortBy>` 的列定义，`HEADINGS`
  只在 `FileList` 内使用，不影响外部。

### 工具栏（`frontend/src/views/browser_view.rs`）

最终形态（后续修正后）：工具栏排序块恢复，但整体包在 `mode == ViewMode::Grid` 条件内渲染，
与列表表头共用 `sort_sel`/`apply_sort`。以下初版删除清单是已被取代的中间态（实现于 Task 3，
Task 5 按模式条件恢复）：

- 删除：`SORT_OPTIONS`、`sort_value`、`sort_by_value`、`on_sort_change`、`on_toggle_dir`、
  工具栏中的 `.sort` 块（label + select + 方向按钮）、`sort_options` 渲染代码，
  以及样式 `.sort` / `.sort-label` / `.sort-select` / `.dir`（含 hover/active/focus）。
- 保留：`sort_sel` 状态与 `apply_sort`（改为接收表头点击、算出新 `(SortBy, SortDir)` 后调用），
  `FileList` 调用处传入 `sort_by` / `sort_dir` / `on_sort`。
- 工具栏其余部分（目录内搜索、计数、网格/列表切换）不动。搜索筛选仍按已有排序过滤（`state.items`
  已排序），无需新逻辑。

### 不变的部分

- `lib/sort.rs` 的 `sort_items` 比较规则、文件夹优先、null 最后：不改，仅新增点击语义纯函数。
- `BrowserStore::set_sort`、加载时按当前排序排序：不改。
- 空目录仍是“此目录为空”（无表头、不需要排序）；加载中/锁定/失败/全局搜索等状态不出现表头，
  与现状一致。切换网格↔列表时排序状态保持。

## 测试

- `lib/sort.rs` host 单测：点击当前列取反、点击其它列用默认方向（名称 Asc / 大小·修改 Desc）；
  既有 `sort_items` 测试全保留。
- WASM 测试 `frontend/tests/browser.rs`：
  - 删除 `browser_sort_select_displays_state_default`；`BrowserViewHarness` 注释同步。
    （后续修正后改为 `browser_toolbar_sort_only_in_grid_mode`：网格下 `#sortBy` 存在、列表下消失。）
  - `FileListHarness` 补 `sort_by` / `sort_dir` / `on_sort` props（捕获回调）：
    断言列表模式下三列为按钮、当前列箭头正确、点击 `大小` 表头上报 `SortBy::Size`、
    `类型`/`操作` 不是按钮；网格模式下无表头按钮。
  - 断言列表模式下 `BrowserView` 渲染结果中不存在 `#sortBy`（网格模式下存在）。
- 验证命令：`cargo test --manifest-path frontend/Cargo.toml`（host），以及可行的情况下
  `trunk build --release --locked`（WASM 编译）；WASM 测试套件按现有方式抽查。
