// Compact splash for the offline autoloader. It only builds a status line, a
// slim progress bar and a log panel, and keeps at most 40 log lines in the DOM
// so the page stays cheap on the console's WebKit process.
(function () {
  'use strict';
  var output = document.getElementById('console');
  if (!output || document.getElementById('loader')) return;

  var config = window.WKAL_PAGE || {};
  var version = config.version ? ' v' + config.version : '';

  document.title = 'Really No Limits' + version;

  var loader = document.createElement('main');
  loader.id = 'loader';
  loader.dataset.state = 'loading';
  loader.innerHTML =
    '<header id="topbar">' +
      '<span id="brand">Really No Limits</span>' +
      '<span id="tab">Offline Autoloader</span>' +
      '<span id="pageVersion">' + version + '</span>' +
    '</header>' +
    '<div id="loaderInner">' +
      '<h1 id="splashTitle">Really No Limits' + version + '</h1>' +
      '<div id="statusRow">' +
        '<span id="spinner" aria-hidden="true"></span>' +
        '<span id="okmark" aria-hidden="true">&#10003;</span>' +
        '<span id="errmark" aria-hidden="true">!</span>' +
        '<p id="splashStatus" role="status" aria-live="polite">Starting exploit...</p>' +
      '</div>' +
      '<p id="splashHint">Keep this page open.</p>' +
      '<div id="progressContainer" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0">' +
        '<div id="progressBar"></div>' +
      '</div>' +
    '</div>';
  document.body.appendChild(loader);

  var status = document.getElementById('splashStatus');
  var hint = document.getElementById('splashHint');
  var progress = document.getElementById('progressContainer');
  var bar = document.getElementById('progressBar');

  var details = document.createElement('details');
  details.id = 'logBox';
  details.open = true;
  details.innerHTML =
    '<summary>View log</summary>' +
    '<div id="logMeta">Really No Limits' + version +
    (config.buildTime ? ' (built ' + config.buildTime + ')' : '') +
    ' &middot; Based on the open-source WebKit Autoloader by PLK</div>';
  details.appendChild(output);
  document.body.appendChild(details);

  var percent = 0;
  var finished = false;
  var sent = false;
  var sawLog = false;

  function update(next, message, state) {
    percent = Math.max(percent, next);
    bar.style.width = percent + '%';
    status.textContent = message;
    progress.setAttribute('aria-valuenow', String(percent));
    progress.setAttribute('aria-valuetext', message);

    var mode = state || 'running';
    if (mode === 'done') {
      loader.dataset.state = 'done';
      hint.textContent = 'You can close this window safely.';
      details.open = false;
    } else if (mode === 'error' || mode === 'stopped') {
      loader.dataset.state = 'error';
      hint.textContent = 'Open the log for details.';
      details.open = true;
    } else {
      loader.dataset.state = 'loading';
      hint.textContent = 'Keep this page open.';
    }
  }
  update(0, 'Starting exploit...');

  // If the runtime never writes a line, say so instead of spinning forever.
  setTimeout(function () {
    if (!sawLog && !finished) {
      status.textContent = 'Exploit did not start. Check the log.';
      hint.textContent = 'The log below should show the reason.';
      details.open = true;
    }
  }, 8000);

  function reportStartupError(message) {
    var text = String(message || 'Unknown startup error');
    loader.dataset.state = 'error';
    status.textContent = 'Startup error.';
    hint.textContent = 'Open the log for details.';
    details.open = true;
    output.textContent += '\n[error] ' + text + '\n';
  }

  window.addEventListener('error', function (event) {
    if (event && event.target && event.target !== window) {
      reportStartupError(
        event.target.src || event.target.href || 'Failed to load a page script'
      );
    } else {
      reportStartupError((event && event.message) || 'Script error');
    }
  }, true);

  window.addEventListener('unhandledrejection', function (event) {
    var reason = event && event.reason;
    reportStartupError(reason && reason.message ? reason.message : String(reason));
  });

  function readLine(line) {
    sawLog = true;
    var text = line.textContent || '';
    var error = /(?:^|\s)log-(?:error|minus)(?:\s|$)/.test(line.className);
    var summary = /queue finished: \d+\/\d+ completed, (\d+) failed/.exec(text);
    if (summary) {
      finished = true;
      if (Number(summary[1]) !== 0) update(percent, 'Autoload failed. See the log above.', 'error');
      else update(100, sent ? 'Autoload finished.' : 'Payloads finished.', 'done');
      return;
    }
    if (/queue stopped:/.test(text)) {
      finished = true;
      if (error) update(percent, 'Stopped. See the log above.', 'error');
      else if (/ELF loader is already accepting connections/.test(text))
        update(100, 'ELF loader already running. Nothing to do.', 'done');
      else update(percent, 'Stopped. See the log above.', 'stopped');
      return;
    }
    if (error) {
      update(percent, 'An error occurred. See the log above.', 'error');
      return;
    }
    if (finished) return;
    if (/Autoload: sent \d+ bytes/.test(text)) {
      sent = true;
      update(98, 'Finishing autoload...');
    } else if (/Staging and sending|Autoload: staging/i.test(text)) update(95, 'Loading autoload payload...');
    else if (/Wobkot Relapse completed|Created bin thread|kernel exploit complete, we are root/i.test(text)) update(90, 'ELF loader ready...');
    else if (/Achieved jailbreak|ps9_stage4.*PASS/i.test(text)) update(80, 'Privileges ready...');
    else if (/Achieved (?:unrestricted kernel RW|kernel ARW)|ps8_stage3.*PASS/i.test(text)) update(65, 'Kernel read/write ready...');
    else if (/Wobkot Relapse|===RELAPSE===|kernel exploit starting/i.test(text)) update(40, 'Starting kernel exploit...');
    else if (/Wobkot userland ready|Achieved ROP/i.test(text)) update(30, 'WebKit ready...');
    else if (/Achieved ARW/i.test(text)) update(20, 'Preparing WebKit...');
    else if (/Starting Wobkot userland/i.test(text)) update(10, 'Starting WebKit exploit...');
    else {
      var stage = /\bSTAGE\s*([0-5])\b/i.exec(text);
      if (stage) update(40 + Number(stage[1]) * 10, 'Running kernel exploit...');
    }
  }

  // Observe the native log instead of replacing writeLog or the module APIs.
  var observer = new MutationObserver(function (records) {
    var changed = [];
    function remember(node) {
      if (node.nodeType !== 1) node = node.parentNode;
      while (node && node.parentNode !== output) node = node.parentNode;
      if (node && changed.indexOf(node) < 0) changed.push(node);
    }
    records.forEach(function (record) {
      if (record.target === output) {
        for (var i = 0; i < record.addedNodes.length; i++) remember(record.addedNodes[i]);
      } else remember(record.target);
    });
    changed.forEach(readLine);
    while (output.children.length > 40) output.removeChild(output.firstElementChild);
    output.scrollTop = output.scrollHeight;
  });
  observer.observe(output, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['class'] });
}());
