# NubeShelf

**English** | [简体中文](README.zh-CN.md)

A self-hosted, single-user OneDrive web drive. One Rust binary (the frontend is embedded), browse directories in the browser, preview images/text/PDFs, play audio and video (with resume), favorites, and recent visits. An admin can list directories in `/admin` and set one unified password to lock those subtrees (enter it once, everything opens for 7 days). Read-only: no upload/delete/rename.

Access model: **public read-only by default** — anyone can browse, preview, play, and download; the admin signs in to `/admin` with a 6-digit authenticator code (TOTP) to turn public access off, change settings, or reset the authenticator. There is no site password, no username/password accounts, and no user table.

- Backend: Rust + Actix Web + sled (embedded KV store, holds all persistent state)
- Frontend: Yew (Rust/WASM) + Trunk + stylist; the build output is embedded into the binary with `rust-embed`
- No config file; settings do not read environment variables: the CLI has only `--listen` and `--data-dir` (plus a localhost-only `admin recovery` maintenance subcommand), and everything else is edited in the web UI and stored in sled. The one exception is the log level, which `RUST_LOG` can adjust (by default this site's and access logs go to stderr, so startup and request logs work out of the box; `RUST_LOG=warn` narrows them, `=debug` widens them to dependencies)

Design docs: `docs/superpowers/specs/2026-12-01-onedrive-drive-design.md`; admin TOTP and public read-only access: `docs/superpowers/specs/2026-12-08-admin-totp-design.md`.

---

## 1. Register an Azure app

NubeShelf reads OneDrive through the Microsoft Graph authorization-code flow, so you need your own app registration (free; personal and work/school accounts both work).

1. Open [Azure portal → Microsoft Entra ID → App registrations](https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade) → **New registration**.
2. Under **Supported account types**, pick one:
   - Personal OneDrive → *Accounts in this organizational directory only* (single tenant) or *Any organizational directory and personal Microsoft accounts*;
   - Work/school accounts (including E5 developer subscriptions) → *Accounts in my organizational directory only* (**single tenant**).
   - The `tenant` field in nubeshelf accepts `organizations` (work/school), `consumers` (personal), or a tenant ID typed directly.
3. **Redirect URI**: choose the **Web** platform and enter

   ```
   https://your-domain/api/auth/callback
   ```

   It must match the callback URL nubeshelf actually uses byte for byte (scheme, host, port, path). **An explicitly configured callback URL normally must be `https`**; for local development you can use `http://localhost:8080/api/auth/callback` or `http://127.0.0.1:8080/api/auth/callback`, and both the setup wizard and `/admin` accept them. Other `http` addresses are still rejected, and IPv6 loopback `http://[::1]:...` is not supported. You can also leave the field empty and let the backend infer the URL from the access host and `X-Forwarded-Proto`; for a real deployment, register a public `https` domain.
4. Note the **Application (client) ID** → that is `client_id` in the setup wizard.
5. **Certificates & secrets** → **New client secret**, and note down its **value** → `client_secret`. A secret is shown only once; leave the page and it is gone.
6. **API permissions** → Add a permission → **Microsoft Graph → Delegated permissions**, and check only these two:
   - `Files.Read` — read-only access to the user's own files (enough, and minimal)
   - `offline_access` — obtain a refresh token, otherwise you must sign in to Microsoft again every time the access token expires
   `Files.ReadWrite` is not needed: nubeshelf is a read-only drive.
7. With a work/school tenant, click **Grant admin consent**. Without it the consent page fails with `AADSTS65001`. Personal accounts (`consumers`) have no such button; skip this step.
8. (Enterprise/school tenants only) Under **App registration → Authentication → Advanced (optional)**, keep "Supported account types" consistent with step 2; `tenant` may be `organizations` or the tenant ID itself.

> An E5 developer subscription must be renewed every 90 days in the developer program, or Microsoft cleans up the tenant and its files. nubeshelf is only a browsing frontend and takes no responsibility for data custody.

## 2. Build

### 2.1 Build order (important)

**Build the frontend first, then build/test the backend.**

Note that **the MSRV and the full build toolchain are not the same thing**:

- **Both frontend and backend require MSRV 1.92, edition 2024** (`rust-version` / `edition` in the root and `frontend/` `Cargo.toml`). Building only the backend needs 1.92; an older toolchain fails at compile time with an error that gives no hint at the cause. Dependencies are also resolved for 1.92 (`cargo +1.92 update` pins 1.92-compatible versions).
- **A full build (frontend + backend) uses Rust 1.99.1**: this repo pins toolchain 1.99.1 + Trunk 0.22.2 for the frontend build, and the Docker frontend stage uses the same version (the backend MSRV is proven by the `rust:1.92-alpine` image pinned exactly in the Docker backend stage; see section 5). The frontend build needs no Node.

```bash
# One-time frontend tooling (skip the second line if trunk 0.22.2 is already installed)
rustup target add wasm32-unknown-unknown
cargo install --locked trunk --version 0.22.2

(cd frontend && trunk build --release --locked)
cargo build --release
```

Why: `rust-embed` reads `frontend/dist/` **when compiling the backend crate**. Getting the order wrong does not fail the build; it produces a binary whose pages return 503 ("frontend assets not built yet").

The same applies to `cargo test`: `tests/api_static.rs` needs a real `index.html` and Trunk assets (`static/*.js`, `static/*_bg.wasm`) in `frontend/dist`, so **running `cargo test` in a freshly cloned repo fails** (the cases return 503). Run `(cd frontend && trunk build --release --locked)` first, then `cargo test`.

### 2.2 Development mode

```bash
# Terminal 1: backend
cargo run -- --listen 127.0.0.1:8080 --data-dir ./data

# Terminal 2: frontend dev server (Trunk, proxies /api → 127.0.0.1:8080, see frontend/Trunk.toml)
cd frontend && trunk serve
```

Open `http://localhost:3000` in the browser (the `[serve]` port in `frontend/Trunk.toml`). Frontend changes need no backend restart; `trunk serve` rebuilds and hot-reloads on source changes.

### 2.3 Tests

```bash
cargo test --manifest-path frontend/Cargo.toml   # frontend Rust tests (host side; WASM-only tests via wasm-pack test --headless)
cargo test                                       # backend (build the frontend first)
```

### 2.4 Release check (run once before releasing)

```bash
cargo test --release --test api_static
```

The default `cargo test` runs with `debug_assertions`, under which rust-embed reads `frontend/dist` **from disk** in debug builds — i.e. a plain `cargo test` does not test the exact bytes embedded into the binary. Only `--release` takes the embed path (`include_bytes!` + compile-time key table), so this command is part of the release process, not optional.

## 3. Run

```bash
./target/release/nubeshelf --listen 0.0.0.0:8080 --data-dir /data
```

| Flag | Default | Description |
|---|---|---|
| `--listen <addr>` | `0.0.0.0:8080` | Listen address and port |
| `--data-dir <dir>` | `./data` | The only writable directory; sled data lives in `<dir>/app.db/` |

No other flags, no config file, settings do not read environment variables. Site title, public-access switch, playback mode, and Azure credentials are all changed in `/admin` and written to sled.

After startup, the console (stderr; in Docker, `docker logs`) prints the listen address, per-request access logs (method, path, status, bytes, duration), and error/warning lines for server/API 5xx errors and background search-index rebuilds. Paths are logged without query strings, so an OAuth callback `code` never reaches the logs. The log level defaults to `nubeshelf=info,actix_web=info` and can be adjusted with `RUST_LOG` (`RUST_LOG=warn` narrows it, `=debug` widens it to dependencies) — with no adjustment you get this site's and access logs out of the box.

The only maintenance subcommand must run while **the service is stopped** (sled holds the data directory exclusively): `nubeshelf admin recovery --data-dir ./data`; see "Legacy instances: migration and recovery" in section 4.

## 4. Setup wizard and admin sign-in

### First-time setup (`/setup`)

1. Open the home page after startup. If the instance was **never configured** (sled has no `client_id` yet) you are taken to `/setup` automatically. If it is configured but has no Microsoft grant yet, the admin is taken to the **authorization guide page** `/authorize`, while anonymous visitors see a read-only page explaining that the admin has not connected OneDrive.
2. Stage one is a form covering all Azure and site settings:
   - **Redirect URI**: prefilled with `https://your-domain/api/auth/callback` inferred from the current host. **Register this address in Azure first** (section 1, step 3). For local development you can enter `http://localhost:8080/api/auth/callback` or `http://127.0.0.1:8080/api/auth/callback`; leave it empty to infer from the host.
   - **tenant**: `organizations` (work/school/E5), `consumers` (personal OneDrive), or pick "Custom" and type a tenant ID directly.
   - **client_id / client_secret**: the values from your Azure app registration.
   - **Site title / site logo**: the topbar text; add an emoji or an image URL (`https://…/logo.png`, `/logo.png` both render as an image; anything else is shown as text).
   - **Root folder**: a `/Photos`-style path; empty or `/` means the whole OneDrive (enter an existing folder path; existence is not validated — a nonexistent path makes the listing error), changeable later in `/admin`; the directory-protection list is interpreted as virtual paths (relative to the root) and re-anchored against the new root after a change.
   - **Playback mode**: `redirect` (Microsoft direct link, zero server bandwidth) or `proxy` (relayed through this server).
3. Click **Save and bind authenticator** → the page switches to a QR code → scan it with an authenticator app (Microsoft Authenticator, 1Password, Google Authenticator, …) → enter the **6-digit code** it shows → **Confirm and finish binding**.
4. After binding succeeds, click **Sign in to Microsoft** (the button on this page, or the same-named button on `/authorize`) → Microsoft account consent → back to the home page, where you see the file listing.

**Nothing is submitted before the code is confirmed.** Stage one only stages the settings, the TOTP secret, and a pending-binding record valid for 15 minutes; a wrong code writes no real configuration, and after expiry you just fill the form again. An instance allows only one pending binding at a time — **a second browser gets 409** (`enrollment_in_progress`) and cannot steal or replace the QR code. The QR code is the only copy of the code; refreshing the page fetches it again via `GET /api/setup/qr`; to start over, click **Cancel** under the QR code (`DELETE /api/setup`).

`setupRequired` means only **never configured** (no `client_id` yet), so the wizard is a true "first time" entry: it closes as soon as configuration is submitted, and after that an unauthorized instance only ever shows `/authorize`. All settings from then on live behind the **Admin** link (`/admin`) in the navigation bar.

### Admin page (`/admin`)

`/admin` is the only admin page, and the **Admin** link in the topbar is always visible:

- **Not signed in**: shows a 6-digit code input. A correct code issues a 7-day admin session cookie; the topbar then gains a **Sign out** link.
- **Settings**: site title, logo, playback mode, root folder; the **public access** switch (see the next section); **directory protection** (protected-folder list + unified password; see "Directory protection" below); Azure tenant / client_id / client_secret / redirect URI; at the top, a **Connected / Not connected** indicator (from `authorized` in `/api/config`, i.e. whether a refresh token exists in sled) and a **Reauthorize** button (jumps the whole page to the Microsoft sign-in).
- **Admin security → Reset authenticator**: when you change phones or lose the authenticator, first enter the current code from the authenticator, then scan the new QR code and confirm. Once the new code is confirmed the old authenticator is void immediately, and **admin sessions on other devices lose validity too**.
- The favorites and recent-visits overlays are shown to admins only.

Details:

- **Empty means unchanged.** `client_secret` is never echoed back, so it is always an empty input; empty = unchanged, a new value = replace. The same goes for `tenant`. `siteTitle` / `siteLogo` are written literally — clearing them clears them. An empty `redirectUri` means "infer from the host"; but the page submits only **changed** fields, so a stored explicit URL can be replaced but not cleared — to go back to inference, type the inferred address back in exactly. **Exception: clearing the root folder means reset to `/`** (clearing = whole drive again, not "unchanged"; entering `/` does the same). The directory-protection password likewise keeps its value when empty (a new value replaces it and immediately invalidates old unlocks); clearing "protected folders" really clears the list (nothing is protected any more).
- Changing tenant / client_id / client_secret / redirect URI invalidates the saved grant (a refresh token belongs to the app registration that issued it). The page asks for a confirmation checkbox before saving, and after saving prompts you to click **Reauthorize** and sign in to Microsoft again.
- After saving credential changes, the page says reauthorization is required. Even if the page reloads, you only land on `/authorize`, never back in the setup wizard — `setupRequired` asks "has it ever been configured", not "is there a token", so **even a typo'd credential is recoverable** (say, one wrong character in `client_secret`): on `/authorize`, **Go to admin page** takes you to `/admin`.

### Public access

**Public full read-only access is the default**: anyone can browse, preview, play, and download without signing in. The **public access** switch in `/admin` → can turn it off — when off, all of those reads require an admin session and anonymous visitors are directed to `/admin`.

Two things are unrelated to this switch:

- **Favorites, recent visits, and playback progress are always admin-only**: public visitors cannot see the entry points, and `/api/list` does not return `progress` to them either.
- **Directory protection (the unified folder password) applies in both modes**; public access does not bypass directory locks.

### Directory protection

Maintain two things under **Directory protection** in `/admin`: the **protected folders** list (multi-line text, one path per line) and one **unified password**, then save. Rules:

- Paths in the list are **virtual paths relative to the root folder** (the same as the paths you see in the browser address bar, e.g. `/Photos`, `/Private/Docs`). After the root folder changes, the list is re-interpreted against the new root. A wrong path (nonexistent) simply protects nothing and does not error — the same as the root-folder field.
- A matched **directory and its subtree** requires this one password to browse/preview/play/download; entering `/` in the list protects the whole root. Individual files cannot be protected.
- **Enter once, everything opens**: a correct password issues a 7-day unlock cookie during which every protected directory opens directly, no repeated prompts. The cookie carries the password version, so **changing the password immediately invalidates all old unlocks** (an unlocked browser shows the prompt again on next refresh); changing only the list keeps unlock state.
- The password is **stored only as a PBKDF2-HMAC-SHA256 hash** (random salt, 200,000 rounds), never in plaintext, and the settings page never shows the original password. Five consecutive wrong unlock attempts from one address / thirty site-wide (5-minute window) return 429.
- **A list without a password, or an emptied list, both mean no protection** (there is no password to unlock with; locking everyone out helps no one). To disable protection, clear the list; leaving the password hash behind is harmless.
- `.password` files already on the drive **no longer take effect** (the UI still hides all dotfiles). After upgrading from an old version, if you want to keep protecting directories, list them under "Directory protection" and set a password there.

### Legacy instances: migration and recovery

**Instances with an old site password** (deployed before this branch): `/admin` shows a migration form instead of the code input directly. Enter the **old password** → the system creates a migration binding record and shows a QR code → scan it, enter the 6-digit code to confirm. On success the old password is deleted entirely, the new authenticator takes over, and all sessions issued before the migration become invalid at the same time.

**Instances without an old site password whose authenticator is lost**: there is no web entry point; only local operation works.

1. **Stop the service** (sled holds the data directory exclusively).
2. On the machine running the data directory, run:

   ```bash
   nubeshelf admin recovery --data-dir ./data
   ```

   `--data-dir` must match the one used at service start (default `./data`). It works before or after the subcommand: `nubeshelf --data-dir ./data admin recovery` is equivalent. The command prints a one-time token to stdout only; the store keeps only its hash, valid for 15 minutes.
3. Restart the service, open `/admin/recover` (the "use a local recovery token" link on `/admin` leads there too), paste the token → scan the QR code → enter the 6-digit code to confirm.

After redemption the token is void immediately, and it replaces any existing pending binding; if the following binding then expires, the token cannot be reused — just run the command again. The existing secret is **not deleted** before confirmation, so running the command by mistake leaves no authentication gap; replacement happens only on successful confirmation, and all old sessions are invalidated.

### API overview

Page routes: `/setup` (only when `setupRequired`), `/admin`, `/admin/recover`, `/authorize` (only admins can start authorization), `/*path` (the file browser). `/admin` and `/admin/recover` decide what they show from their own state; the landing logic (`setupRequired` → `/setup`; private instance and not an admin → `/admin`; admin unauthorized → `/authorize`; otherwise the file browser) never steals them away.

Endpoints fall into exactly three gating classes, there is no fourth:

- **Public**: `GET /api/config` (seven fields: `siteTitle`, `siteLogo`, `publicAccess`, `adminConfigured`, `setupRequired`, `migrationRequired`, `authorized`; **no Azure prefill, `rootPath` is admin-only** — the full settings including `rootPath` come only from `/api/settings` to admins, and public `/api/config` is still those seven fields), `GET /api/me` (`{adminAuthenticated, canRead}`, `canRead = publicAccess || adminAuthenticated`).
- **Read** (anonymous when `publicAccess` is on): `/api/list`, `/api/stream`, `/api/preview`, `/api/raw`, `/api/thumb`, `/api/unlock`, `/api/search`, `/api/search/refresh`.
- **Admin-only**: `GET/PUT /api/settings`, `GET /api/auth/start`, `GET /api/auth/callback`, `/api/favorites` (GET/POST/DELETE), `/api/recent` (GET/POST), `PUT /api/progress`, and all binding/migration/recovery endpoints (`/api/admin/*`). `POST /api/logout` belongs to none of the classes: it only clears this browser's session cookie and returns 200 to everyone.

`POST /api/login` (`{code}`) verifies the 6-digit code and issues a session — the only everyday sign-in path. Three other write paths need no existing session but each needs a different proof: `POST /api/setup` (unconfigured instances only), `POST /api/admin/migrate` (old site password), `POST /api/admin/recover` (local recovery token). `POST /api/setup` only stages, never submits; submission is `POST /api/setup/confirm`, and likewise for `/api/admin/enrollment/confirm`. QR-code, binding-state, settings, and session-related responses carry `Cache-Control: no-store` and never return a TOTP secret or an `otpauth://` URI. Failures of login, setup confirmation, migration, recovery, reset, and directory-protection unlock are rate-limited: 5 per 5 minutes per direct peer address, 30 per 5 minutes instance-wide, with `429 rate_limited` beyond that. `X-Forwarded-For` is never trusted (the source address is the direct peer). A successful authentication clears this address's counter; the instance-level counter is cleared only by setup confirmation, never by ordinary login.

## 5. Docker

```bash
docker build -t nubeshelf .
docker run -d --name nubeshelf -p 8080:8080 -v nubeshelf:/data nubeshelf
```

Or skip building and use the shipped `docker-compose.yml` (image published at `quay.io/eziosweet/nubeshelf:0.1.1`): `docker compose up -d`. The service definition (port, `/data` volume, restart policy) lives in that file.

The image is a three-stage Alpine/musl build (see `Dockerfile`): `rust:1.99.1-alpine` installs the wasm32 target + Trunk 0.22.2 and runs `trunk build --release --locked` for the frontend → `rust:1.92-alpine` builds the backend as a static `x86_64-unknown-linux-musl` binary → `alpine:3.22` runs it. The backend stage is pinned exactly to MSRV 1.92 (a green build is the contract); the full-build 1.99.1 toolchain is only for the frontend stage (see 2.1). Frontend output is copied into the backend stage **before** `cargo build --release` for the reason given in 2.1.

The runtime image contains only `/usr/local/bin/nubeshelf` and `ca-certificates`; `/data` is a volume and sled data lives inside it. The container runs with exec form, so `docker stop` sends SIGTERM.

Reverse-proxy + TLS (certbot) example:

```yaml
services:
  nubeshelf:
    image: nubeshelf
    restart: unless-stopped
    ports: ["127.0.0.1:8080:8080"]
    volumes: ["nubeshelf:/data"]

  nginx:
    image: nginx:alpine
    restart: unless-stopped
    ports: ["80:80", "443:443"]
    volumes:
      - ./nginx.conf:/etc/nginx/conf.d/default.conf:ro
      - /etc/letsencrypt:/etc/letsencrypt:ro
```

## 6. Reverse proxy

nubeshelf needs to know "the domain and protocol the user actually used", and two things depend on it:

1. **The `Secure` flag on cookies**: when https is detected, admin-session and unlock cookies both carry `Secure`.
2. **Redirect-URI inference**: with `redirectUri` empty in settings, the callback URL is assembled from the `X-Forwarded-Proto` scheme plus the `Host` header.

So when TLS terminates at the proxy, forward these two headers:

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header Host              $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header X-Real-IP         $remote_addr;
    # Audio/video in proxy mode is a streamed response; disable buffering or playback will stutter
    proxy_buffering off;
    client_max_body_size 0;
}
```

Key points:

- `proxy_set_header Host $host` cannot be omitted. Without it, `Host` becomes `127.0.0.1:8080`, the inferred callback URL no longer matches the one registered in Azure byte for byte, and Microsoft will refuse authorization.
- `X-Forwarded-Proto` decides whether cookies carry `Secure`. Without it, https access is treated as an http scenario and cookie behavior becomes inconsistent.
- If you do not want to depend on inference, set the **redirect URI** explicitly in `/admin` to `https://your-domain/api/auth/callback`. Local development may use `http://localhost:<port>/...` or `http://127.0.0.1:<port>/...`; other HTTP addresses are still rejected by the backend.
- Large-file download/playback is streamed forwarding; `proxy_buffering off` (or Nginx's `X-Accel-Buffering: no`) avoids memory buildup and first-byte delay.

## 7. Feature overview

| Feature | Description |
|---|---|
| Access modes | Public full read-only by default (browsing, preview, playback, download); the **public access** switch in `/admin` can turn it off so only admins can read |
| Admin sign-in | Enter the authenticator app's 6-digit TOTP code on `/admin` to get a 7-day session; the **Admin** topbar link is always present, and after sign-in a **Sign out** link appears |
| Directory browsing | Breadcrumbs, grid/list toggle, and folders-first sorting (in list mode, click a header — Name/Size/Modified — to sort, with ↑/↓ on the active column; clicking the active column reverses direction, clicking another column sorts in its default direction; in grid mode use the toolbar dropdown + direction button; both share one sort that survives mode switches); at most 2000 items per directory, beyond that a "Only the first 2000 items are shown" notice appears |
| Global search | The topbar search box searches file names drive-wide (press `/` to focus; the background index rebuilds every 10 minutes and can be refreshed immediately via `POST /api/search/refresh`; while the index is not ready it says so and polls), clicking a result opens its folder (folders) or the file preview |
| Root folder | Default `/` (the whole OneDrive). Set a folder path like `/Photos` in the setup wizard or `/admin` (enter an existing folder path; existence is not validated — a nonexistent path makes the listing error); the browser navigates virtual paths, the root itself shows as `/`, breadcrumbs show no upper levels, and you cannot escape above the root. Changing the root takes effect immediately with no reauthorization, and changing back to `/` restores the whole drive; changing the root does not affect unlock state (the unlock cookie only proves the password and carries the password version, unrelated to path and root); the directory-protection list uses virtual paths and is re-interpreted against the new root. Favorites/recent entries are virtual-path snapshots — after a root change old entries can 404 or point at a same-named path under the new root; they are not migrated automatically; playback progress is keyed by file id and is unaffected by root changes |
| Previews | Image lightbox (left/right within the same directory), text (≤1 MiB), embedded PDF |
| Thumbnails | Image and video cards use `/api/thumb`; when Microsoft has no thumbnail, fall back to the type icon instead of a broken image |
| Playback | Video overlay player and audio bottom bar, with seeking (Range) |
| Resume | Reports progress every 10 seconds during playback and on pause/close; reopening resumes where you left off, cards show "watched xx%", finishing clears it. **Admin-only** |
| Favorites | Click the heart in the preview to favorite; the Favorites overlay in the navigation bar lists snapshots, clicking jumps to the containing directory and opens the item. **Admin-only** |
| Recent visits | Opening any preview is recorded, deduplicated within 5 minutes per file, keeping the latest 200. **Admin-only** |
| Admin settings | `/admin`: site title / logo / playback mode / root folder, public-access switch, directory protection (protected-folder list + unified password), Azure credentials and reauthorization, authenticator reset |
| Download | The **Download** action in the preview overlay (and the audio bar), via `GET /api/stream?path=…&download=1`, preserving the original file name (`Content-Disposition: filename*=UTF-8''…`); `# ? ' % space Chinese emoji` all save correctly. A file card is itself a button and cannot nest a download button, so this lives in the overlay |
| Directory locks (directory protection) | In `/admin` "Directory protection", list protected folders (virtual paths relative to the root, one per line) and set a unified password: matching directories and their subtrees need the password (enter it once, everything opens for 7 days); only the PBKDF2 hash is stored (random salt, 200,000 rounds), wrong attempts are rate-limited to 429 after 5 failures; all dotfiles are hidden in the UI. **Public access does not bypass it**. **Upgrade note**: `.password` files already on the drive no longer lock anything — to keep protecting directories, list them in "Directory protection" and set a password |
| Theme | All colors/rounding/fonts converge in `frontend/src/styles.rs` (stylist global styles) — change that one file to reskin; built-in dark + light themes, the toggle is remembered in localStorage (key in `frontend/src/lib/theme.rs`, matching the preload inline script in `frontend/index.html`) |
| License | BSD 3-Clause; see `LICENSE` in the repo root |

## 8. Manual verification checklist

End-to-end verification with real credentials (run it yourself after deployment):

1. `(cd frontend && trunk build --release --locked) && cargo build --release` passes.
2. Start with an empty data directory: `./target/release/nubeshelf --listen 127.0.0.1:8080 --data-dir /tmp/nubeshelf-e2e`.
3. Open the browser → `/setup` → fill in real Azure credentials → **Save and bind authenticator** → scan the QR code → enter the 6-digit code → **Confirm and finish binding** → sign in to Microsoft → see the file listing. Before confirming, deliberately enter a wrong code once: the configuration must not be submitted and the page must stay on the QR code.
4. Before turning off public access, open the same address in another browser (or an incognito window) with no session: browsing, preview, playback, and download should all work.
5. `/admin`: when not signed in it shows the 6-digit code input; entering the current code from your authenticator opens the settings page; the topbar gains a **Sign out** link.
6. `/admin` → turn off **public access** → an anonymous browser refresh must be asked to sign in as admin (`/api/*` returns 401) while the admin can still read; turn it back on and anonymous reading returns.
7. Browsing / breadcrumbs / grid-list toggle; sorting: in list mode click a header (Name/Size/Modified) to toggle ascending/descending with the correct arrow on the active column, in grid mode use the toolbar dropdown + direction button, and the sort survives mode switches; image lightbox left/right; video playback with seeking; audio bar; text and PDF previews.
8. Special-character files (`# ? ' % space Chinese emoji`) open and download, with the correct download file name (the download entry is at the top right of the preview overlay).
8b. Image/video cards show thumbnails; files without a Microsoft-provided thumbnail fall back to the emoji icon, with no broken images.
8c. Favorite / unfavorite; recent visits list what you just watched; close mid-playback and reopen to resume, with the listing showing "watched xx%". These appear only in an admin session.
9. Directory protection: in `/admin` "Directory protection", enter two lines (e.g. `/Photos`, `/Private/Docs`) plus a unified password and save; open a new incognito window into any protected directory → prompt, correct password enters, the next protected directory opens without a prompt; the 6th wrong attempt within the window returns 429; deep-link file URLs are still blocked; putting a `.password` file on the drive no longer triggers any lock. **Run this with public access on too**; after changing the password and saving, an unlocked browser's refresh must prompt again and the old password must be rejected.
10. `/admin` settings: change the site title (the topbar updates immediately); set the site logo to an image URL (the topbar shows the image); switch `streamMode` to `proxy` and video still plays; changing credentials triggers the reauthorization flow (confirmation checkbox before saving, `authorized` shows disconnected after saving).
11. **Reset authenticator**: `/admin` → Reset authenticator → enter the current 6-digit code → scan the new QR code → enter the new code to confirm. Afterwards the old authenticator can no longer sign in, and **admin sessions in other browsers are kicked out**.
12. **Old-password instance migration**: start with a data directory from before this branch removed the site password → `/admin` shows the migration form → enter the old password → scan the QR code → enter the 6-digit code to confirm → the new authenticator works, the old password is invalid.
13. **No-password instance recovery**: stop the service → `nubeshelf admin recovery --data-dir <dir>` → note the printed one-time token → restart → `/admin/recover` → paste the token → scan the QR code → enter the 6-digit code to confirm → admin is usable.
14. **Root folder (initial setup)**: start another empty data directory, fill `/Photos` in stage one of the setup wizard, finish binding and Microsoft authorization; the home page shows only that directory's content, the root displays as virtual `/`, and the breadcrumb has no upper level (no `/Photos` layer under the root).
15. **Root folder (change in `/admin`)**: change the root in `/admin` to another folder path; it takes effect immediately with no reauthorization (no jump to reauthorization, still connected); unlock state is global (only the password version matters), so a root change does not invalidate it and no re-entry is needed; favorite entries point at same-named relative paths under the new root and may 404, which matches snapshot semantics.
16. **Root folder and directory protection**: with `/` in the list, virtual `/` is locked and opens only after the correct password (i.e. the whole root is protected); after changing the root to `/Photos`, `/2024` in the list locks Photos/2024 under the new root (virtual view).
17. **Change the root back to `/`**: fill in `/` (or clear the root-folder field in `/admin`) and the whole drive returns; breadcrumbs and upper levels are visible again.
18. **Nonexistent root folder**: save a nonexistent path as the root; the listing shows an error instead of a blank page, and changing back to a valid path resumes browsing.
19. Docker: `docker build -t nubeshelf . && docker run -p 8080:8080 -v nubeshelf:/data nubeshelf` → repeat the key items of 3–9.

## 9. Known limitations

- **Playback formats depend on the browser**: mp4(H.264/AAC)/webm/mp3/flac and other natively supported formats play; whether mkv, HEVC, DTS, etc. work depends on the browser. No transcoding — an explicit tradeoff.
- **Direct-link expiry**: `redirect` mode uses Microsoft download direct links valid for about 1 hour. Seeking within a normal episode is unaffected; seeking long after playback starts may 403. `proxy` mode re-resolves the direct link per request, so it has no such problem.
- **sled is still beta (0.34)**: it stores credentials and session keys alike. If data breaks, delete `data/app.db/` and rebuild — that means reauthorization and all old sessions invalidated (lost progress/favorites are disposable, credentials must be re-entered).
- **First-setup exposure window**: before the code is confirmed, `/setup` and `POST /api/setup` on an unconfigured instance are open to anyone who can reach it — the first visitor can bind their own authenticator and authorize their own Microsoft account (`/api/auth/*` requires an admin session, which has been tightened). **Finish initialization on a trusted network before exposing it publicly**: i.e. complete `/setup` (Azure/site settings → scan QR code → 6-digit confirmation) and Microsoft authorization. While a pending binding record exists, other browsers only get 409 and cannot steal the QR code; but this only narrows the window to "the first visitor", it does not close it.
- **The authenticator is the only credential**: no site password, no username/password, no recovery codes. A lost authenticator can only be recovered locally with `nubeshelf admin recovery --data-dir <dir>` (service stopped), nowhere else. After a reset or recovery completes, admin sessions on all devices are invalidated and the 6-digit code must be entered again.
- **Public access is on by default**: the moment setup finishes, the site is readable by everyone. To make it private, turn it off in `/admin`; do not count on the default.
- **`GET /api/progress` is not implemented** (the design doc §6.4 listed it). Per-file playback progress is returned in bulk by the `progress` field of `GET /api/list`, and a deep-linked file has no `itemId` to ask about, so this read endpoint has no caller; during implementation it was deleted together with its tests, to avoid leaving an unused path in a security-sensitive API. Writes remain `PUT /api/progress`.
- **A 405 on page routes has an empty body** (only `Allow: GET, HEAD`). The JSON error envelope is the `/api/*` contract, not the page routes'; under `/api/*` everything still uses the JSON envelope, including unknown paths, wrong methods, and query-string parse failures.
- **The callback address can only be replaced, not reset to "infer by leaving empty".** Once an explicit address is stored, clearing it in `/admin` and saving does not erase it (empty = unchanged). To go back to host inference, type the inferred address back in exactly (the field's hint shows it).
- **Directory protection is one global password**: enter it once and all protected directories open (no per-directory unlocks); changing the password immediately invalidates all old unlock cookies. An empty list, or a list with no password set, protects nothing; protected targets can only be set by an admin in `/admin`, and `.password` files on the drive no longer lock anything.
- **Read-only**: no upload, delete, rename, move; no multi-account, sharing links, WebDAV, Office document previews, video transcoding, or external subtitles.
- **Favorites/recent entries are snapshots**: a rename or move on the OneDrive side makes old entries 404 after clicking (v1 does not chase renames).
- **Single instance**: sled holds the data directory exclusively; the same directory cannot be served by two processes.
