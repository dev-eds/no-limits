const logger = {
  verbose: true, // enable for debug logs

  init() {
    this.console = document.getElementById('console');
  },
  info(msg) {
    this.log('[+]', `${msg}`);
  },
  error(msg) {
    this.log('[-]', `${msg}`);
  },
  debug(msg) {
    if (this.verbose) this.log('[*]', `${msg}`);
  },
  log(prefix, msg) {
    if (!this.console) return;

    this.console.append(`${prefix} ${String(msg).replace(/\n/g, `\n${prefix} `)}\n`);
    this.console.scrollTop = this.console.scrollHeight;
  },
};

window.onerror = function (message, source, line, column, error) {
  let msg = message;

  if (error && error.stack) {
    msg += `\n${error.stack}`;
  } else {
    msg += `\n@${source}:${line}:${column}`;
  }

  logger.error(msg);
  return true;
};

window.onunhandledrejection = function (event) {
  const err = event.reason;

  let msg = err && err.message ? err.message : String(err);

  if (err && err.stack) {
    msg += `\n${err.stack}`;
  }

  logger.error(msg);
};

function load_script(src) {
  return new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.src = src;
    script.onload = resolve;
    script.onerror = () => {
      reject(new Error(`Failed to load script: ${src}`));
    };
    document.head.appendChild(script);
  });
}

async function load_file(src) {
  const res = await fetch(src);

  if (!res.ok) {
    throw new Error(`HTTP ${res.status}: ${src}`);
  }

  const buf = await res.arrayBuffer();
  return new Uint8Array(buf);
}

async function main() {
  await load_script('src/misc.js');

  version.init();

  switch (version.console) {
    case 4:
      await load_script('src/ps4/impl.js');
      break;
    case 5:
      await load_script('src/ps5/impl.js');
      break;
    default:
      throw new Error(`Unsupported console ${version.console}`);
  }

  await load_script('src/userland.js');
  await userland_main();

  await load_script('src/kernel.js');
  await kernel_main();
}

function set_status(message, state) {
  const text = document.getElementById('splash-status');
  if (text) {
    text.textContent = message;
  }

  const hint = document.getElementById('splash-hint');
  if (hint) {
    if (state === 'ok') {
      hint.textContent = 'You can close this window safely.';
    } else if (state === 'error') {
      hint.textContent = 'Open the log for details, then close this window and try again.';
    } else {
      hint.textContent = 'Keep this page open while the exploit runs.';
    }
  }

  const splash = document.getElementById('splash');
  if (splash) {
    splash.dataset.state = state || 'loading';
  }
}

// Ask the desktop client to push the offline shortcut and Payload Manager to
// elfldr. Fire-and-forget: the server retries until elfldr is listening and
// the request is idempotent, so duplicates are harmless.
function request_hub_launch() {
  try {
    const params = new URLSearchParams(location.search);
    const forced = params.get('ps5') === '1';
    const ps5 = /PlayStation 5/i.test(navigator.userAgent || '');
    const detected = typeof version !== 'undefined' && version.console === 5;
    if (!forced && !ps5 && !detected) return;

    fetch('/api/payloads/launch', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ file: 'pldmgr.elf' }),
      cache: 'no-store',
    }).catch(() => {});
  } catch (_err) {
    /* older hub or offline; the Wobkot log still shows the result */
  }
}

// The installer serves a small SVG logo. An <img> probe is not subject to CORS
// or private-network fetch rules, so it reliably tells us when the local
// installer server is ready.
function installer_ready(timeoutMs) {
  return new Promise((resolve) => {
    const image = new Image();
    let settled = false;
    const finish = (ready) => {
      if (settled) return;
      settled = true;
      image.onload = null;
      image.onerror = null;
      resolve(ready);
    };
    image.onload = () => finish(true);
    image.onerror = () => finish(false);
    image.src = 'http://127.0.0.1:18181/logo.svg?t=' + Date.now();
    setTimeout(() => finish(false), timeoutMs || 1000);
  });
}

// The installer normally opens the browser itself. When that is refused (the
// browser is already on this exploit page), navigate this page to the
// installer's local server as soon as it is listening. That guarantees the
// cache/install step runs.
async function open_shortcut_installer() {
  try {
    const params = new URLSearchParams(location.search);
    const forced = params.get('ps5') === '1';
    const ps5 = /PlayStation 5/i.test(navigator.userAgent || '');
    if (!forced && !ps5) return;

    let version = '';
    try {
      const response = await fetch('/api/payloads', { cache: 'no-store' });
      if (!response.ok) return;
      const info = await response.json();
      if (!info || info.sendShortcut === false) return;
      if (!info.shortcut || info.shortcut.present === false) return;
      version = info.shortcut.version || '';
    } catch (_err) {
      return;
    }

    const url =
      'http://127.0.0.1:18181/' +
      (version ? '?v=' + encodeURIComponent(version) : '');

    for (let attempt = 0; attempt < 60; attempt++) {
      if (await installer_ready(1000)) {
        location.href = url;
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  } catch (_err) {
    /* leave the success screen in place */
  }
}

function show_success(message, launch) {
  const fallback = document.getElementById('wobkot-success-fallback');
  if (fallback) fallback.remove();

  set_status(message, 'ok');
  logger.info(message);
  if (launch !== false) {
    request_hub_launch();
    open_shortcut_installer();
  }
}

function finish() {
  let message = 'Jailbreak successful.';
  if (window.WOBKOT_ALREADY_JAILBREAKED) {
    message = 'Console already jailbroken.';
  } else if (!window.WOBKOT_JAILBREAKED) {
    message = 'Console ready.';
  }

  // A fresh jailbreak installs the offline shortcut (if enabled); an already
  // jailbroken console only needs Payload Manager.
  show_success(message, !window.WOBKOT_ALREADY_JAILBREAKED);
}

// The kernel thread join can block the JS event loop after the jailbreak log.
// A meta refresh is handled by the browser itself, so it still presents a
// success screen when post_jailbreak() never resolves. It reloads the Wobkot
// page with ?status=ok instead of navigating to the app menu.
function arm_success_fallback(seconds) {
  if (document.getElementById('wobkot-success-fallback')) {
    return;
  }

  const url = new URL(location.href);
  url.searchParams.set('status', 'ok');
  url.searchParams.delete('force');
  url.searchParams.delete('wobkot');

  const meta = document.createElement('meta');
  meta.id = 'wobkot-success-fallback';
  meta.httpEquiv = 'refresh';
  meta.content = `${seconds || 4};url=${url.href}`;
  document.head.appendChild(meta);
}

// Browser-console test hooks.
window.wobkot_finish = finish;
window.wobkot_arm_success = arm_success_fallback;
window.wobkot_status = set_status;

// A restored Wobkot page must rerun the console check, not sit on a stale
// splash/log snapshot.
window.addEventListener('pageshow', function (event) {
  if (event.persisted) {
    location.reload();
  }
});

logger.init();

const startParams = new URLSearchParams(location.search);
const forceRun =
  startParams.get('force') === '1' || startParams.get('wobkot') === 'force';

async function elfldr_listening() {
  try {
    const response = await fetch('/api/elfldr', { cache: 'no-store' });
    if (!response.ok) return null;
    const result = await response.json();
    return result && typeof result.listening === 'boolean'
      ? result.listening
      : null;
  } catch (_err) {
    return null;
  }
}

(async function boot() {
  const startStatus = startParams.get('status');
  if (startStatus === 'ok') {
    // Browser-level success fallback: the exploit page was reloaded after a
    // successful jailbreak, so present the result without running it again.
    window.WOBKOT_JAILBREAKED = true;
    show_success('Jailbreak successful.');
    return;
  }
  if (startStatus === 'error') {
    set_status('Jailbreak failed. Open the log for details.', 'error');
    return;
  }

  if (!forceRun) {
    const listening = await elfldr_listening();

    if (listening === true) {
      // The elfldr payload loader is already running on this console.
      // Do not load the exploit scripts. The shortcut was installed by the
      // first jailbreak, so only refresh Payload Manager and stay on the
      // success screen.
      window.WOBKOT_ALREADY_JAILBREAKED = true;
      show_success('Console already jailbroken.', false);
      // Do not re-send payloads automatically, but if the user triggers the
      // shortcut from the desktop, open the installer page when it appears.
      open_shortcut_installer();
      return;
    }
  }

  main()
    .then(finish)
    .catch((err) => {
      logger.error(err && err.stack ? err.stack : String(err));

      if (window.WOBKOT_JAILBREAKED || window.WOBKOT_ALREADY_JAILBREAKED) {
        // A later payload setup error must not mark a completed jailbreak as
        // failed.
        finish();
        return;
      }

      set_status('Jailbreak failed. Open the log for details.', 'error');
    });
})();
