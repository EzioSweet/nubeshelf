# Loopback OAuth 回调 HTTP 支持 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 允许显式 OAuth 回调使用 `http://localhost` 和 `http://127.0.0.1`，其他 HTTP 仍拒绝。

**Architecture:** 在现有 `validate_redirect_uri` 中增加精确 loopback 主机例外；初始化与设置端点继续共用该函数。

**Tech Stack:** Rust、Actix Web、`url`、sled。

**Spec:** `docs/superpowers/specs/2026-12-09-loopback-oauth-redirect-design.md`

## Global Constraints

- 公网 HTTP 回调必须继续返回 400。
- loopback 例外只匹配精确主机 `localhost` 与 `127.0.0.1`。
- 空 `redirectUri` 的推断行为不变。
- 不改变 OAuth 令牌、Cookie 或访问控制语义。

## Review Focus

- `localhost.example.com` 与 `127.0.0.1.example.com` 不得被误放行。
- 带端口与路径的 loopback URL 必须可用。
- 非 loopback HTTP 与 IPv6 `[::1]` 必须仍被拒绝。
- 初始化与 `/admin` 设置必须通过同一校验规则。

---

### Task 1: 放宽校验并更新文档

**Files:**
- Modify: `src/web/api.rs`
- Test: `src/web/api.rs`
- Test: `tests/api_auth.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: `validate_redirect_uri(&str) -> Result<(), ApiError>`
- Produces: 同一函数接受 HTTPS 与两个精确 loopback 主机的 HTTP。

- [x] **Step 1: 写失败测试**

在 `redirect_uri_validation_accepts_only_absolute_https_urls` 中加入应接受的 `http://localhost:8080/api/auth/callback` 与 `http://127.0.0.1:3000/cb`，并重命名测试。将 `http://localhost.example/cb`、`http://127.0.0.1.example/cb`、`http://[::1]:8080/cb` 加入拒绝用例。扩展 `settings_put_with_a_valid_https_redirect_uri_persists_it`，覆盖 loopback HTTP 的保存。

- [x] **Step 2: 运行测试确认失败**

Run: `cargo test --lib redirect_uri_validation_accepts_https_and_loopback_http_urls`
Expected: FAIL，loopback HTTP 被拒绝。

- [x] **Step 3: 实现最小校验例外**

在 `validate_redirect_uri` 中允许 `scheme == "https"`，或 `scheme == "http"` 且 `host_str()` 精确为 `localhost` / `127.0.0.1`。更新错误提示。

- [x] **Step 4: 更新 README**

说明本地可直接登记并填写 `http://localhost:8080/api/auth/callback` 或 `http://127.0.0.1:8080/api/auth/callback`；其他 HTTP 仍拒绝，IPv6 loopback 不受支持。

- [x] **Step 5: 运行验证**

Run: `cargo test --all-targets && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check`
Expected: PASS。

- [x] **Step 6: Commit**

```bash
git add src/web/api.rs tests/api_auth.rs README.md docs/superpowers/specs/2026-12-09-loopback-oauth-redirect-design.md docs/superpowers/plans/2026-12-09-loopback-oauth-redirect.md
git commit -m "fix(oauth): allow loopback HTTP redirect URIs"
```
