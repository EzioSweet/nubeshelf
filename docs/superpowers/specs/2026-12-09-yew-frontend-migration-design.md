## 附录 A：已批准设计

### 决策与范围

- 用户选择原地一次性重写，主要目标是移除 npm/Node，由 Rust 统一构建。
- Yew 0.23 + yew-router；`frontend/` 为独立 crate 和 lockfile，后端 MSRV 与业务代码保持不变。
- `stylist 0.15.1` 对应 Yew 0.23，使用 `css!`、`global_style!`、`<Global />` 和 `yew_integration`；不启用运行时 parser。
- 原生 video/audio 替代 xgplayer；原生 controls 外观可随浏览器变化，不另写一套播放器皮肤。
- 保留全部页面、API、访问控制、中文文案、主题、浏览/预览、TOTP、收藏、最近和续播行为；不增加新功能或 SSR。
- Trunk 0.22.2 输出 hash JS/WASM 到 `dist/static/`，保留 `.gitkeep`，dev proxy 原样转发 `/api`；Docker 完全移除 Node。

### 状态与异步约束

- Config/Me 由 shell 统一刷新；setup → private admin → admin reauthorize → browser 的 guard 顺序不变。
- Browser latest-wins 且加载时保留旧列表；Favorites 全局共享、乐观更新、写失败回滚；Recent 五分钟去重；Panel 单槽和一次性 pending handoff。
- 所有认证变更 await Config refresh；所有监听器和异步回调在 unmount 后不得留下副作用。
- 未知 API 错误 code 原样保留；非 JSON/空响应使用 status fallback。

### 样式约束

- 深色 `:root` 和亮色 `[data-theme="light"]` 的 token 集合保持一致。
- `_listing.scss` 的共享几何变成 CSS 自定义属性；组件 scoped style 使用编译期 stylist 宏。
- 保留 index.html 提前读取 `nubeshelf:theme` 的 inline script，避免 WASM 启动前闪烁。
- 原 SCSS 文本扫描改为 computed-style、响应式和真实交互测试。

### 媒体约束

- 不自动播放；`loadedmetadata` 后一次性恢复并按实际 duration clamp。
- timeupdate 十秒门限，pause/seek/close flush，ended 发送 `{position_ms: duration_ms, duration_ms}`。
- resume 未落地不得写 0；主动 seek 解除保护；零/未知 duration 不视为完成。
- 仅管理员且有 item id 时写进度；后台失败不阻断播放；关闭/切换时先上报再 pause。
- 视频全屏 Esc 先退出全屏；方向键仅图片导航；audio bar 不锁滚动。

### 风险接受

- 原地重写期间可能暂时不可运行。
- WASM 首包和编译时间可能增加，release 使用 wasm-opt，本次不引入复杂拆分。
- 完整构建使用较新 Rust/Trunk，后端单独构建仍保留 1.82 MSRV。
- 现有 594 个测试以行为矩阵替换，不追求机械保持数量。
- 真实 Microsoft/TOTP/媒体条件不可用时必须报告未验证项，不能用截图或单元测试冒充端到端通过。

### 官方资料

- Yew 0.23 入门与 MSRV: https://yew.rs/docs/getting-started/introduction
- Yew Router: https://yew.rs/docs/concepts/router
- Yew 测试: https://yew.rs/docs/more/testing
- stylist 文档: https://docs.rs/stylist/latest/stylist/
- stylist Yew 集成: https://docs.rs/stylist/latest/stylist/yew/index.html
- Trunk 资产: https://trunk-rs.github.io/trunk/guide/assets
- Trunk 配置: https://trunk-rs.github.io/trunk/guide/configuration/
- Trunk proxy: https://trunk-rs.github.io/trunk/guide/advanced/proxy.html
