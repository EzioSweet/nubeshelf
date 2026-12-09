# 新拟物派前端重写设计（双主题 · 全界面 · 补三项功能）

日期：2026-12-09 · 状态：待批准 · 模板：`stitch_web_file_indexer_ui.zip`（_1 管理 / _2 预览 / _3 目录）

## 意图与为什么

把现有 Yew + stylist 前端从「深蓝边框 + 实色面」整体换成新拟物派：固定左上光源，
每个元素与背景同色，凸起用外阴影对、凹陷用 inset 阴影对、按下即翻转，层次只由
模糊/偏移两段阴影承担，无边框、无实色填充，字号字重比常规保守。

## 已拍板的决策（2026-12-09 对话）

1. **双主题**：保留深/亮切换。亮色 = Stitch 基色 `#ededed`；深色另定同光源深灰基。
2. **全界面**：目录、预览、顶栏、弹窗、面板、setup、管理员登录/设置、授权页统一。
3. **补功能**（仅这三项，指标井与 Material 网络字体不做）：目录内搜索、行内复制直链、
   Markdown 渲染/源码切换。不新增后端接口；图标保留现有 emoji/SVG。

## 目标 / 非目标 / 反目标

- 目标：全部可见面同色拟物；悬停收影、按下翻凹、焦点显式描边；三项新功能可用；
  通过 `cargo test`（前端 host 测试）与 `trunk build`。
- 非目标：不改 API/路由语义（预览 `?preview=`、视图模式本地存储、排序本地状态保持现状）；
  不做 Markdown 表格/脚注/任务列表/语法高亮/远程图片；不引新依赖（手写安全子集渲染）；
  不把列表改成 `<table>`（保持现有 div 网格行，避免动 DOM 契约）。
- 反目标（出现即失败）：任何新边框/实色面/大字重回潮；嵌套交互元素（复制按钮不得进卡片按钮内）；
  未转义 HTML 注入；`transition: all`；`outline: none` 无替代。

## 设计令牌（`frontend/src/styles.rs` 全局层）

两个主题块必须定义**相同** token 集（现有对称性测试继续成立），只换值：

| token | 亮色（Stitch） | 深色（同光源） |
|---|---|---|
| `--bg / --surface / --surface-raised / --surface-hover / --track` | 全部 `#ededed` | 全部 `#2b2e35` |
| `--neu-shadow`（右下暗影色） | `#c4c4c4` | `#1b1d22` |
| `--neu-highlight`（左上高光色） | `#ffffff` | `#3c414b` |
| `--neu-raised` | `8px 8px 16px shadow, -8px -8px 16px highlight` | 同式，换深色两色 |
| `--neu-raised-sm` | `4px 4px 8px …` | 同式 |
| `--neu-raised-xs`（小按钮悬停） | `2px 2px 5px …` | 同式 |
| `--neu-recessed` / `--neu-recessed-sm` | raised 的 inset 版 | 同式 |
| `--neu-recessed-focus` | inset，暗边换 `rgba(180,83,9,.28)` | inset，暗边换琥珀半透 |
| `--text` | `#1f2937` | `#eceef1` |
| `--muted` | `#525866` | `#aab1ba` |
| `--text-faint` | 调深到与基色对比 ≥4.5（Stitch 无此级，约 `#5d6672`，实现时验算） | `#8f97a1`（已验 4.60） |
| `--accent` | Stitch `#b45309` 对基色仅 4.29，作填充/图标/描边用；文本级强调改用 `--accent-hover` 的深琥珀 `#92400e`（6.06），活动态文字走文本级 | `#e8a33d`（6.30，文本填充同用） |
| `--danger` | `#b91c1c`（5.53） | `#ff8a75`（5.92） |
| `--success` | `#146c34` 级（≥4.5，实现时验算，Stitch `#15803d` 为 4.28） | `#63c78a`（6.52） |
| `--warning` | `#8a5a07` 级（≥4.5，Stitch/Yellow700 不足） | `#e5b83c`（7.28） |
| `--border / --hairline` | `transparent`（保留 token 名，新样式不再引用；残留引用也自动变无边框=拟物） | 同左 |
| `--accent-soft / --danger-soft` | 保留半透值兼容残留引用，新样式改凹陷+彩字 | 同左 |
| `--radius-lg / --radius / --radius-sm` | `24px / 16px / 12px` | 同左 |
| `--shadow / --shadow-lg` | 别名到 raised / raised 大档（兼容未改到的模态阴影引用） | 同左 |
| `--font-sans` | `Inter, system-ui, …`（本地有 Inter 则用之，无网络字体） | 同左 |

对比度口径（实现时脚本验算后定值）：正文 ≥4.5、图标/填充/描边 ≥3.0。已验算：
亮 ink 12.54 / muted 6.09；深 ink 11.69 / muted 6.28。

全局规则（styles.rs）：`prefers-reduced-motion` 时关全部 transition/animation；
`button,a,input,select,textarea,label` 加 `touch-action: manipulation`；`<html>`
设 `-webkit-tap-highlight-color: transparent`、`overscroll-behavior` 按指针类型；
顶栏左右内边距纳入 `env(safe-area-inset-*)`；`.topbar` 去边框用基色；`.nav` 凸起、
`.navActive`/`[aria-expanded="true"]` 改凹陷+文本级强调色+字重 500（需同步改测试）。

## 组件改法（每处 `css!` 逐个落地，不改行为/DOM 语义）

- **卡/面板/模态框**：无边框、同色面、`var(--neu-raised)`、圆角 `--radius-lg`；
  遮罩（scrim/overlay）保留深色半透（功能例外：压暗背景才能衬托媒体与模态）。
- **输入/下拉**：去边框，`--neu-recessed` 凹陷；`:focus` 走 `--neu-recessed-focus`；
  `<select>` 保留原生控件，仅换容器样式（Windows 深色下显式 bg/color 用 token，
  原生箭头不变）。
- **按钮**：分三档——主按钮 raised→悬停 raised-sm→按下 recessed-sm，强调色只作文字/图标色；
  小图标钮 raised-sm→xs→凹陷；幽灵/取消钮同小钮档，静色 muted 字。全部
  `:focus-visible` 用 `outline: 2px solid var(--accent); outline-offset: 2px`（Stitch 为 3px，
  2px 防溢出容器裁切；任何 `outline: none` 必须有此替代，品牌链接的 Stitch 原写法不照抄）。
  过渡只列举 `box-shadow, color, transform`，禁止 `all`。
- **分段切换**（网格/列表、Markdown 渲染/源码）：容器 recessed-sm + 内边距 + 间距（去掉
  `overflow: hidden` 否则焦点描边被裁）；活动段 raised-sm + 强调字；非活动段透明静色，
  悬停加深字色。保留 `aria-pressed`。
- **文件行/卡**：列表行悬停翻 recessed-sm、按下 recessed；网格卡悬停收影 + `translateY(-2px)`
  （reduced-motion 时全局关过渡且不位移）。标题字重封顶 500，数值保持 `tabular-nums`。
- **进度条**：轨 recessed-sm 药丸，填充保留强调色实填（功能指示，非面层）。
- **错误/警告/成功提示**：去边框去填充，recessed-sm 井 + 对应彩色字 + `role=alert/status` 保留。
- **预览媒体**：图/视频/PDF 舞台保留深底或仅加凹陷井衬边（媒体自身黑底为功能例外）；
  音频条 raised 底栏，seek 轨 recessed、填充强调色、滑块 raised-sm。
- **二维码白盒**（enrollment）：保留 `#ffffff` 背景（扫码可读性功能例外），外加 raised 影。
- **字阶收敛**：卡片标题 1.05–1.2rem/500（原 600 与 1.35rem 下调），正文 0.85–0.95rem，
  标签 0.75rem；长文件名容器加 `min-w-0`/截断（沿用已有 line-clamp/ellipsis）。

## 三项新功能

### 1. 目录内搜索（`BrowserView` 工具栏）
- 纯函数 `lib/search.rs::filter_items(&[Item], &str) -> Vec<Item>`：查询 trim 后按名称
  大小写不敏感包含过滤；空查询返回全部。host 单测覆盖。
- 控件：`<input type=search name=q autocomplete=off spellcheck=false>`，标签可见「搜索」，
  placeholder「搜索当前目录文件名…」（`…` 非 `...`）；受控值随状态同步。
- 本地状态（沿排序/视图模式先例，不进 URL；预览的 `?preview=` 独占查询串不与之纠缠），
  目录路径变化时清空（搜的是当前目录）。
- 快捷键：按 `/` 且焦点不在 input/textarea/select/contentEditable 时聚焦搜索框
  （纯函数 `lib/search::should_focus_search` 单测；窗口监听在 effect 中注册/注销）。
- 无匹配：独立空状态「没有匹配的文件或目录」+「当前目录下未找到包含该关键词的资源，
  请尝试更换关键词。」+「清除搜索条件」按钮；查询非空时工具栏显「筛选出 N 项」`role=status`。
- 与现有「仅显示前 2000 项」横幅共存（横幅描述目录本身，搜索描述过滤结果）。

### 2. 行内复制直链（新组件 `components/copy_link_button.rs`，仿 `favorite_button` 形态）
- 卡片结构调整（关键约束）：卡片本体仍是单个 `<button>`（嵌套按钮无效），改为外层
  `div` 包裹：打开按钮在前、复制钮为**同级兄弟**后置。网格模式复制钮绝对定位卡右上；
  列表模式新增第 6 列「操作」（`--listing-row-columns` 加 `2.5rem`，表头同步加「操作」）。
  仅文件显示（文件夹无直链）。DOM 顺序保持「打开钮在复制钮前」，已有按索引取卡片的
  WASM 测试契约不破（实现后复跑该测试集确认；若破则同步修测试）。
- 复制内容：绝对地址 = 当前 origin + `download_url(path)`（`api/preview.rs` 新增纯函数
  `absolute_download_url(origin, path)`，单测覆盖编码）。剪贴板走 `navigator.clipboard.writeText`
  （web-sys 加 `Clipboard` feature），失败（无权限/非安全上下文）回退为按钮文案提示
  「复制失败，请改用下载」类下一步文案，绝不静默假成功。
- 反馈：按钮 `aria-label="复制 {name} 直链"`，冠静区 `aria-live=polite` 播报「已复制直链」/
  失败句；成功时字形切 ✓、路径变化时复位（不引定时器，免清理竞态）。

### 3. Markdown 渲染切换（`lib/markdown.rs` 纯解析 + `text_preview` 渲染）
- 判定：路径后缀 `.md/.markdown`（不分大小写）才出切换钮，纯函数置于 `viewer/preview.rs`
  （如 `is_markdown_path`），单测覆盖。
- 解析（手写安全子集，不引依赖）：块级标题 `#`–`######`、段落、无序/有序列表、引用、
  分隔线、围栏代码块；行内代码、**加粗**、*斜体*、`[text](url)` 链接（仅 `http/https/mailto`
  及 `#`/`/` 开头，余者只显文字）、`![alt](url)` 只显 alt 文字（不远程取图）。未闭合定界符
  按字面输出；源 HTML 一律按纯文本（复用现有「文本节点转义」立场，不 `inner_html`）。
- 视图：渲染模式挂 `<article>`，标题 `text-wrap: balance`、代码块凹陷井、链接新窗加
  `rel=noopener noreferrer`；源码模式 = 现有 `<pre>` 原样。模式钮 affix 于预览盒顶（Stitch _2 式分段切换），
  `aria-pressed`，路径变化复位到渲染模式。
- Toggle 标题用标题式文案「渲染视图 / 源码视图」；无 Markdown 文件不渲染切换钮，
  行为与现文本预览完全一致。

## 测试与验收

- 更新已钉旧样式的断言：`styles.rs` 单测（活动导航块）、`tests/shell.rs`（活动项背景/字重）、
  `tests/theme.rs`（token 清单加 `--neu-*`）。
- 新增 host 单测：`lib/search`、`lib/markdown`、`is_markdown_path`、`absolute_download_url`。
- 验收顺序：`cargo test --manifest-path frontend/Cargo.toml` → `trunk build --release` →
  `cargo test --release --test api_static`（后端 embed 新 dist）→ 按 bundled
  web-design-guidelines 对改动文件做 `file:line` 复审并修正违规。
- 残留扫描：改后 `grep "1px solid"` 与 `background: var(--accent)`（填充面）应只剩
  功能例外（二维码白盒、进度填充、原生控件 accent-color）。

## Builder 自检（自查，未另派子代理）

- 已答：三项功能落点（搜索在 BrowserView、复制钮须为卡片兄弟节点、Markdown 走
  TextPreview 不动取数链路 `/api/raw`）均由现有代码决定，不需再问。
- 我的裁量（请在批准时顺带确认）：列表加第 6 列「操作」放复制钮；搜索不进 URL 且按
  目录重置；Markdown 渲染默认开、图片语法只显 alt；亮色文本强调色比 Stitch 略深一档
  （对比度 ≥4.5 优先于与模板逐字节一致）。
- 仍开着但不改变建法：深色基色 `#2b2e35` 为我的取值，批准即认可其明暗档位。
