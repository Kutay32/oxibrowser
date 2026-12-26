// OxiBrowser AOT WebView2 compatibility shim.
// Loaded only inside patched extension pages/service workers (never in web tabs).
(() => {
  const g = typeof globalThis !== 'undefined' ? globalThis : self;
  if (!g || !g.chrome || g.__OXI_COMPAT_SHIM__) return;
  g.__OXI_COMPAT_SHIM__ = true;

  const postHost = (payload) => {
    try {
      const serialized = JSON.stringify(payload);
      if (g.ipc && typeof g.ipc.postMessage === 'function') {
        g.ipc.postMessage(serialized);
        return true;
      }
      if (g.chrome.webview && typeof g.chrome.webview.postMessage === 'function') {
        g.chrome.webview.postMessage(serialized);
        return true;
      }
    } catch (_) {}
    return false;
  };

  // MV2 compatibility aliases onto MV3 chrome.action
  if (g.chrome.action) {
    if (!g.chrome.browserAction) g.chrome.browserAction = g.chrome.action;
    if (!g.chrome.pageAction) g.chrome.pageAction = g.chrome.action;

    if (typeof g.chrome.action.setBadgeText === 'function') {
      const origSetBadgeText = g.chrome.action.setBadgeText.bind(g.chrome.action);
      g.chrome.action.setBadgeText = (details, callback) => {
        if (details && typeof details.text === 'string') {
          postHost({ kind: 'ext-badge', text: details.text.slice(0, 8) });
        }
        return callback ? origSetBadgeText(details, callback) : origSetBadgeText(details);
      };
    }

    if (typeof g.chrome.action.setBadgeBackgroundColor === 'function') {
      const origSetBadgeColor = g.chrome.action.setBadgeBackgroundColor.bind(g.chrome.action);
      g.chrome.action.setBadgeBackgroundColor = (details, callback) => {
        if (details && details.color !== undefined) {
          postHost({ kind: 'ext-badge-color', color: details.color });
        }
        return callback ? origSetBadgeColor(details, callback) : origSetBadgeColor(details);
      };
    }
  }

  // Fallback for chrome.runtime.openOptionsPage inside WebView2 extension windows
  if (g.chrome.runtime && typeof g.chrome.runtime.openOptionsPage === 'function') {
    const origOpenOptions = g.chrome.runtime.openOptionsPage.bind(g.chrome.runtime);
    g.chrome.runtime.openOptionsPage = (callback) => {
      if (postHost({ kind: 'ext-open-options' })) {
        if (typeof callback === 'function') callback();
        return Promise.resolve();
      }
      return callback ? origOpenOptions(callback) : origOpenOptions();
    };
  }

  // Fallback for chrome.sidePanel.open (WebView2 has no native side panel frame)
  if (g.chrome.sidePanel && typeof g.chrome.sidePanel.open === 'function') {
    const origSidePanelOpen = g.chrome.sidePanel.open.bind(g.chrome.sidePanel);
    g.chrome.sidePanel.open = (options, callback) => {
      if (postHost({ kind: 'ext-open-sidepanel' })) {
        if (typeof callback === 'function') callback();
        return Promise.resolve();
      }
      return callback ? origSidePanelOpen(options, callback) : origSidePanelOpen(options);
    };
  }
})();
