import test from 'node:test';
import assert from 'node:assert/strict';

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
  canAccessSettings,
  resolveRoleDisplay,
} from '../../web/core/nav.js';
import { registerArea, getArea, unregisterArea, listAreas } from '../../web/core/registry.js';
import { api, ApiError, setUnauthorizedHandler } from '../../web/core/api.js';
import {
  ARTIFACT_KINDS,
  appPrefix,
  namePrefix,
  canonicalExtensionName,
  canExtendLayer,
  blankArtifact,
  prepareArtifactForSave,
  buildWizardArtifacts,
} from '../../web/designer/model.js';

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

test('safeInternalRedirect blocks open redirects and auth loops', () => {
  assert.equal(safeInternalRedirect('/app/sales/form/order?page=2'), '/app/sales/form/order?page=2');
  assert.equal(safeInternalRedirect('/designer/app/sales/model/core'), '/designer/app/sales/model/core');
  assert.equal(safeInternalRedirect('//evil.example/phish'), '/');
  assert.equal(safeInternalRedirect('https://evil.example/'), '/');
  assert.equal(safeInternalRedirect('/\\evil'), '/');
  assert.equal(safeInternalRedirect('/login?next=/'), '/');
  assert.equal(safeInternalRedirect('/setup'), '/');
  assert.equal(safeInternalRedirect('/signed-out'), '/');
  assert.equal(safeInternalRedirect('/expired'), '/');
  assert.equal(safeInternalRedirect('/foo\nbar'), '/');
});

test('matchRoute maps auth, home, work, designer, settings, and Emu aliases', () => {
  assert.equal(matchRoute('/setup').name, 'setup');
  assert.equal(matchRoute('/login').name, 'login');
  assert.equal(matchRoute('/invite?token=abc').query.get('token'), 'abc');
  assert.equal(matchRoute('/signed-out').name, 'signed-out');
  assert.equal(matchRoute('/expired').name, 'expired');
  assert.equal(matchRoute('/').area, 'home');

  const workForm = matchRoute('/app/billing/form/invoice');
  assert.equal(workForm.area, 'work');
  assert.deepEqual(workForm.params, { app: 'billing', form: 'invoice' });

  const workRec = matchRoute('/app/billing/form/invoice/99');
  assert.equal(workRec.name, 'work-record');
  assert.deepEqual(workRec.params, { app: 'billing', form: 'invoice', id: '99' });

  const designerModel = matchRoute('/designer/app/billing/model/core');
  assert.equal(designerModel.area, 'designer');
  assert.deepEqual(designerModel.params, { app: 'billing', model: 'core' });

  const settingsUsers = matchRoute('/settings/users');
  assert.equal(settingsUsers.area, 'settings');
  assert.equal(settingsUsers.params.section, 'users');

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

  // Dirty-draft tracking
  state.scoped.setDirty({ app: 'sales', model: 'core', object: 'order:1' }, true, 'Order 1');
  assert.equal(state.scoped.hasDirty(), true);
  assert.deepEqual(state.scoped.dirtyLabels(), ['Order 1']);

  // Switching account identity wipes all previous private state and dirty guards
  const changed = state.applyUser({ id: 2, email: 'member@example.test', isMasterAdmin: false });
  assert.equal(changed, true);
  assert.equal(state.scoped.size(), 0);
  assert.equal(state.scoped.hasDirty(), false);
  assert.equal(state.scoped.get({ app: 'sales', model: 'core', object: 'order:1' }), undefined);
});

test('nav metadata filtering, first form lookup, breadcrumbs, and env/role gating', () => {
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

  // Designer allowed in DEV, forbidden in UAT/PROD
  const owner = { isMasterAdmin: true, capabilities: {} };
  assert.equal(canAccessDesigner(owner, state.meta, 'DEV'), true);
  assert.equal(canAccessDesigner(owner, state.meta, 'UAT'), false);
  assert.equal(canAccessDesigner(owner, state.meta, 'PROD'), false);
  assert.equal(canAccessSettings(owner, state.meta), true);
  assert.equal(canAccessSettings({ isMasterAdmin: false, capabilities: {} }, state.meta), false);

  // Role display resolves human label + secondary technical name
  setLocale('en');
  assert.deepEqual(resolveRoleDisplay('FW_SystemAdminRole', []), {
    label: 'System Administrator',
    technicalName: 'FW_SystemAdminRole',
  });
  assert.deepEqual(
    resolveRoleDisplay('SalesClerk', [{ name: 'SalesClerk', label: 'Sales Clerk' }]),
    { label: 'Sales Clerk', technicalName: 'SalesClerk' },
  );
  setLocale('th');
  assert.deepEqual(resolveRoleDisplay('FW_SystemAdminRole', []), {
    label: 'ผู้ดูแลระบบ',
    technicalName: 'FW_SystemAdminRole',
  });
  setLocale('en');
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

test('api client parses structured errors and invokes 401 unauthorized hook', async () => {
  const originalFetch = globalThis.fetch;
  let unauthorizedHit = 0;
  setUnauthorizedHandler(() => { unauthorizedHit += 1; });

  try {
    globalThis.fetch = async () => ({
      ok: false,
      status: 401,
      statusText: 'Unauthorized',
      headers: new Headers({ 'content-type': 'application/json' }),
      json: async () => ({ code: 'unauthenticated', error: 'Sign in to continue' }),
    });

    await assert.rejects(
      () => api.get('/api/me'),
      (err) => err instanceof ApiError && err.status === 401 && err.code === 'unauthenticated' && err.message === 'Sign in to continue',
    );
    assert.equal(unauthorizedHit, 1);

    globalThis.fetch = async () => ({
      ok: false,
      status: 422,
      statusText: 'Unprocessable Entity',
      headers: new Headers({ 'content-type': 'application/json' }),
      json: async () => ({
        code: 'validation',
        error: 'Validation failed',
        diagnostics: [{ path: '/name', message: 'must be lowercase' }],
      }),
    });

    await assert.rejects(
      () => api.post('/api/designer/artifacts', {}),
      (err) => err instanceof ApiError && err.status === 422 && err.message.includes('/name: must be lowercase'),
    );
  } finally {
    setUnauthorizedHandler(null);
    globalThis.fetch = originalFetch;
  }
});

test('designer model covers all 27 kinds, prefix/extension naming, layer order, and wizard output', () => {
  assert.equal(ARTIFACT_KINDS.length, 27);
  assert.equal(appPrefix('system'), 'FW');
  assert.equal(appPrefix('sales'), 'SALES');
  assert.equal(appPrefix('sales-ops'), 'SALESOPS');
  assert.equal(namePrefix('sales'), 'SALES_');
  assert.equal(
    canonicalExtensionName('sales', 'custom', 'SALES_Order'),
    'SALES_custom_SALES_Order_Extension',
  );
  assert.equal(canExtendLayer('CUS', 'DEV'), true);
  assert.equal(canExtendLayer('DEV', 'DEV'), false);
  assert.equal(canExtendLayer('SYS', 'CUS'), false);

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

  // Full wizard produces 4 artifacts with prefix names and zero sample records
  const full = buildWizardArtifacts({
    appName: 'sales',
    appLabel: 'Sales',
    modelName: 'core',
    modelLayer: 'DEV',
    emptyApp: false,
    entityName: 'Order',
    entityLabel: 'Orders',
    fields: [{ name: 'orderNo', label: 'Order No', type: 'string', mandatory: true }],
  });
  assert.deepEqual(full.map((a) => `${a.kind}:${a.name}`), [
    'app:sales',
    'table:SALES_Order',
    'form:SALES_OrderForm',
    'menu:SALES_MainMenu',
  ]);

  // Empty app wizard produces only the app manifest with its model
  const empty = buildWizardArtifacts({
    appName: 'blank',
    appLabel: 'Blank',
    modelName: 'core',
    modelLayer: 'DEV',
    emptyApp: true,
  });
  assert.equal(empty.length, 1);
  assert.equal(empty[0].kind, 'app');
  assert.equal(empty[0].name, 'blank');
  assert.equal(empty[0].models.length, 1);
});
