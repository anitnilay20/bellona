// Page helpers for agent tools. Runs in an isolated WebKit content world: it shares the
// DOM with the page but not its JavaScript, so page scripts can't see or tamper with it.
// Called as the body of an async function with `op` and `argsJson`; returns a string.

const S = (globalThis.__gpuiAgentState ??= { next: 1, byRef: new Map(), byEl: new WeakMap() });
const args = JSON.parse(argsJson || '{}');

const clean = (s) => (s || '').replace(/\s+/g, ' ').trim();
const clip = (s, n) => (s.length > n ? s.slice(0, n - 1) + '…' : s);
const quote = (s) => JSON.stringify(s);

function refOf(el) {
  let ref = S.byEl.get(el);
  if (!ref) {
    ref = 'e' + S.next++;
    S.byEl.set(el, ref);
  }
  S.byRef.set(ref, new WeakRef(el));
  return ref;
}

function lookup(ref) {
  const el = S.byRef.get(String(ref).replace(/^\[?ref=/, '').replace(/\]$/, ''))?.deref();
  if (!el || !el.isConnected) {
    throw new Error(`No element ${ref} on the page now (it may have changed). Call read_page again.`);
  }
  return el;
}

const STRONG = [
  'a[href]', 'button', 'input:not([type=hidden])', 'select', 'textarea', 'summary',
  '[contenteditable=""]', '[contenteditable=true]', '[contenteditable=plaintext-only]',
  ...['button', 'link', 'checkbox', 'radio', 'switch', 'tab', 'menuitem', 'menuitemcheckbox',
    'menuitemradio', 'option', 'combobox', 'textbox', 'searchbox', 'slider', 'spinbutton', 'treeitem']
    .map((r) => `[role=${r}]`),
].join(',');
const WEAK = '[tabindex]:not([tabindex="-1"]),[onclick]';
const LANDMARKS = {
  NAV: 'navigation', MAIN: 'main', HEADER: 'banner', FOOTER: 'contentinfo', ASIDE: 'complementary',
  FORM: 'form', DIALOG: 'dialog', SEARCH: 'search',
};
const LANDMARK_ROLES = new Set(['navigation', 'main', 'banner', 'contentinfo', 'complementary', 'form',
  'dialog', 'alertdialog', 'search', 'region']);
const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'HEAD', 'META', 'LINK', 'SVG', 'svg', 'PATH', 'path']);

// Containers are walked unless hidden outright (a zero-size box can still hold visible,
// absolutely positioned children); controls must also take up space to count.
function isVisible(el) {
  if (el.getAttribute('aria-hidden') === 'true') return false;
  const cs = getComputedStyle(el);
  if (cs.display === 'contents') return true;
  if (cs.display === 'none' || cs.visibility === 'hidden' || cs.visibility === 'collapse') return false;
  if (el.matches(STRONG)) {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  return true;
}

function roleOf(el) {
  const role = el.getAttribute('role');
  if (role) return role;
  const tag = el.tagName;
  if (tag === 'A') return 'link';
  if (tag === 'BUTTON' || tag === 'SUMMARY') return 'button';
  if (tag === 'SELECT') return 'combobox';
  if (tag === 'TEXTAREA' || el.isContentEditable) return 'textbox';
  if (tag === 'INPUT') {
    const t = (el.type || 'text').toLowerCase();
    if (['button', 'submit', 'reset', 'image'].includes(t)) return 'button';
    if (t === 'checkbox') return 'checkbox';
    if (t === 'radio') return 'radio';
    if (t === 'range') return 'slider';
    if (t === 'search') return 'searchbox';
    if (t === 'file') return 'file picker';
    if (['number'].includes(t)) return 'spinbutton';
    if (['date', 'time', 'datetime-local', 'month', 'week', 'color'].includes(t)) return t + ' field';
    return 'textbox';
  }
  return 'clickable';
}

function nameOf(el) {
  const doc = el.ownerDocument;
  let n = clean(el.getAttribute('aria-label'));
  if (!n) {
    const ids = el.getAttribute('aria-labelledby');
    if (ids) n = clean(ids.split(/\s+/).map((id) => doc.getElementById(id)?.innerText || '').join(' '));
  }
  if (!n && el.labels?.length) n = clean([...el.labels].map((l) => l.innerText).join(' '));
  const tag = el.tagName;
  if (!n && tag === 'IMG') n = clean(el.alt);
  if (!n && tag === 'INPUT' && ['button', 'submit', 'reset'].includes(el.type)) {
    n = clean(el.value) || (el.type === 'submit' ? 'Submit' : '');
  }
  if (!n && !['INPUT', 'TEXTAREA', 'SELECT'].includes(tag)) {
    n = clean(el.innerText) ||
      clean([...el.querySelectorAll('img[alt]')].map((i) => i.alt).join(' ')) ||
      clean(el.querySelector('svg title')?.textContent);
  }
  if (!n) n = clean(el.getAttribute('title')) || clean(el.getAttribute('placeholder')) || clean(el.getAttribute('name'));
  return clip(n, 120);
}

function describe(el) {
  const role = roleOf(el);
  const parts = [`${role}${nameOf(el) ? ' ' + quote(nameOf(el)) : ''}`, `[ref=${refOf(el)}]`];
  const tag = el.tagName;
  if (role === 'link' && el.href && !el.href.startsWith('javascript:')) parts.push('→ ' + clip(el.href, 120));
  if (tag === 'INPUT' || tag === 'TEXTAREA') {
    const t = (el.type || '').toLowerCase();
    if (t === 'checkbox' || t === 'radio') {
      if (el.checked) parts.push('[checked]');
    } else if (t === 'password') {
      if (el.value) parts.push('value=(hidden)');
    } else if (!['button', 'submit', 'reset', 'image'].includes(t)) {
      if (el.value) parts.push('value=' + quote(clip(el.value, 200)));
      if (el.placeholder && el.placeholder !== nameOf(el)) parts.push('placeholder=' + quote(clip(el.placeholder, 80)));
    }
  } else if (tag === 'SELECT') {
    const selected = el.selectedOptions?.[0];
    if (selected) parts.push('value=' + quote(clean(selected.text)));
    const opts = [...el.options].slice(0, 15).map((o) => clean(o.text)).filter(Boolean);
    if (opts.length) parts.push('options: ' + opts.map(quote).join(', ') + (el.options.length > 15 ? ', …' : ''));
  } else if (el.isContentEditable && el.innerText.trim()) {
    parts.push('value=' + quote(clip(clean(el.innerText), 200)));
  }
  const checked = el.getAttribute('aria-checked') ?? el.getAttribute('aria-pressed') ?? el.getAttribute('aria-selected');
  if (checked === 'true') parts.push('[checked]');
  if (el.getAttribute('aria-expanded')) parts.push(el.getAttribute('aria-expanded') === 'true' ? '[expanded]' : '[collapsed]');
  if (el.disabled || el.getAttribute('aria-disabled') === 'true') parts.push('[disabled]');
  return parts.join(' ');
}

function readPage(max) {
  const lines = [];
  let size = 0;
  let truncated = false;
  const push = (depth, text) => {
    if (truncated) return;
    const line = '  '.repeat(depth) + '- ' + text;
    if (size + line.length > max) {
      truncated = true;
      return;
    }
    lines.push(line);
    size += line.length + 1;
  };
  const flushText = (depth, buf) => {
    const t = clean(buf.join(' '));
    if (t) push(depth, 'text ' + quote(clip(t, 600)));
    buf.length = 0;
  };
  const blocky = (el) => {
    const d = getComputedStyle(el).display;
    return !d.startsWith('inline') && d !== 'contents';
  };

  const walk = (node, depth, skipText = false) => {
    if (truncated) return;
    const buf = [];
    const children = node.shadowRoot ? [...node.shadowRoot.childNodes, ...node.childNodes] : [...node.childNodes];
    for (const child of children) {
      if (truncated) return;
      if (child.nodeType === Node.TEXT_NODE) {
        if (!skipText) buf.push(child.textContent);
        continue;
      }
      if (child.nodeType !== Node.ELEMENT_NODE || SKIP.has(child.tagName) || !isVisible(child)) continue;
      const el = child;
      const tag = el.tagName;
      const strong = el.matches(STRONG);
      const heading = /^H[1-6]$/.test(tag) || el.getAttribute('role') === 'heading';
      const hasInner = el.querySelector(STRONG) || el.shadowRoot;
      // Inline text and inline elements without controls join the current text run.
      // A label's text is already the name of the field it labels.
      if (tag === 'LABEL' && el.control && isVisible(el.control)) {
        if (hasInner) walk(el, depth, true);
        continue;
      }
      if (!strong && !heading && !hasInner && tag !== 'IMG' && tag !== 'IFRAME' && tag !== 'TABLE' &&
        !el.matches(WEAK) && !blocky(el)) {
        buf.push(el.innerText);
        continue;
      }
      flushText(depth, buf);
      if (strong) {
        push(depth, describe(el));
      } else if (heading) {
        const level = tag.startsWith('H') ? tag[1] : el.getAttribute('aria-level') || '2';
        push(depth, `heading ${quote(clip(clean(el.innerText), 200))} [level ${level}]`);
        if (hasInner) walk(el, depth + 1);
      } else if (tag === 'IMG') {
        if (clean(el.alt)) push(depth, 'image ' + quote(clip(clean(el.alt), 120)));
      } else if (tag === 'IFRAME') {
        let doc = null;
        try { doc = el.contentDocument; } catch (_) {}
        if (doc?.body) {
          push(depth, 'iframe ' + quote(clip(el.src || '', 100)) + ':');
          walk(doc.body, depth + 1);
        } else {
          push(depth, 'iframe ' + quote(clip(el.src || '', 100)) + ' (other site, not readable)');
        }
      } else if (tag === 'TABLE' && !hasInner) {
        push(depth, 'table:');
        for (const row of el.rows) {
          const cells = [...row.cells].map((c) => clip(clean(c.innerText), 120));
          if (cells.some(Boolean)) push(depth + 1, 'row: ' + cells.join(' | '));
        }
      } else {
        const role = el.getAttribute('role');
        const landmark = LANDMARK_ROLES.has(role) ? role : LANDMARKS[tag];
        const weak = el.matches(WEAK) && !hasInner && clean(el.innerText).length < 150;
        if (weak) {
          push(depth, describe(el));
        } else if (landmark && (landmark !== 'region' || el.getAttribute('aria-label'))) {
          const label = clean(el.getAttribute('aria-label'));
          push(depth, landmark + (label ? ' ' + quote(clip(label, 80)) : '') + ':');
          walk(el, depth + 1);
        } else {
          walk(el, depth);
        }
      }
    }
    flushText(depth, buf);
  };

  walk(document.body || document.documentElement, 0);
  const se = document.scrollingElement || document.documentElement;
  const head = [
    `Page: ${document.title}`,
    `URL: ${location.href}`,
    `Viewport ${innerWidth}×${innerHeight}, scrolled to ${Math.round(se.scrollTop)} of ${se.scrollHeight}px`,
    '',
  ];
  if (truncated) lines.push(`… (outline cut at ${max} characters; scroll, or call get_text, for more)`);
  if (!lines.length) lines.push('(no visible content)');
  return head.concat(lines).join('\n');
}

function center(el) {
  el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
  const r = el.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
}

function mouse(target, type, x, y, buttons) {
  const init = { bubbles: true, cancelable: true, composed: true, clientX: x, clientY: y, button: 0, buttons, view: window };
  if (type.startsWith('pointer')) {
    target.dispatchEvent(new PointerEvent(type, { ...init, pointerId: 1, pointerType: 'mouse', isPrimary: true }));
  } else {
    target.dispatchEvent(new MouseEvent(type, init));
  }
}

function click(el) {
  const { x, y } = center(el);
  const top = document.elementFromPoint(x, y);
  const covered = top && top !== el && !el.contains(top) && !top.contains(el) ? top : null;
  for (const t of ['pointerover', 'pointerenter', 'mouseover', 'pointerdown', 'mousedown']) mouse(el, t, x, y, 1);
  if (el.focus) el.focus({ preventScroll: true });
  for (const t of ['pointerup', 'mouseup']) mouse(el, t, x, y, 0);
  el.click();
  let note = `Clicked ${roleOf(el)} ${quote(nameOf(el))}`;
  if (covered) note += ` (note: it was covered by ${covered.tagName.toLowerCase()} ${quote(clip(clean(covered.innerText), 60))}, which may be a dialog to close first)`;
  return note;
}

function key(target, type, k) {
  const code = k.length === 1 ? (/[a-z]/i.test(k) ? 'Key' + k.toUpperCase() : /\d/.test(k) ? 'Digit' + k : '') : k;
  return target.dispatchEvent(new KeyboardEvent(type, { key: k, code, bubbles: true, cancelable: true, composed: true, view: window }));
}

const isTextField = (el) =>
  el && (el.isContentEditable || el.tagName === 'TEXTAREA' ||
    (el.tagName === 'INPUT' && !['checkbox', 'radio', 'button', 'submit', 'reset', 'file', 'range', 'image'].includes((el.type || '').toLowerCase())));

function insertText(el, text, replace) {
  el.focus({ preventScroll: true });
  if (el.isContentEditable) {
    if (replace) document.execCommand('selectAll');
    if (!document.execCommand('insertText', false, text)) el.innerText = replace ? text : el.innerText + text;
    return;
  }
  const before = el.value;
  if (replace) el.select?.();
  else el.setSelectionRange?.(el.value.length, el.value.length);
  let ok = false;
  try { ok = document.execCommand('insertText', false, text); } catch (_) {}
  const want = replace ? text : before + text;
  if (!ok || el.value !== want) {
    const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value')?.set;
    setter ? setter.call(el, want) : (el.value = want);
    el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType: 'insertText', data: text }));
  }
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

function pressEnter(el) {
  const go = key(el, 'keydown', 'Enter');
  key(el, 'keypress', 'Enter');
  if (go) {
    if (el.tagName === 'INPUT' && el.form) {
      el.form.requestSubmit();
    } else if (el.tagName === 'A' || el.tagName === 'BUTTON' || el.getAttribute('role') === 'button') {
      el.click();
    }
  }
  key(el, 'keyup', 'Enter');
}

function focusables() {
  return [...document.querySelectorAll(STRONG + ',' + WEAK)].filter((e) => !e.disabled && isVisible(e) && e.tabIndex >= 0);
}

function scroller(direction) {
  const se = document.scrollingElement || document.documentElement;
  const vertical = direction === 'up' || direction === 'down';
  const canScroll = (e) => vertical ? e.scrollHeight > e.clientHeight + 1 : e.scrollWidth > e.clientWidth + 1;
  if (canScroll(se)) return se;
  // Apps often scroll an inner panel instead of the page.
  let e = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
  while (e && e !== document.body) {
    const o = getComputedStyle(e)[vertical ? 'overflowY' : 'overflowX'];
    if ((o === 'auto' || o === 'scroll') && canScroll(e)) return e;
    e = e.parentElement;
  }
  return se;
}

async function run() {
  switch (op) {
    case 'read_page':
      return readPage(args.max_chars || 30000);
    case 'get_text': {
      const text = (document.body?.innerText || '').replace(/\n{3,}/g, '\n\n').trim();
      const max = args.max_chars || 30000;
      const head = `Page: ${document.title}\nURL: ${location.href}\n\n`;
      return head + (text.length > max ? text.slice(0, max) + `\n… (cut at ${max} characters)` : text || '(no text)');
    }
    case 'click':
      return click(lookup(args.ref));
    case 'type': {
      const el = lookup(args.ref);
      center(el);
      if (el.tagName === 'SELECT') {
        const want = clean(args.text).toLowerCase();
        const opt = [...el.options].find((o) => clean(o.text).toLowerCase() === want || o.value.toLowerCase() === want) ||
          [...el.options].find((o) => clean(o.text).toLowerCase().includes(want));
        if (!opt) throw new Error(`No option ${quote(args.text)} in ${quote(nameOf(el))}`);
        el.value = opt.value;
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        return `Selected ${quote(clean(opt.text))} in ${quote(nameOf(el))}`;
      }
      if (!isTextField(el)) throw new Error(`${args.ref} is a ${roleOf(el)}, not a text field`);
      insertText(el, args.text, args.clear !== false);
      if (args.submit) pressEnter(el);
      return `Typed into ${roleOf(el)} ${quote(nameOf(el))}${args.submit ? ' and pressed Enter' : ''}`;
    }
    case 'press_key': {
      const el = args.ref ? lookup(args.ref) : document.activeElement || document.body;
      const k = { Space: ' ', Esc: 'Escape', Return: 'Enter', Up: 'ArrowUp', Down: 'ArrowDown', Left: 'ArrowLeft', Right: 'ArrowRight' }[args.key] || args.key;
      if (k === 'Enter') {
        pressEnter(el);
      } else {
        const go = key(el, 'keydown', k);
        if (k.length === 1) key(el, 'keypress', k);
        if (go) {
          if (k === 'Tab') {
            const all = focusables();
            const next = all[(all.indexOf(el) + 1) % all.length];
            next?.focus();
          } else if (k === 'Backspace' && isTextField(el)) {
            document.execCommand('delete');
          } else if (k === ' ' && (el.tagName === 'BUTTON' || ['checkbox', 'radio'].includes(el.type) || el.getAttribute('role') === 'button')) {
            el.click();
          } else if (k.length === 1 && isTextField(el)) {
            insertText(el, k, false);
          } else if (!isTextField(el)) {
            const s = scroller('down');
            const page = innerHeight * 0.85;
            const by = { PageDown: page, PageUp: -page, ArrowDown: 40, ArrowUp: -40, ' ': page }[k];
            if (by) s.scrollBy({ top: by, behavior: 'instant' });
            if (k === 'Home') s.scrollTo({ top: 0, behavior: 'instant' });
            if (k === 'End') s.scrollTo({ top: s.scrollHeight, behavior: 'instant' });
          }
        }
        key(el, 'keyup', k);
      }
      const now = document.activeElement;
      return `Pressed ${args.key}` + (now && now !== document.body ? ` (focus: ${roleOf(now)} ${quote(nameOf(now))} [ref=${refOf(now)}])` : '');
    }
    case 'scroll': {
      if (args.ref) {
        const el = lookup(args.ref);
        center(el);
        return `Scrolled ${roleOf(el)} ${quote(nameOf(el))} into view`;
      }
      const s = scroller(args.direction);
      const vertical = args.direction === 'up' || args.direction === 'down';
      const amount = args.amount || (vertical ? innerHeight : innerWidth) * 0.85;
      const sign = args.direction === 'up' || args.direction === 'left' ? -1 : 1;
      s.scrollBy({ top: vertical ? sign * amount : 0, left: vertical ? 0 : sign * amount, behavior: 'instant' });
      const pos = vertical ? s.scrollTop : s.scrollLeft;
      const total = vertical ? s.scrollHeight - s.clientHeight : s.scrollWidth - s.clientWidth;
      return `Scrolled ${args.direction} to ${Math.round(pos)} of ${Math.max(0, Math.round(total))}px` +
        (pos <= 0 && sign < 0 ? ' (at the top)' : pos >= total - 1 && sign > 0 ? ' (at the end)' : '');
    }
    case 'wait_for': {
      const deadline = Date.now() + (args.timeout_ms || 10000);
      while (Date.now() < deadline) {
        if ((document.body?.innerText || '').includes(args.text)) return `Found ${quote(args.text)}`;
        await new Promise((r) => setTimeout(r, 200));
      }
      throw new Error(`${quote(args.text)} did not appear within ${args.timeout_ms || 10000} ms`);
    }
    default:
      throw new Error('Unknown agent op ' + op);
  }
}

return await run();
