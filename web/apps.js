/* PS5 Payload Hub — supported apps
 *
 * Every entry becomes a card on the home menu. Fields:
 *   port    default web-UI port (first item of "ports" when that is present)
 *   ports   optional list of known fallback ports, tried in order
 *   mono    2-letter monogram used for the generated icon and artwork
 *   cat     category label shown on the card chip
 *   accent  card accent colour
 *   name, meta, desc, tags   card copy
 *
 * The four featured apps (Payload Manager, Elf-Arsenal+, Breeze, PrefBar) keep
 * their hand-built cards with real screenshots inside payload-shortcuts.html,
 * so they are not listed here. Anything added below is rendered automatically.
 */
window.PS5_APPS = [
    {
      port: 7070, mono: "PM", cat: "Manager", accent: "#3f8cff",
      name: "Prospero Manager", meta: "Files · PKG · saves",
      desc: "All-in-one manager: browse the console filesystem, install PKGs, handle save data and fire payloads from a single dashboard.",
      tags: ["Files", "PKG", "Saves"]
    },
    {
      port: 8080, mono: "WS", cat: "Launcher", accent: "#22b8cf",
      name: "WebSrv", meta: "Homebrew launcher",
      desc: "The classic ps5-payload web server: homebrew launcher plus a filesystem browser for moving files in and out of the console.",
      tags: ["Homebrew", "Files", "Launcher"]
    },
    {
      port: 8081, mono: "AD", cat: "Dumper", accent: "#f0a02a",
      name: "App Dumper", meta: "Dump installed apps",
      desc: "Dump installed applications straight to USB, with options for decrypted ELFs and elf2fself conversion of the output.",
      tags: ["Dump", "Backup", "USB"]
    },
    {
      port: 8082, mono: "GS", cat: "Saves", accent: "#b06bff",
      name: "Garlic Save Manager", meta: "Save-game management",
      desc: "Decrypt, encrypt and re-region save data, browse per-title save folders and push the result back to the console.",
      tags: ["Saves", "Decrypt", "Region"]
    },
    {
      port: 8585, ports: [8585, 8282, 8989, 9876], mono: "KO", cat: "Overlay", accent: "#ff6b81",
      name: "PS5 Overlay (KUS)", meta: "In-game overlay · fallback ports",
      desc: "Settings for the KUS overlay: where it sits, how big it draws and which readings are layered over the game.",
      tags: ["Overlay", "HUD", "Fallbacks"]
    },
    {
      port: 8844, mono: "PK", cat: "PKG", accent: "#ffb020",
      name: "PKG Manager", meta: "Package installer",
      desc: "Queue and install PKG files from local storage or a remote URL, with live progress and an install history.",
      tags: ["PKG", "Install", "Queue"]
    },
    {
      port: 8888, mono: "ZF", cat: "Files", accent: "#4fd1a5",
      name: "ZHTTP File Manager", meta: "Web file manager",
      desc: "Upload, download, rename and delete files on the console over plain HTTP — handy from a phone or another PC.",
      tags: ["Files", "Transfer", "Upload"]
    },
    {
      port: 6800, mono: "A2", cat: "Downloads", accent: "#7c8cff",
      name: "aria2 / AriaNg", meta: "Download manager",
      desc: "AriaNg front-end for the aria2 downloader running on the console — queue large PKG and game downloads.",
      tags: ["Download", "Queue", "aria2"]
    },
    {
      port: 6970, mono: "PG", cat: "Downloads", accent: "#8b6bff",
      name: "Pegasus DL", meta: "PKG downloads",
      desc: "Pegasus download manager for fetching PKG links directly onto the console without a detour through a PC.",
      tags: ["PKG", "Downloads", "Direct"]
    },
    {
      port: 6971, mono: "AP", cat: "Emulators", accent: "#e879f9",
      name: "APR Emu Updater", meta: "Emulator management",
      desc: "Per-game emulator management and updates for the APR emulation stack, including per-title configuration.",
      tags: ["Emulation", "Updates", "Per-game"]
    },
    {
      port: 7777, mono: "SM", cat: "Control", accent: "#38bdf8",
      name: "SMPlusGui", meta: "ShadowMount+ · console control",
      desc: "ShadowMount+ console control UI: mounts, running processes and system tweaks in one panel.",
      tags: ["Mount", "System", "Control"]
    },
    {
      port: 8095, mono: "OP", cat: "Input", accent: "#34d399",
      name: "AnyPad / OmniPad", meta: "Controller management",
      desc: "Controller management for AnyPad and OmniPad: pair pads, remap buttons and inspect connected input devices.",
      tags: ["Controller", "Remap", "Input"]
    },
    {
      port: 5910, mono: "GC", cat: "Tools", accent: "#fb923c",
      name: "PS5 Game Compressor", meta: "Compression UI",
      desc: "Compress and decompress game data on the console itself to reclaim SSD space, with per-title job control.",
      tags: ["Compress", "Storage", "Jobs"]
    },
    {
      port: 5905, mono: "BF", cat: "Files", accent: "#60a5fa",
      name: "BFpilot File Explorer", meta: "PS5 file explorer",
      desc: "PS5 file explorer for browsing, copying and cleaning up the console filesystem without a shell.",
      tags: ["Files", "Explorer", "Cleanup"]
    }
  ];
