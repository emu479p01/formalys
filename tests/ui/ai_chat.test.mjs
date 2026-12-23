import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

import {
  AI_END_REASONS,
  endReasonLabel,
  toolDisplayName,
  parseSafeTextSegments,
  shouldSendOnComposerKey,
  nextPollBackoffMs,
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

test('all contract end reasons and tool names are localized in EN and TH', () => {
  const tools = [
    'get_capabilities',
    'list_artifacts',
    'get_artifact',
    'get_schema',
    'validate_changes',
    'propose_changes',
    'list_proposals',
  ];

  for (const locale of ['en', 'th']) {
    setLocale(locale);
    for (const reason of AI_END_REASONS) {
      const label = endReasonLabel(reason, t);
      assert.ok(label && label !== reason && !label.startsWith('ui.'), `${locale}: missing reason ${reason}`);
    }
    for (const tool of tools) {
      const label = toolDisplayName(tool, t);
      assert.ok(label && label !== tool && !label.startsWith('ui.'), `${locale}: missing tool ${tool}`);
    }
    assert.ok(providerLabel('claude_cli', t).includes('Claude'));
  }
  setLocale('en');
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
