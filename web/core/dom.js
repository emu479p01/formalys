/**
 * Safe DOM helpers for strict-CSP native ES modules.
 * Builds elements exclusively via createElement and textContent, with no inline style attributes.
 */

export function el(tag, attrs = null, children = null) {
  const node = document.createElement(tag);
  if (attrs) {
    for (const [key, value] of Object.entries(attrs)) {
      if (value === undefined || value === null || value === false) continue;
      if (key === 'className') {
        node.className = String(value);
      } else if (key === 'text') {
        node.textContent = String(value);
      } else if (key === 'dataset' && typeof value === 'object') {
        for (const [dk, dv] of Object.entries(value)) {
          if (dv !== undefined && dv !== null) node.dataset[dk] = String(dv);
        }
      } else if (key.startsWith('on') && typeof value === 'function') {
        node.addEventListener(key.slice(2).toLowerCase(), value);
      } else if (value === true) {
        node.setAttribute(key, '');
        if (key in node && typeof node[key] === 'boolean') {
          node[key] = true;
        }
      } else if (key === 'value' && ('value' in node)) {
        node.value = String(value);
      } else {
        node.setAttribute(key, String(value));
      }
    }
  }
  appendChildren(node, children);
  return node;
}

export function appendChildren(parent, children) {
  if (children === null || children === undefined || children === false) return;
  if (Array.isArray(children)) {
    for (const child of children) appendChildren(parent, child);
    return;
  }
  if (typeof children === 'string' || typeof children === 'number') {
    parent.appendChild(document.createTextNode(String(children)));
    return;
  }
  parent.appendChild(children);
}

export function clearNode(node) {
  if (!node) return;
  if (typeof node.replaceChildren === 'function') {
    node.replaceChildren();
    return;
  }
  while (node.firstChild) {
    const child = node.firstChild;
    if (child.parentNode === node) node.removeChild(child);
    else break;
  }
}

export function announce(message) {
  const live = document.getElementById('live-region');
  if (!live) return;
  live.textContent = '';
  if (message) {
    live.textContent = String(message);
  }
}

export function envBadgeClass(env) {
  const upper = String(env || '').toUpperCase();
  if (upper === 'DEV') return 'badge badge-env-dev';
  if (upper === 'UAT') return 'badge badge-env-uat';
  if (upper === 'PROD') return 'badge badge-env-prod';
  return 'badge badge-env-unknown';
}

export function renderBanner({ type = 'info', text, actions = [] }) {
  return el('div', {
    className: `banner banner-${type}`,
    role: type === 'error' ? 'alert' : 'status',
  }, [
    el('div', { className: 'banner-body', text }),
    actions.length ? el('div', { className: 'banner-actions' }, actions) : null,
  ]);
}

/**
 * Accessible stacked modal dialog with Escape-to-close, Tab focus trap, and focus restoration.
 * Finding 9 + P10 #18: opening a child modal never removes its parent; only the top dialog
 * handles keyboard/backdrop events and closing the child restores the parent and focus.
 */
const modalStack = [];
let modalSeq = 0;

/** True while a dialog is open: it takes Tab and Escape before anything under it. */
export const hasOpenDialog = () => modalStack.some((entry) => entry.card.isConnected);

export function openModal({ title, body, footer = [], onClose = null, canClose = null, closeLabel = 'Close', cardClass = '' }) {
  const root = document.getElementById('modal-root');
  if (!root) return () => {};
  // Prune any detached entries (e.g. if a route teardown wiped #modal-root).
  for (let i = modalStack.length - 1; i >= 0; i -= 1) {
    if (modalStack[i].card.parentNode !== root) {
      modalStack.splice(i, 1);
    }
  }
  const opener = document.activeElement;
  root.hidden = false;

  const titleId = `modal-title-${Date.now()}-${++modalSeq}`;
  let closed = false;

  const closeBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    'aria-label': closeLabel,
    text: '×',
    onClick: () => close('button'),
  });

  const card = el('div', {
    className: cardClass ? `modal-card ${cardClass}` : 'modal-card',
    role: 'dialog',
    'aria-modal': 'true',
    'aria-labelledby': titleId,
    tabindex: '-1',
  }, [
    el('div', { className: 'modal-header' }, [
      el('h2', { id: titleId, className: 'modal-title', text: title }),
      closeBtn,
    ]),
    el('div', { className: 'modal-body' }, body),
    footer.length ? el('div', { className: 'modal-footer' }, footer) : null,
  ]);

  const entry = { card, close: null, opener };

  // Hide parent visually from screen readers / focus while child is on top, keeping DOM intact
  const prevTop = modalStack[modalStack.length - 1];
  if (prevTop) {
    prevTop.card.hidden = true;
    prevTop.card.setAttribute('aria-modal', 'false');
  }

  const onKeydown = (event) => {
    if (modalStack[modalStack.length - 1] !== entry) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      close('escape');
      return;
    }
    if (event.key === 'Tab') {
      const focusable = card.querySelectorAll(
        'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
      );
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && (document.activeElement === first || document.activeElement === card)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
  };
  document.addEventListener('keydown', onKeydown);

  const close = (reason = 'dismiss') => {
    if (closed) return;
    // A dialog may ask before it closes. Leaving the page closes it without asking.
    if (reason !== 'leave' && canClose && !canClose(reason)) return;
    closed = true;
    document.removeEventListener('keydown', onKeydown);
    const idx = modalStack.indexOf(entry);
    if (idx >= 0) modalStack.splice(idx, 1);
    if (typeof card.remove === 'function') {
      card.remove();
    } else if (card.parentNode) {
      card.parentNode.removeChild(card);
    }

    const nextTop = modalStack[modalStack.length - 1];
    if (nextTop) {
      nextTop.card.hidden = false;
      nextTop.card.setAttribute('aria-modal', 'true');
      root.hidden = false;
      if (opener && typeof opener.focus === 'function' && nextTop.card.contains(opener)) {
        try { opener.focus(); } catch { /* detached */ }
      } else {
        try { nextTop.card.focus(); } catch { /* detached */ }
      }
    } else {
      root.hidden = true;
      if (opener && typeof opener.focus === 'function') {
        try { opener.focus(); } catch { /* element may be detached */ }
      }
    }
    if (onClose) onClose(reason);
  };

  entry.close = close;
  modalStack.push(entry);

  root.onclick = (event) => {
    if (event.target === root) {
      const top = modalStack[modalStack.length - 1];
      if (top) top.close('backdrop');
    }
  };
  root.appendChild(card);
  card.focus();
  return close;
}

export function confirmDialog({ title, message, confirmLabel, cancelLabel, danger = false }) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    const close = openModal({
      title,
      body: el('p', { className: 'card-desc', text: message }),
      onClose: () => finish(false),
      footer: [
        el('button', {
          type: 'button',
          className: 'btn',
          text: cancelLabel,
          onClick: () => {
            finish(false);
            close('cancel');
          },
        }),
        el('button', {
          type: 'button',
          className: danger ? 'btn btn-danger' : 'btn btn-primary',
          'data-testid': 'modal-confirm',
          text: confirmLabel,
          onClick: () => {
            finish(true);
            close('confirm');
          },
        }),
      ],
    });
  });
}

/** The one bar of actions under a page title: the main action first, view actions on the right. */
export function actionBar(primary = [], secondary = [], attrs = {}) {
  return el('div', { ...attrs, className: 'action-bar' }, [
    el('div', { className: 'action-bar-primary' }, primary),
    el('div', { className: 'action-bar-secondary' }, secondary),
  ]);
}

/** A section's heading (read out, as the page title shows it) and its one line of explanation. */
export function sectionIntro(title, text) {
  return [
    el('h2', { className: 'sr-only', text: title }),
    text ? el('p', { className: 'section-desc', text }) : null,
  ];
}

/** A flat block with a small heading, and actions of its own at the right of it. */
export function panel(title, children, { actions = null, ...attrs } = {}) {
  return el('section', { ...attrs, className: attrs.className ? `card panel ${attrs.className}` : 'card panel' }, [
    title || actions
      ? el('div', { className: 'panel-head' }, [
        title ? el('h3', { className: 'card-title', text: title }) : null,
        actions ? el('div', { className: 'row-actions' }, actions) : null,
      ])
      : null,
    children,
  ]);
}

/** Phone layout: windows up to this width. The same query as the style sheets. */
export const PHONE_QUERY = '(max-width: 640px)';

const phoneQuery = () => (typeof window !== 'undefined' ? window.matchMedia?.(PHONE_QUERY) : null);

export function isPhone() {
  return Boolean(phoneQuery()?.matches);
}

/** Calls `listener` when the window crosses the phone width. Returns how to stop. */
export function onPhoneChange(listener) {
  const query = phoneQuery();
  query?.addEventListener?.('change', listener);
  return () => query?.removeEventListener?.('change', listener);
}

let openSheets = 0;

/**
 * The phone's sheet and overflow menu: a dialog (focus trap, Escape, backdrop, focus back to
 * the opener) that also holds the page still and closes on navigation and on leaving the
 * phone width. `closeOnAction` closes it before the pressed button or link does its work.
 * It also ends when `owner`, by default the page on screen, leaves the document.
 */
export function openSheet({
  cardClass = '', onClose = null, closeOnAction = false, owner = null, body, footer, ...options
}) {
  const belongsTo = owner ?? document.getElementById('app-root')?.firstElementChild;
  let pageWatch = null;
  let close = () => {};
  const leave = () => close('leave');
  const stopWatching = onPhoneChange(leave);
  window.addEventListener?.('popstate', leave);
  openSheets += 1;
  document.body?.classList.add('has-sheet');
  close = openModal({
    ...options,
    body,
    footer,
    cardClass: `sheet ${cardClass}`.trim(),
    onClose: (reason) => {
      pageWatch?.disconnect();
      stopWatching();
      window.removeEventListener?.('popstate', leave);
      openSheets -= 1;
      if (openSheets <= 0) document.body?.classList.remove('has-sheet');
      onClose?.(reason);
    },
  });
  if (belongsTo && typeof MutationObserver !== 'undefined') {
    pageWatch = new MutationObserver(() => {
      if (!belongsTo.isConnected) leave();
    });
    pageWatch.observe(document.body, { childList: true, subtree: true });
  }
  const card = document.getElementById('modal-root')?.lastElementChild;
  const actions = closeOnAction ? 'a, button:not(:disabled)' : 'a[data-nav="true"]';
  // Capture: the sheet goes first, so a dialog the button opens is not stacked on it.
  card?.querySelector('.modal-body')?.addEventListener('click', (event) => {
    if (event.target?.closest?.(actions)) close('action');
  }, true);
  return close;
}

/** Widths up to this one have a navigation drawer instead of the rail and panel (shell.css). */
export const DRAWER_QUERY = '(max-width: 899px)';
/** From this width the menu panel starts open. */
export const WIDE_QUERY = '(min-width: 1200px)';

const media = (query) => (typeof window !== 'undefined' ? window.matchMedia?.(query) : null);

export const matchesMedia = (query) => Boolean(media(query)?.matches);

/** Calls `listener` when `query` starts or stops matching. Returns how to stop. */
export function onMediaChange(query, listener) {
  const list = media(query);
  list?.addEventListener?.('change', listener);
  return () => list?.removeEventListener?.('change', listener);
}

/**
 * The element that scrolls the page of the signed-in shell. The window does not scroll there:
 * a page that reads or sets its own scroll position uses this element. `scrollIntoView`,
 * `position: sticky` and focus() work inside it without help. A page may mark its own area
 * with `data-page-scroll`; that area is the scroller for as long as its style makes it one.
 */
export function mainScroller(main = document.getElementById('main-content')) {
  const inner = main?.querySelector?.('[data-page-scroll]');
  return inner && getComputedStyle(inner).overflowY === 'auto' ? inner : main;
}

/** Where the page, and the list area inside it, are scrolled. */
export function readScrollPlace(main = document.getElementById('main-content')) {
  const area = main?.querySelector?.('[data-page-scroll]');
  return { page: main?.scrollTop ?? 0, area: area?.scrollTop ?? 0 };
}

const SCROLL_KEYS = ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' ', 'Enter', 'Tab'];

/**
 * Scrolls the page and the list area back to `place` and holds them there while the data is
 * still loading. Ends once the place has been reached and kept, once a list has drawn its
 * records (`data-drawn`), when the person scrolls, presses a key or points at the page, or
 * when the page is left. A control marked `data-keep-scroll`, such as Retry, does not end
 * it. Returns how to stop.
 */
export function holdScrollPlace(main, place, { settle = 500 } = {}) {
  const events = ['wheel', 'touchmove', 'keydown', 'pointerdown'];
  let since = null;
  let done = false;
  let frame = 0;
  const onPerson = (event) => {
    if (event.target?.closest?.('[data-keep-scroll]')) return;
    if (event.type === 'keydown') {
      if (!SCROLL_KEYS.includes(event.key)) return;
      // Tab on the way to Retry scrolls nothing.
      if (event.key === 'Tab' && main.querySelector('[data-keep-scroll]')) return;
    }
    stop();
  };
  const stop = () => {
    done = true;
    cancelAnimationFrame(frame);
    for (const type of events) document.removeEventListener(type, onPerson, true);
  };
  const step = () => {
    if (done) return;
    const area = main.querySelector('[data-page-scroll]');
    let reached = true;
    for (const [node, top] of [[main, place.page], [area, place.area]]) {
      if (!(top > 0)) continue;
      if (node && Math.abs(node.scrollTop - top) > 1) node.scrollTop = top;
      if (!node || Math.abs(node.scrollTop - top) > 1) reached = false;
    }
    if (reached || area?.hasAttribute('data-drawn')) since ??= Date.now();
    else since = null;
    if (!main.isConnected || (since !== null && Date.now() - since > settle)) stop();
    else frame = requestAnimationFrame(step);
  };
  for (const type of events) document.addEventListener(type, onPerson, true);
  step();
  return stop;
}
