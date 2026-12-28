/** A small DOM for node tests of modules that build the page with core/dom.js. */

export class FakeNode {
  constructor(tag) {
    this.tagName = String(tag).toUpperCase();
    this.attributes = new Map();
    this.childNodes = [];
    this.listeners = new Map();
    this.dataset = {};
    this.value = '';
    this.checked = false;
    this.disabled = false;
    this.hidden = false;
    this.className = '';
    this.parentNode = null;
    this.text = '';
  }

  get children() { return this.childNodes.filter((n) => n.tagName !== '#TEXT'); }
  get firstChild() { return this.childNodes[0] ?? null; }
  get id() { return this.getAttribute('id') ?? ''; }
  set id(v) { this.setAttribute('id', v); }
  get isConnected() {
    return this === globalThis.document?.body || Boolean(this.parentNode?.isConnected);
  }

  get textContent() {
    return this.childNodes.length ? this.childNodes.map((n) => n.textContent).join('') : this.text;
  }

  set textContent(v) {
    this.childNodes = [];
    this.text = String(v);
  }

  setAttribute(k, v) { this.attributes.set(k, String(v)); }
  getAttribute(k) { return this.attributes.get(k) ?? null; }
  removeAttribute(k) { this.attributes.delete(k); }
  appendChild(child) {
    child.parentNode?.removeChild(child);
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }

  removeChild(child) {
    this.childNodes = this.childNodes.filter((n) => n !== child);
    child.parentNode = null;
    return child;
  }

  remove() { this.parentNode?.removeChild(this); }
  replaceChildren(...nodes) {
    for (const n of this.childNodes) n.parentNode = null;
    this.childNodes = [];
    this.text = '';
    for (const n of nodes) this.appendChild(n);
  }

  contains(node) { return node === this || this.childNodes.some((n) => n.contains(node)); }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }

  removeEventListener(type, fn) {
    this.listeners.set(type, (this.listeners.get(type) ?? []).filter((f) => f !== fn));
  }

  /** Runs the listeners of this node only and returns the event, to see what was stopped. */
  dispatch(type, extra = {}) {
    const event = {
      target: this,
      defaultPrevented: false,
      stopped: false,
      preventDefault() { this.defaultPrevented = true; },
      stopPropagation() { this.stopped = true; },
      ...extra,
    };
    for (const fn of [...(this.listeners.get(type) ?? [])]) fn(event);
    return event;
  }

  click() { return this.dispatch('click'); }
  focus() {
    globalThis.document.activeElement = this;
    this.dispatch('focus');
  }

  /** Every node below this one that passes `test`. */
  findAll(test) {
    const out = [];
    for (const n of this.childNodes) {
      if (test(n)) out.push(n);
      out.push(...n.findAll(test));
    }
    return out;
  }

  byTestId(id) { return this.findAll((n) => n.getAttribute('data-testid') === id)[0] ?? null; }
  /** Knows `tag[attribute]` only; anything else finds nothing. */
  querySelectorAll(selector) {
    const m = /^(\w+)\[([\w-]+)\]$/.exec(selector);
    return m ? this.findAll((n) => n.tagName === m[1].toUpperCase() && n.getAttribute(m[2]) !== null) : [];
  }
}

export function installDom() {
  const body = new FakeNode('body');
  const modalRoot = new FakeNode('div');
  modalRoot.id = 'modal-root';
  body.appendChild(modalRoot);
  const listeners = new FakeNode('document');
  globalThis.document = {
    body,
    activeElement: body,
    createElement: (tag) => new FakeNode(tag),
    createElementNS: (_namespace, tag) => new FakeNode(tag),
    createTextNode: (text) => {
      const node = new FakeNode('#text');
      node.text = String(text);
      return node;
    },
    getElementById: (id) => body.findAll((n) => n.id === id)[0] ?? null,
    addEventListener: (type, fn) => listeners.addEventListener(type, fn),
    removeEventListener: (type, fn) => listeners.removeEventListener(type, fn),
  };
  return { body, modalRoot };
}

/** Lets pending promise callbacks run. */
export const settle = () => new Promise((resolve) => setImmediate(resolve));
