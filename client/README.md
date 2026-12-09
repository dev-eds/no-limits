# PS5 Payload Hub — desktop client

A Tauri v2 desktop client that wraps the existing **PS5 Payload Hub** page from
`../web/` and adds two local services:

1. **HTTP and HTTPS servers on this computer** that serve the hub to the Tauri
   window, to localhost, and to LAN devices (`http://192.168.1.100/` and
   `https://192.168.1.100/` in this setup).
2. **A DNS resolver** that applies the [nanoDNS](https://github.com/drakmor/nanoDNS)
   override list, resolving the PlayStation/PSN domains to **this computer's LAN
   address** (auto-detected, `192.168.1.100` here) where the hub is listening.

> Screenshots are not included in this repository so that local network
> addresses are not published. Run the client to see the hub, Wobkot, DNS and
> settings panels.

## What is inside

- `site/index.html`, `site/apps.js` — the original hub UI from `../web/`, served
  verbatim with Local DNS and Wobkot added to the Settings/config area.
- `site/local.css`, `site/local.js` — client-only additions (config rows, DNS and
  Wobkot modals, live query table, domain matcher, console-address detection).
- `src-tauri/src/http.rs` — axum server, embedded assets and the small local API.
- `src-tauri/src/dns.rs` — UDP (and TCP when permitted) DNS server with upstream
  forwarding and a bounded query log.
- `src-tauri/src/net.rs` — LAN IPv4 detection and `auto` target/listener resolution.
- `src-tauri/src/wobkot.rs` — imported Wobkot assets, writable runtime folder and
  payload readiness checks.
- `autoloader/` — source for the customized Really No Limits offline shortcut
  installer, plus its `build_really_no_limits.ps1` build script.
- `src-tauri/assets/shortcut.elf` — the built offline installer embedded in the
  client.
- `src-tauri/src/domains.rs` — the nanoDNS masks, exceptions and shell-style
  wildcard matcher, with unit tests.
- `src-tauri/src/broker.rs` — the privileged port helper used on Linux/macOS so
  ports 53, 80 and 443 work without running the app as root.
- `src-tauri/src/config.rs` — JSON configuration.

## Quick start

```powershell
cd client
npm install
npm run dev
```

The same commands work on macOS and Linux (`npm install && npm run dev`).

The app starts both servers before opening the window:

```
[hub] serving the hub on http://127.0.0.1/
[hub] LAN hub URL http://192.168.1.100/
[hub] HTTPS hub on https://127.0.0.1/
[hub] LAN HTTPS URL https://192.168.1.100/
[hub] DNS resolver on 127.0.0.1:53, 192.168.1.100:53 (target 192.168.1.100), UDP
```

The Tauri window loads the hub from the localhost URL, so the app and a normal
browser see exactly the same page. The DNS answer uses the LAN address so other
devices (for example the PS5) can reach the hub too.

### Probes and CORS

The hub checks payload ports directly from the page. In the Tauri window,
WebView2 runs with web security disabled (and site isolation trials off), so
those cross-origin probes work and the console stays clean. Normal browsers use
`mode: "no-cors"` for the same calls: the requests still reach the services and
no CORS errors are logged, but responses are opaque, so the setup scan can only
confirm that a port responds, not fingerprint the page body.

WebKit (macOS/Linux) and Android WebView have no equivalent switch, so the app
skips those flags there and the hub falls back to the same `no-cors` probing a
normal browser uses.

Because the Tauri window disables the same-origin policy on Windows, only load
trusted local content in it. The hub and its API are served by this app.

## Console address detection

The hub reuses wobkot's PlayStation user-agent detection before choosing a
console address:

- **PS4/PS5 browser:** the hub stores `localhost` as the console address and skips
  scanning. Payload cards point at `http://localhost:<port>/`, which is the
  console running the browser.
- **Tauri app / normal PC browser:** the hub never seeds the server's own IP. On
  first run it shows the **Connect your console** page with an empty manual
  field, so you scan the network or type the console address.
- Scanned or manually entered addresses set `ps5hub.consoleManual=1` and are
  preserved across restarts.
- The setup scan skips the hub server itself, so it is never suggested as a
  console.
- `?ps5=1` forces the PlayStation path (localhost + wobkot auto-run) for testing
  or if a console UA is not detected.

## PS5 boot flow

The server inspects the User-Agent on `/`:

- Desktop/Tauri → the full hub.
- PS4/PS5 → a 303 redirect to `/wobkot/`. A console browser **never** sees the
  desktop app menu, even with `?wobkot=done`, `?wobkot=off` or any other query.

Wobkot performs the jailbreak check and stays on the result screen:

- It asks the PC server to probe the console's **elfldr port 9021**. If 9021 is
  listening, the console is already jailbroken: the page shows the success
  screen and asks the server to send the offline shortcut and Payload Manager
  immediately, without loading the exploit.
- If 9021 is closed, the exploit scripts load. `kernel_main()`’s `setuid(0)`
  check decides whether the kernel exploit is needed. Once elfldr is running,
  the server sends the bundled offline shortcut first, then Payload Manager.
- The page **never navigates to the home menu or the hub**. It stays on the
  Wobkot splash with a green success screen or a red error screen.
- Use `?wobkot=force` (or **Force autorun** in the Wobkot panel) to bypass the
  9021 probe and run the exploit check anyway.

## Wobkot exploit

The complete wobkot project is imported at `/wobkot/`. On first run its source is
seeded into a writable folder:

```
%APPDATA%\com.neo.ps5payloadhub\wobkot
```

Behavior:

- A PS4 or PS5 browser opening the hub receives a 303 redirect to `/wobkot/`;
  the server-side check treats any User-Agent containing `PlayStation` as a
  console, so the heavy hub is never served to a console.
- Before loading the exploit scripts, Wobkot asks the PC server to TCP-probe
  the console's elfldr port 9021. If it is listening, the page shows the success
  screen and sends the shortcut plus Payload Manager immediately. Otherwise the
  exploit scripts load and `setuid(0)` decides whether to jailbreak.
- **Force autorun** (`?wobkot=force`) skips the 9021 probe and runs the exploit
  check regardless.
- The exploit page shows a splash screen with a spinner and the message
  **`enabling real unlimited play`**; the execution log is collapsed behind the
  **View log** control. Success shows a green check; failure shows a red error
  screen.
- After `kernel_main()` completes — including the existing `setuid(0)` check for
  an already-jailbroken console — the page **stays on the success screen**. It
  does not navigate to the hub or the home menu.
- Success is based on the actual jailbreak: `jailbreak()` completing, or
  `setuid(0) === 0` when it was already jailbroken. A later `post_jailbreak()`
  payload-loader error is logged but does **not** mark the jailbreak as failed;
  the page still reports success. Failures before the jailbreak completes stay
  on the Wobkot error screen.
- A browser-level 4-second fallback is armed immediately after
  `Achieved jailbreak !!`. If `post_jailbreak()` blocks on the kernel thread join,
  the browser reloads the Wobkot page with `?status=ok` and presents the success
  screen instead of navigating away.
- The runtime folder is served at `/wobkot/`; files are read from the runtime
  folder first and fall back to the embedded import.
- `/?wobkot=force` forces the redirect from the hub. `?wobkot=done` and
  `?wobkot=off` no longer show the app menu on a console.
- The seeded `src/ps5/impl.js` is updated once when the bundled runtime gains
  the elfldr → Payload Manager launch. Later edits to that file are preserved.
- The **Local DNS** and **Wobkot** rows under **Settings → Client tools** show
  their status and open the respective panels. They are client configuration,
  not payload cards.

### Payloads

The desktop client prepares all three PS5 payloads in the runtime folder:

```
PS5 (3.00 – 13.60):
  %APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps5\kexp.bin       (bundled)
  %APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps5\pldmgr.elf     (GitHub)
  %APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps5\elfldr.elf     (GitHub)
  %APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps5\shortcut.elf   (bundled)

PS4 (9.00 – 12.02):
  %APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps4\payload.bin   (manual)
```

- **kexp** is seeded from the copy bundled with the client. Set
  `payloads.kexp_source` to a local `kexp.bin` to use a different build; the
  existing file is only replaced when that setting is explicit.
- **Payload Manager** comes from
  [`itsPLK/ps5-payload-manager`](https://github.com/itsPLK/ps5-payload-manager/releases).
- **elfldr** comes from
  [`ps5-payload-dev/elfldr`](https://github.com/ps5-payload-dev/elfldr/releases)
  (`elfldr-ps5.elf`).
- **Offline shortcut** is a customized Really No Limits build of the
  [`ps5-webkit-autoloader`](https://github.com/itsPLK/ps5-webkit-autoloader),
  bundled at `src-tauri/assets/shortcut.elf`. Its source and build script are
  in [`autoloader/`](autoloader/README_REALLY_NO_LIMITS.md). It installs the
  **Really No Limits** homescreen app (`NEOH00001`), caches its page, and exits.
  After a reboot, the shortcut runs without this PC, executes the exploit and
  starts the embedded Payload Manager automatically. Its autostart folder is
  `really_no_limits` on USB or `/data`. The **Install offline shortcut after
  Payload Manager** switch controls whether the installer is sent with each
  launch; turn it off after the shortcut is installed.
- On startup the client fills in missing payloads and follows the latest release
  while the saved selection is `latest`.
- The **Wobkot** panel has a version selector for Payload Manager and elfldr and
  a **Download** button that replaces the files with the selected releases.
- The download record (tag, asset name, size, time) is stored next to the
  payloads in `payloads.json`.
- The jailbreak script loads the files from `src/ps5/` and sends them to the
  console; the client only keeps them downloaded and served.
- After the jailbreak, the script starts elfldr and then calls
  `POST /api/payloads/launch` on the hub. The desktop client uses the console's
  address from the request peer, connects to `<console>:9021` and streams
  `pldmgr.elf` as a raw ELF outside the browser. When the offline shortcut
  option is enabled, it waits briefly and streams `shortcut.elf` afterwards.
  This avoids browser CORS, mixed-content and TCP limitations. If the exploit
  page is navigated away by the browser-level timeout, the `?wobkot=done`
  return page repeats the request; the endpoint ignores duplicate launches.

The app serves them at `/wobkot/src/...`. The Wobkot panel updates the missing /
found state after **Refresh status**. If GitHub cannot be reached, existing
payload files stay in place and the panel shows the error.

The original project serves through `host.py` over HTTPS on 443. This client
serves the same files over both HTTP on port 80 and HTTPS on port 443, so the
hub and exploit share an origin for each scheme and the return-to-home behavior
works. `host.py` and `localhost.pem` are imported for reference; the PEM is
deliberately not exposed over HTTP.

### Build installers

```powershell
npm run build          # current platform (Windows: NSIS + MSI)
npm run build:linux    # deb + rpm + AppImage (run on Linux)
npm run build:mac      # universal .app + .dmg
npm run build:android  # APK (arm64, armv7, x86, x86_64)
npm run build:android:debug  # same, signed with the debug key for sideloading
```

Outputs are written under `src-tauri/target/release/bundle/` on desktop and
`src-tauri/gen/android/app/build/outputs/apk/` on Android. `.github/workflows/build.yml`
does the same for Linux, macOS, Windows and Android on every push.

Prerequisites:

| Target | Requirements |
| --- | --- |
| Windows | Rust MSVC toolchain, WebView2 (preinstalled on Windows 10/11), NSIS/WiX downloaded by Tauri on first build |
| Linux | Rust, `libwebkit2gtk-4.1-dev`, `libappindicator3-dev`, `librsvg2-dev`, `patchelf` |
| macOS | macOS with Xcode command line tools; both `aarch64-apple-darwin` and `x86_64-apple-darwin` targets for a universal build |
| Android | Android SDK + NDK (`ANDROID_HOME`, `NDK_HOME`), JDK 17+, the four `*-linux-android` Rust targets, then `npm run android:init` once |

The Android project lives in `src-tauri/gen/android` and should be committed
with the rest of the source. Its release manifest allows cleartext traffic
because the UI is served by the app itself over `http://127.0.0.1`.

Android runs the same Rust services, but a non-root app cannot bind ports below
1024 and there is no desktop authentication agent to delegate to, so the
HTTP/HTTPS/DNS servers fall back to 8080/8443/5353. The console-facing redirect
setup is therefore best run on a desktop, where ports 80, 443 and 53 are
available (on Linux and macOS the app asks for administrator rights once).

## DNS rules

The defaults come from `main.c` in `drakmor/nanoDNS`:

| Override mask | Answer |
| --- | --- |
| `*.playstation.com` | this computer's LAN IPv4 (`auto`) |
| `*.playstation.com.*` | this computer's LAN IPv4 (`auto`) |
| `playstation.com` | this computer's LAN IPv4 (`auto`) |
| `*.playstation.net` | this computer's LAN IPv4 (`auto`) |
| `*.playstation.net.*` | this computer's LAN IPv4 (`auto`) |
| `*.psndl.net` | this computer's LAN IPv4 (`auto`) |
| `playstation.net` | this computer's LAN IPv4 (`auto`) |
| `psndl.net` | this computer's LAN IPv4 (`auto`) |

Exceptions bypass the overrides and are forwarded upstream:

```
feature.api.playstation.com
*.stun.playstation.net
stun.*.playstation.net
ena.net.playstation.net
post.net.playstation.net
gst.prod.dl.playstation.net
```

Upstreams are tried in order: `1.1.1.1`, `8.8.8.8`, `77.88.8.8`. Matching is
shell-style (`*`, `?`, `[a-z]`) and identical to nanoDNS's matcher.

Only `A`/`ANY` queries get the redirect address. `AAAA` and other record types
get a `NOERROR`/NODATA answer, exactly like nanoDNS, so clients fall back to
IPv4. Everything else is forwarded upstream unchanged.

## Configuration

The file is created on first run:

| Platform | Path |
| --- | --- |
| Windows | `%APPDATA%\com.neo.ps5payloadhub\config.json` |
| macOS | `~/Library/Application Support/com.neo.ps5payloadhub/config.json` |
| Linux | `~/.config/com.neo.ps5payloadhub/config.json` |

```json
{
  "http": {
    "port": 80,
    "bind": "0.0.0.0"
  },
  "dns": {
    "enabled": true,
    "port": 53,
    "bind": "auto",
    "target": "auto",
    "ttl": 60,
    "timeout_ms": 1500,
    "upstreams": ["1.1.1.1", "8.8.8.8", "77.88.8.8"]
  },
  "payloads": {
    "auto_download": true,
    "pldmgr": "latest",
    "elfldr": "latest",
    "send_shortcut": true,
    "kexp_source": ""
  }
}
```

Notes:

- **`dns.target: "auto"`** resolves to the IPv4 address used by the default
  route — `192.168.1.100` on this machine. The DNS panel shows the actual value.
  Set a fixed IPv4 here if the machine has multiple NICs or a VPN changes the
  route. `localhost` switches back to `127.0.0.1`.
- **`dns.bind: "auto"`** listens on loopback **and** the detected LAN address.
  That keeps `nslookup ... 127.0.0.1` working locally while letting a PS5 query
  `192.168.1.100`. Use `0.0.0.0` to try all interfaces, or a fixed IPv4.
- **`http.bind: "0.0.0.0"`** exposes both listeners to the LAN. The Tauri window
  still loads `http://127.0.0.1/`.
- **HTTPS is served on 443.** A self-signed certificate is generated under
  `<config>/tls` with SANs for `localhost`, `127.0.0.1`, `::1`, the detected LAN
  IP and the redirected PSN domains. Accept the browser warning once. If 443 is
  busy, the app falls back to 8443 and shows a warning.
- **DNS answer:** the resolver returns the LAN IP, which is the same address
  serving both port 80 and port 443.
- **`http.port` is 80 on purpose.** Redirected domains open `http://<domain>/`,
  which means port 80. If 80 is unavailable the app falls back to 8080 and shows
  a warning; you can then open the hub URL directly.
- **`dns.port` may fall back.** Windows Internet Connection Sharing
  (`SharedAccess`) can hold wildcard UDP 53. The app prefers specific binds
  (`127.0.0.1` + LAN) so it normally still gets port 53. If no bind succeeds it
  falls back to **5353** and shows the actual port in the DNS panel.
- **Low ports (53/80/443).** Console redirects only work when the resolver is on
  **53** and the hub is on **80/443**, which Unix reserves for root. The first
  time the app needs them, it asks for administrator rights (`pkexec` on Linux,
  the system password dialog on macOS). A short-lived helper binds the ports,
  hands the sockets to the app, and exits, so the app itself never runs as
  root. If `pkexec` is missing (or you start the app from a terminal), run the
  app with `sudo` instead: it then binds the ports directly. Decline the prompt
  (or set `PS5HUB_NO_ELEVATE=1`) and the services fall back to 5353/8080/8443,
  which a console cannot use for the redirect flow. Windows allows the low
  ports for a normal user; Android cannot bind them without root.
- **`dns.enabled`** is updated by the toggle in the DNS panel and survives
  restarts. Sockets are kept across a stop/start cycle, so toggling DNS does
  not lose port 53.
- TCP on port 53 can be denied by Windows even when UDP works. DNS still works
  over UDP; TCP is used only by clients that explicitly request it.
- Existing configs created by the first loopback-only build are migrated
  automatically when they still contain the exact old defaults.

## Verifying it

Inside the DNS panel, use **Test the matcher** for a dry run, or query the real
server:

```powershell
nslookup playstation.com 192.168.1.100
nslookup store.playstation.com 192.168.1.100
nslookup feature.api.playstation.com 192.168.1.100

# Windows equivalent
Resolve-DnsName -Server 192.168.1.100 -Name store.playstation.com -Type A
```

The **Live queries** table shows the last 250 requests, including the matched
rule, the answer and the client.

Both schemes serve the same page. The HTTPS listener uses a generated
self-signed certificate, so the first visit shows the browser warning:

```
http://192.168.1.100/
https://192.168.1.100/      (accept the certificate warning)
```

The DNS answer is the same LAN IP for both; no separate HTTPS address is needed.

To actually use the redirects, set the console's (or this machine's) DNS server
to the address shown as **Redirect target** in the DNS panel — `192.168.1.100`
here. Changing the system resolver affects all DNS traffic, so only do this when
you intend to use the redirects.

## Local HTTP(S) API

The page uses these same-origin endpoints, so it works identically in the Tauri
window and in a normal browser:

| Method | Path | Purpose |
| --- | --- | --- |
| `GET` | `/api/status` | Server/DNS state, rules, config path |
| `GET` | `/api/elfldr` | TCP-probe the requesting console's elfldr port 9021 |
| `GET` | `/api/payloads` | Installed payloads, available releases, download state |
| `POST` | `/api/payloads/refresh` | `{"pldmgr": "latest", "elfldr": "v0.28"}` download/replace |
| `POST` | `/api/payloads/launch` | `{"file": "pldmgr.elf"}` push pldmgr and the shortcut to elfldr on the requester's port 9021 |
| `POST` | `/api/payloads/settings` | `{"send_shortcut": true/false}` send the offline shortcut installer |
| `POST` | `/api/dns/toggle` | `{"enabled": true/false}` start/stop |
| `GET` | `/api/dns/log` | Query log |
| `POST` | `/api/dns/log/clear` | Clear the log |
| `POST` | `/api/dns/test` | `{"domain": "..."}` dry-run matcher |

## Caveats

- The hub is exposed on the LAN when using the default `http.bind`. Anyone who
  can reach `http://192.168.1.100/` can open the hub and toggle the resolver.
- On startup, when the resolver is active and the inbound DNS rules are missing,
  the app requests elevation. The UAC prompt is the confirmation; approving it
  creates inbound **UDP 53** and **TCP 53** rules for the Private/Domain
  profiles. The **Local DNS** panel shows `Firewall: allowed` or `blocked`.
- Windows Firewall may also prompt for the HTTP/HTTPS listeners. Allow
  private-network access for ports 80 and 443.
- On Linux/macOS the administrator prompt appears on every launch that needs the
  low ports, because the helper does not stay resident. The helper only binds
  the sockets and exits; the app never runs as root. macOS may also show its
  application-firewall prompt for the app the first time it accepts LAN
  connections. If the helper cannot start (some AppImage setups, because
  `pkexec` sanitises the AppImage environment), use the deb/rpm package or run
  the AppImage with `sudo`.
- If the elevation prompt is declined, add the rules manually from an elevated
  PowerShell (and restart the app):

  ```powershell
  New-NetFirewallRule -DisplayName 'PS5 Payload Hub - DNS UDP' `
    -Direction Inbound -Action Allow -Protocol UDP -LocalPort 53 -Profile Private,Domain

  New-NetFirewallRule -DisplayName 'PS5 Payload Hub - DNS TCP' `
    -Direction Inbound -Action Allow -Protocol TCP -LocalPort 53 -Profile Private,Domain
  ```

  The app listens on `192.168.1.100:53`, not `127.0.0.1:53`, for LAN clients.
  Test from the other machine with:

  ```powershell
  nslookup playstation.com 192.168.1.100
  ```
- If this computer's DHCP address changes, `auto` picks the new address after a
  restart. Set a fixed `dns.target` and a DHCP reservation if the console must
  keep working without restarting the app.
- The bundled page is the original hub UI. Its payload cards probe
  `http://<hub-host>:<payload-port>/`; when those services are not running the
  browser logs ordinary CORS/connection errors. The cards are still shown
  (the client seeds `ps5hub.hideDown = 0`) and can be pointed at a real console
  from the hub's address dialog.
- Redirects are served on both HTTP (80) and HTTPS (443). The HTTPS certificate
  is self-signed, so browsers show a warning; accept it for this local host.
- Browsers with Secure DNS / DNS-over-HTTPS enabled bypass the system resolver
  entirely. Disable DoH for the redirects to apply.
- The resolver is not installed as a system service, and the app does not change
  firewall or DNS settings for you.
