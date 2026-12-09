# Really No Limits — offline autoloader

This is the customized build of
[`itsPLK/ps5-webkit-autoloader`](https://github.com/itsPLK/ps5-webkit-autoloader)
used for the Really No Limits homescreen shortcut. The built installer is
embedded in the desktop client at:

```
client/src-tauri/assets/shortcut.elf
```

The Tauri client seeds that file into
`%APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps5\shortcut.elf` and sends it to
elfldr after Payload Manager. It is **not** downloaded from GitHub.

## Customizations

| Item | Value |
| --- | --- |
| App name | `Really No Limits` |
| Title ID | `NEOH00001` (kept for in-place updates) |
| Installer version | `1.1.7` |
| Installer port | `18181` |
| Deeplink | `http://127.0.0.1:18181/app/index.html` |
| Autostart folder | `really_no_limits` |
| App-specific folder | `really_no_limits_<title-id>` (for example `really_no_limits_PPSA01650`) |
| Internal fallback | `/data/really_no_limits` |
| Embedded payload | the `pldmgr.elf` copied from the client payload folder |
| Page title/footer | `Really No Limits` |
| Icon | `assets/icon.svg` (blue orbit + green core) |

The unified autoloader changes are in
`third_party/ps5-unified-autoloader/include/autoloader.h`, `src/main.c` and
`src/sync.c`; the installer identity is in `include/wkali.h`,
`include/installer_config.h`, `assets/param.json.template` and the
`frontend/` pages.

## Build

Requirements: Docker Desktop, Git submodules, and the client payloads already
downloaded (`pldmgr.elf` and `elfldr.elf` in the app's `wobkot/src/ps5`
folder).

```powershell
cd client\autoloader
.\build_really_no_limits.ps1
```

The script:

1. copies the selected `pldmgr.elf` into the unified autoloader so the
   shortcut launches that build by default;
2. builds the unified autoloader inside the PS5 SDK image;
3. builds `installer.elf` with the Neo page/identity;
4. copies it to `client\src-tauri\assets\shortcut.elf`.

The normal client build then bundles the installer with `include_bytes!` and
seeds it at startup.

## Runtime behavior

After the installer runs once, reboot the console. The **Really No Limits**
homescreen app then:

1. runs the Wobkot/Relapse exploit offline (the only kernel exploit path);
2. looks for `really_no_limits/autoload.txt` on USB or `/data`;
3. if no config exists, starts the embedded `pldmgr.elf`;
4. if a config exists, launches the listed payloads in order.

`autoload.txt` keeps the same format:

```text
# comment
my_payload.elf
!1000
@sync
```

The original project and its license are preserved in this directory. See
`LICENSE` and the upstream README for credits.
