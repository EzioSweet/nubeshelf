# 本地 OAuth 回调允许 Loopback HTTP 设计

日期：2026-12-09

## 意图

显式配置的 OAuth `redirectUri` 目前只接受 HTTPS，导致本地开发必须清空字段并依赖请求头推断。允许 Microsoft 官方支持的 loopback HTTP 回调，同时保持公网 HTTP 被拒绝。

## 规则

- 接受绝对 `https://...` URL。
- 接受主机精确为 `localhost` 或 `127.0.0.1` 的 `http://...` URL，端口与路径不限。
- 拒绝其他 HTTP URL，包括疑似 loopback 的 `localhost.example.com`、`127.0.0.1.example.com` 和 IPv6 `[::1]`。
- 空值仍表示按请求域名与协议推断；本设计不改变该行为。

## 方案

复用 `validate_redirect_uri`：先解析 URL，再允许 HTTPS，或仅允许上述两个 loopback 主机的 HTTP。错误提示说明本地例外。初始化与 `/admin` 设置共用该校验，因此行为一致。

备选方案是放开所有 HTTP；它会让公网回调降级为明文，不采用。保留“只能清空推断”的现状则仍要求本地用户理解代理头，也不采用。

## 范围

修改后端校验及测试、错误文案和 README。不改变 OAuth state、Cookie、令牌交换或访问控制。
