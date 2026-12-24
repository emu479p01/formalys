import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

import {
  AI_END_REASONS,
  AI_TOOL_NAMES,
  endReasonLabel,
  toolDisplayName,
  parseSafeTextSegments,
  shouldSendOnComposerKey,
  nextPollBackoffMs,
  advanceRunCursor,
  idKey,
  findById,
  reconcileToolSteps,
} from '../../web/designer/aiChat.js';
import {
  buildConnectionPayload,
  isCliProvider,
  providerLabel,
  parsePositiveIntOrNull,
} from '../../web/settings/ai.js';
import { matchRoute } from '../../web/core/router.js';
import { canAccessSettingsSection, buildBreadcrumbs } from '../../web/core/nav.js';
import { EN_MESSAGES } from '../../web/core/locales/en.js';
import { TH_MESSAGES } from '../../web/core/locales/th.js';
import { setLocale, t } from '../../web/core/i18n.js';

const ROOT = path.resolve(import.meta.dirname, '..', '..');

test('parseSafeTextSegments keeps untrusted HTML and markdown links as plain text and splits code blocks', () => {
  const input = 'Hello <img src=x onerror=alert(1)> [click](https://evil.test)\n```json\n{"a":1}\n```\nDone.';
  const segs = parseSafeTextSegments(input);
  assert.equal(segs.length, 3);
  assert.equal(segs[0].type, 'text');
  assert.ok(segs[0].value.includes('<img src=x onerror=alert(1)>'));
  assert.ok(segs[0].value.includes('[click](https://evil.test)'));
  assert.equal(segs[1].type, 'code');
  assert.equal(segs[1].lang, 'json');
  assert.equal(segs[1].value, '{"a":1}\n');
  assert.equal(segs[2].type, 'text');
  assert.equal(segs[2].value, '\nDone.');
});

test('shouldSendOnComposerKey respects Enter, Shift+Enter, modifiers, and Thai IME composition', () => {
  assert.equal(shouldSendOnComposerKey({ key: 'Enter', shiftKey: false, isComposing: false, keyCode: 13 }), true);
  assert.equal(shouldSendOnComposerKey({ key: 'Enter', shiftKey: true, isComposing: false, keyCode: 13 }), false);
  assert.equal(shouldSendOnComposerKey({ key: 'Enter', ctrlKey: true }), false);
  assert.equal(shouldSendOnComposerKey({ key: 'Enter', metaKey: true }), false);
  assert.equal(shouldSendOnComposerKey({ key: 'Enter', isComposing: true, keyCode: 13 }), false);
  assert.equal(shouldSendOnComposerKey({ key: 'Enter', isComposing: false, keyCode: 229 }), false);
  assert.equal(shouldSendOnComposerKey({ key: 'a' }), false);
});

test('nextPollBackoffMs increases and caps at 15000ms', () => {
  assert.equal(nextPollBackoffMs(1), 1000);
  assert.equal(nextPollBackoffMs(2), 2000);
  assert.equal(nextPollBackoffMs(3), 4000);
  assert.equal(nextPollBackoffMs(4), 8000);
  assert.equal(nextPollBackoffMs(5), 15000);
  assert.equal(nextPollBackoffMs(20), 15000);
});

test('all contract end reasons and real 7 MCP tool names are localized in EN and TH', () => {
  const expectedTools = [
    'get_capabilities',
    'get_artifact_schema',
    'get_change_set_schema',
    'list_artifacts',
    'validate_change_set',
    'propose_change_set',
    'get_proposal_status',
  ];
  assert.deepEqual(AI_TOOL_NAMES, expectedTools);

  for (const locale of ['en', 'th']) {
    setLocale(locale);
    for (const reason of AI_END_REASONS) {
      const label = endReasonLabel(reason, t);
      assert.ok(label && label !== reason && !label.startsWith('ui.'), `${locale}: missing reason ${reason}`);
    }
    for (const tool of expectedTools) {
      const label = toolDisplayName(tool, t);
      assert.ok(label && label !== tool && !label.startsWith('ui.'), `${locale}: missing tool ${tool}`);
    }
    assert.ok(providerLabel('claude_cli', t).includes('Claude'));
  }
  setLocale('en');
});

test('regression #5: advanceRunCursor uses server next verbatim and deduplicates seq', () => {
  const seen = new Set();
  const batch1 = advanceRunCursor(0, [{ seq: 1, type: 'text', text: 'A' }], 1, seen);
  assert.equal(batch1.nextCursor, 1);
  assert.equal(batch1.accepted.length, 1);

  // Next poll uses after=1 and receives event 2 (not skipped!) plus a duplicate of 1 (ignored!).
  const batch2 = advanceRunCursor(
    batch1.nextCursor,
    [
      { seq: 1, type: 'text', text: 'A' },
      { seq: 2, type: 'tool', callId: 'c1', name: 'propose_change_set', state: 'done', proposalId: 7 },
    ],
    2,
    seen,
  );
  assert.equal(batch2.nextCursor, 2);
  assert.equal(batch2.accepted.length, 1);
  assert.equal(batch2.accepted[0].seq, 2);
  assert.equal(batch2.accepted[0].proposalId, 7);
});

test('regression #3: idKey and findById handle numeric IDs with string select values', () => {
  const conns = [{ id: 101, name: 'Numeric' }, { id: 202, name: 'Other' }];
  assert.equal(idKey(101), '101');
  assert.equal(idKey(null), '');
  const found = findById(conns, '101');
  assert.ok(found);
  assert.equal(found.id, 101);
  assert.equal(typeof found.id, 'number');
  assert.equal(findById(conns, '999'), null);
});

test('regression #8: reconcileToolSteps deduplicates saved and live tool cards', () => {
  const saved = [
    { id: 1, role: 'user', runId: 5, content: { text: 'hi' } },
    { id: 2, role: 'tool', runId: 5, content: { callId: 't1', name: 'list_artifacts', ok: true } },
    { id: 3, role: 'tool', runId: 5, content: { name: 'propose_change_set', proposalId: 99, ok: true } },
  ];
  const live = [
    { callId: 't1', name: 'list_artifacts', state: 'done' },
    { callId: 't2', name: 'propose_change_set', state: 'done', proposalId: 99 },
  ];
  const { saved: outSaved, live: outLive } = reconcileToolSteps(saved, live, 5);
  assert.equal(outSaved.length, 1);
  assert.equal(outSaved[0].role, 'user');
  assert.equal(outLive.length, 2);
});

test('regression guards for blockers #1, #2, #3, #4, #6, #7, #9, #10', () => {
  const chatSrc = fs.readFileSync(path.join(ROOT, 'web/designer/aiChat.js'), 'utf8');
  const designerSrc = fs.readFileSync(path.join(ROOT, 'web/designer/designer.js'), 'utf8');
  const settingsSrc = fs.readFileSync(path.join(ROOT, 'web/settings/ai.js'), 'utf8');
  const apiSrc = fs.readFileSync(path.join(ROOT, 'web/core/api.js'), 'utf8');

  // #1: approval uses in-place notice & non-remounting metadata reload
  assert.ok(chatSrc.includes('onNotice: showInPlaceNotice'));
  assert.ok(designerSrc.includes('reloadMetadata({ render: false })'));
  assert.ok(designerSrc.includes('hadDirtyBefore || hasDirtyNow'));

  // #2: async responses gated by viewGen, controls disabled while convLoading
  assert.ok(chatSrc.includes('let viewGen = 0;'));
  assert.ok(chatSrc.includes('convLoading'));

  // #3: effective connection bound to active conversation
  assert.ok(chatSrc.includes('activeConversation.connectionId'));

  // #4: connection modal tracks teardown & clears secret on close/account change
  assert.ok(settingsSrc.includes('secretClearers'));
  assert.ok(settingsSrc.includes('clearSecret();'));
  assert.ok(settingsSrc.includes('state.scoped.onClear(teardownAll)'));

  // #6: AbortSignal forwarded in api.js, pause/resume lifecycle in aiChat.js & designer.js
  assert.ok(apiSrc.includes('signal = undefined'));
  assert.ok(apiSrc.includes("err.code === 'aborted'") || apiSrc.includes("'aborted'"));
  assert.ok(chatSrc.includes('chatPanel.pause') || designerSrc.includes('chatPanel.pause()'));
  assert.ok(designerSrc.includes('chatPanel.resume()'));

  // #7: drafts keyed per conversation, cleared only after server accepts message
  assert.ok(chatSrc.includes('draftsByConv'));
  const postIdx = chatSrc.indexOf('/messages`,');
  const delIdx = chatSrc.indexOf('draftsByConv.delete(origDraftKey)');
  assert.ok(postIdx > 0 && delIdx > postIdx, 'draft must be cleared only after POST succeeds');

  // #9: narrow sheet uses modal semantics and Tab trap
  assert.ok(chatSrc.includes("root.setAttribute('aria-modal', 'true')"));

  // #10: streaming buffer cleared only when transcript refresh succeeds
  assert.ok(chatSrc.includes('if (refreshedOk && !destroyed && openState && myGen === viewGen)'));
});

test('buildConnectionPayload enforces write-only secret, baseUrl+secret rule, CLI warning, and limits', () => {
  assert.equal(isCliProvider('claude_cli'), true);
  assert.equal(isCliProvider('codex_cli'), true);
  assert.equal(isCliProvider('anthropic'), false);

  // Never sends empty secret string
  const noSecret = buildConnectionPayload({
    existing: { id: 'c1', provider: 'anthropic', baseUrl: null, hasSecret: true },
    scope: 'organization',
    provider: 'anthropic',
    name: 'Org Claude',
    model: 'claude-sonnet-4-5',
    secret: '',
    enabled: true,
  });
  assert.equal(noSecret.errorKey, undefined);
  assert.equal('secret' in noSecret.payload, false);

  // Changing baseUrl when a secret is stored requires a new secret
  const baseUrlNoSecret = buildConnectionPayload({
    existing: { id: 'c2', provider: 'openai_compatible', baseUrl: 'https://a.example/v1', hasSecret: true },
    scope: 'organization',
    provider: 'openai_compatible',
    name: 'Custom',
    model: 'gpt-x',
    baseUrl: 'https://b.example/v1',
    secret: '',
    enabled: true,
  });
  assert.equal(baseUrlNoSecret.errorKey, 'ui.aiSettings.errorBaseUrlNeedsSecret');

  const baseUrlWithSecret = buildConnectionPayload({
    existing: { id: 'c2', provider: 'openai_compatible', baseUrl: 'https://a.example/v1', hasSecret: true },
    scope: 'organization',
    provider: 'openai_compatible',
    name: 'Custom',
    model: 'gpt-x',
    baseUrl: 'https://b.example/v1',
    secret: 'sk-new-secret',
    enabled: true,
  });
  assert.equal(baseUrlWithSecret.errorKey, undefined);
  assert.equal(baseUrlWithSecret.payload.secret, 'sk-new-secret');

  // CLI cannot be enabled without acknowledging subscription warning
  const cliNoAck = buildConnectionPayload({
    scope: 'organization',
    provider: 'claude_cli',
    name: 'Server Claude',
    model: 'claude-sonnet-4-5',
    enabled: true,
    acknowledgeWarning: false,
  });
  assert.equal(cliNoAck.errorKey, 'ui.aiSettings.errorWarningRequired');

  const cliWithAck = buildConnectionPayload({
    scope: 'organization',
    provider: 'claude_cli',
    name: 'Server Claude',
    model: 'claude-sonnet-4-5',
    enabled: true,
    acknowledgeWarning: true,
  });
  assert.equal(cliWithAck.errorKey, undefined);
  assert.equal(cliWithAck.payload.acknowledgeWarning, true);
  assert.equal('secret' in cliWithAck.payload, false);

  // Invalid limit rejected
  assert.equal(parsePositiveIntOrNull(''), null);
  assert.equal(parsePositiveIntOrNull('42'), 42);
  assert.ok(Number.isNaN(parsePositiveIntOrNull('0')));
  assert.ok(Number.isNaN(parsePositiveIntOrNull('1.5')));
  const badLimit = buildConnectionPayload({
    scope: 'organization',
    provider: 'openai',
    name: 'Org OAI',
    model: 'gpt-5',
    dailyRuns: '0',
  });
  assert.equal(badLimit.errorKey, 'ui.aiSettings.errorLimitInvalid');
});

test('/settings/ai route is Master Admin only and has EN/TH breadcrumbs', () => {
  const r = matchRoute('/settings/ai');
  assert.equal(r.name, 'settings');
  assert.equal(r.area, 'settings');
  assert.equal(r.params.section, 'ai');

  assert.equal(canAccessSettingsSection({ isMasterAdmin: true }, {}, 'ai'), true);
  assert.equal(canAccessSettingsSection({ isMasterAdmin: false, capabilities: { securityAdmin: true } }, {}, 'ai'), false);
  assert.equal(canAccessSettingsSection({ isMasterAdmin: false, capabilities: { maintenance: true } }, {}, 'ai'), false);

  setLocale('en');
  const crumbs = buildBreadcrumbs(r, { meta: { apps: [] } });
  assert.equal(crumbs[crumbs.length - 1].label, EN_MESSAGES['ui.settings.tabAi']);
  setLocale('th');
  const crumbsTh = buildBreadcrumbs(r, { meta: { apps: [] } });
  assert.equal(crumbsTh[crumbsTh.length - 1].label, TH_MESSAGES['ui.settings.tabAi']);
  setLocale('en');
});

test('security and reuse guards for aiChat.js and ai.js', () => {
  const chatSrc = fs.readFileSync(path.join(ROOT, 'web/designer/aiChat.js'), 'utf8');
  const settingsSrc = fs.readFileSync(path.join(ROOT, 'web/settings/ai.js'), 'utf8');

  for (const [name, src] of [['aiChat.js', chatSrc], ['ai.js', settingsSrc]]) {
    assert.equal(/innerHTML|outerHTML|insertAdjacentHTML|document\.write/.test(src), false, `${name} must not inject HTML`);
    assert.equal(/\bstyle\s*=/.test(src), false, `${name} must not use inline style attributes`);
  }

  // Reuses shared proposal card from aiProposals.js instead of duplicating approval rules
  assert.ok(chatSrc.includes("from './aiProposals.js'"));
  assert.ok(chatSrc.includes('renderProposalCard('));
  assert.equal(chatSrc.includes('buildApproveProposalPayload('), false);
});
