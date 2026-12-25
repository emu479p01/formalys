import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

import {
  AI_DATA_TOOL_NAMES,
  reconcileToolSteps,
  titleConversation,
  toolDisplayName,
  toolStepNote,
} from '../../web/core/aiChatShared.js';
import {
  PROPOSAL_STATUSES,
  findRecordHref,
  formatProposalValue,
  proposalStatusLabel,
  normalizeAssistantAvailability,
} from '../../web/work/aiAssistant.js';
import {
  normalizeAppPolicy,
  buildPolicyPayload,
  summarizePolicy,
  blockedFieldReasonLabel,
} from '../../web/settings/aiData.js';
import { matchRoute } from '../../web/core/router.js';
import { canAccessSettingsSection, buildBreadcrumbs } from '../../web/core/nav.js';
import { EN_MESSAGES } from '../../web/core/locales/en.js';
import { TH_MESSAGES } from '../../web/core/locales/th.js';
import { setLocale, t } from '../../web/core/i18n.js';

const ROOT = path.resolve(import.meta.dirname, '..', '..');

test('all 6 data tool names and proposal statuses are localized in EN and TH', () => {
  assert.deepEqual(AI_DATA_TOOL_NAMES, [
    'describe_data',
    'search_records',
    'get_record',
    'summarize_records',
    'propose_record_create',
    'propose_record_update',
  ]);
  for (const locale of ['en', 'th']) {
    setLocale(locale);
    for (const tool of AI_DATA_TOOL_NAMES) {
      const label = toolDisplayName(tool, t);
      assert.ok(label && label !== tool && !label.startsWith('ui.'), `${locale}: missing tool ${tool}`);
    }
    for (const status of PROPOSAL_STATUSES) {
      const label = proposalStatusLabel(status, t);
      assert.ok(label && label !== status && !label.startsWith('ui.'), `${locale}: missing status ${status}`);
    }
    assert.ok(blockedFieldReasonLabel('encrypted', t).length > 0);
    assert.ok(blockedFieldReasonLabel('attachment', t).length > 0);
  }
  setLocale('en');
});

test('reconcileToolSteps deduplicates saved and live recordProposalId steps', () => {
  const saved = [
    { id: 1, role: 'user', runId: 9, content: { text: 'create customer' } },
    { id: 2, role: 'tool', runId: 9, content: { name: 'propose_record_create', recordProposalId: 42, ok: true } },
  ];
  const live = [
    { callId: 'c1', name: 'propose_record_create', state: 'done', recordProposalId: 42 },
  ];
  const res = reconcileToolSteps(saved, live, 9);
  assert.equal(res.saved.length, 1);
  assert.equal(res.live.length, 1);
});

test('findRecordHref builds link to saved record form', () => {
  const meta = {
    forms: [{ name: 'customerForm', table: 'Customer', app: 'sales' }],
  };
  assert.equal(findRecordHref(meta, 'sales', 'Customer', 12), '/app/sales/form/customerForm/12');
  assert.equal(findRecordHref(meta, 'sales', 'OtherTable', 12), null);
  assert.equal(findRecordHref(meta, 'sales', 'Customer', null), null);
});

test('normalizeAssistantAvailability and formatProposalValue handle edge cases', () => {
  assert.deepEqual(
    normalizeAssistantAvailability({ available: true, reason: null, connections: [{ id: 1 }] }),
    { available: true, reason: null, connections: [{ id: 1 }] },
  );
  assert.deepEqual(
    normalizeAssistantAvailability({ available: false, reason: 'data_off' }),
    { available: false, reason: 'data_off', connections: [] },
  );
  setLocale('en');
  assert.equal(formatProposalValue(null), '—');
  assert.equal(formatProposalValue(''), '—');
  assert.equal(formatProposalValue(true), EN_MESSAGES['ui.common.yes']);
  assert.equal(formatProposalValue(false), EN_MESSAGES['ui.common.no']);
  assert.equal(formatProposalValue('Acme'), 'Acme');
});

test('aiData policy helpers enforce read-required and blocked fields', () => {
  const normalized = normalizeAppPolicy({
    app: 'sales',
    label: 'Sales',
    enabled: true,
    tables: [
      {
        name: 'Customer',
        label: 'Customer',
        read: false,
        create: true,
        edit: true,
        fields: [
          { name: 'name', label: 'Name', type: 'text', open: true, blocked: null },
          { name: 'taxId', label: 'Tax ID', type: 'text', open: true, blocked: 'encrypted' },
          { name: 'logo', label: 'Logo', type: 'file', open: true, blocked: 'attachment' },
        ],
      },
    ],
  });
  assert.equal(normalized.tables[0].create, false);
  assert.equal(normalized.tables[0].edit, false);
  assert.equal(normalized.tables[0].fields[1].open, false);
  assert.equal(normalized.tables[0].fields[2].open, false);

  normalized.tables[0].read = true;
  normalized.tables[0].create = true;
  const payload = buildPolicyPayload(normalized);
  assert.deepEqual(payload, {
    enabled: true,
    tables: [{ name: 'Customer', read: true, create: true, edit: false, fields: ['name'] }],
  });

  const summary = summarizePolicy(normalized);
  assert.equal(summary.openTables, 1);
  assert.equal(summary.createTables, 1);
  assert.equal(summary.editTables, 0);
  assert.equal(summary.openFields, 1);
  assert.equal(summary.lockedFields, 2);
});

test('/settings/ai-data route is Master Admin only and has EN/TH breadcrumbs', () => {
  const r = matchRoute('/settings/ai-data');
  assert.equal(r.name, 'settings');
  assert.equal(r.area, 'settings');
  assert.equal(r.params.section, 'ai-data');

  assert.equal(canAccessSettingsSection({ isMasterAdmin: true }, {}, 'ai-data'), true);
  assert.equal(canAccessSettingsSection({ isMasterAdmin: false, capabilities: { securityAdmin: true } }, {}, 'ai-data'), false);
  assert.equal(canAccessSettingsSection({ isMasterAdmin: false, capabilities: { maintenance: true } }, {}, 'ai-data'), false);

  setLocale('en');
  assert.equal(buildBreadcrumbs(r, { meta: { apps: [] } }).at(-1).label, EN_MESSAGES['ui.settings.tabAiData']);
  setLocale('th');
  assert.equal(buildBreadcrumbs(r, { meta: { apps: [] } }).at(-1).label, TH_MESSAGES['ui.settings.tabAiData']);
  setLocale('en');
});

test('api.js translates network and aborted errors and new UI modules stay XSS/style safe', () => {
  const apiSrc = fs.readFileSync(path.join(ROOT, 'web/core/api.js'), 'utf8');
  assert.ok(apiSrc.includes("t('ui.api.networkError')"));
  assert.ok(apiSrc.includes("t('ui.api.aborted')"));
  assert.ok(EN_MESSAGES['ui.api.networkError']);
  assert.ok(TH_MESSAGES['ui.api.networkError']);
  assert.notEqual(EN_MESSAGES['ui.api.networkError'], TH_MESSAGES['ui.api.networkError']);

  for (const rel of ['web/core/aiChatShared.js', 'web/work/aiAssistant.js', 'web/settings/aiData.js']) {
    const src = fs.readFileSync(path.join(ROOT, rel), 'utf8');
    assert.equal(/innerHTML|outerHTML|insertAdjacentHTML|document\.write/.test(src), false, `${rel} must not inject HTML`);
    assert.equal(/\bstyle\s*=/.test(src), false, `${rel} must not use inline style attributes`);
  }
});

test('a finished step says nothing about ok, and a new conversation takes its first message as name', () => {
  assert.equal(toolStepNote({ name: 'search_records', summary: 'search_records: ok' }), '');
  assert.equal(toolStepNote({ name: 'get_record', summary: 'get_record: failed', diagnostics: 'Not available' }), 'Not available');
  assert.equal(toolStepNote({ name: 'get_record', summary: 'get_record: failed' }), '');
  assert.equal(toolStepNote({ name: 'search_records', summary: '2 records found' }), '2 records found');
  const list = [{ id: 1, title: '' }, { id: 2, title: 'Kept' }];
  titleConversation(list, 1, 'ก'.repeat(70));
  titleConversation(list, 2, 'Other');
  assert.deepEqual(list.map((c) => c.title), ['ก'.repeat(60), 'Kept']);
});
