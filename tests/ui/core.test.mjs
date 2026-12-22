import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { EN_MESSAGES } from '../../web/core/locales/en.js';
import { TH_MESSAGES } from '../../web/core/locales/th.js';
import { t, setLocale, clearServerMessages, normalizeLocaleTag, getLocale } from '../../web/core/i18n.js';
import { createAppState, makePartitionKey } from '../../web/core/state.js';
import { safeInternalRedirect, matchRoute } from '../../web/core/router.js';
import {
  isMenuItemVisible,
  resolveMenuItemTarget,
  firstAccessibleFormInApp,
  flattenMenuLeaves,
  buildBreadcrumbs,
  canAccessDesigner,
  canViewDesigner,
  canAccessSettings,
  canAccessSettingsSection,
  resolveRoleDisplay,
} from '../../web/core/nav.js';
import { registerArea, getArea, unregisterArea, listAreas } from '../../web/core/registry.js';
import { el, openModal, confirmDialog } from '../../web/core/dom.js';
import { api, ApiError, setUnauthorizedHandler } from '../../web/core/api.js';
import { randomUpdateId, buildUpdateSwitchPayload, normalizeUpdateStatus } from '../../web/settings/updates.js';
import { buildUserSavePayload } from '../../web/settings/users.js';
import {
  ARTIFACT_KINDS,
  KIND_GROUPS,
  appPrefix,
  namePrefix,
  ensureAppPrefix,
  canonicalExtensionName,
  canExtendLayer,
  isSecurityKind,
  isValidFieldName,
  suggestSlugFromLabel,
  suggestFieldNameFromLabel,
  suggestTechnicalNameFromLabel,
  blankArtifact,
  prepareArtifactForSave,
  buildWizardArtifacts,
  buildModelManifestUpdate,
} from '../../web/designer/model.js';
import { diffArtifactFields, buildMergedArtifact, normalizePreviewResponse, openChangeReviewModal } from '../../web/designer/changeFlow.js';
import {
  renderAppEditor,
  renderTableEditor,
  renderEnumEditor,
  renderFormEditor,
  renderMenuEditor,
  renderPrivilegeEditor,
  renderDutyEditor,
  renderRoleEditor,
} from '../../web/designer/editorsCore.js';
import {
  renderViewEditor,
  renderChartEditor,
  renderDataEntityEditor,
  renderCodeEditor,
  renderTranslationEditor,
  renderReportEditor,
} from '../../web/designer/editorsSecondary.js';
import { flattenAnyOfBranches, detectMatchingBranch, renderSchemaEditor } from '../../web/designer/schemaEditor.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..', '..');

// Minimal DOM shim for running DOM-building modules in Node tests (P12 #2 property test)
function installMinimalDom() {
  class FakeNode {
    constructor(tag) {
      this.tagName = tag.toUpperCase();
      this.attributes = new Map();
      this.children = [];
      this.listeners = new Map();
      this.dataset = {};
      this.textContent = '';
      this.value = '';
      this.checked = false;
      this.disabled = false;
      this.className = '';
      this.parentNode = null;
    }
    setAttribute(k, v) { this.attributes.set(k, String(v)); }
    getAttribute(k) { return this.attributes.get(k) ?? null; }
    hasAttribute(k) { return this.attributes.has(k); }
    removeAttribute(k) { this.attributes.delete(k); }
    addEventListener(evt, fn) {
      if (!this.listeners.has(evt)) this.listeners.set(evt, []);
      this.listeners.get(evt).push(fn);
    }
    removeEventListener(evt, fn) {
      const list = this.listeners.get(evt);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    }
    dispatch(evt, extra = {}) {
      const event = { target: this, preventDefault() {}, stopPropagation() {}, ...extra };
      for (const fn of [...(this.listeners.get(evt) || [])]) fn(event);
    }
    appendChild(child) {
      if (child && typeof child === 'object') {
        if (child.parentNode && typeof child.parentNode.removeChild === 'function') {
          child.parentNode.removeChild(child);
        }
        child.parentNode = this;
      }
      this.children.push(child);
      return child;
    }
    removeChild(child) {
      const idx = this.children.indexOf(child);
      if (idx >= 0) {
        this.children.splice(idx, 1);
        if (child && typeof child === 'object') child.parentNode = null;
      }
      return child;
    }
    remove() {
      if (this.parentNode && typeof this.parentNode.removeChild === 'function') {
        this.parentNode.removeChild(this);
      }
    }
    replaceChildren(...nodes) {
      for (const c of this.children) {
        if (c && typeof c === 'object') c.parentNode = null;
      }
      this.children = [];
      for (const n of nodes) this.appendChild(n);
    }
    get firstChild() { return this.children[0] ?? null; }
    get childNodes() { return this.children; }
    get lastElementChild() { return this.children[this.children.length - 1] ?? null; }
    contains(target) {
      if (this === target) return true;
      for (const c of this.children) {
        if (c && typeof c.contains === 'function' && c.contains(target)) return true;
      }
      return false;
    }
    focus() {
      if (globalThis.document) globalThis.document.activeElement = this;
    }
    matchesSelector(sel) {
      if (!sel) return false;
      const parts = sel.split(',').map((s) => s.trim());
      return parts.some((p) => {
        if (p.startsWith('#')) return this.id === p.slice(1);
        if (p.startsWith('.')) return (this.className || '').split(/\s+/).includes(p.slice(1));
        if (p.startsWith('[') && p.endsWith(']')) {
          const inner = p.slice(1, -1);
          const eq = inner.indexOf('=');
          if (eq >= 0) {
            const k = inner.slice(0, eq).trim();
            const v = inner.slice(eq + 1).trim().replace(/^["']|["']$/g, '');
            return this.getAttribute(k) === v;
          }
          return this.hasAttribute(inner);
        }
        return this.tagName === p.toUpperCase();
      });
    }
    querySelectorAll(sel) {
      const out = [];
      this.findAll((n) => n !== this && typeof n.matchesSelector === 'function' && n.matchesSelector(sel), out);
      return out;
    }
    querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
    findAll(pred, out = []) {
      if (pred(this)) out.push(this);
      for (const c of this.children) {
        if (c && typeof c.findAll === 'function') c.findAll(pred, out);
      }
      return out;
    }
    get classList() {
      const self = this;
      const list = () => (self.className || '').split(/\s+/).filter(Boolean);
      return {
        add(...cls) { const s = new Set(list()); cls.forEach((c) => c && s.add(c)); self.className = [...s].join(' '); },
        remove(...cls) { const s = new Set(list()); cls.forEach((c) => s.delete(c)); self.className = [...s].join(' '); },
        contains(c) { return list().includes(c); },
        toggle(c, force) {
          const s = new Set(list());
          const on = force === undefined ? !s.has(c) : Boolean(force);
          if (on) s.add(c); else s.delete(c);
          self.className = [...s].join(' ');
          return on;
        },
      };
    }
  }
  const prevDoc = globalThis.document;
  const body = new FakeNode('body');
  const modalRoot = new FakeNode('div');
  modalRoot.id = 'modal-root';
  body.appendChild(modalRoot);
  const docListeners = new Map();
  globalThis.document = {
    documentElement: { lang: 'en' },
    body,
    activeElement: body,
    createElement: (tag) => new FakeNode(tag),
    createTextNode: (txt) => ({ nodeType: 3, textContent: String(txt) }),
    getElementById: (id) => (id === 'modal-root' ? modalRoot : body.findAll((n) => n.id === id)[0] ?? null),
    querySelector: (sel) => body.querySelector(sel),
    querySelectorAll: (sel) => body.querySelectorAll(sel),
    addEventListener: (evt, fn) => {
      if (!docListeners.has(evt)) docListeners.set(evt, []);
      docListeners.get(evt).push(fn);
    },
    removeEventListener: (evt, fn) => {
      const list = docListeners.get(evt);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    dispatchEvent: (evt) => {
      for (const fn of [...(docListeners.get(evt.type) || [])]) fn(evt);
    },
    _docListeners: docListeners,
    _modalRoot: modalRoot,
  };
  return () => { globalThis.document = prevDoc; };
}

test('English and Thai locales have identical keys and no legacy demo words', () => {
  const enKeys = Object.keys(EN_MESSAGES).sort();
  const thKeys = Object.keys(TH_MESSAGES).sort();
  assert.deepEqual(thKeys, enKeys, 'th.js and en.js must define the exact same message keys');

  for (const [lang, dict] of [['en', EN_MESSAGES], ['th', TH_MESSAGES]]) {
    for (const [k, v] of Object.entries(dict)) {
      assert.equal(typeof v, 'string', `${lang}.${k} must be a string`);
      assert.ok(v.trim().length > 0, `${lang}.${k} must not be empty`);
      assert.ok(!/\balice\b/i.test(v), `${lang}.${k} must not contain legacy demo account name`);
      assert.ok(!/\binventory\b/i.test(v), `${lang}.${k} must not contain legacy demo app name`);
    }
  }
});

test('C1: zero hard-coded literal visible strings in new UI modules (web/{auth,core,home,settings,designer})', () => {
  const dirs = ['web/auth', 'web/core', 'web/home', 'web/settings', 'web/designer'];
  const files = [];
  for (const rel of dirs) {
    const abs = path.join(REPO_ROOT, rel);
    for (const entry of fs.readdirSync(abs, { withFileTypes: true })) {
      if (entry.isFile() && entry.name.endsWith('.js')) {
        files.push(path.join(abs, entry.name));
      }
    }
  }

  // Matches attribute assignments with literal single/double quoted strings containing English letters
  const attrPatterns = [
    /\b(?:text|placeholder|title)\s*:\s*(['"])([^'"\\]*[A-Za-z]{2,}[^'"\\]*)\1/g,
    /['"]aria-label['"]\s*:\s*(['"])([^'"\\]*[A-Za-z]{2,}[^'"\\]*)\1/g,
  ];
  // Matches direct literal string children inside checkbox/label arrays like `[cb, 'Mandatory']`
  const checkboxLiteralPattern = /\[\s*[a-zA-Z0-9_.]+\s*,\s*(['"])([A-Za-z][^'"\\]{1,})\1\s*\]/g;

  // Allowed purely technical/non-translatable tokens (font names, punctuation, symbols, placeholders)
  const allowList = new Set([
    'Close', // default parameter fallback in dom.js openModal
  ]);

  const violations = [];
  for (const file of files) {
    const relPath = path.relative(REPO_ROOT, file);
    const src = fs.readFileSync(file, 'utf8');
    const lines = src.split('\n');
    lines.forEach((line, i) => {
      const trimmed = line.trim();
      if (trimmed.startsWith('//') || trimmed.startsWith('*') || trimmed.startsWith('/*')) return;
      for (const re of [...attrPatterns, checkboxLiteralPattern]) {
        re.lastIndex = 0;
        let m;
        while ((m = re.exec(line)) !== null) {
          const lit = m[2];
          if (allowList.has(lit)) continue;
          // Ignore single-word icon/unit/size technical enums that aren't user prose
          violations.push(`${relPath}:${i + 1}: literal visible string "${lit}"`);
        }
      }
    });
  }

  assert.deepEqual(
    violations,
    [],
    `Found hard-coded visible strings bypassing locales:\n${violations.join('\n')}`,
  );
});

test('i18n resolves server overrides, regional fallbacks (th-TH -> th), and interpolation', () => {
  clearServerMessages();
  assert.equal(normalizeLocaleTag('th_th'), 'th-TH');
  setLocale('th-TH');
  assert.equal(getLocale(), 'th-TH');
  assert.equal(t('ui.header.masterAdmin'), TH_MESSAGES['ui.header.masterAdmin']);
  assert.equal(t('ui.home.menuCount', { count: 3 }), '3 เมนู');

  setLocale('en', { 'ui.home.title': 'Custom Server Title' });
  assert.equal(t('ui.home.title'), 'Custom Server Title');
  clearServerMessages();
  assert.equal(t('ui.home.title'), EN_MESSAGES['ui.home.title']);
});

test('safeInternalRedirect blocks open redirects, javascript URLs, and auth loops (P10 #14, #21)', () => {
  assert.equal(safeInternalRedirect('/app/sales/form/order?page=2#top'), '/app/sales/form/order?page=2#top');
  assert.equal(safeInternalRedirect('/designer/app/sales/model/core'), '/designer/app/sales/model/core');
  assert.equal(safeInternalRedirect('//evil.example/phish'), '/');
  assert.equal(safeInternalRedirect('https://evil.example/'), '/');
  assert.equal(safeInternalRedirect('javascript:alert(1)'), '/');
  assert.equal(safeInternalRedirect('/\\evil'), '/');
  assert.equal(safeInternalRedirect('/login?next=/'), '/');
  assert.equal(safeInternalRedirect('/setup'), '/');
  assert.equal(safeInternalRedirect('/signed-out'), '/');
  assert.equal(safeInternalRedirect('/expired'), '/');
  assert.equal(safeInternalRedirect('/foo\nbar'), '/');

  // Menu item.route passes through safeInternalRedirect (P10 #14)
  assert.equal(resolveMenuItemTarget({ route: 'javascript:alert(1)' }, 'sales'), null);
  assert.equal(resolveMenuItemTarget({ route: 'https://evil.example/x' }, 'sales'), null);
  assert.equal(resolveMenuItemTarget({ route: '//evil.example/x' }, 'sales'), null);
  assert.equal(resolveMenuItemTarget({ route: '/app/sales/form/orders?tab=1' }, 'sales'), '/app/sales/form/orders?tab=1');
});

test('matchRoute maps auth, home, work, designer, settings/sign-in, account, and preserves fullPath (P10 #21)', () => {
  assert.equal(matchRoute('/setup').name, 'setup');
  assert.equal(matchRoute('/login').name, 'login');
  assert.equal(matchRoute('/invite?token=abc').query.get('token'), 'abc');
  assert.equal(matchRoute('/signed-out').name, 'signed-out');
  assert.equal(matchRoute('/expired').name, 'expired');
  assert.equal(matchRoute('/').area, 'home');

  const workForm = matchRoute('/app/billing/form/invoice?x=1#line-2');
  assert.equal(workForm.area, 'work');
  assert.equal(workForm.fullPath, '/app/billing/form/invoice?x=1#line-2');
  assert.deepEqual(workForm.params, { app: 'billing', form: 'invoice' });

  const workRec = matchRoute('/app/billing/form/invoice/99');
  assert.equal(workRec.name, 'work-record');
  assert.deepEqual(workRec.params, { app: 'billing', form: 'invoice', id: '99' });

  const designerModel = matchRoute('/designer/app/billing/model/core');
  assert.equal(designerModel.area, 'designer');
  assert.deepEqual(designerModel.params, { app: 'billing', model: 'core' });

  assert.equal(matchRoute('/settings/users').params.section, 'users');
  assert.equal(matchRoute('/settings/sign-in').params.section, 'sign-in');
  assert.equal(matchRoute('/account').params.section, 'account');
  assert.equal(matchRoute('/account/security').params.section, 'account');
  assert.equal(matchRoute('/account/password').params.section, 'password');

  // Emu route aliases resolve cleanly into Formalys System Settings
  assert.equal(matchRoute('/system/security/users').params.section, 'users');
  assert.equal(matchRoute('/system/apps-models').params.section, 'applications');
  assert.equal(matchRoute('/system/maintenance').params.section, 'updates');
});

test('ScopedStateStore partitions private state by account/app/model/object and wipes on identity change', () => {
  const state = createAppState();
  assert.throws(() => state.scoped.set({ app: 'sales', object: 'order' }, { draft: 1 }));

  state.applyUser({ id: 1, email: 'owner@example.test', isMasterAdmin: true });
  const k1 = state.scoped.set({ app: 'sales', model: 'core', object: 'order:1' }, { total: 100 });
  const k2 = state.scoped.set({ app: 'hr', model: 'core', object: 'order:1' }, { total: 200 });
  assert.notEqual(k1, k2);
  assert.equal(
    k1,
    makePartitionKey({ account: '1:owner@example.test', app: 'sales', model: 'core', object: 'order:1' }),
  );
  assert.deepEqual(state.scoped.get({ app: 'sales', model: 'core', object: 'order:1' }), { total: 100 });
  assert.deepEqual(state.scoped.get({ app: 'hr', model: 'core', object: 'order:1' }), { total: 200 });
  assert.equal(state.scoped.entriesForApp('sales').length, 1);

  state.scoped.setDirty({ app: 'sales', model: 'core', object: 'order:1' }, true, 'Order 1');
  assert.equal(state.scoped.hasDirty(), true);
  assert.deepEqual(state.scoped.dirtyLabels(), ['Order 1']);

  const changed = state.applyUser({ id: 2, email: 'member@example.test', isMasterAdmin: false });
  assert.equal(changed, true);
  assert.equal(state.scoped.size(), 0);
  assert.equal(state.scoped.hasDirty(), false);
  assert.equal(state.scoped.get({ app: 'sales', model: 'core', object: 'order:1' }), undefined);
});

test('nav metadata filtering, first form lookup, breadcrumbs, and env/role gating (P10 #11)', () => {
  setLocale('en');
  const app = {
    name: 'billing',
    label: 'Billing',
    menus: [
      {
        name: 'main',
        items: [
          { id: 'hidden-1', label: 'Secret', form: 'secret', hidden: true },
          {
            id: 'grp-1',
            label: 'Sales',
            items: [
              { id: 'inv', label: 'Invoices', target: { type: 'form', name: 'invoices' } },
              { id: 'rpt', label: 'Summary', target: { type: 'report', name: 'monthly' } },
              { id: 'act', label: 'Close', target: { type: 'function', name: 'closeMonth' } },
            ],
          },
        ],
      },
    ],
  };

  assert.equal(isMenuItemVisible({ hidden: true }), false);
  assert.equal(isMenuItemVisible({ visible: false }), false);
  assert.equal(isMenuItemVisible({ label: 'Visible' }), true);
  assert.equal(firstAccessibleFormInApp(app), 'invoices');
  assert.equal(resolveMenuItemTarget({ target: { type: 'report', name: 'monthly' } }, 'billing'), '/report/monthly');
  assert.equal(resolveMenuItemTarget({ target: { type: 'function', name: 'closeMonth' } }, 'billing'), '/action/closeMonth');

  const leaves = flattenMenuLeaves(app);
  assert.deepEqual(leaves.map((l) => l.itemId), ['inv', 'rpt', 'act']);

  const state = {
    meta: {
      apps: [app],
      forms: [{ name: 'invoices', label: 'Customer Invoices' }],
      capabilities: { designer: true, securityAdmin: false },
    },
  };
  const crumbs = buildBreadcrumbs(matchRoute('/app/billing/form/invoices/7'), state);
  assert.deepEqual(crumbs.map((c) => c.label), ['Home', 'Billing', 'Customer Invoices', '#7']);
  assert.equal(crumbs[3].href, null);

  // Designer editing allowed in DEV only; read-only viewing allowed for designer/master admin
  const owner = { isMasterAdmin: true, capabilities: {} };
  const plainMember = { isMasterAdmin: false, capabilities: {} };
  assert.equal(canAccessDesigner(owner, state.meta, 'DEV'), true);
  assert.equal(canAccessDesigner(owner, state.meta, 'UAT'), false);
  assert.equal(canAccessDesigner(owner, state.meta, 'PROD'), false);
  assert.equal(canViewDesigner(owner, state.meta), true);
  assert.equal(canViewDesigner(plainMember, { apps: [], capabilities: {} }), false);
  assert.equal(canAccessSettings(owner, state.meta), true);
  assert.equal(canAccessSettings(plainMember, { capabilities: {} }), false);

  // Role display resolves human label + secondary technical name
  assert.deepEqual(resolveRoleDisplay('FW_SystemAdminRole', []), {
    label: 'System Administrator',
    technicalName: 'FW_SystemAdminRole',
  });
  setLocale('th');
  assert.deepEqual(resolveRoleDisplay('FW_SystemAdminRole', []), {
    label: 'ผู้ดูแลระบบ',
    technicalName: 'FW_SystemAdminRole',
  });
  setLocale('en');
});

test('updates contract: X-Formalys-Update-Id uses SECONDS-HEX32 and switch body matches runner (P10 #7)', () => {
  const id = randomUpdateId(1_700_000_123_456);
  assert.match(id, /^1700000123-[0-9a-f]{32}$/);

  const payload = buildUpdateSwitchPayload('1.0.1', '1.0.0');
  assert.deepEqual(payload, { version: '1.0.1', if_current: '1.0.0', confirm: true });
});

test('area extension registry validates handlers and supports mount/unmount registration', () => {
  assert.throws(() => registerArea('', { mount() {} }));
  assert.throws(() => registerArea('work', {}));

  const handler = { mount() {} };
  registerArea('work', handler);
  assert.equal(getArea('work'), handler);
  assert.ok(listAreas().includes('work'));
  unregisterArea('work');
  assert.equal(getArea('work'), null);
});

test('api client awaits 401 handler and surfaces plain-text Axum deserialization errors (P10 #8, #13)', async () => {
  const originalFetch = globalThis.fetch;
  let awaitedDone = false;
  setUnauthorizedHandler(async () => {
    await new Promise((r) => setTimeout(r, 10));
    awaitedDone = true;
  });

  try {
    globalThis.fetch = async () => ({
      ok: false,
      status: 401,
      statusText: 'Unauthorized',
      headers: new Headers({ 'content-type': 'application/json' }),
      text: async () => JSON.stringify({ code: 'unauthenticated', error: 'Sign in to continue' }),
    });

    await assert.rejects(
      () => api.get('/api/me'),
      (err) => err instanceof ApiError && err.status === 401 && err.code === 'unauthenticated' && err.message === 'Sign in to continue',
    );
    assert.equal(awaitedDone, true, '401 handler must be awaited before request rejects');

    // Plain-text Axum Json rejection with text/plain or empty content-type (P10 #13)
    globalThis.fetch = async () => ({
      ok: false,
      status: 422,
      statusText: 'Unprocessable Entity',
      headers: new Headers({ 'content-type': 'text/plain; charset=utf-8' }),
      text: async () => 'Failed to deserialize JSON body: unknown field `displayName`',
    });

    await assert.rejects(
      () => api.post('/api/setup/complete', {}),
      (err) => err instanceof ApiError && err.status === 422 && err.message.includes('unknown field `displayName`'),
    );
  } finally {
    setUnauthorizedHandler(null);
    globalThis.fetch = originalFetch;
  }
});

test('designer model covers 27 kinds, 6 Add groups, security kinds, label->technical name suggestion, and non-boolean titleField (C6, C9, P12 #16)', () => {
  assert.equal(ARTIFACT_KINDS.length, 27);
  const groupedKinds = KIND_GROUPS.flatMap((g) => [...g.base, ...g.extensions]);
  assert.equal(groupedKinds.length, 26, '6 Add groups must cover all 26 non-app artifact kinds');
  assert.equal(new Set(groupedKinds).size, 26);

  // Security kinds are Master Admin only
  for (const k of ['role', 'duty', 'privilege', 'roleExtension', 'dutyExtension', 'privilegeExtension']) {
    assert.equal(isSecurityKind(k), true);
  }
  assert.equal(isSecurityKind('table'), false);

  assert.equal(appPrefix('system'), 'FW');
  assert.equal(appPrefix('sales'), 'SALES');
  assert.equal(appPrefix('sales-ops'), 'SALESOPS');
  assert.equal(namePrefix('sales'), 'SALES_');
  assert.equal(ensureAppPrefix('sales', 'Order'), 'SALES_Order');
  assert.equal(ensureAppPrefix('sales', 'SALES_Order'), 'SALES_Order');
  assert.equal(
    canonicalExtensionName('sales', 'custom', 'SALES_Order'),
    'SALES_custom_SALES_Order_Extension',
  );
  assert.equal(canExtendLayer('CUS', 'DEV'), true);
  assert.equal(canExtendLayer('DEV', 'DEV'), false);
  assert.equal(canExtendLayer('SYS', 'CUS'), false);

  // Label -> technical name suggestions (C9)
  assert.equal(suggestSlugFromLabel('Sales Operations'), 'sales-operations');
  assert.equal(suggestFieldNameFromLabel('Order Amount'), 'orderAmount');
  assert.equal(suggestTechnicalNameFromLabel('table', 'Customer Orders', 'sales'), 'SALES_CustomerOrders');
  assert.equal(suggestTechnicalNameFromLabel('form', 'Customer Orders', 'sales'), 'SALES_CustomerOrdersForm');
  assert.equal(suggestTechnicalNameFromLabel('menu', 'Main Nav', 'sales'), 'SALES_MainNavMenu');

  // Field name regex validation (P12 #16)
  assert.equal(isValidFieldName('orderAmount'), true);
  assert.equal(isValidFieldName('Order No'), false);
  assert.equal(isValidFieldName('123bad'), false);

  // Wizard never picks a boolean field as titleField (P12 #16)
  const wizBoolFirst = buildWizardArtifacts({
    appName: 'sales',
    appLabel: 'Sales',
    modelName: 'core',
    modelLayer: 'DEV',
    emptyApp: false,
    entityName: 'Task',
    entityLabel: 'Tasks',
    fields: [
      { name: 'done', label: 'Done', type: 'boolean', mandatory: false },
      { name: 'title', label: 'Title', type: 'string', mandatory: true },
    ],
  });
  const tbl = wizBoolFirst.find((a) => a.kind === 'table');
  assert.equal(tbl.titleField, 'title', 'titleField must pick string-like field, never boolean');

  for (const kind of ARTIFACT_KINDS) {
    const draft = blankArtifact(kind, { app: 'sales', model: 'core', layer: 'DEV', target: 'SALES_Base' });
    assert.equal(draft.kind, kind);
    const prepared = prepareArtifactForSave(draft, { app: 'sales', model: 'core', layer: 'DEV' });
    if (kind !== 'app') {
      assert.equal(prepared.app, 'sales');
      assert.equal(prepared.model, 'core');
      assert.equal(prepared.layer, 'DEV');
    }
  }
});

test('P12 #1: stale conflict field-by-field merge preserves concurrent server edits', () => {
  const serverArtifact = {
    kind: 'translation',
    name: 'SALES_ThaiLabels',
    app: 'sales',
    model: 'core',
    layer: 'DEV',
    label: 'Concurrent Server Edit',
    locale: 'th',
    resources: { 'label.existing': 'เดิม' },
  };
  const myDraft = {
    kind: 'translation',
    name: 'SALES_ThaiLabels',
    app: 'sales',
    model: 'core',
    layer: 'DEV',
    label: 'My Draft Label',
    locale: 'th',
    resources: { 'label.existing': 'เดิม', 'label.added': 'เพิ่มใหม่' },
  };

  const diffs = diffArtifactFields(myDraft, serverArtifact);
  assert.deepEqual(diffs.map((d) => d.key).sort(), ['label', 'resources.label.added']);

  // Keep server label, keep mine resources.label.added -> concurrent edit survives!
  const merged = buildMergedArtifact(myDraft, serverArtifact, {
    label: 'server',
    'resources.label.added': 'mine',
  });
  assert.equal(merged.label, 'Concurrent Server Edit');
  assert.deepEqual(merged.resources, { 'label.existing': 'เดิม', 'label.added': 'เพิ่มใหม่' });
});

test('P12 #2: property test — opening/saving parity fixtures and complex artifacts never alters untouched types or values', () => {
  const schemaFile = JSON.parse(
    fs.readFileSync(path.join(REPO_ROOT, 'tests/parity/reference/inputs/EMU-schema.json'), 'utf8'),
  );
  const schemaByKind = new Map(
    schemaFile.metadataArtifactSchema.anyOf.map((v) => [v.properties.kind.const, v]),
  );

  // Load every valid artifact from parity fixtures
  const fixtureArtifacts = [];
  for (const name of ['app.json', 'model.json', 'models.json']) {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'tests/fixtures/emu', name), 'utf8'));
    for (const art of pkg.artifacts || []) fixtureArtifacts.push(art);
  }

  // Add complex valid artifacts covering tricky anyOf & tuple schemas
  const complexExamples = [
    ...fixtureArtifacts,
    {
      kind: 'view',
      name: 'SALES_OrderView',
      app: 'sales',
      model: 'core',
      layer: 'DEV',
      label: 'Orders',
      source: { table: 'SALES_Order', alias: 't' },
      joins: [],
      columns: [{ name: 'amount', label: 'Amount', expression: { type: 'field', ref: 't.amount' } }],
      parameters: [{ name: 'minTotal', type: 'real', required: true }],
      filters: [
        { ref: 't.amount', operator: 'gte', value: 10 },
        { ref: 't.active', operator: 'eq', value: true },
        { ref: 't.status', operator: 'in', value: ['open', 'pending'] },
        { ref: 't.total', operator: 'gt', value: { parameter: 'minTotal' } },
      ],
      groupBy: ['t.status'],
      orderBy: [{ column: 'amount', direction: 'desc' }],
    },
    {
      kind: 'report',
      name: 'SALES_InvoiceReport',
      app: 'sales',
      model: 'core',
      layer: 'DEV',
      label: 'Invoice',
      dataSource: 'SALES_Order',
      defaultFont: 'NotoSansThai',
      layoutVersion: 2,
      designUnit: 'cm',
      page: { size: 'Custom', orientation: 'portrait', width: 210, height: 297, margins: [15, 12, 15, 12] },
      bands: [{ kind: 'detail', height: 12, elements: [] }],
      parameters: [{ field: 'createdAt', operator: 'from', label: 'From', required: false }],
      lineSources: [],
    },
    {
      kind: 'table',
      name: 'SALES_RichTable',
      app: 'sales',
      model: 'core',
      layer: 'DEV',
      label: 'Rich',
      titleField: 'code',
      fields: [
        {
          name: 'code',
          type: 'string',
          label: 'Code',
          mandatory: true,
          allowEdit: false,
          allowEditOnCreate: true,
          default: 'NEW',
        },
        {
          name: 'qty',
          type: 'int',
          default: 0,
        },
        {
          name: 'customerId',
          type: 'reference',
          reference: {
            table: 'SALES_Customer',
            displayField: 'name',
            displayFields: ['code', 'name'],
            onDelete: 'restrict',
            copyFields: [{ from: 'name', to: 'customerName' }],
          },
        },
      ],
    },
    {
      kind: 'form',
      name: 'SALES_PickerForm',
      app: 'sales',
      model: 'core',
      layer: 'DEV',
      label: 'Picker Form',
      table: 'SALES_Order',
      listFields: ['name'],
      groups: [{ id: 'grp-1', label: 'Main', fields: ['name'] }],
      actions: [
        {
          id: 'act-pick',
          label: 'Add items',
          type: 'picker',
          action: 'SALES_AddItems',
          picker: {
            table: 'SALES_Item',
            columns: ['code', 'name'],
            multiple: true,
          },
        },
      ],
    },
  ];

  const restoreDom = installMinimalDom();
  try {
    setLocale('en');
    for (const original of complexExamples) {
      const schema = schemaByKind.get(original.kind);
      assert.ok(schema, `Missing EMU schema for ${original.kind}`);

      // 1) Open in schema editor and prepare without touching anything -> MUST be deep-equal!
      const draftUntouched = JSON.parse(JSON.stringify(original));
      let dirtyCount = 0;
      renderSchemaEditor({
        schema,
        draft: draftUntouched,
        readOnly: false,
        onChange: () => { dirtyCount += 1; },
      });
      assert.equal(dirtyCount, 0, `${original.kind}/${original.name}: rendering schema editor must not fire onChange`);
      const savedUntouched = prepareArtifactForSave(draftUntouched, {
        app: original.app,
        model: original.model,
        layer: original.layer,
      });
      assert.deepEqual(
        savedUntouched,
        original,
        `${original.kind}/${original.name}: open + save without changes altered artifact`,
      );

      // 2) Edit ONE property (label) -> every other property must remain identical!
      const draftOneEdit = JSON.parse(JSON.stringify(original));
      draftOneEdit.label = `${original.label || original.name} Edited`;
      const savedOneEdit = prepareArtifactForSave(draftOneEdit, {
        app: original.app,
        model: original.model,
        layer: original.layer,
      });
      const expected = JSON.parse(JSON.stringify(original));
      expected.label = draftOneEdit.label;
      assert.deepEqual(
        savedOneEdit,
        expected,
        `${original.kind}/${original.name}: editing label altered unrelated properties`,
      );
    }

    // 3) Explicitly verify view filter `anyOf` branch detection and report `margins` tuple numeric types!
    const viewFilterValSchema = schemaByKind.get('view').properties.filters.items.properties.value;
    const branches = flattenAnyOfBranches(viewFilterValSchema);
    assert.ok(branches && branches.length >= 6, 'view.filters[].value must flatten into typed branches');
    assert.equal(branches[detectMatchingBranch(branches, 10)].type, 'number');
    assert.equal(branches[detectMatchingBranch(branches, true)].type, 'boolean');
    assert.equal(branches[detectMatchingBranch(branches, ['a'])].type, 'array');
    assert.equal(branches[detectMatchingBranch(branches, { parameter: 'p' })].type, 'object');

    // Edit one report margin via schemaEditor tuple control -> all 4 margins stay JS numbers!
    const repDraft = JSON.parse(JSON.stringify(complexExamples.find((x) => x.name === 'SALES_InvoiceReport')));
    const repRoot = renderSchemaEditor({
      schema: schemaByKind.get('report'),
      draft: repDraft,
      readOnly: false,
      onChange: () => {},
    });
    const margin0 = repRoot.findAll((n) => n.getAttribute?.('data-testid') === 'schema-tuple-page_margins-0')[0];
    assert.ok(margin0, 'report page.margins must render fixed tuple slot 0');
    margin0.value = '25';
    margin0.dispatch('input');
    assert.deepEqual(repDraft.page.margins, [25, 12, 15, 12]);
    assert.equal(typeof repDraft.page.margins[0], 'number');
  } finally {
    restoreDom();
  }
});

test('Finding 1: revalidate after preview expiry uses ORIGINAL baseRevision and opens conflict screen on mismatch (upsert + delete)', async () => {
  const restoreDom = installMinimalDom();
  try {
    setLocale('en');
    const seenRevs = [];
    let applyCount = 0;
    const serverArt = {
      kind: 'table',
      name: 'SALES_Order',
      app: 'sales',
      model: 'core',
      layer: 'DEV',
      label: 'B concurrent label',
    };
    const store = {
      revision: 'rev-1',
      async validateChangeSet(payload) {
        seenRevs.push(payload.baseRevision);
        if (payload.baseRevision === 'rev-1' && seenRevs.length === 1) {
          return { previewId: 'pv-1', valid: true, diff: [{ op: 'update', kind: 'table', name: 'SALES_Order' }], schemaEffects: [] };
        }
        if (payload.baseRevision === 'rev-1') {
          throw new ApiError(409, 'stale_revision', 'Stale');
        }
        throw new Error(`Unexpected newer revision submitted: ${payload.baseRevision}`);
      },
      async applyChangeSet() {
        applyCount += 1;
        throw new ApiError(410, 'preview_expired', 'Expired');
      },
      async snapshot() {
        return { revision: 'rev-2', artifacts: [serverArt] };
      },
      rememberOrphansFromEffects() {},
    };

    // Case A: upsert edit
    await openChangeReviewModal({
      store,
      baseRevision: 'rev-1',
      description: 'Edit label',
      operations: [{ op: 'upsert', kind: 'table', name: 'SALES_Order', artifact: { ...serverArt, label: 'A draft label' } }],
    });
    const applyBtn = document._modalRoot.querySelector('[data-testid="btn-confirm-apply"]');
    assert.ok(applyBtn);
    applyBtn.dispatch('click');
    await new Promise((r) => setTimeout(r, 10));

    const revalBtn = document._modalRoot.querySelector('[data-testid="btn-revalidate-expired"]');
    assert.ok(revalBtn, 'expired banner must offer revalidate button');
    revalBtn.dispatch('click');
    await new Promise((r) => setTimeout(r, 10));

    assert.deepEqual(seenRevs, ['rev-1', 'rev-1'], 'revalidate must send ORIGINAL baseRevision, never rev-2');
    assert.equal(applyCount, 1);
    assert.ok(document._modalRoot.querySelector('[data-testid="stale-revision-compare"]'), 'must open conflict screen on revision mismatch');
    assert.ok(document._modalRoot.querySelector('[data-testid="stale-merge-table"]'), 'must show field-by-field merge for upsert conflict');

    // Case B: delete operation when server item changed
    seenRevs.length = 0;
    applyCount = 0;
    document._modalRoot.replaceChildren();
    await openChangeReviewModal({
      store,
      baseRevision: 'rev-1',
      description: 'Delete table',
      operations: [{ op: 'delete', kind: 'table', name: 'SALES_Order' }],
    });
    document._modalRoot.querySelector('[data-testid="btn-confirm-apply"]').dispatch('click');
    await new Promise((r) => setTimeout(r, 10));
    document._modalRoot.querySelector('[data-testid="btn-revalidate-expired"]').dispatch('click');
    await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual(seenRevs, ['rev-1', 'rev-1'], 'delete revalidate must send ORIGINAL baseRevision');
    assert.ok(document._modalRoot.querySelector('[data-testid="stale-revision-compare"]'), 'delete conflict must show changed server item');
  } finally {
    restoreDom();
  }
});

test('Finding 2: model create/update uses app manifest change-set helper and designer.js no longer calls openModelReviewModal', () => {
  const original = {
    kind: 'app',
    name: 'sales',
    label: 'Sales',
    defaultLocale: 'en',
    models: [
      { name: 'core', label: 'Core', layer: 'STD', extraProp: 'keep-me' },
    ],
  };
  const created = buildModelManifestUpdate(original, 'custom', { label: 'Custom Ext', layer: 'CUS' });
  assert.equal(created.models.length, 2);
  assert.deepEqual(created.models[0], { name: 'core', label: 'Core', layer: 'STD', extraProp: 'keep-me' });
  assert.deepEqual(created.models[1], { name: 'custom', label: 'Custom Ext', layer: 'CUS' });
  assert.equal(original.models.length, 1, 'must not mutate input manifest');

  const updated = buildModelManifestUpdate(created, 'core', { label: 'Core v2', layer: 'STD' });
  assert.deepEqual(updated.models[0], { name: 'core', label: 'Core v2', layer: 'STD', extraProp: 'keep-me' });
  assert.deepEqual(updated.models[1], { name: 'custom', label: 'Custom Ext', layer: 'CUS' });

  const designerSrc = fs.readFileSync(path.join(REPO_ROOT, 'web/designer/designer.js'), 'utf8');
  assert.ok(!designerSrc.includes('openModelReviewModal'), 'designer.js must not use plain-PUT model review');
  assert.ok(!designerSrc.includes('.saveModel('), 'designer.js must not call plain PUT saveModel');
  assert.ok(designerSrc.includes('buildModelManifestUpdate'), 'designer.js must build app manifest change set');
});

test('Finding 3: Design editors of ALL 27 kinds preserve untouched properties (default: "", absent indexes, absent dimensions)', () => {
  const restoreDom = installMinimalDom();
  try {
    setLocale('en');
    const mockStore = {
      catalog: {
        tables: [], enums: [], forms: [], menus: [], views: [], charts: [],
        dataEntities: [], reports: [], functions: [], scripts: [],
        privileges: [], duties: [], roles: [], apps: [],
      },
      artifacts: [],
      apps: [],
      getArtifact: () => null,
      getSchemaForKind: () => null,
      validateReport: async () => ({ valid: true }),
    };

    const minimalByKind = {
      app: { kind: 'app', name: 'sales', label: 'Sales', defaultLocale: 'en', models: [{ name: 'core', label: 'Core', layer: 'DEV' }] },
      table: {
        kind: 'table', name: 'SALES_Order', app: 'sales', model: 'core', layer: 'DEV', label: 'Orders',
        fields: [{ name: 'note', type: 'string', label: 'Note', default: '' }],
        // indexes intentionally absent
      },
      tableExtension: {
        kind: 'tableExtension', name: 'SALES_Order.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Orders Ext', table: 'SALES_Order',
        fields: [{ name: 'tag', type: 'string', label: 'Tag', default: '' }],
        // indexes and fieldOverrides intentionally absent
      },
      enum: { kind: 'enum', name: 'SALES_Status', app: 'sales', model: 'core', layer: 'DEV', label: 'Status', values: [{ name: 'open', value: 0, label: 'Open' }] },
      enumExtension: { kind: 'enumExtension', name: 'SALES_Status.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Status Ext', enum: 'SALES_Status' },
      form: { kind: 'form', name: 'SALES_OrderForm', app: 'sales', model: 'core', layer: 'DEV', label: 'Order Form', table: 'SALES_Order' },
      formExtension: { kind: 'formExtension', name: 'SALES_OrderForm.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Form Ext', form: 'SALES_OrderForm' },
      menu: { kind: 'menu', name: 'SALES_Main', app: 'sales', model: 'core', layer: 'DEV', label: 'Main' },
      menuExtension: { kind: 'menuExtension', name: 'SALES_Main.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Main Ext', menu: 'SALES_Main' },
      privilege: { kind: 'privilege', name: 'SALES_Read', app: 'sales', model: 'core', layer: 'DEV', label: 'Read' },
      privilegeExtension: { kind: 'privilegeExtension', name: 'SALES_Read.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Read Ext', privilege: 'SALES_Read' },
      duty: { kind: 'duty', name: 'SALES_Ops', app: 'sales', model: 'core', layer: 'DEV', label: 'Ops' },
      dutyExtension: { kind: 'dutyExtension', name: 'SALES_Ops.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Ops Ext', duty: 'SALES_Ops' },
      role: { kind: 'role', name: 'SALES_Manager', app: 'sales', model: 'core', layer: 'DEV', label: 'Manager' },
      roleExtension: { kind: 'roleExtension', name: 'SALES_Manager.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Manager Ext', role: 'SALES_Manager' },
      view: { kind: 'view', name: 'SALES_V', app: 'sales', model: 'core', layer: 'DEV', label: 'View' },
      viewExtension: { kind: 'viewExtension', name: 'SALES_V.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'View Ext', view: 'SALES_V' },
      chart: { kind: 'chart', name: 'SALES_C', app: 'sales', model: 'core', layer: 'DEV', label: 'Chart', type: 'bar', view: 'SALES_V', dimension: 'x' },
      chartExtension: { kind: 'chartExtension', name: 'SALES_C.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Chart Ext', chart: 'SALES_C' },
      dataEntity: { kind: 'dataEntity', name: 'SALES_E', app: 'sales', model: 'core', layer: 'DEV', label: 'Entity', rootTable: 'SALES_Order' },
      dataEntityExtension: { kind: 'dataEntityExtension', name: 'SALES_E.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Entity Ext', dataEntity: 'SALES_E' },
      script: { kind: 'script', name: 'SALES_S', app: 'sales', model: 'core', layer: 'DEV', label: 'Script', code: 'return 1;' },
      scriptExtension: { kind: 'scriptExtension', name: 'SALES_S.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Script Ext', script: 'SALES_S', code: 'return 2;' },
      function: { kind: 'function', name: 'SALES_F', app: 'sales', model: 'core', layer: 'DEV', label: 'Function', code: 'return 1;' },
      functionExtension: { kind: 'functionExtension', name: 'SALES_F.cus', app: 'sales', model: 'core', layer: 'CUS', label: 'Function Ext', function: 'SALES_F', code: 'return 2;' },
      translation: { kind: 'translation', name: 'SALES_T', app: 'sales', model: 'core', layer: 'DEV', label: 'Labels', locale: 'th' },
      report: {
        kind: 'report', name: 'SALES_R', app: 'sales', model: 'core', layer: 'DEV', label: 'Report',
        page: { size: 'Custom' }, // width, height, margins intentionally absent
      },
    };

    const renderers = {
      app: (d) => renderAppEditor({ draft: d, store: mockStore, readOnly: false, onChange: () => {} }),
      table: (d) => renderTableEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      tableExtension: (d) => renderTableEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      enum: (d) => renderEnumEditor({ draft: d, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      enumExtension: (d) => renderEnumEditor({ draft: d, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      form: (d) => renderFormEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      formExtension: (d) => renderFormEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      menu: (d) => renderMenuEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      menuExtension: (d) => renderMenuEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      privilege: (d) => renderPrivilegeEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      privilegeExtension: (d) => renderPrivilegeEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      duty: (d) => renderDutyEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      dutyExtension: (d) => renderDutyEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      role: (d) => renderRoleEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      roleExtension: (d) => renderRoleEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      view: (d) => renderViewEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      viewExtension: (d) => renderViewEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      chart: (d) => renderChartEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      chartExtension: (d) => renderChartEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      dataEntity: (d) => renderDataEntityEditor({ draft: d, store: mockStore, chain: null, isExtension: false, readOnly: false, onChange: () => {} }),
      dataEntityExtension: (d) => renderDataEntityEditor({ draft: d, store: mockStore, chain: null, isExtension: true, readOnly: false, onChange: () => {} }),
      script: (d) => renderCodeEditor({ draft: d, store: mockStore, chain: null, kind: 'script', readOnly: false, onChange: () => {} }),
      scriptExtension: (d) => renderCodeEditor({ draft: d, store: mockStore, chain: null, kind: 'scriptExtension', readOnly: false, onChange: () => {} }),
      function: (d) => renderCodeEditor({ draft: d, store: mockStore, chain: null, kind: 'function', readOnly: false, onChange: () => {} }),
      functionExtension: (d) => renderCodeEditor({ draft: d, store: mockStore, chain: null, kind: 'functionExtension', readOnly: false, onChange: () => {} }),
      translation: (d) => renderTranslationEditor({ draft: d, store: mockStore, readOnly: false, onChange: () => {} }),
      report: (d) => renderReportEditor({ draft: d, store: mockStore, readOnly: false, onChange: () => {} }),
    };

    assert.equal(Object.keys(renderers).length, ARTIFACT_KINDS.length, 'property test must cover all 27 kinds');
    for (const kind of ARTIFACT_KINDS) {
      const original = minimalByKind[kind];
      assert.ok(original, `missing fixture for kind ${kind}`);
      const draft = JSON.parse(JSON.stringify(original));
      renderers[kind](draft);
      // Simulate editing ONLY the label
      draft.label = `${original.label} Edited`;
      const saved = prepareArtifactForSave(draft, { app: 'sales', model: 'core', layer: original.layer || 'DEV', isNew: false });
      assert.equal(saved.label, `${original.label} Edited`, `${kind}: label change must persist`);
      // Compare everything else strictly, including key presence!
      const expected = JSON.parse(JSON.stringify(original));
      expected.label = `${original.label} Edited`;
      assert.deepEqual(saved, expected, `${kind}: opening Design editor + changing label must not inject or strip any other property`);
    }
    // Explicit assertions on the three cited review examples:
    const tblDraft = JSON.parse(JSON.stringify(minimalByKind.table));
    renderers.table(tblDraft);
    tblDraft.label = 'Orders v2';
    const tblSaved = prepareArtifactForSave(tblDraft, { app: 'sales', model: 'core', layer: 'DEV', isNew: false });
    assert.equal(tblSaved.fields[0].default, '', 'explicit default: "" must survive');
    assert.equal('indexes' in tblSaved, false, 'absent indexes must stay absent');

    const repDraft = JSON.parse(JSON.stringify(minimalByKind.report));
    renderers.report(repDraft);
    repDraft.label = 'Report v2';
    const repSaved = prepareArtifactForSave(repDraft, { app: 'sales', model: 'core', layer: 'DEV', isNew: false });
    assert.deepEqual(repSaved.page, { size: 'Custom' }, 'absent Custom dimensions and margins must stay absent');
  } finally {
    restoreDom();
  }
});

test('Finding 8: shell drawer/locale redraws preserve mounted editor and dirty guards clear only after success', () => {
  const appSrc = fs.readFileSync(path.join(REPO_ROOT, 'web/core/app.js'), 'utf8');
  const designerSrc = fs.readFileSync(path.join(REPO_ROOT, 'web/designer/designer.js'), 'utf8');

  assert.ok(appSrc.includes('syncDrawerAndSidebar'), 'drawer/sidebar toggle must update classes in place without remounting');
  assert.ok(appSrc.includes('if (ok && state.scoped.hasDirty())'), 'locale change must preserve mounted dirty editor');
  // In designer.js, neither model modal nor reload button may clear _dirtyGuards before the async op succeeds
  assert.ok(!/if \(!proceed\) return;\s*state\.scoped\._dirtyGuards\.clear/.test(designerSrc), 'model modal must not clear dirty guards before apply succeeds');
  assert.ok(!/if \(!ok\) return;\s*state\.scoped\._dirtyGuards\.clear/.test(designerSrc), 'reload must not clear dirty guards before reload succeeds');
  assert.ok(designerSrc.includes('if (shouldClearDirty) state.scoped._dirtyGuards.clear()'), 'reload clears dirty guards only after store.reload() succeeds');
  assert.ok(designerSrc.includes('if (confirmedDiscard) state.scoped._dirtyGuards.clear()'), 'model modal clears dirty guards only after onApplied succeeds');
});

test('Finding 5: ScopedStateStore notifies onClear listeners on clearAll (sign-out/401) and designer clears store before mount', () => {
  const st = createAppState();
  let cleared = 0;
  const unsub = st.scoped.onClear(() => { cleared += 1; });
  st.scoped.syncAccount({ id: 'u1', email: 'u1@example.test', role: 'owner' });
  const clearedAfterFirst = cleared;
  st.scoped.set({ app: 'sales', model: 'core', object: 't1' }, { secret: 1 });
  st.scoped.syncAccount({ id: 'u2', email: 'u2@example.test', role: 'member' });
  assert.equal(cleared, clearedAfterFirst + 1, 'identity change via syncAccount must trigger onClear listener');
  st.clearPrivate();
  assert.equal(cleared, clearedAfterFirst + 2, 'clearPrivate must trigger onClear listener to wipe Designer store');
  unsub();
  st.clearPrivate();
  assert.equal(cleared, clearedAfterFirst + 2, 'unsubscribed listener must not fire');

  const designerSrc = fs.readFileSync(path.join(REPO_ROOT, 'web/designer/designer.js'), 'utf8');
  assert.ok(designerSrc.includes('export function clearDesignerStore()'), 'designer.js must export clearDesignerStore');
  assert.ok(/clearDesignerStore\(\);\s*const store = storeForAccount/.test(designerSrc), 'mountDesignerArea must clear store before mounting');
  assert.ok(designerSrc.includes('state.scoped.onClear(clearDesignerStore)'), 'designer.js must hook into session teardown');
});

test('Finding 9 + P10 #18: stacked dialogs preserve parent, route Escape/Tab to top, and restore focus & listeners', async () => {
  const restoreDom = installMinimalDom();
  try {
    let parentClosed = 0;
    const parentBtn = el('button', { type: 'button', text: 'Open child', id: 'parent-trigger' });
    const parentBody = el('div', { className: 'parent-body' }, [parentBtn]);
    const closeParent = openModal({
      title: 'Parent review',
      body: parentBody,
      onClose: () => { parentClosed += 1; },
    });
    const parentCard = document._modalRoot.children[0];
    parentBtn.focus();

    // Open child confirmation dialog on top
    const confirmPromise = confirmDialog({
      title: 'Confirm replace',
      message: 'Overwrite?',
      confirmLabel: 'Replace',
      cancelLabel: 'Cancel',
      danger: true,
    });
    assert.equal(document._modalRoot.children.length, 2, 'child modal must not remove parent modal');
    assert.equal(parentClosed, 0, 'parent onClose must not fire when child opens');
    assert.equal(parentCard.hidden, true, 'parent card is temporarily hidden behind child');

    // Escape closes ONLY child
    document.dispatchEvent({ type: 'keydown', key: 'Escape', preventDefault() {} });
    const confirmed = await confirmPromise;
    assert.equal(confirmed, false);
    assert.equal(parentClosed, 0, 'Escape on child must not close parent');
    assert.equal(document._modalRoot.children.length, 1, 'parent remains mounted after child closes');
    assert.equal(parentCard.hidden, false, 'parent is visible again after child closes');
    assert.equal(document.activeElement, parentBtn, 'focus returns to parent opener button');

    // Closing parent clears stack and removes all keydown listeners
    closeParent('done');
    assert.equal(parentClosed, 1);
    assert.equal(document._modalRoot.children.length, 0);
    assert.equal(document._modalRoot.hidden, true);
    assert.equal((document._docListeners.get('keydown') || []).length, 0, 'no dangling keydown handlers after stack empties');
  } finally {
    restoreDom();
  }
});

test('Finding 6 + P10 #7: normalizeUpdateStatus reads runner {version, source, eligible} objects without [object Object]', () => {
  const status = normalizeUpdateStatus({
    runner: 'online',
    current: '1.0.0',
    previous: { version: '0.9.9', source: 'release', eligible: false },
    highest_healthy: '1.0.0',
    latest: { version: '1.0.1' },
    staged: [
      { version: '1.0.1', source: 'fetch', eligible: true },
      { version: '1.0.2', source: 'upload', eligible: false },
    ],
    last_switch: null,
    job: { state: 'idle' },
    now: 1760000000,
  });
  assert.equal(status.current, '1.0.0');
  assert.deepEqual(status.previous, { version: '0.9.9', source: 'release', eligible: false });
  assert.equal(status.latest, '1.0.1');
  assert.equal(status.phase, 'idle');
  assert.equal(status.staged.length, 2);
  assert.equal(status.staged[0].version, '1.0.1');
  assert.equal(status.staged[0].eligible, true);
  assert.equal(status.staged[1].eligible, false);
  // String-shaped garbage must never leak as a valid staged/previous object
  const bad = normalizeUpdateStatus({ current: '1.0.0', previous: '0.9.9', staged: ['1.0.1'] });
  assert.equal(bad.previous, null);
  assert.deepEqual(bad.staged, []);
});

test('P10 #12 + Finding 10: failed catalog omits roles/appAccess on edit; access summary labels definitions accurately', () => {
  const editNoCatalog = buildUserSavePayload({
    email: 'member@example.test',
    displayName: 'Member',
    enabled: true,
    selectedRoles: new Set(),
    grants: [],
    existing: { id: 'u1' },
    password: '',
    catalogAvailable: false,
  });
  assert.equal('roles' in editNoCatalog, false, 'must omit roles when catalog failed to load');
  assert.equal('appAccess' in editNoCatalog, false, 'must omit appAccess when catalog failed to load');

  const editWithCatalog = buildUserSavePayload({
    email: 'member@example.test',
    displayName: 'Member',
    enabled: true,
    selectedRoles: new Set(['SALES_Role']),
    grants: [{ appName: 'sales', canOpen: true, canCustomize: false }],
    existing: { id: 'u1' },
    password: '',
    catalogAvailable: true,
  });
  assert.deepEqual(editWithCatalog.roles, ['SALES_Role']);
  assert.deepEqual(editWithCatalog.appAccess, [{ appName: 'sales', canOpen: true, canCustomize: false }]);

  assert.match(EN_MESSAGES['ui.designer.access.grantedVia'], /Permissions that include this item/i);
  assert.ok(!/Also accessible via/i.test(EN_MESSAGES['ui.designer.access.grantedVia']));
  assert.match(TH_MESSAGES['ui.designer.access.grantedVia'], /สิทธิ์ที่รวมรายการนี้ไว้/);
});

test('Item 9: P12 #1 deep object/array-by-ID diff+merge, P12 #14 retry error, P12 #19 Custom 595x842, P10 #4/#11/#21', () => {
  // P12 #1: nested object keys compared individually
  const serverTrans = {
    kind: 'translation', name: 'SALES_TH', app: 'sales', model: 'core', layer: 'DEV',
    label: 'TH', resources: { a: 'server-a', b: 'same' },
  };
  const draftTrans = {
    kind: 'translation', name: 'SALES_TH', app: 'sales', model: 'core', layer: 'DEV',
    label: 'TH', resources: { a: 'same-old', b: 'same', c: 'mine-c' },
  };
  const transDiffs = diffArtifactFields(draftTrans, serverTrans);
  assert.deepEqual(transDiffs.map((d) => d.key).sort(), ['resources.a', 'resources.c']);
  const mergedTrans = buildMergedArtifact(draftTrans, serverTrans, { 'resources.a': 'server', 'resources.c': 'mine' });
  assert.deepEqual(mergedTrans.resources, { a: 'server-a', b: 'same', c: 'mine-c' });

  // P12 #1: array of objects matched by id/name
  const serverTbl = {
    kind: 'table', name: 'SALES_Order', app: 'sales', model: 'core', layer: 'DEV',
    fields: [
      { name: 'code', type: 'string', label: 'Code (server)' },
      { name: 'note', type: 'string', label: 'Note' },
    ],
  };
  const draftTbl = {
    kind: 'table', name: 'SALES_Order', app: 'sales', model: 'core', layer: 'DEV',
    fields: [
      { name: 'code', type: 'string', label: 'Code' },
      { name: 'note', type: 'string', label: 'Note (mine)' },
    ],
  };
  const tblDiffs = diffArtifactFields(draftTbl, serverTbl);
  assert.deepEqual(tblDiffs.map((d) => d.key).sort(), ['fields[name:code]', 'fields[name:note]']);
  const mergedTbl = buildMergedArtifact(draftTbl, serverTbl, { 'fields[name:code]': 'server', 'fields[name:note]': 'mine' });
  assert.equal(mergedTbl.fields.find((f) => f.name === 'code').label, 'Code (server)');
  assert.equal(mergedTbl.fields.find((f) => f.name === 'note').label, 'Note (mine)');

  // P10 #4: invite view never reads query-string token
  const inviteSrc = fs.readFileSync(path.join(REPO_ROOT, 'web/auth/invite.js'), 'utf8');
  assert.ok(!inviteSrc.includes("route.query.get('token')"), 'invite.js must not accept legacy query-string token');

  // P10 #21: bare /settings preserves fullPath including query/hash
  const matchedSettings = matchRoute('/settings?tab=1#top');
  assert.equal(matchedSettings.fullPath, '/settings?tab=1#top');

  // P10 #11: maintenance capability enters updates/instance, NOT users/roles/sign-in
  const maintUser = { isMasterAdmin: false, capabilities: { maintenance: true, securityAdmin: false } };
  assert.equal(canAccessSettingsSection(maintUser, null, 'updates'), true);
  assert.equal(canAccessSettingsSection(maintUser, null, 'instance'), true);
  assert.equal(canAccessSettingsSection(maintUser, null, 'users'), false);
  assert.equal(canAccessSettingsSection(maintUser, null, 'roles'), false);
  assert.equal(canAccessSettingsSection(maintUser, null, 'sign-in'), false);

  // P12 #19: Custom report size fallback matches server 595 x 842
  const secSrc = fs.readFileSync(path.join(REPO_ROOT, 'web/designer/editorsSecondary.js'), 'utf8');
  assert.ok(secSrc.includes('draft.page.width ?? 595'), 'Custom report width fallback must be 595');
  assert.ok(secSrc.includes('draft.page.height ?? 842'), 'Custom report height fallback must be 842');

  // Customize grant from real /api/metadata shape uses top-level `customizeApps`
  assert.equal(canViewDesigner({ isMasterAdmin: false }, { apps: [], customizeApps: ['sales'] }), true);
  assert.equal(canViewDesigner({ isMasterAdmin: false }, { apps: [], customizeApps: [] }), false);
});

test('normalizePreviewResponse never lets an unrecognized response render silently', () => {
  const fallback = 'Unexpected response. Close, reload, and try again.';

  // Null, primitive, empty object, or missing previewId/diff must fail with the fallback message.
  assert.deepEqual(normalizePreviewResponse(null, fallback), { ok: false, message: fallback });
  assert.deepEqual(normalizePreviewResponse('oops', fallback), { ok: false, message: fallback });
  assert.deepEqual(normalizePreviewResponse({}, fallback), { ok: false, message: fallback });
  assert.deepEqual(normalizePreviewResponse({ valid: true, diff: [] }, fallback), { ok: false, message: fallback });
  assert.deepEqual(normalizePreviewResponse({ valid: true, previewId: 'abc' }, fallback), { ok: false, message: fallback });
  assert.deepEqual(normalizePreviewResponse({ valid: false }, fallback), { ok: false, message: fallback });

  // valid: false with error/message promotes it into diagnostics so the error list is shown.
  const promoted = normalizePreviewResponse({ valid: false, code: 'bad_script', message: 'Script syntax failed' }, fallback);
  assert.equal(promoted.ok, true);
  assert.equal(promoted.preview.diagnostics[0].message, 'Script syntax failed');

  // Valid server response passes through untouched.
  const good = { valid: true, previewId: 'p1', diff: [{ op: 'create', kind: 'scriptExtension', name: 'X' }] };
  assert.deepEqual(normalizePreviewResponse(good, fallback), { ok: true, preview: good });
});
