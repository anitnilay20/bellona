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

  const BAD_KEY_TEST = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F\uF700-\uF8FF]/;
  const BAD_KEY_STRIP = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F\uF700-\uF8FF]/g;
  const isBadCode = (c) =>
    (c >= 0 && c <= 8) || c === 11 || c === 12 || (c >= 14 && c <= 31) || c === 127 || (c >= 0xF700 && c <= 0xF8FF);
  document.addEventListener('keypress', (e) => {
    if (isBadCode(e.charCode) || (e.key && BAD_KEY_TEST.test(e.key))) {
      e.preventDefault();
    }
  }, true);
  document.addEventListener('beforeinput', (e) => {
    if (e.data && BAD_KEY_TEST.test(e.data)) {
      e.preventDefault();
    }
  }, true);
  document.addEventListener('input', (e) => {
    const el = e.target;
    if (el && typeof el.value === 'string' && BAD_KEY_TEST.test(el.value)) {
      const pos = el.selectionStart;
      const cleaned = el.value.replace(BAD_KEY_STRIP, '');
      const diff = el.value.length - cleaned.length;
      el.value = cleaned;
      if (typeof pos === 'number') {
        const next = Math.max(0, pos - diff);
        el.setSelectionRange(next, next);
      }
    }
  }, true);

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
