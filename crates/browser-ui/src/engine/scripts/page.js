// Injected into every page's main frame before its own scripts.
// Reports hovered links and same-document navigations, and forwards browser shortcuts
// that the native web view would otherwise keep while the page has keyboard focus.
(function () {
  if (window.__gpuiBrowser) return;
  Object.defineProperty(window, '__gpuiBrowser', { value: true });
  const ipc = window.ipc;
  const post = (o) => { try { ipc.postMessage(JSON.stringify(o)); } catch (_) {} };

  let last = null;
  document.addEventListener('mouseover', (e) => {
    const a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    const href = a ? a.href : null;
    if (href !== last) { last = href; post({ t: 'hover', v: href }); }
  }, true);
  document.addEventListener('mouseleave', () => {
    if (last) { last = null; post({ t: 'hover', v: null }); }
  });

  const notify = () => post({ t: 'url', v: location.href });
  for (const k of ['pushState', 'replaceState']) {
    const orig = history[k];
    history[k] = function () { const r = orig.apply(this, arguments); notify(); return r; };
  }
  addEventListener('popstate', notify);
  addEventListener('hashchange', notify);

  const isMac = /Mac/.test(navigator.platform);
  const SHORTCUTS = new Set(['KeyT', 'KeyW', 'shift-KeyT', 'KeyL', 'KeyR', 'BracketLeft', 'BracketRight',
    'shift-BracketLeft', 'shift-BracketRight', 'Equal', 'shift-Equal', 'Minus', 'Digit0',
    'KeyF', 'KeyD', 'alt-KeyI', 'shift-KeyB', 'shift-KeyH', 'Comma']);
  document.addEventListener('keydown', (e) => {
    if (!(isMac ? e.metaKey : e.ctrlKey)) return;
    const key = (e.shiftKey ? 'shift-' : '') + (e.altKey ? 'alt-' : '') + e.code;
    if (!SHORTCUTS.has(key)) return;
    e.preventDefault();
    e.stopPropagation();
    post({ t: 'key', v: key });
  }, true);
})();
