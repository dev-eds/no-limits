# PS5 Payload Hub — No Limits

A desktop client for the **PS5 Payload Hub**. It serves the hub from your own
computer, runs a nanoDNS-compatible resolver that points PlayStation/PSN domains
at your PC, and bundles the **Wobkot** jailbreak page together with the offline
shortcut installer and Payload Manager.

The same app is also a normal hub for the payload web services running on a
jailbroken PS5 (Payload Manager, Elf-Arsenal+, Breeze, PrefBar and more).

## Supported firmware (Exploit only. Payload manager/explorer/viewer also work on newer versions)

| Console | Minimum OFW | Maximum OFW |
| --- | --- | --- |
| PS5 | 3.00 | 13.60 |

> This project is provided **as it is**, for use on consoles you own. It is
> dual-use security research and homebrew software: do not use it to infringe
> copyrights, bypass licensing you do not own, or access systems without
> authorization. See [Terms of use](#terms-of-use).

![PS5 Payload Hub — Cards view](docs/screenshots/hub-overview.jpg)

## Screenshots

| | |
|:---:|:---:|
| ![Console view](docs/screenshots/console-view.jpg) | ![Settings — client tools](docs/screenshots/settings-client-tools.jpg) |
| **Console-style view** | **Settings → Client tools** |
| ![Local DNS](docs/screenshots/local-dns.jpg) | ![Wobkot](docs/screenshots/wobkot.jpg) |
| **Local DNS** | **Wobkot** |

![Connect your console](docs/screenshots/connect-console.jpg)

## How to use

### 1. Download

Download the latest **`ps5-payload-hub.exe`** from the
[Releases](https://github.com/dev-eds/no-limits/releases) page. If no prebuilt
binary is attached yet, build from source using the steps below.

Windows 10/11 x64 is the packaged target. macOS, Linux and Android builds can be
produced from source (see [Build from source](#build-from-source)).

### 2. Run it

1. Double-click `ps5-payload-hub.exe`.
2. If Windows SmartScreen appears, choose **More info → Run anyway**.
3. Allow the app through the firewall for **private networks** when prompted.
4. The app starts the web server (ports 80/443) and the DNS resolver (port 53),
   then opens the hub window.

The window itself loads `http://127.0.0.1/`, so it always shows the same page a
browser would see.

### 3. Find your redirect address

Open **Settings → Client tools → Local DNS**. The panel shows:

- **Redirect target** — your computer's LAN IPv4 address (for example
  `192.168.1.100`). Use this as the DNS server on the console.
- **Hub URL / LAN URL / HTTPS URL** — the addresses the hub is served on.
- **Firewall** — `allowed` or `blocked`.

If the resolver could not bind port 53, the panel shows the fallback port
(`5353`). Console redirects need the real port 53, so close whatever is holding
it (usually Windows Internet Connection Sharing) and press **Refresh status**.

### 4. Point the PS5 at it

On the PS5:

1. **Settings → Network → Set Up Internet Connection**.
2. Select your network, press **Options → Advanced Settings**.
3. Set **DNS Settings** to **Manual**.
4. **Primary DNS** = the **Redirect target** shown in the app.
5. **Secondary DNS** = leave it blank or repeat the same address.
6. Save and test the connection.

Then open the **PS5 User's Guide**. The DNS resolver redirects the PlayStation
manual domain to this app, so the guide loads the Wobkot exploit page instead of
the manual:

- **Newer firmware:** Settings → Guide & Tips, Health & Safety, and Other
  Information → Guide & Tips → User's Guide.
- **Older firmware:** Settings → User's Guide, Health and Safety, and Other
  Information → User's Guide.

You do not need to type a URL on the console. From a PC on the same network, the
hub is also available at `http://<redirect-target>/`.

Wobkot starts automatically. It checks whether the console is already
jailbroken:

- **Already jailbroken / elfldr running** — it shows the success screen and
  sends the offline shortcut and Payload Manager.
- **Not jailbroken** — it runs the bundled exploit for your firmware, then sends
  the payloads.

Keep the app running while the console uses the redirect.

### 5. Optional: install the offline shortcut

The bundled **Really No Limits** shortcut can be installed on the console so it
runs after a reboot **without this PC**. Send it once from the Wobkot flow, then
turn off **Install offline shortcut after Payload Manager** in the Wobkot panel.
The shortcut installs the `NEOH00001` home-screen app and caches the page.

### 6. Restore normal DNS when done

Set the console's DNS back to **Automatic** if you no longer want the redirects.
Browsers with DNS-over-HTTPS enabled bypass the resolver, so disable DoH while
using this feature.

### Using it as a plain payload hub

On a jailbroken console, start the payload web services as usual and open the
hub from the PS5 browser or from another device on the LAN. The hub cards point
at `http://<console-ip>:<port>/`. Use **Change console address** in the hub to
scan for the console or type its address.

## Features

- **Local hub server** — HTTP on 80 and HTTPS on 443, serving the same UI to the
  desktop window, localhost and LAN devices.
- **Local DNS resolver** — nanoDNS-compatible overrides for `*.playstation.com`,
  `*.playstation.net`, `*.psndl.net` and more, with a live query log.
- **Wobkot jailbreak page** — bundled and served at `/wobkot/`; console browsers
  are redirected there automatically.
- **Payload management** — downloads and keeps Payload Manager, elfldr and the
  offline shortcut up to date; can push them to elfldr on port 9021.
- **Offline shortcut** — customized Really No Limits autoloader installer.
- **Cross-platform source** — Tauri v2 (Windows, macOS, Linux, Android).

Screenshots are intentionally not published with the source because the
originals showed local network addresses.

## Build from source

Requirements: Node.js 20+, Rust (stable) and the Tauri prerequisites for your
platform.

```powershell
cd client
npm install
npm run dev          # development
npm run build        # installer for the current platform
```

Platform builds:

```powershell
npm run build:linux    # deb + rpm + AppImage (run on Linux)
npm run build:mac      # universal .app + .dmg
npm run build:android  # APK (arm64, armv7, x86, x86_64)
```

The Windows binary lands at
`client/src-tauri/target/release/ps5-payload-hub.exe`.

Detailed documentation (DNS rules, API, configuration, caveats) is in
[`client/README.md`](client/README.md).

## Project layout

```
client/                 Tauri desktop client
  site/                 Hub UI served by the app (local CSS/JS additions)
  src-tauri/src/        Rust services: HTTP, HTTPS, DNS, network, payloads
  src-tauri/assets/     Bundled kexp, shortcut and icon assets
  autoloader/           Source for the Really No Limits offline installer
web/                    Original hub reference page
.github/workflows/      CI builds for Linux, macOS, Windows and Android
```

## Configuration

The app creates a JSON config on first run:

| Platform | Path |
| --- | --- |
| Windows | `%APPDATA%\com.neo.ps5payloadhub\config.json` |
| macOS | `~/Library/Application Support/com.neo.ps5payloadhub/config.json` |
| Linux | `~/.config/com.neo.ps5payloadhub/config.json` |

Key options: `http.port`, `http.bind`, `dns.port`, `dns.bind`, `dns.target`,
`dns.upstreams` and `payloads.*`. See
[`client/README.md`](client/README.md#configuration) for the full reference.

## Troubleshooting

- **Port 53 busy** — Windows Internet Connection Sharing (`SharedAccess`) or
  another resolver is holding it. Stop that service or keep the fallback port in
  mind; console redirects need port 53.
- **Firewall blocked** — allow the app on private networks, or add inbound
  UDP/TCP 53 and TCP 80/443 rules.
- **Console cannot reach the PC** — confirm both devices are on the same LAN and
  that the redirect target is the PC's current address. A DHCP reservation keeps
  the address stable.
- **HTTPS certificate warning** — the app generates a self-signed certificate;
  accept the warning once.
- **DNS-over-HTTPS** — disable Secure DNS/DoH in the console or browser,
  otherwise the system resolver is bypassed.

## License

The original code in this repository is released under the
[Apache License 2.0](LICENSE). Vendored components under `client/autoloader/`
and `client/site/wobkot/` retain their own licenses (GPL-3.0, MIT, CC-BY-4.0);
see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Because the combined
distribution includes GPL-3.0 components, redistribution of the combined work
must comply with the GPL-3.0 terms.

Copyright (c) 2026 dev-eds and contributors.

```
Apache License, Version 2.0

Copyright (c) 2026 dev-eds and contributors

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
```

## Terms of use

**Provided "as it is".** This software is supplied without warranty of any kind,
express or implied, including but not limited to the warranties of
merchantability, fitness for a particular purpose and non-infringement. In no
event shall the authors or copyright holders be liable for any claim, damages or
other liability, whether in an action of contract, tort or otherwise, arising
from, out of or in connection with the software or the use or other dealings in
the software.

By downloading, building or running this software you agree that:

- You use it **entirely at your own risk**. Modifying a console may void its
  warranty, and an interrupted or incorrect operation can leave it unstable.
- You will use it only on consoles and hardware **you own or are authorized to
  modify**.
- You are responsible for complying with the laws of your country and with any
  agreements that apply to you.
- This project does **not** condone or facilitate piracy, copyright
  infringement, account theft or cheating in online games. Do not use it to
  obtain or run software you do not have the right to use.
- The authors are not affiliated with Sony Interactive Entertainment. PlayStation
  and PS5 are trademarks of their respective owners.
- No support, update or compatibility guarantee is provided. Firmware changes
  can break the tools at any time.

If you do not agree with these terms, do not use the software.

## Credits

- [nanoDNS](https://github.com/drakmor/nanoDNS) — DNS override approach.
- [ps5-webkit-autoloader](https://github.com/itsPLK/ps5-webkit-autoloader) —
  offline shortcut base.
- [ps5-payload-manager](https://github.com/itsPLK/ps5-payload-manager) and
  [elfldr](https://github.com/ps5-payload-dev/elfldr) — payload tooling.
- [Tauri](https://tauri.app/) — desktop shell.
- Everyone who contributed payloads, fixes and testing.
