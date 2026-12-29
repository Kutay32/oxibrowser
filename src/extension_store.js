(() => {
  if (window !== top || location.origin !== 'https://chromewebstore.google.com') return;
  const listing = () => location.pathname.match(/^\/detail\/(?:[^/]+\/)*([a-p]{32})\/?$/)?.[1];
  const send = kind => window.ipc.postMessage(JSON.stringify({kind}));
  let current, state, error, button, original;

  function render() {
    const id = listing();
    if (id !== current) {
      current = id;
      state = 'ready';
      error = '';
      if (id) send('cws-query');
    }
    if (!id) return;
    const target = document.querySelector('button[jsname="wQO0od"]') ||
      Array.from(document.querySelectorAll('button')).find(b =>
        /^(Chrome['’]a ekle|Add to Chrome)$/i.test(b.textContent.trim()));
    if (!target) return;
    if (target !== button) {
      button = target;
      original = button.querySelector('[jsname="V67aGc"]') || button;
    }
    const label = {ready: 'OxiBrowser’a ekle', busy: 'İndiriliyor…', installed: 'Kuruldu · Yönet',
      failed: 'Tekrar dene', private: 'Gizli sekmede kurulamaz'}[state];
    if (original.textContent !== label) original.textContent = label;
    button.disabled = state === 'busy' || state === 'private';
    button.title = error || label;
    let notice = document.getElementById('oxi-store-error');
    if (error && !notice) {
      notice = document.createElement('div');
      notice.id = 'oxi-store-error';
      notice.setAttribute('role', 'alert');
      notice.style.cssText = 'max-width:300px;margin-top:8px;font-size:14px;overflow-wrap:anywhere';
      button.after(notice);
    }
    if (notice && notice.textContent !== error) notice.textContent = error;
  }

  window.addEventListener('oxi-store-state', e => {
    if (e.detail.id !== listing()) return;
    state = e.detail.state;
    error = e.detail.error;
    render();
  });
  window.addEventListener('click', event => {
    if (!listing() || !button || !event.composedPath().includes(button)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (!event.isTrusted || button.disabled) return;
    send(state === 'installed' ? 'cws-manage' : 'cws-install');
  }, true);
  let queued = false;
  new MutationObserver(() => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      render();
    });
  }).observe(document, {childList: true, subtree: true});
  window.addEventListener('popstate', render);
  render();
})();
