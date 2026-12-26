// WebView2 gives the popup its own currentWindow. Resolve the parent from
// tabs the extension itself can see, preserving its existing permissions.
(() => {
  if (top !== window || location.protocol !== 'chrome-extension:' || !window.chrome?.tabs?.query) return;
  const query = chrome.tabs.query.bind(chrome.tabs);
  const parent = query({active: true}).then(tabs =>
    tabs.find(t => t.url === __ACTIVE_URL__)?.windowId);
  chrome.tabs.query = (info, callback) => {
    if (!info?.currentWindow) return callback ? query(info, callback) : query(info);
    const result = parent.then(windowId => {
      if (windowId === undefined) return query(info);
      const {currentWindow, ...filter} = info;
      return query({...filter, windowId});
    });
    if (callback) { result.then(callback); return; }
    return result;
  };
})();
