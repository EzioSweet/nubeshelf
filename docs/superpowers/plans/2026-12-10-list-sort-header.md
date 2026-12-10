# 列表排序移到表头 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 删除工具栏排序下拉与方向按钮，把排序入口唯一化为列表表头三个可点击列（名称/大小/修改时间），点击语义沿用现有默认方向。

**Architecture:** `lib/sort.rs` 新增表头点击的纯函数 `sort_after_header_click`；`FileList` 新增 `sort_by`/`sort_dir`/`on_sort` 三个 props 并把可排序表头渲染为按钮；`BrowserView` 删除全部工具栏排序控件与样式，只保留把表头点击换算为新排序后调用既有 `apply_sort`/`store.set_sort` 的胶水。

**Tech Stack:** Rust 2024 edition（MSRV 1.92）、Yew + stylist、Trunk 0.22.2 前端构建；测试为 host 侧 `cargo test`（`frontend/src` 内 `#[cfg(test)]`）与 wasm-bindgen WASM 测试（`frontend/tests/browser.rs`，`wasm-pack test --headless --chrome frontend`）。

**Spec:** `docs/superpowers/specs/2026-12-10-list-sort-header-design.md`

## Global Constraints

- 不改排序规则本身：文件夹永远优先、名称忽略大小写、未知 `size`/`modified` 两向最后、稳定排序（`frontend/src/lib/sort.rs` 既有 `sort_items` 及测试全保留）。
- 不改任何后端 API；不把列表改成 `<table>`，表头与行继续读共享 `--listing-row-*` 几何变量。
- `类型`、`操作` 两列不可排序，保持普通文字。
- 网格模式没有排序入口（已拍板的退化），排序状态在 `BrowserStore` 本地切换视图不丢。
- 前端完整构建用 Rust 1.99.1 + Trunk 0.22.2；只跑 host 测试可用 1.92。
- 残留即失败：渲染结果中不存在 `#sortBy` 下拉、工具栏方向按钮；`SORT_OPTIONS` 等已删符号不得再被引用。

## Review Focus

- 点非当前列时用户预期“切过去并按该列惯用方向排”（名称升序、大小/修改时间降序），而非一律升序——Task 1 测试钉住。
- 网格模式用户找不到排序入口会以为排序被删了——Task 3 的 WASM 断言钉住“无 `#sortBy`”这一既定行为，网格仍按列表最后所选排序显示。
- 右对齐列（大小/修改时间）的表头按钮若左缩进，会与行内数值错列——Task 2 样式要求按钮整体右对齐并在验证步目检。
- 只显示箭头不说明方向时键盘/读屏用户无法知道点下去是升序还是降序——Task 2 用 `aria-label` 写明当前方向，且 WASM 测试断言其文本。
- 空目录/加载中/锁定/失败/全局搜索状态下不应冒出表头按钮（无可排序对象）——保持现行由 `BrowserView` 状态分支决定是否渲染 `FileList`，Task 2 的空态断言钉住网格空态文案不变、Task 3 的既有状态测试不得回归。

---

### Task 1: 表头点击语义纯函数（`lib/sort.rs`）

**Files:**
- Modify: `frontend/src/lib/sort.rs`
- Test: `frontend/src/lib/sort.rs` 内 `#[cfg(test)] mod tests`（新增用例）

**Interfaces:**
- Consumes: 既有 `SortBy::{Name, Size, Modified}`、`SortDir::{Asc, Desc}`。
- Produces: `pub fn sort_after_header_click(current: (SortBy, SortDir), clicked: SortBy) -> (SortBy, SortDir)` —— Task 3 的 `BrowserView` 调用它。现有 `default_dir` 语义迁入此函数：名称 Asc、大小/修改时间 Desc。

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn header_click_toggles_current_column_and_uses_default_dir_for_new_column() {
    // 当前列取反
    assert_eq!(
        sort_after_header_click((SortBy::Name, SortDir::Asc), SortBy::Name),
        (SortBy::Name, SortDir::Desc)
    );
    assert_eq!(
        sort_after_header_click((SortBy::Size, SortDir::Desc), SortBy::Size),
        (SortBy::Size, SortDir::Asc)
    );
    // 新列用默认方向：名称升、大小/修改降
    assert_eq!(
        sort_after_header_click((SortBy::Size, SortDir::Desc), SortBy::Name),
        (SortBy::Name, SortDir::Asc)
    );
    assert_eq!(
        sort_after_header_click((SortBy::Name, SortDir::Asc), SortBy::Size),
        (SortBy::Size, SortDir::Desc)
    );
    assert_eq!(
        sort_after_header_click((SortBy::Name, SortDir::Asc), SortBy::Modified),
        (SortBy::Modified, SortDir::Desc)
    );
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path frontend/Cargo.toml header_click_toggles_current_column_and_uses_default_dir_for_new_column`
Expected: 编译失败，`sort_after_header_click` 未找到。

- [ ] **Step 3: 实现 `sort_after_header_click`**

在 `sort_items` 之前新增该函数（签名见 Interfaces）：`clicked == current.0` 时翻转方向，否则 `(clicked, default_dir(clicked))`，其中默认方向逻辑从 `browser_view.rs` 现有 `default_dir` 原样迁来。**不要**改 `sort_items`。

- [ ] **Step 4: 运行确认通过（连同既有排序测试）**

Run: `cargo test --manifest-path frontend/Cargo.toml lib::sort`
Expected: PASS（新用例 + folders-first / nulls-last / case-insensitive 等既有测试不变）。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/lib/sort.rs
git commit -m "feat(frontend): add header-click sort semantics"
```

### Task 2: `FileList` 表头三列变可点击按钮

**Files:**
- Modify: `frontend/src/components/file_list.rs`（props、`HEADINGS`、表头渲染、`.head` 样式）
- Modify: `frontend/tests/browser.rs`（`FileListHarness`、`ThumbSwapHarness` 及另一处行内 `FileList` 调用补齐新 props；新增/扩展 WASM 断言）

**Interfaces:**
- Consumes: `SortBy`、`SortDir`（`crate::lib::sort`）。
- Produces: `FileListProps` 新增必填字段 `pub sort_by: SortBy`、`pub sort_dir: SortDir`、`pub on_sort: Callback<SortBy>`——Task 3 的 `BrowserView` 按此签名传参。三处测试调用点同理补 `(SortBy::Name, SortDir::Asc)` 与空回调。（若编译器还有遗漏的 `FileList` 调用点，grep `FileList` 于 `frontend/src`、`frontend/tests` 补齐。）

- [ ] **Step 1: 改测试（先红）**

在 `frontend/tests/browser.rs`：
- `FileListHarnessProps` 增加捕获排序点击的回显状态（如 `use_state_eq` 存一个 `Option<SortBy>` 并渲染为文本），`on_sort` 把被点列写入该状态；
- 扩展 `file_list_grid_list_empty_and_truncated_notice` 的列表分支断言：
  - `名称`/`大小`/`修改时间` 是 `<button>`（用既有 `button_by_text` 找到）；
  - 当前列（默认 `Name/Asc`）的按钮文本含 `↑`，且 `aria-label` 含“升序”；
  - 点击 `大小` 按钮后回显状态变为 `size`（断言其文本/属性，写明被断言的具体标记于测试中）；
  - `类型`、`操作` 不是按钮：`root.query_selector_all("button")` 中无仅含该文字的按钮。
- 网格分支新增断言：网格下不存在表头排序按钮（卡片按钮之外无含 `修改时间` 的按钮）。


- [ ] **Step 2: 运行确认失败**

Run: `wasm-pack test --headless --chrome frontend`（在仓库根执行；工具不可用时在 Step 4 用 `trunk build` 替代并注明）
Expected: 新断言失败（表头还不是按钮）。

- [ ] **Step 3: 实现表头按钮**

`file_list.rs`：
- `HEADINGS: [(&str, bool); 5]` 改为带可选排序键的列定义，如 `[(&str, bool, Option<SortBy>); 5]`，依次：名称/左/Name、类型/左/None、大小/右/Size、修改时间/右/Modified、操作/右/None。
- 渲染：排序键 `Some(by)` → `<button type="button" class="head-sort" title=… aria-label=… onclick=…>`，回调 `props.on_sort.emit(by)`；当前列标签后追加 `<span aria-hidden="true">↑/↓</span>`（Asc 用 `↑`、Desc 用 `↓`，与已删的工具栏方向符号一致）。`aria-label`：当前列写“按{标签}排序，当前升序，点击改为降序”/“当前降序，点击改为升序”；非当前列写“按{标签}排序”。`None` 列保持现有 `<span>`（右对齐的带 `class="right"`）。
- 样式：新增 `.head-sort`——无边框、`background: transparent`、继承字体与颜色（落入 `.head` 的 `color: var(--text-faint)` 与 0.75rem）、`cursor: pointer`、`padding: 0`；右对齐列的按钮加 `justify-self: end`（或等效使整体靠右）；`:focus-visible` 用与其他按钮一致的 `outline: 2px solid var(--accent); outline-offset: 1px`；悬停时文字变 `var(--text)`。不得改 `.head` 的 `grid-template-columns: var(--listing-row-columns)` 与行几何。

- [ ] **Step 4: 运行确认通过**

Run: `wasm-pack test --headless --chrome frontend`（或 `trunk build --release --locked` 于 `frontend/` 下编译通过）
Expected: PASS——既有 `file_list_grid_list_empty_and_truncated_notice`、缩略图回退等用例不变绿，新增表头断言全过。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/components/file_list.rs frontend/tests/browser.rs
git commit -m "feat(frontend): make list headers clickable sort buttons"
```

### Task 3: 删除工具栏排序，`BrowserView` 接线到 `FileList`

**Files:**
- Modify: `frontend/src/views/browser_view.rs`
- Modify: `frontend/tests/browser.rs`（删除 `browser_sort_select_displays_state_default` 及其 harness 注释中的 sort-select 表述；新增“无 `#sortBy`”断言）
- Test: host 单测（`browser_view.rs` 内既有 `#[cfg(test)]` 保持全绿）＋ WASM 套件

**Interfaces:**
- Consumes: Task 1 的 `sort_after_header_click`、Task 2 的 `FileListProps{sort_by, sort_dir, on_sort}`、`store.set_sort`（不变）。
- Produces: 无新公共接口。

- [ ] **Step 1: 改测试（先红）**

`frontend/tests/browser.rs`：
- 删除 `browser_sort_select_displays_state_default`（`#sortBy` 已定删除），`BrowserViewHarness` 上方注释改述为“工具栏渲染且不存在排序下拉”；
- 新增断言（复用其挂载流程：等工具栏 `#fileSearch` 出现并 tick 若干次后）：`root.query_selector("#sortBy")` 为 `None`，且不存在文本为 `↑`/`↓` 的独立方向按钮。

- [ ] **Step 2: 运行确认失败**

Run: 同 Task 2 Step 2 的命令。
Expected: 新断言失败（`#sortBy` 仍在)。

- [ ] **Step 3: 删除工具栏排序并接线**

`browser_view.rs`：
- 删除：`SORT_OPTIONS` 常量、`sort_value`、`sort_by_value`、`on_sort_change`、`on_toggle_dir`、模块顶部的下拉说明注释、工具栏中 `.sort` 块（label/select/方向按钮）、渲染处的 `sort_options` 收集代码、样式 `.sort` / `.sort-label` / `.sort-select` / `.dir`（含 `:hover`/`:active`/`:focus-visible` 三组规则）。删除后无未用导入残留（`wasm_bindgen::JsCast` 若仅供 select/input 读取则保留给搜索框）。
- 新增：`on_sort_header: Callback<SortBy>`——用当前 `sort_sel` 调 `sort_after_header_click(*sort_sel, clicked)` 得新 `(by, dir)`，再走既有 `apply_sort(by, dir)`（删除 `default_dir` 私有函数，其语义已迁至 Task 1）。
- `FileList` 调用处补 `sort_by={sort_by} sort_dir={sort_dir} on_sort={on_sort_header}`。

- [ ] **Step 4: 运行确认通过**

Run:
```bash
cargo test --manifest-path frontend/Cargo.toml
wasm-pack test --headless --chrome frontend   # 或 (cd frontend && trunk build --release --locked)
```
Expected: host 全绿；WASM 套件全绿（新“无 `#sortBy`”断言通过、既有搜索/README/全局搜索/缩略图用例不回归）。

- [ ] **Step 5: Commit**

```bash
git add frontend/src/views/browser_view.rs frontend/tests/browser.rs
git commit -m "feat(frontend): move listing sort to list headers, drop toolbar sort"
```

### Task 4: 整体验证与目检

**Files:** 无（只验证）

- [ ] **Step 1: 全量构建与测试**

```bash
cargo test --manifest-path frontend/Cargo.toml
(cd frontend && trunk build --release --locked)
```
Expected: 全绿；grep 确认：`grep -rn "sortBy\|SORT_OPTIONS" frontend/src frontend/tests` 无残留（`docs/` 中的计划/设计文档除外）。

- [ ] **Step 2: 目检（trunk serve 或 release 二进制）**

桌面与窄屏各看一次：列表模式下表头三按钮对齐各自列值（大小/修改时间靠右）、当前列箭头正确、点击切换后顺序立变且不重拉列表；切到网格无排序控件但顺序保持；空目录仍为“此目录为空”。
Expected: 与 Review Focus 五项一致，无错位/残留控件。

### Task 5: 网格模式恢复独立排序入口（后续修正，2026-12-10）

用户修正已批准设计第 2 条：网格仍要有排序入口。工具栏下拉+方向按钮恢复，**仅网格模式渲染**，
与列表表头共用同一份排序状态（`sort_sel` / `BrowserStore::set_sort` 不变）。
`default_dir` 已在 Task 1 迁入 `lib/sort.rs`，改为 `pub` 供下拉回调复用，不再在视图层留副本。

- [ ] **Step 1: 改测试（先红）**：`browser_has_no_toolbar_sort` 改为
  `browser_toolbar_sort_only_in_grid_mode`——默认网格下 `#sortBy` 与方向按钮存在；
  点击「列表」后 `#sortBy` 与独立方向按钮消失。
- [ ] **Step 2: 实现**：恢复 `SORT_OPTIONS`/`sort_value`/`sort_by_value`/`on_sort_change`/
  `on_toggle_dir`/`.sort*` 样式与工具栏标记，标记整体包在 `mode == Grid` 条件内；
  `sort.rs` 的 `default_dir` 改 `pub`。
- [ ] **Step 3: 验证**：host 测试全绿、wasm32 测试编译、`trunk build --release --locked`、
  浏览器目检（网格下拉改大小后行序变、切列表表头箭头同步）。
