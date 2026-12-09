# 新拟物派前端重写 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 Yew 前端整体换成双主题新拟物派（同色面、无边框、双段阴影塑形），并补目录搜索、行内复制直链、Markdown 渲染切换三项功能。

**Architecture:** 只消费现有 CSS 变量体系：`styles.rs` 全局 token 按主题换值（亮 `#ededed` / 深 `#2b2e35`），每个组件 `css!` 把边框+实色面逐处改同色凸起/凹陷；新功能均为纯函数库（`lib/search`、`lib/markdown`）+ 组件接线，不动 API 与路由契约。

**Tech Stack:** Yew 0.23 / stylist 0.15.1 / web-sys（加 `Clipboard` feature）/ Trunk 0.22.2（`/home/eziosweet/.asdf/installs/rust/1.99.1/bin/trunk`）

**Spec:** `docs/superpowers/specs/2026-12-09-neumorphic-ui-design.md`

## Global Constraints

- 前端 MSRV 1.84，不加新 crate 依赖（Markdown 手写子集；剪贴板用 web-sys 已有 crate 的 feature）。
- 双主题 token 集必须逐一同名（`styles.rs` 对称性测试）；文本级色对基色对比 ≥4.5，填充/描边 ≥3.0。
- 禁：`transition: all`、`outline: none` 无替代、边框与实色面层（例外仅：二维码白盒、进度填充、原生控件 `accent-color`、媒体黑底、模态遮罩）。
- DOM 契约：卡片打开 `<button>` 须仍是卡内首个交互元素；`?preview=` 路由、localStorage 键 `nubeshelf:theme`/视图模式不变。

## Review Focus

- 剪贴板在非安全上下文/无权限时不可用：须落失败文案而非假成功（Task 3）。
- 搜索查询含大小写/中文/首尾空格，及与既有 2000 项横幅同时出现（Task 4）。
- Markdown 未闭合 `**`、裸 HTML、伪造 `javascript:` 链接：只显字面安全文本（Task 2/5）。
- 文件路径进 URL/JSON 时含 `# % +` 与中文：复制直链必须走 `download_url` 编码再拼 origin（Task 2/3）。
- 焦点描边在 `overflow:hidden` 容器（分段切换）内被裁：须移除该裁切（Task 1/6）。

---

### Task 1: 全局 token 与外壳（styles.rs / index.html / theme_toggle）

**Files:**
- Modify: `frontend/src/styles.rs`（两主题块 + `.shell/.topbar/.nav/.notice` + 全局 reduced-motion/touch/overscroll）
- Modify: `frontend/index.html`（`theme-color` meta 随预绘脚本切换）
- Modify: `frontend/src/components/theme_toggle.rs`（改样式 + 点击同步 meta）
- Test: `frontend/src/styles.rs` 内单测；`frontend/tests/shell.rs`；`frontend/tests/theme.rs`

**Interfaces:**
- Produces: `--neu-raised/--neu-raised-sm/--neu-raised-xs/--neu-recessed/--neu-recessed-sm/--neu-recessed-focus`、`--neu-shadow/--neu-highlight`（两主题同名）；`--listing-row-columns` 暂不动（Task 3 改）。
- 色值定版：亮 `--accent:#9a4a08`（文本/描边共用，5.34）、`--accent-hover:#92400e`、`--success:#146c34`、`--warning:#8a5a07`、`--text-faint:#5d6672`；深按 spec 表。

- [ ] **Step 1: 写失败测试**——改 `styles.rs` 单测：活动导航块断言 `box-shadow: var(--neu-recessed-sm)`、`color: var(--accent)`、`font-weight: 500`，并断言 token 清单含 `--neu-raised` 等六项。
- [ ] **Step 2: 跑测试确认失败** `cargo test --manifest-path frontend/Cargo.toml styles::` → 期望旧断言过、新断言失败（先只改测试运行一次确认红）。
- [ ] **Step 3: 实现**——重写两主题块（同名 token）、外壳类改拟物、加全局规则（reduced-motion 禁过渡、触摸 `touch-action`、安全区顶栏内边距）、`index.html` 预绘脚本同步 meta、`theme-color` 初始为深色基；ThemeToggle 样式改小钮拟物且点击更新 meta。
- [ ] **Step 4: 同步 WASM 测试期望**——`tests/shell.rs` 活动项断言改：背景=基色、阴影含 `inset`、字重 500；`tests/theme.rs` TOKENS 加 `--neu-*`。
- [ ] **Step 5: 跑测试** `cargo test --manifest-path frontend/Cargo.toml` → PASS。

### Task 2: 纯函数库（search / markdown / is_markdown_path / absolute_download_url）

**Files:**
- Create: `frontend/src/lib/search.rs`（`filter_items`、`should_focus_search`）
- Create: `frontend/src/lib/markdown.rs`（`parse_blocks` + `Block`/`Inline` 枚举）
- Modify: `frontend/src/lib/mod.rs`（加 `pub mod search; pub mod markdown;`）
- Modify: `frontend/src/components/viewer/preview.rs`（`is_markdown_path`）
- Modify: `frontend/src/api/preview.rs`（`absolute_download_url(origin, path) -> String`）
- Modify: `frontend/Cargo.toml`（web-sys features 加 `"Clipboard"`）

**Interfaces:**
- `filter_items(items: &[Item], query: &str) -> Vec<Item>`：空/纯空白→全部；否则名称 `to_lowercase().contains(q)`。
- `should_focus_search(key: &str, target_editable: bool) -> bool`：`key=="/"` 且非 editable 才 true。
- `parse_blocks(&str) -> Vec<Block>`；Inline 变体 `Text(String)/Code(String)/Emph(String)/Strong(String)/Link{text,url}`，url 的安全校验在渲染层还是解析层二选一并单测钉死（择一：解析层只收 `http/https/mailto/#//` 开头，其余降为 `Text`）。
- `is_markdown_path(path) -> bool`：`.md`/`.markdown` 不分大小写。

- [ ] **Step 1: 写失败测试**——每文件内 `#[cfg(test)]`：搜索（空查、大小写、中文、空格 trim、斜杠守卫）、markdown（标题/段落/列表/代码块/加粗/行内码/链接降级/未闭合定界符/裸 HTML 按字面）、`is_markdown_path`（`.MD`、无后缀、`.mdx` 不算）、`absolute_download_url`（复用既有 `NASTY` 编码常量）。
- [ ] **Step 2: 写实现** 至测试全绿；`parse_blocks` 只切块与行内片段，不产 HTML。
- [ ] **Step 3: 跑** `cargo test --manifest-path frontend/Cargo.toml` → PASS。

### Task 3: 复制直链组件 + 卡片/列表结构

**Files:**
- Create: `frontend/src/components/copy_link_button.rs`（`CopyLinkButton`，props: `path: String, name: String`）
- Modify: `frontend/src/components/mod.rs`（导出）
- Modify: `frontend/src/components/file_card.rs`（外层 div 包裹、打开钮在前、复制钮同级后置；仅文件）
- Modify: `frontend/src/components/file_list.rs`（第 6 列「操作」表头＋容器卡片化）
- Modify: `frontend/src/styles.rs`（`--listing-row-columns` 尾加 `2.5rem` 一列，两主题同步）

**Interfaces:**
- Consumes: `api::absolute_download_url`（Task 2）、`web_sys::Navigator::clipboard().write_text()`。
- 复制成功：`aria-live=polite` 区域文本「已复制直链」且钮字形变「✓」；失败「复制失败，请手动复制直链或改用下载」且 `aria-label` 同步；`path` 变化复位。
- 网格：复制钮绝对定位右上（外层 `position: relative`）；列表：第 6 列静置。

- [ ] **Step 1: 实现组件**——剪贴板 Promise 失败/缺失路径都走失败分支；origin 取 `window.location.origin()`，取不到时用相对 `download_url`。
- [ ] **Step 2: 改卡片与列表**——保持 `FileCard` 的 `on_open` 与缩略图逻辑不变，仅包一层与加兄弟钮；表头加「操作」右对齐。
- [ ] **Step 3: 跑 host 测试 + 检查** `cargo test --manifest-path frontend/Cargo.toml` PASS；确认 `tests/browser.rs` 的按钮索引假设仍成立（WASM 集在 Task 7 统一复跑/修正）。

### Task 4: 目录搜索 UI（browser_view）

**Files:**
- Modify: `frontend/src/views/browser_view.rs`（搜索状态、`filter_items` 接线、`/` 快捷键、无匹配空状态、工具栏拟物含分段切换修正）

**Interfaces:**
- Consumes: `lib::search::{filter_items, should_focus_search}`（Task 2）。
- 状态：`query: UseState<String>` 受控输入 `id="fileSearch" name="q" type="search" autocomplete="off" spellcheck={false}`，placeholder「搜索当前目录文件名…」，可见标签「搜索」。
- `drive_path` 变化时清 query（`use_effect_with`）；`items` 过滤后喂 `FileList`；查询非空且结果为空且非 loading 时渲独立空状态（含「清除搜索条件」钮），工具栏显 `role=status` 的「筛选出 N 项」。

- [ ] **Step 1: 实现**——窗口 `keydown` 监听在 effect 内注册、清理注销；守卫纯函数已单测。
- [ ] **Step 2: 跑测试** PASS（host 编译 WASM 目标另在 Task 7）。

### Task 5: Markdown 渲染切换（text_preview）

**Files:**
- Modify: `frontend/src/components/viewer/text_preview.rs`（模式状态、切换钮、`render_blocks` 由 `Vec<Block>` 生 Html）

**Interfaces:**
- Consumes: `lib::markdown::{parse_blocks, Block, Inline}`、`viewer::preview::is_markdown_path`（Task 2）。
- 仅当 Ready 且 `is_markdown_path(path)` 显示分段钮「渲染视图/源码视图」（`aria-pressed`，容器 recessed-sm）；默认渲染；路径变化复位。链接新窗 `target=_blank rel="noopener noreferrer"`；标题加平衡换行类；围栏代码块凹陷井。

- [ ] **Step 1: 实现**——取数链路（`raw_text`、取消标志、失败文案）不动，仅在 Ready 分支按模式渲 `<article>` 或原 `<pre>`。
- [ ] **Step 2: 跑测试** PASS。

### Task 6: 其余界面拟物收尾

**Files:** Modify: `components/breadcrumb.rs`、`components/favorite_button.rs`、`components/enrollment_form.rs`、`components/lock_modal.rs`、`components/state_panel.rs`、`components/viewer/{viewer_overlay,image_lightbox,video_player,audio_bar,pdf_preview}.rs`、`views/{setup_view,admin_login,admin_settings,authorize_view,admin_view}.rs`（各文件的 `css!` 块）

**Interfaces:** 消费 Task 1 token；规则照 spec「组件改法」逐处执行（卡 raised lg、输入 recessed、主钮三段阴影、错误井彩字、分段切换去 `overflow:hidden`）。

- [ ] **Step 1: 逐文件改样式**，DOM 与回调不动；二维码白盒、原生 checkbox/select、seek 轨道等功能例外保留并在代码注释标明。
- [ ] **Step 2: 残留扫描** `grep -rn "1px solid" frontend/src` 与填充面 `background: var(--accent)` 应只剩例外清单；`grep -rn "transition: all\|outline: none\|outline-none"` 应零命中（焦点替代除外）。

### Task 7: 全量验收

**Files:** 无新增代码（发现问题回炉对应任务）。

- [ ] **Step 1:** `cargo test --manifest-path frontend/Cargo.toml` → PASS。
- [ ] **Step 2:** `trunk build --release --locked`（在 `frontend/`，用全路径 trunk）→ 成功产新 `dist`。
- [ ] **Step 3:** `cargo test --release --test api_static` → PASS（embed 新 dist）。
- [ ] **Step 4:** 按 bundled web-design-guidelines 复审改动文件，违规逐条修正后重跑 Step 1–3。
- [ ] **Step 5:** WASM 测试集（`tests/*.rs`）如环境允许用 wasm-pack 跑；跑不了则在交付说明写明未跑项与原因（host 测试通过不冒充 WASM 通过）。

---

## Self-Review

- Spec 覆盖：双主题(token→T1) / 全界面(T1+T6) / 搜索(T2+T4) / 复制直链(T2+T3) / Markdown(T2+T5) / 例外清单(T6) / 验收(T7) 全覆盖；指标井与网络字体在 spec 非目标，计划不含。
- 类型一致：`filter_items`、`should_focus_search`、`parse_blocks`/`Block`/`Inline`、`is_markdown_path`、`absolute_download_url(origin, path)` 在 T2 定义、T3–T5 按名消费。
- Review Focus 五项分别落 T3（剪贴板失败）、T4（查询与横幅）、T2/T5（未闭合/伪链接）、T2/T3（编码）、T1/T6（描边裁切）。
