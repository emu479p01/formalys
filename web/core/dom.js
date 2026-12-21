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
 * Accessible modal dialog with Escape-to-close and focus restoration.
 */
export function openModal({ title, body, footer = [], onClose = null, closeLabel = 'Close' }) {
  const root = document.getElementById('modal-root');
  if (!root) return () => {};
  const opener = document.activeElement;
  clearNode(root);
  root.hidden = false;

  const titleId = `modal-title-${Date.now()}`;
  let closed = false;

  const close = (reason = 'dismiss') => {
    if (closed) return;
    closed = true;
    document.removeEventListener('keydown', onKeydown);
    clearNode(root);
    root.hidden = true;
    if (opener && typeof opener.focus === 'function') {
      try { opener.focus(); } catch { /* element may be detached */ }
    }
    if (onClose) onClose(reason);
  };

  const onKeydown = (event) => {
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

  const closeBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    'aria-label': closeLabel,
    text: '×',
    onClick: () => close('button'),
  });

  const card = el('div', {
    className: 'modal-card',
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

  root.onclick = (event) => {
    if (event.target === root) close('backdrop');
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
