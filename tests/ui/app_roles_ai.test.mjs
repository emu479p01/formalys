/**
 * Unit tests for 1.1.0 UI features (C1-C6):
 * - C2: App Admin role filtering and open-without-role warnings
 * - C3: Wizard starter privilege & role artifacts against EMU-schema.json + collision checks
 * - C4: AI Tools token payload and available apps helpers
 * - C5: AI Proposals confirmation/high-risk/delete helpers
 * - C6: Route matching and EN/TH locale parity for all new keys
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  isAppAdminRoleEntry,
  filterGeneralRoles,
  appsOpenWithoutRole,
  unknownAssignedRoles,
  unknownAppGrants,
  buildUserSavePayload,
} from '../../web/settings/users.js';
import { buildWizardArtifacts, findWizardNameCollisions } from '../../web/designer/model.js';
import {
  availableAiApps,
  parseExpiryDays,
  buildAiTokenCreatePayload,
  formatTokenScopes,
  mcpEndpointUrl,
  tokenStatus,
  DEFAULT_EXPIRES_IN_DAYS,
  MAX_EXPIRES_IN_DAYS,
} from '../../web/settings/aiTools.js';
import {
  diffArtifactProperties,
  isSensitiveDiffKey,
  formatDiffValue,
  canApproveProposal,
  effectLabel,
  proposalNeedsHighRiskConfirm,
  buildApproveProposalPayload,
  canDeleteProposal,
} from '../../web/designer/aiProposals.js';
import { canAccessAiTools } from '../../web/core/nav.js';
import { setLocale } from '../../web/core/i18n.js';
import { matchRoute } from '../../web/core/router.js';
import { EN_MESSAGES as en } from '../../web/core/locales/en.js';
import { TH_MESSAGES as th } from '../../web/core/locales/th.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..', '..');

function loadSchemaBranch(kind) {
  const schemaPath = path.join(repoRoot, 'tests/parity/reference/inputs/EMU-schema.json');
  const schema = JSON.parse(fs.readFileSync(schemaPath, 'utf8'));
  const branch = (schema.metadataArtifactSchema?.anyOf || []).find(
    (b) => b.properties?.kind?.const === kind,
  );
  assert.ok(branch, `Schema branch for kind "${kind}" must exist in EMU-schema.json`);
  return branch;
}

test('C2: filterGeneralRoles omits built-in <app>:admin roles so they are not listed twice', () => {
  const apps = [{ name: 'sales', label: 'Sales' }, { name: 'hr', label: 'HR' }];
  const roles = [
    { name: 'sales:admin', label: 'Sales Admin', app: 'sales', builtIn: true },
    { name: 'hr:admin', label: 'HR Admin', app: 'hr', builtIn: true },
    { name: 'SALES_User', label: 'Sales User', app: 'sales', builtIn: false },
    { name: 'FW_DesignerRole', label: 'Designer' },
  ];

  assert.equal(isAppAdminRoleEntry(roles[0]), true);
  assert.equal(isAppAdminRoleEntry('sales:admin'), true);
  assert.equal(isAppAdminRoleEntry('SALES_User'), false);

  const general = filterGeneralRoles(roles, apps);
  assert.deepEqual(
    general.map((r) => r.name),
    ['SALES_User', 'FW_DesignerRole'],
  );
});

test('C2: appsOpenWithoutRole warns when Open is granted without a role in that app', () => {
  const catalogRoles = [
    { name: 'sales:admin', label: 'Sales Admin', app: 'sales', builtIn: true },
    { name: 'SALES_User', label: 'Sales User', app: 'sales', builtIn: false },
    { name: 'HR_User', label: 'HR User', app: 'hr', builtIn: false },
  ];
  const grants = [
    { appName: 'sales', label: 'Sales', canOpen: true, canCustomize: false },
    { appName: 'hr', label: 'HR', canOpen: true, canCustomize: false },
    { appName: 'stock', label: 'Stock', canOpen: false, canCustomize: true },
  ];

  // Neither sales nor hr has a role assigned
  let missing = appsOpenWithoutRole(grants, new Set(), catalogRoles);
  assert.deepEqual(missing.map((g) => g.appName), ['sales', 'hr']);

  // Assigning sales:admin satisfies sales; HR_User satisfies hr
  missing = appsOpenWithoutRole(grants, new Set(['sales:admin', 'HR_User']), catalogRoles);
  assert.deepEqual(missing, []);

  // Assigning SALES_User satisfies sales, leaving hr
  missing = appsOpenWithoutRole(grants, new Set(['SALES_User']), catalogRoles);
  assert.deepEqual(missing.map((g) => g.appName), ['hr']);
});

test('C2: buildUserSavePayload preserves <app>:admin role alongside grants', () => {
  const payload = buildUserSavePayload({
    email: 'ada@example.test',
    displayName: 'Ada',
    enabled: true,
    selectedRoles: new Set(['sales:admin', 'HR_User']),
    grants: [{ appName: 'sales', canOpen: false, canCustomize: true }],
    existing: { id: 1 },
    password: '',
    catalogAvailable: true,
  });
  assert.deepEqual(payload.roles, ['sales:admin', 'HR_User']);
  assert.deepEqual(payload.appAccess, [{ appName: 'sales', canOpen: false, canCustomize: true }]);
});

test('C3: wizard starter artifacts include privilege and role matching EMU-schema with no collisions', () => {
  const artifacts = buildWizardArtifacts({
    appName: 'sales',
    appLabel: 'Sales',
    modelName: 'core',
    modelLabel: 'Core',
    modelLayer: 'DEV',
    emptyApp: false,
    entityName: 'Order',
    entityLabel: 'Order',
    fields: [
      { name: 'code', label: 'Code', type: 'string', mandatory: true },
      { name: 'amount', label: 'Amount', type: 'real', mandatory: false },
    ],
    pageLabel: 'Orders',
    navigationLabel: 'Orders',
    navigationIcon: 'table',
  });

  // No name collisions across all artifacts
  const names = artifacts.map((a) => a.name);
  assert.equal(new Set(names).size, names.length, `Duplicate artifact names: ${names.join(', ')}`);

  const table = artifacts.find((a) => a.kind === 'table');
  const form = artifacts.find((a) => a.kind === 'form');
  const menu = artifacts.find((a) => a.kind === 'menu');
  const priv = artifacts.find((a) => a.kind === 'privilege');
  const role = artifacts.find((a) => a.kind === 'role');

  assert.ok(table && form && menu && priv && role);
  assert.equal(priv.name, 'SALES_OrderUse');
  assert.equal(role.name, 'SALES_User');
  assert.equal(role.label, 'Sales User');
  assert.notEqual(priv.name, table.name);
  assert.notEqual(priv.name, form.name);
  assert.notEqual(role.name, table.name);
  assert.notEqual(role.name, form.name);

  // Privilege grants read, create, update on the table (delete left out) plus the form
  assert.deepEqual(priv.tablePermissions, [
    {
      table: table.name,
      read: true,
      create: true,
      update: true,
      delete: false,
    },
  ]);
  assert.deepEqual(priv.forms, [form.name]);
  assert.deepEqual(role.privileges, [priv.name]);

  // Verify against EMU-schema.json (required fields, allowed keys, name regex)
  for (const art of [priv, role]) {
    const schema = loadSchemaBranch(art.kind);
    for (const req of schema.required || []) {
      assert.ok(req in art, `${art.kind} missing required field ${req}`);
    }
    const allowedKeys = new Set(Object.keys(schema.properties || {}));
    for (const k of Object.keys(art)) {
      assert.ok(allowedKeys.has(k), `${art.kind} has unexpected field ${k}`);
    }
    const nameRe = new RegExp(schema.properties.name.pattern);
    assert.ok(nameRe.test(art.name), `${art.kind} name ${art.name} does not match ${nameRe}`);
  }

  // Empty app skips privilege and role
  const emptyArtifacts = buildWizardArtifacts({
    appName: 'empty-app',
    appLabel: 'Empty App',
    modelName: 'core',
    modelLabel: 'Core',
    modelLayer: 'DEV',
    emptyApp: true,
  });
  assert.equal(emptyArtifacts.length, 1);
  assert.equal(emptyArtifacts[0].kind, 'app');
});

test('C4: AI Tools helpers normalize apps, payload, and MCP endpoint', () => {
  const state = {
    user: { isMasterAdmin: false },
    meta: {
      apps: [
        { name: 'sales', label: 'Sales', canCustomize: true },
        { name: 'hr', label: 'HR', canCustomize: false },
        { name: 'system', label: 'System', canCustomize: true },
      ],
      customizeApps: ['stock'],
    },
  };
  assert.deepEqual(
    availableAiApps(state).map((a) => a.name),
    ['sales', 'stock'],
  );

  const payload = buildAiTokenCreatePayload({
    name: '  Local Claude  ',
    apps: ['sales', 'sales'],
    scopes: ['inspect', 'invalid', 'propose'],
    expiresInDays: MAX_EXPIRES_IN_DAYS,
  });
  assert.deepEqual(payload, {
    name: 'Local Claude',
    apps: ['sales'],
    scopes: ['inspect', 'propose'],
    expiresInDays: MAX_EXPIRES_IN_DAYS,
  });

  // Out-of-range values are rejected instead of silently clamped
  assert.equal(
    buildAiTokenCreatePayload({
      name: 'Too long',
      apps: ['sales'],
      scopes: ['inspect'],
      expiresInDays: 999,
    }),
    null,
  );

  const defaultPayload = buildAiTokenCreatePayload({
    name: 'Default',
    apps: ['sales'],
    scopes: ['inspect'],
    expiresInDays: '',
  });
  assert.equal(defaultPayload.expiresInDays, DEFAULT_EXPIRES_IN_DAYS);
  assert.equal(mcpEndpointUrl('https://formalys.example'), 'https://formalys.example/mcp');
});

test('C5: AI proposals helpers require confirmations and restrict delete to reviewed items', () => {
  const safeProposal = {
    status: 'pending',
    preview: { diff: [{ op: 'create', kind: 'table', name: 'SALES_Note', highRisk: false }], destructive: false },
    executableChanges: [],
  };
  assert.equal(proposalNeedsHighRiskConfirm(safeProposal), false);
  assert.equal(buildApproveProposalPayload(safeProposal, { confirmation: false, confirmHighRisk: false }), null);
  assert.deepEqual(
    buildApproveProposalPayload(safeProposal, { confirmation: true, confirmHighRisk: false }),
    { confirmation: true },
  );
  assert.equal(canDeleteProposal(safeProposal), false);

  const execProposal = {
    status: 'approved',
    preview: { diff: [], destructive: false },
    executableChanges: [{ kind: 'function', name: 'SALES_Calc', before: 'a', after: 'b' }],
  };
  assert.equal(proposalNeedsHighRiskConfirm(execProposal), true);
  assert.equal(buildApproveProposalPayload(execProposal, { confirmation: true, confirmHighRisk: false }), null);
  assert.deepEqual(
    buildApproveProposalPayload(execProposal, { confirmation: true, confirmHighRisk: true }),
    { confirmation: true, confirmHighRisk: true },
  );
  assert.equal(canDeleteProposal(execProposal), true);
});

test('C6: routes and EN/TH locale parity for all 1.1.0 keys', () => {
  assert.equal(matchRoute('/account/ai-tools').name, 'account-ai-tools');
  assert.equal(matchRoute('/designer/ai-proposals').name, 'designer-ai-proposals');

  const enKeys = Object.keys(en);
  const thKeys = Object.keys(th);
  const missingInTh = enKeys.filter((k) => !(k in th));
  const missingInEn = thKeys.filter((k) => !(k in en));
  assert.deepEqual(missingInTh, [], `Keys missing in th.js: ${missingInTh.join(', ')}`);
  assert.deepEqual(missingInEn, [], `Keys missing in en.js: ${missingInEn.join(', ')}`);
});

test('C4: token status reads the server time in Unix seconds', () => {
  const now = Math.floor(Date.now() / 1000);
  assert.equal(tokenStatus({ expiresAt: now - 60 }).key, 'ui.aiTools.statusExpired');
  assert.equal(tokenStatus({ expiresAt: now + 60 }).key, 'ui.aiTools.statusActive');
  assert.equal(tokenStatus({ expiresAt: now + 60, revokedAt: now }).key, 'ui.aiTools.statusRevoked');
});

test('Fix 2: artifact property diff, sensitive keys, and pending approval gate', () => {
  assert.equal(isSensitiveDiffKey('privilege', 'tablePermissions'), true);
  assert.equal(isSensitiveDiffKey('function', 'runAs'), true);
  assert.equal(isSensitiveDiffKey('table', 'label'), false);

  const diffs = diffArtifactProperties(
    { name: 'SALES_Priv', label: 'Old', tablePermissions: [{ table: 'A', read: true }] },
    { name: 'SALES_Priv', label: 'New', tablePermissions: [{ table: 'A', read: true, delete: true }] },
    'privilege',
  );
  assert.equal(diffs.length, 2);
  const labelDiff = diffs.find((d) => d.key === 'label');
  const permDiff = diffs.find((d) => d.key === 'tablePermissions');
  assert.ok(labelDiff && permDiff);
  assert.equal(permDiff.sensitive, true);
  assert.ok(formatDiffValue(permDiff.after).includes('"delete": true'));

  // Missing artifacts on a pending proposal disables Approve
  assert.equal(
    canApproveProposal({ status: 'pending', canApprove: true, stale: false, artifacts: null }),
    false,
  );
  assert.equal(
    canApproveProposal({ status: 'pending', canApprove: true, stale: false, artifacts: [] }),
    true,
  );
});

test('Fix 3: AI Tools gate allows Customize-only users and Master Admin', () => {
  assert.equal(canAccessAiTools({ isMasterAdmin: true }, {}), true);
  assert.equal(canAccessAiTools({ isMasterAdmin: false }, { customizeApps: ['sales'] }), true);
  assert.equal(
    canAccessAiTools({ isMasterAdmin: false }, { apps: [{ name: 'sales', canCustomize: true }] }),
    true,
  );
  assert.equal(canAccessAiTools({ isMasterAdmin: false }, { apps: [{ name: 'sales', canCustomize: false }] }), false);
});

test('Fix 4 & 5: partial user save payload, unknown app grants, and unknown assigned roles', () => {
  const unchanged = buildUserSavePayload({
    email: 'ada@example.test',
    displayName: 'Ada Lovelace',
    enabled: true,
    selectedRoles: new Set(['SALES_User']),
    grants: [{ appName: 'sales', canOpen: true, canCustomize: false }],
    existing: { id: 1 },
    password: '',
    catalogAvailable: true,
    rolesDirty: false,
    appAccessDirty: false,
  });
  assert.equal('roles' in unchanged, false);
  assert.equal('appAccess' in unchanged, false);

  const rolesOnly = buildUserSavePayload({
    email: 'ada@example.test',
    displayName: 'Ada',
    enabled: true,
    selectedRoles: new Set(['SALES_User']),
    grants: [],
    existing: { id: 1 },
    password: '',
    catalogAvailable: true,
    rolesDirty: true,
    appAccessDirty: false,
  });
  assert.deepEqual(rolesOnly.roles, ['SALES_User']);
  assert.equal('appAccess' in rolesOnly, false);

  const staleApps = unknownAppGrants(
    [{ appName: 'sales', canOpen: true }, { appName: 'legacy', canOpen: false, canCustomize: true }],
    [{ name: 'sales', label: 'Sales' }],
  );
  assert.deepEqual(staleApps.map((g) => g.appName), ['legacy']);
  assert.equal(staleApps[0].unknownApp, true);

  const staleRoles = unknownAssignedRoles(
    ['sales:admin', 'SALES_User', 'DELETED_Role'],
    [{ name: 'SALES_User', app: 'sales' }],
    [{ name: 'sales', label: 'Sales' }],
  );
  assert.deepEqual(staleRoles, ['DELETED_Role']);
});

test('Fix 6: wizard detects starter entity colliding with starter role name', () => {
  const collisions = findWizardNameCollisions({
    appName: 'sales',
    entityName: 'User',
    emptyApp: false,
  });
  assert.deepEqual(collisions, ['SALES_User']);

  const caseCollisions = findWizardNameCollisions({
    appName: 'sales',
    entityName: 'user',
    emptyApp: false,
  });
  assert.deepEqual(caseCollisions, ['SALES_User']);

  assert.deepEqual(
    findWizardNameCollisions({ appName: 'sales', entityName: 'Order', emptyApp: false }),
    [],
  );
});

test('Fix 9: parseExpiryDays rejects non-integer, scientific, and out-of-range values', () => {
  assert.equal(parseExpiryDays(''), DEFAULT_EXPIRES_IN_DAYS);
  assert.equal(parseExpiryDays('1'), 1);
  assert.equal(parseExpiryDays('30'), 30);
  assert.equal(parseExpiryDays('365'), 365);
  assert.equal(parseExpiryDays('1e2'), null);
  assert.equal(parseExpiryDays('1.5'), null);
  assert.equal(parseExpiryDays('0'), null);
  assert.equal(parseExpiryDays('-1'), null);
  assert.equal(parseExpiryDays('366'), null);
  assert.equal(parseExpiryDays('abc'), null);
});

test('Fix 11: effect labels and token scopes are localized in EN and TH', () => {
  const effects = ['orphan-table', 'create-table', 'add-field', 'metadata-only'];
  setLocale('en');
  for (const eff of effects) {
    assert.notEqual(effectLabel(eff), eff, `EN effectLabel should translate ${eff}`);
  }
  assert.ok(!formatTokenScopes(['inspect', 'propose']).includes('inspect'));

  setLocale('th');
  for (const eff of effects) {
    assert.notEqual(effectLabel(eff), eff, `TH effectLabel should translate ${eff}`);
  }
  const thScopes = formatTokenScopes(['inspect', 'validate', 'propose']);
  assert.equal(thScopes.includes('inspect'), false);
  assert.equal(thScopes.includes('validate'), false);
  assert.equal(thScopes.includes('propose'), false);
  setLocale('en');
});

test('Fix 1, 7, 8, 10: static source guards for modal teardown, owner wizard gate, busy clearing, and a11y', () => {
  const aiToolsSrc = fs.readFileSync(path.join(repoRoot, 'web/settings/aiTools.js'), 'utf8');
  assert.ok(aiToolsSrc.includes('state?.scoped?.onClear'), 'aiTools must tear down dialogs on session clear');
  const showIdx = aiToolsSrc.indexOf('showTokenOnceModal(tokenText, payload.name)');
  const loadIdx = aiToolsSrc.indexOf('await load();', showIdx);
  assert.ok(showIdx > 0 && loadIdx > showIdx, 'token modal must be shown before refreshing list');

  const designerSrc = fs.readFileSync(path.join(repoRoot, 'web/designer/designer.js'), 'utf8');
  assert.ok(designerSrc.includes("if (!isOwner)"), 'wizard route must gate on Master Admin');
  assert.ok(designerSrc.includes('if (isSubView && isOwner)'), 'toolbar wizard button must gate on Master Admin');

  const proposalsSrc = fs.readFileSync(path.join(repoRoot, 'web/designer/aiProposals.js'), 'utf8');
  assert.ok(proposalsSrc.includes('ai-proposal-detail-heading'), 'detail heading must exist for keyboard focus');
  assert.ok(proposalsSrc.includes('focusDetailHeading = true'), 'selecting proposal must move focus to detail heading');
  assert.ok(
    proposalsSrc.indexOf('busy = false;\n        await load();') > 0,
    'busy must be cleared before reloading proposal list',
  );

  const usersSrc = fs.readFileSync(path.join(repoRoot, 'web/settings/users.js'), 'utf8');
  assert.ok(usersSrc.includes("className: 'data-table responsive-table', 'data-testid': 'user-grants-table'"));
  assert.ok(usersSrc.includes("'aria-label': `${appAriaPrefix} — ${t('ui.settings.roles.openGrant')}`"));
});
