/* Local client additions.
 *
 * Loaded before the hub's inline script so the console address can be seeded
 * before first boot. All DNS wiring happens on DOMContentLoaded.
 */
(function () {
  "use strict";

  try {
    var isConsole = window.PS5_HUB_IS_CONSOLE === true;
    var manualHost = localStorage.getItem("ps5hub.consoleManual") === "1";
    var savedHost = localStorage.getItem("ps5hub.console");

    if (isConsole) {
      // The payload services run on the console itself. Use localhost instead
      // of the PC/server address or a network scan.
      if (!manualHost || !savedHost) {
        localStorage.setItem("ps5hub.console", "localhost");
      }
    } else if (!manualHost) {
      // Never point a desktop/Tauri client at its own server address. Clear
      // the previous auto-seed so the Connect your console screen is shown.
      localStorage.removeItem("ps5hub.console");
    }

    // The desktop client usually has no payload services on localhost, so show
    // the whole catalog by default instead of filtering down to nothing.
    if (!localStorage.getItem("ps5hub.hideDown")) {
      localStorage.setItem("ps5hub.hideDown", "0");
    }

    // Used by the setup scan to avoid listing the hub server itself as a
    // "console" result on a non-PS5 client.
    if (!isConsole) {
      var served = location.hostname;
      if (/^\d{1,3}(\.\d{1,3}){3}$/.test(served) && served !== "127.0.0.1") {
        window.PS5_HUB_SERVER_IP = served;
      }
    }
  } catch (_err) {
    /* localStorage may be unavailable; the hub falls back to its setup modal */
  }

  window.PS5_HUB_LOCAL = true;
  try {
    window.PS5_HUB_TAURI =
      new URLSearchParams(location.search).get("client") === "tauri";
  } catch (_err) {
    window.PS5_HUB_TAURI = false;
  }

  // If the hub is restored from the back/forward or page cache, it must not be
  // shown without running the console check again.
  window.addEventListener("pageshow", function (event) {
    var isConsole =
      window.PS5_HUB_IS_CONSOLE === true || /playstation/i.test(navigator.userAgent || "");
    if (!isConsole) return;

    var navigation =
      performance.getEntriesByType && performance.getEntriesByType("navigation")[0];
    var restored =
      event.persisted || (navigation && navigation.type === "back_forward");
    if (!restored) return;

    try {
      var params = new URLSearchParams(location.search);
      var debug = params.get("ps5") ? "?ps5=1" : "";
      location.replace("/wobkot/" + debug);
    } catch (_err) {
      /* ignore */
    }
  });

  var state = {
    status: null,
    log: [],
    modal: false,
    wobkotModal: false,
    busy: false,
    payloads: null,
    payloadsBusy: false,
    timer: 0,
    lastError: "",
  };

  function $(id) {
    return document.getElementById(id);
  }

  function esc(value) {
    return String(value == null ? "" : value).replace(/[&<>"']/g, function (c) {
      return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c];
    });
  }

  function api(path, options) {
    var opts = Object.assign({ cache: "no-store" }, options || {});
    if (opts.body && !opts.headers) opts.headers = { "Content-Type": "application/json" };
    return fetch(path, opts).then(function (res) {
      if (!res.ok) throw new Error("HTTP " + res.status);
      return res.json();
    });
  }

  function fmtTime(ms) {
    try {
      return new Date(ms).toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
      });
    } catch (_err) {
      return "—";
    }
  }

  function actionClass(action) {
    var known = ["redirect", "exception", "forward", "nodata", "servfail"];
    return known.indexOf(action) === -1 ? "" : action;
  }

  function setNote(text, kind) {
    var note = $("dnsNote");
    if (!note) return;
    note.textContent = text || "";
    note.className = "dns-note" + (kind ? " is-" + kind : "");
    note.hidden = !text;
  }

  function setPill(running, busy) {
    var pill = $("dnsBtn");
    if (!pill) return;
    pill.classList.toggle("is-on", !!running && !busy);
    pill.classList.toggle("is-off", !running && !busy);
    pill.classList.toggle("is-busy", !!busy);
    var label = pill.querySelector(".label");
    if (label) label.textContent = busy ? "DNS…" : running ? "DNS on" : "DNS off";
    pill.title = busy
      ? "Applying DNS setting…"
      : running
        ? "DNS resolver is running"
        : "DNS resolver is stopped";
  }

  function setDnsTool(running) {
    var stateChip = $("settingsDnsState");
    var meta = $("settingsDnsMeta");
    var dns = (state.status && state.status.dns) || {};

    if (stateChip) {
      stateChip.textContent = running ? "on" : "off";
      stateChip.className = "settings-tool-state " + (running ? "ok" : "off");
    }

    if (meta) {
      if (running) {
        var binds = String(dns.bind || "")
          .split(",")
          .map(function (value) { return value.trim(); })
          .filter(Boolean);
        var endpoint = binds.length
          ? binds.map(function (bind) { return bind + ":" + dns.port; }).join(" · ")
          : (dns.target || "127.0.0.1") + ":" + (dns.port || 53);
        meta.textContent = "Resolver on " + endpoint;
      } else {
        meta.textContent = "Resolver stopped";
      }
    }
  }

  function renderRules(status) {
    var rules = $("dnsRules");
    var exceptions = $("dnsExceptions");
    if (rules) {
      rules.innerHTML = (status.rules || [])
        .map(function (rule) {
          return (
            '<li><span>' +
            esc(rule.mask) +
            '</span><span class="tag">' +
            esc(rule.target) +
            "</span></li>"
          );
        })
        .join("");
    }
    if (exceptions) {
      exceptions.innerHTML = (status.exceptions || [])
        .map(function (mask) {
          return '<li><span>' + esc(mask) + '</span><span class="tag warm">upstream</span></li>';
        })
        .join("");
    }
  }

  function renderLog() {
    var body = $("dnsLogBody");
    var count = $("dnsLogCount");
    if (!body) return;

    if (count) {
      count.textContent = state.log.length
        ? state.log.length + (state.log.length === 1 ? " entry" : " entries")
        : "waiting for queries";
    }

    if (!state.log.length) {
      body.innerHTML =
        '<tr><td colspan="7" class="dns-log-empty">No queries yet. Point a resolver at this client or run the test below.</td></tr>';
      return;
    }

    body.innerHTML = state.log
      .map(function (entry) {
        return (
          "<tr>" +
          '<td class="mono">' + esc(fmtTime(entry.at)) + "</td>" +
          '<td class="domain mono" title="' + esc(entry.domain) + '">' + esc(entry.domain) + "</td>" +
          '<td class="mono">' + esc(entry.qtype) + "</td>" +
          '<td><span class="dns-action ' + esc(actionClass(entry.action)) + '">' + esc(entry.action) + "</span></td>" +
          '<td class="rule mono">' + esc(entry.rule || "—") + "</td>" +
          '<td class="mono">' + esc(entry.answer || "—") + "</td>" +
          '<td class="mono client">' + esc(entry.client || "—") + "</td>" +
          "</tr>"
        );
      })
      .join("");
  }

  function renderPanel(status) {
    var dns = status.dns || {};
    var httpInfo = status.http || {};
    var cfg = status.config || {};
    var running = !!dns.running;
    var binds = String(dns.bind || "")
      .split(",")
      .map(function (value) { return value.trim(); })
      .filter(Boolean);
    var targetText = dns.target || status.redirectTarget || cfg.resolvedTarget || "";

    var stateValue = $("dnsStateValue");
    if (stateValue) {
      stateValue.textContent = running ? "running" : dns.error ? "error" : "stopped";
      stateValue.className = "value " + (running ? "ok" : "off");
    }

    var endpoint = $("dnsEndpoint");
    if (endpoint) {
      endpoint.textContent = running && binds.length
        ? binds.map(function (bind) { return bind + ":" + dns.port; }).join(" · ")
        : "—";
    }

    var queries = $("dnsQueries");
    if (queries) queries.textContent = String(dns.queries || 0);

    var target = $("dnsTarget");
    if (target) target.textContent = targetText || "LAN address";

    var introTarget = $("dnsIntroTarget");
    if (introTarget) introTarget.textContent = targetText || "this computer's LAN address";

    var web = $("dnsWeb");
    if (web) {
      web.textContent = httpInfo.url || "—";
      web.title = httpInfo.url || "";
    }

    var lanWeb = $("dnsLanWeb");
    if (lanWeb) {
      lanWeb.textContent = httpInfo.lanUrl || "—";
      lanWeb.title = httpInfo.lanUrl || "";
    }

    var httpsWeb = $("dnsHttps");
    if (httpsWeb) {
      httpsWeb.textContent = httpInfo.httpsLanUrl || httpInfo.httpsUrl || "—";
      httpsWeb.title = httpInfo.httpsLanUrl || httpInfo.httpsUrl || "";
    }

    var firewallOk = !status.firewall || status.firewall.dnsRulesPresent !== false;
    var firewall = $("dnsFirewall");
    if (firewall) {
      firewall.textContent = firewallOk ? "allowed" : "blocked";
      firewall.className = "value " + (firewallOk ? "ok" : "off");
    }

    var enabled = $("dnsEnabled");
    if (enabled) {
      enabled.checked = running;
      enabled.disabled = state.busy;
    }

    var configPath = $("dnsConfigPath");
    if (configPath) configPath.textContent = cfg.path || "—";
    var configPathRow = $("dnsConfigRow");
    if (configPathRow) configPathRow.hidden = !cfg.path;

    renderRules(status);

    var loopbackOnly = binds.length > 0 && binds.every(function (bind) {
      return bind === "127.0.0.1" || bind === "localhost" || bind === "::1";
    });

    if (dns.error) {
      setNote(dns.error, "error");
    } else if (running && status.firewall && status.firewall.dnsRulesPresent === false) {
      setNote(
        "Windows Firewall is blocking inbound DNS. Approve the elevation prompt (or restart the app) to allow UDP/TCP 53 from the LAN.",
        "warn"
      );
    } else if (dns.note) {
      setNote(dns.note, "warn");
    } else if (httpInfo.port && httpInfo.port !== 80) {
      setNote(
        "The hub is on port " +
          httpInfo.port +
          ", not 80. Redirected domains open http://<domain>/ which expects port 80. Open " +
          (httpInfo.url || "the hub URL") +
          " directly, or free port 80 and restart.",
        "warn"
      );
    } else if (httpInfo.httpsEnabled === false && httpInfo.httpsNote) {
      setNote("HTTPS on 443 is unavailable: " + httpInfo.httpsNote, "warn");
    } else if (httpInfo.httpsEnabled && httpInfo.httpsNote) {
      setNote(httpInfo.httpsNote, "warn");
    } else if (loopbackOnly) {
      setNote(
        "Listening on loopback only, so other devices cannot use this resolver. Set dns.bind to auto or 0.0.0.0 in the config file and restart.",
        "warn"
      );
    } else if (
      running &&
      targetText &&
      ["127.0.0.1", "localhost", "::1"].indexOf(String(httpInfo.bind || "")) !== -1
    ) {
      setNote(
        "The resolver is LAN-reachable, but the hub HTTP server is bound to loopback, so redirected clients cannot load it. Set http.bind to 0.0.0.0 and restart.",
        "warn"
      );
    } else if (running && targetText) {
      var secure = httpInfo.httpsLanUrl
        ? " Secure HTTPS: " + httpInfo.httpsLanUrl + "."
        : "";
      setNote(
        "LAN clients can use " +
          targetText +
          " as their DNS server. The hub is served at " +
          (httpInfo.lanUrl || httpInfo.url || "the local URL") +
          "." +
          secure,
        ""
      );
    } else {
      setNote("", "");
    }
  }

  function wobkotLabel(wobkot) {
    if (!wobkot) return { text: "checking", cls: "" };
    var ps5 = wobkot.ps5 && wobkot.ps5.ready;
    var ps4 = wobkot.ps4 && wobkot.ps4.ready;
    if (ps5 && ps4) return { text: "ready", cls: "ok" };
    if (ps5) return { text: "PS5 ready", cls: "ok" };
    if (ps4) return { text: "PS4 ready", cls: "ok" };
    return { text: "missing", cls: "off" };
  }

  function setWobkotTool(wobkot) {
    var chip = $("settingsWobkotState");
    var meta = $("settingsWobkotMeta");
    var info = wobkotLabel(wobkot);

    if (chip) {
      chip.textContent = info.text;
      chip.className = "settings-tool-state " + (info.cls || "");
    }

    if (meta) {
      if (!wobkot) {
        meta.textContent = "Checking payloads…";
      } else if (wobkot.ps5 && wobkot.ps5.ready && wobkot.ps4 && wobkot.ps4.ready) {
        meta.textContent = "PS5 and PS4 payloads ready";
      } else if (wobkot.ps5 && wobkot.ps5.ready) {
        meta.textContent = "PS5 payloads ready";
      } else if (wobkot.ps4 && wobkot.ps4.ready) {
        meta.textContent = "PS4 payload ready";
      } else {
        meta.textContent = "Payloads missing — open to see the paths";
      }
    }
  }

  function tagState(el, found) {
    if (!el) return;
    el.textContent = found ? "found" : "missing";
    el.className = "tag " + (found ? "ok" : "warm");
  }

  function renderWobkot(wobkot) {
    if (!wobkot) return;

    var ps5 = wobkot.ps5 || {};
    var ready = !!wobkot.ready;

    var stateValue = $("wobkotStateValue");
    if (stateValue) {
      stateValue.textContent = ready ? "ready" : "payloads missing";
      stateValue.className = "value " + (ready ? "ok" : "off");
    }

    var ps5Value = $("wobkotPs5Value");
    if (ps5Value) {
      var found = Number(!!ps5.kexp) + Number(!!ps5.pldmgr) + Number(!!ps5.elfldr);
      ps5Value.textContent = ps5.ready
        ? ps5.complete
          ? "ready"
          : "ready · pldmgr missing"
        : found + "/3 found";
      ps5Value.className = "value " + (ps5.ready ? "ok" : "off");
    }

    var root = $("wobkotRoot");
    if (root) root.value = wobkot.root || "";

    tagState($("wobkotKexpTag"), !!ps5.kexp);
    tagState($("wobkotPldmgrTag"), !!ps5.pldmgr);
    tagState($("wobkotElfldrTag"), !!ps5.elfldr);

    var note = $("wobkotNote");
    if (note) {
      note.hidden = false;
      note.className = "dns-note" + (ready ? "" : " is-warn");
      if (ready && !ps5.complete) {
        note.className = "dns-note is-warn";
        note.textContent =
          "kexp and elfldr are ready. Payload Manager is missing; use Download on pldmgr.elf to fetch it.";
      } else if (ready) {
        note.textContent =
          "Payloads are present. PS4/PS5 browsers run Wobkot automatically and stay on the success screen.";
      } else {
        note.textContent =
          "PS5 payloads are missing. kexp is seeded by the client; pick a release and use Download on the missing file.";
      }
    }
  }

  function payloadTag(el, payload) {
    if (!el) return;
    if (!payload || !payload.present) {
      el.textContent = "missing";
      el.className = "tag warm";
      return;
    }
    el.textContent = payload.installedTag || "installed";
    el.className = "tag ok";
  }

  function fillVersionSelect(id, payload) {
    var select = $(id);
    if (!select) return;

    var wanted = (payload && payload.selected) || select.value || "latest";
    var latest = payload && payload.latest;
    while (select.firstChild) select.removeChild(select.firstChild);

    var latestOption = document.createElement("option");
    latestOption.value = "latest";
    latestOption.textContent = latest ? "Latest (" + latest + ")" : "Latest";
    select.appendChild(latestOption);

    ((payload && payload.versions) || []).forEach(function (version) {
      var option = document.createElement("option");
      option.value = version.tag;
      var label = version.tag;
      if (version.prerelease) label += " · pre-release";
      if (payload && payload.installedTag === version.tag) label += " · installed";
      option.textContent = label;
      select.appendChild(option);
    });

    var known = Array.prototype.some.call(select.options, function (option) {
      return option.value === wanted;
    });
    select.value = known ? wanted : "latest";
  }

  function renderPayloads(info) {
    if (!info) return;
    state.payloads = info;
    state.payloadsBusy = !!info.busy;

    var pldmgr = info.pldmgr || {};
    var elfldr = info.elfldr || {};
    var shortcut = info.shortcut || {};

    payloadTag($("wobkotPldmgrTag"), pldmgr);
    payloadTag($("wobkotElfldrTag"), elfldr);
    payloadTag($("wobkotShortcutTag"), shortcut);
    fillVersionSelect("pldmgrVersion", pldmgr);
    fillVersionSelect("elfldrVersion", elfldr);

    var sendShortcut = $("sendShortcut");
    if (sendShortcut) sendShortcut.checked = info.sendShortcut !== false;

    setPayloadActionsDisabled(!!info.busy);

    var launchNote = $("payloadLaunchNote");
    if (launchNote) {
      if (info.launching) {
        launchNote.hidden = false;
        launchNote.className = "dns-note";
        launchNote.textContent = "Sending pldmgr.elf to the console's elfldr…";
      } else if (info.launch) {
        launchNote.hidden = false;
        launchNote.className = "dns-note" + (info.launch.ok ? "" : " is-error");
        launchNote.textContent = "Last launch: " + info.launch.message;
      } else {
        launchNote.hidden = true;
      }
    }

    var note = $("payloadsNote");
    if (!note) return;
    note.hidden = false;
    note.className = "dns-note";

    if (info.error) {
      note.classList.add("is-error");
      note.textContent = info.error;
      return;
    }
    if (info.busy) {
      note.textContent = "Working on the selected payload…";
      return;
    }

    var versionsError = pldmgr.versionsError || elfldr.versionsError;
    if (pldmgr.present && elfldr.present) {
      note.textContent =
        "Ready: Payload Manager " +
        (pldmgr.installedTag || "installed") +
        ", elfldr " +
        (elfldr.installedTag || "installed") +
        ". Saved in " +
        (info.folder || "the runtime folder") +
        ".";
      if (versionsError) {
        note.classList.add("is-warn");
        note.textContent += " GitHub release list unavailable: " + versionsError;
      }
      return;
    }

    note.classList.add("is-warn");
    note.textContent = versionsError
      ? versionsError
      : "Use Download on the missing file to fetch it from GitHub.";
  }

  function loadPayloads() {
    var note = $("payloadsNote");
    if (note && !state.payloadsBusy) {
      note.hidden = false;
      note.className = "dns-note";
      note.textContent = "Checking GitHub releases…";
    }

    return api("/api/payloads")
      .then(function (info) {
        renderPayloads(info);
        if (info && (info.busy || info.launching) && state.wobkotModal) {
          window.setTimeout(function () {
            if (state.wobkotModal) loadPayloads();
          }, 2000);
        }
        return info;
      })
      .catch(function (err) {
        if (!note) return;
        note.hidden = false;
        note.className = "dns-note is-error";
        note.textContent = "Could not load payload versions: " + err.message;
      });
  }

  function payloadButtons() {
    return Array.prototype.slice.call(
      document.querySelectorAll("#payloadList [data-payload-action]")
    );
  }

  function setPayloadActionsDisabled(disabled) {
    payloadButtons().forEach(function (button) {
      button.disabled = disabled;
    });
  }

  function consoleAddress() {
    var isConsole =
      window.PS5_HUB_IS_CONSOLE === true || /playstation/i.test(navigator.userAgent || "");
    if (isConsole) return { body: {}, error: null };

    var saved = null;
    try {
      saved = localStorage.getItem("ps5hub.console");
    } catch (_err) {
      /* no stored console address */
    }
    if (!saved) return { body: {}, error: "Set the console address first, then try again." };
    return { body: { console: saved }, error: null };
  }

  function sendPayload(button) {
    var file = button.getAttribute("data-payload-file") || "";
    var note = $("payloadLaunchNote");
    var target = consoleAddress();
    if (target.error) {
      if (note) {
        note.hidden = false;
        note.className = "dns-note is-error";
        note.textContent = target.error;
      }
      return;
    }

    var body = target.body;
    body.file = file;

    button.disabled = true;
    if (note) {
      note.hidden = false;
      note.className = "dns-note";
      note.textContent = "Sending " + file + " to the console…";
    }

    api("/api/payloads/launch", {
      method: "POST",
      body: JSON.stringify(body),
    })
      .then(function (result) {
        button.disabled = false;
        if (!result || !result.ok) {
          throw new Error((result && result.error) || "send failed");
        }
        if (note) {
          note.hidden = false;
          note.className = "dns-note";
          note.textContent = result.message || file + " send requested";
        }
        loadPayloads();
      })
      .catch(function (err) {
        button.disabled = false;
        if (note) {
          note.hidden = false;
          note.className = "dns-note is-error";
          note.textContent = "Send failed: " + err.message;
        }
      });
  }

  function downloadPayload(button) {
    if (state.payloadsBusy) return;

    var file = button.getAttribute("data-payload-file") || "";
    var selectId = button.getAttribute("data-payload-select");
    var select = selectId ? $(selectId) : null;
    var note = $("payloadsNote");
    var label = button.textContent;

    state.payloadsBusy = true;
    setPayloadActionsDisabled(true);
    button.textContent = "Working…";
    if (note) {
      note.hidden = false;
      note.className = "dns-note";
      note.textContent =
        file === "shortcut.elf"
          ? "Restoring the bundled shortcut.elf…"
          : "Downloading " + file + "…";
    }

    var payload = { file: file };
    if (select) payload.version = select.value;

    api("/api/payloads/refresh", {
      method: "POST",
      body: JSON.stringify(payload),
    })
      .then(function (result) {
        state.payloadsBusy = false;
        button.textContent = label;
        if (result && result.payloads) renderPayloads(result.payloads);
        else setPayloadActionsDisabled(false);
        if (!result || !result.ok) {
          throw new Error((result && result.error) || "payload download failed");
        }
        if (note) {
          note.hidden = false;
          note.className = "dns-note";
          note.textContent =
            file === "shortcut.elf"
              ? "Bundled shortcut.elf restored."
              : file + " updated. The jailbreak script will serve the new file.";
        }
        return refreshWobkotStatus();
      })
      .catch(function (err) {
        state.payloadsBusy = false;
        button.textContent = label;
        setPayloadActionsDisabled(false);
        if (note) {
          note.hidden = false;
          note.className = "dns-note is-error";
          note.textContent = "Download failed: " + err.message;
        }
      });
  }

  function applyWobkot(wobkot) {
    if (!wobkot) return;
    setWobkotTool(wobkot);
    if (state.wobkotModal) renderWobkot(wobkot);
  }

  function applyStatus(status) {
    state.status = status;
    state.lastError = "";

    try {
      if (status.http && status.http.lanUrl) {
        var serverHost = new URL(status.http.lanUrl).hostname;
        if (/^\d{1,3}(\.\d{1,3}){3}$/.test(serverHost)) {
          window.PS5_HUB_SERVER_IP = serverHost;
        }
      }
    } catch (_err) {
      /* keep the value from the initial page host */
    }

    var dns = status.dns || {};
    setPill(!!dns.running, state.busy);
    setDnsTool(!!dns.running);
    applyWobkot(status.wobkot);
    if (state.modal) renderPanel(status);
  }

  function refreshStatus() {
    return api("/api/status")
      .then(applyStatus)
      .catch(function (err) {
        state.lastError = "Could not reach the local hub API: " + err.message;
        if (state.modal) setNote(state.lastError, "error");
      });
  }

  function refreshLog() {
    if (!state.modal) return Promise.resolve();
    return api("/api/dns/log")
      .then(function (payload) {
        state.log = payload.entries || [];
        renderLog();
      })
      .catch(function () {
        /* the status call already surfaces connectivity errors */
      });
  }

  function refreshAll() {
    refreshStatus().then(function () {
      if (state.modal) {
        renderPanel(state.status || {});
        refreshLog();
      }
    });
  }

  function openPanel() {
    var panel = $("dnsPanel");
    if (!panel) return;
    panel.hidden = false;
    state.modal = true;
    document.body.classList.add("modal-open");
    refreshAll();
  }

  function closePanel() {
    var panel = $("dnsPanel");
    if (!panel) return;
    panel.hidden = true;
    state.modal = false;
    var setup = $("setup");
    var settings = $("settings");
    var viewer = $("viewer");
    var wobkotPanel = $("wobkotPanel");
    var otherOverlay =
      (setup && !setup.hidden) ||
      (settings && !settings.hidden) ||
      (viewer && !viewer.hidden) ||
      (wobkotPanel && !wobkotPanel.hidden);
    if (!otherOverlay) document.body.classList.remove("modal-open");
  }

  function refreshWobkotStatus() {
    return api("/api/wobkot/status")
      .then(function (wobkot) {
        if (state.status) state.status.wobkot = wobkot;
        applyWobkot(wobkot);
        return wobkot;
      })
      .catch(function (err) {
        var note = $("wobkotNote");
        if (note) {
          note.hidden = false;
          note.className = "dns-note is-error";
          note.textContent = "Could not read payload status: " + err.message;
        }
      });
  }

  function openWobkotPanel() {
    var panel = $("wobkotPanel");
    if (!panel) return;
    panel.hidden = false;
    state.wobkotModal = true;
    document.body.classList.add("modal-open");
    var current = state.status && state.status.wobkot;
    if (current) renderWobkot(current);
    refreshWobkotStatus();
    loadPayloads();
  }

  function closeWobkotPanel() {
    var panel = $("wobkotPanel");
    if (!panel) return;
    panel.hidden = true;
    state.wobkotModal = false;
    var setup = $("setup");
    var settings = $("settings");
    var viewer = $("viewer");
    var dnsPanel = $("dnsPanel");
    var otherOverlay =
      (setup && !setup.hidden) ||
      (settings && !settings.hidden) ||
      (viewer && !viewer.hidden) ||
      (dnsPanel && !dnsPanel.hidden);
    if (!otherOverlay) document.body.classList.remove("modal-open");
  }

  function openFromSettings(open) {
    var settings = $("settings");
    if (settings) settings.hidden = true;
    open();
  }

  function toggleDns(enabled) {
    if (state.busy) return;
    state.busy = true;
    setPill(!!(state.status && state.status.dns && state.status.dns.running), true);
    setNote(enabled ? "Starting the resolver…" : "Stopping the resolver…", "");

    api("/api/dns/toggle", {
      method: "POST",
      body: JSON.stringify({ enabled: !!enabled }),
    })
      .then(function (payload) {
        state.busy = false;
        if (payload && payload.dns && state.status) state.status.dns = payload.dns;
        if (payload && payload.error) {
          setNote(payload.error, "error");
        } else {
          setNote("", "");
        }
        refreshAll();
      })
      .catch(function (err) {
        state.busy = false;
        setNote("Toggle failed: " + err.message, "error");
        refreshAll();
      });
  }

  function testDomain(domain) {
    var out = $("dnsTestOut");
    if (!out) return;
    var value = String(domain || "").trim();
    if (!value) {
      out.textContent = "Enter a domain first.";
      return;
    }

    out.textContent = "Resolving " + value + "…";
    api("/api/dns/test", {
      method: "POST",
      body: JSON.stringify({ domain: value }),
    })
      .then(function (result) {
        var cls = result.action === "redirect" ? "hit" : result.action === "exception" ? "pass" : "miss";
        var extra = result.target ? ' → <b class="' + cls + '">' + esc(result.target) + "</b>" : "";
        out.innerHTML =
          "<b>" +
          esc(result.domain || value) +
          "</b>" +
          extra +
          "\n" +
          esc(result.summary || result.action);
      })
      .catch(function (err) {
        out.textContent = "Test failed: " + err.message;
      });
  }

  function init() {
    var panel = $("dnsPanel");
    if (!panel) return;

    var pill = $("dnsBtn");
    if (pill) pill.addEventListener("click", openPanel);

    var settingsDns = $("settingsDns");
    if (settingsDns) {
      settingsDns.addEventListener("click", function () {
        openFromSettings(openPanel);
      });
    }

    var settingsWobkot = $("settingsWobkot");
    if (settingsWobkot) {
      settingsWobkot.addEventListener("click", function () {
        openFromSettings(openWobkotPanel);
      });
    }

    var settingsBtn = $("settingsBtn");
    if (settingsBtn) {
      settingsBtn.addEventListener("click", refreshStatus);
    }

    var close = $("dnsClose");
    if (close) close.addEventListener("click", closePanel);

    panel.addEventListener("click", function (event) {
      if (event.target === panel) closePanel();
    });

    var wobkotPanel = $("wobkotPanel");
    var wobkotClose = $("wobkotClose");
    if (wobkotClose) wobkotClose.addEventListener("click", closeWobkotPanel);
    if (wobkotPanel) {
      wobkotPanel.addEventListener("click", function (event) {
        if (event.target === wobkotPanel) closeWobkotPanel();
      });
    }

    var wobkotRefresh = $("wobkotRefresh");
    if (wobkotRefresh) {
      wobkotRefresh.addEventListener("click", function () {
        wobkotRefresh.disabled = true;
        refreshWobkotStatus().then(function () {
          wobkotRefresh.disabled = false;
        });
      });
    }

    var payloadList = $("payloadList");
    if (payloadList) {
      payloadList.addEventListener("click", function (event) {
        var node = event.target;
        while (node && node !== payloadList) {
          var action =
            node.getAttribute && node.getAttribute("data-payload-action");
          if (action) {
            event.preventDefault();
            if (!node.disabled) {
              if (action === "download") downloadPayload(node);
              else if (action === "send") sendPayload(node);
            }
            return;
          }
          node = node.parentNode;
        }
      });
    }

    var sendShortcut = $("sendShortcut");
    if (sendShortcut) {
      sendShortcut.addEventListener("change", function () {
        sendShortcut.disabled = true;
        api("/api/payloads/settings", {
          method: "POST",
          body: JSON.stringify({ send_shortcut: !!sendShortcut.checked }),
        })
          .catch(function (err) {
            var note = $("payloadsNote");
            if (note) {
              note.hidden = false;
              note.className = "dns-note is-error";
              note.textContent = "Could not save the shortcut setting: " + err.message;
            }
          })
          .then(function () {
            sendShortcut.disabled = false;
          });
      });
    }

    document.addEventListener(
      "keydown",
      function (event) {
        if (event.key !== "Escape") return;
        if (state.wobkotModal) {
          event.preventDefault();
          event.stopPropagation();
          closeWobkotPanel();
          return;
        }
        if (!state.modal) return;
        event.preventDefault();
        event.stopPropagation();
        closePanel();
      },
      true
    );

    var enabled = $("dnsEnabled");
    if (enabled) {
      enabled.addEventListener("change", function () {
        toggleDns(enabled.checked);
      });
    }

    var refresh = $("dnsRefresh");
    if (refresh) refresh.addEventListener("click", refreshAll);

    var clear = $("dnsClearLog");
    if (clear) {
      clear.addEventListener("click", function () {
        api("/api/dns/log/clear", { method: "POST" })
          .then(function () {
            state.log = [];
            renderLog();
          })
          .catch(function (err) {
            setNote("Could not clear the log: " + err.message, "error");
          });
      });
    }

    var form = $("dnsTestForm");
    if (form) {
      form.addEventListener("submit", function (event) {
        event.preventDefault();
        var input = $("dnsTestInput");
        testDomain(input ? input.value : "");
      });
    }

    renderLog();
    refreshStatus();

    state.timer = window.setInterval(function () {
      if (document.hidden) return;
      refreshStatus();
      if (state.modal) refreshLog();
    }, 2500);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
