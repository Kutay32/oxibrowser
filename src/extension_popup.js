// WebView2 gives extension popups their own window. Resolve the host browser window
// for both currentWindow and lastFocusedWindow queries, ignoring chrome-extension:// tabs.
(() => {
  if (top !== window || location.protocol !== 'chrome-extension:' || !window.chrome?.tabs?.query) return;
  const query = chrome.tabs.query.bind(chrome.tabs);
  const activeUrl = __ACTIVE_URL__;
  let activeOrigin = '';
  try { activeOrigin = new URL(activeUrl).origin; } catch (_) {}

  const resolveParentWindow = () =>
    query({ active: true }).then((tabs) => {
      const webTabs = (tabs || []).filter((t) => t.url && !t.url.startsWith('chrome-extension://'));
      const exact = webTabs.find((t) => t.url === activeUrl);
      if (exact) return exact.windowId;
      if (activeOrigin) {
        const sameOrigin = webTabs.find((t) => {
          try { return new URL(t.url).origin === activeOrigin; } catch (_) { return false; }
        });
        if (sameOrigin) return sameOrigin.windowId;
      }
      return webTabs[0]?.windowId;
    });

  chrome.tabs.query = (info, callback) => {
    if (!info || (!info.currentWindow && !info.lastFocusedWindow)) {
      return callback ? query(info, callback) : query(info);
    }
    const result = resolveParentWindow().then((windowId) => {
      if (windowId === undefined) return query(info);
      const { currentWindow, lastFocusedWindow, ...filter } = info;
      return query({ ...filter, windowId });
    });
    if (callback) {
      result.then(callback);
      return;
    }
    return result;
  };
})();
